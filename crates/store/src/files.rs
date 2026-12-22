//! Files agents attach to their drafts and sends (#416), kept decoded in chunks and encrypted with
//! the rest of the database until the draft that carries them goes.

use std::io::Read;
use std::time::{Duration, SystemTime};

use engine::LocalDraft;
use rusqlite::{Connection, OptionalExtension, params};

use crate::messages::unix_seconds;
use crate::{Error, Result, Store};

const CHUNK: u64 = 1 << 20;
/// How long a kept file waits for a saved draft to carry it before it is forgotten.
const UNCLAIMED: Duration = Duration::from_secs(24 * 60 * 60);

impl Store {
    /// Keeps `content`, of type `content_type`, for a draft to carry as `AttachedFile::kept`.
    /// Each chunk is a transaction of its own, so a large file doesn't hold the write lock from
    /// other connections. A file no saved draft carries within a day is forgotten.
    pub fn keep_file(&mut self, content_type: &str, mut content: impl Read) -> Result<u64> {
        let now = unix_seconds(SystemTime::now());
        let tx = self.write()?;
        tx.execute(
            "DELETE FROM kept_files WHERE draft IS NULL AND kept_at < ?1",
            [now.saturating_sub(UNCLAIMED.as_secs())],
        )?;
        let id: u64 = tx.query_row(
            "INSERT INTO kept_files (content_type, size, kept_at) VALUES (?1, NULL, ?2) RETURNING id",
            params![content_type, now],
            |row| row.get(0),
        )?;
        tx.commit()?;
        let size = self.keep_chunks(id, &mut content).inspect_err(|_| {
            drop(self.forget_kept_file(id));
        })?;
        self.conn
            .execute("UPDATE kept_files SET size = ?2 WHERE id = ?1", params![id, size])?;
        Ok(id)
    }

    /// The type and bytes of kept file `id`, or `None` once it is gone.
    pub fn kept_file(&self, id: u64) -> Result<Option<(String, Vec<u8>)>> {
        let content_type: Option<String> = self
            .conn
            .query_row(
                "SELECT content_type FROM kept_files WHERE id = ?1 AND size IS NOT NULL",
                [id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(content_type) = content_type else {
            return Ok(None);
        };
        let mut chunks = self
            .conn
            .prepare_cached("SELECT bytes FROM kept_file_chunks WHERE file_id = ?1 ORDER BY seq")?;
        let mut data = Vec::new();
        let mut rows = chunks.query([id])?;
        while let Some(row) = rows.next()? {
            data.extend_from_slice(row.get_ref(0)?.as_blob().map_err(rusqlite::Error::from)?);
        }
        Ok(Some((content_type, data)))
    }

    /// [`Store::kept_file`] as building a message reads a file: one that is gone is `NotFound`.
    pub fn read_kept_file(&self, id: u64) -> std::io::Result<(String, Vec<u8>)> {
        self.kept_file(id)
            .map_err(std::io::Error::other)?
            .ok_or_else(|| std::io::ErrorKind::NotFound.into())
    }

    fn keep_chunks(&mut self, id: u64, content: &mut impl Read) -> Result<usize> {
        let mut size = 0;
        let mut chunk = Vec::new();
        for seq in 0.. {
            chunk.clear();
            (&mut *content)
                .take(CHUNK)
                .read_to_end(&mut chunk)
                .map_err(|error| Error::Database(format!("reading the file to keep: {error}")))?;
            if chunk.is_empty() {
                break;
            }
            self.conn.execute(
                "INSERT INTO kept_file_chunks (file_id, seq, bytes) VALUES (?1, ?2, ?3)",
                params![id, seq, chunk],
            )?;
            size += chunk.len();
        }
        Ok(size)
    }

    pub fn forget_kept_file(&mut self, id: u64) -> Result<()> {
        self.conn.execute("DELETE FROM kept_files WHERE id = ?1", [id])?;
        Ok(())
    }
}

/// Gives `draft` the kept files it carries and forgets those it carried before and no longer does.
pub(crate) fn link_kept_files(conn: &Connection, draft: &LocalDraft) -> Result<()> {
    let carried: Vec<u64> = draft.attachments.iter().filter_map(|file| file.kept).collect();
    let before: Vec<u64> = conn
        .prepare_cached("SELECT id FROM kept_files WHERE draft = ?1")?
        .query_map([draft.id], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for gone in before.iter().filter(|id| !carried.contains(id)) {
        conn.execute("DELETE FROM kept_files WHERE id = ?1", [gone])?;
    }
    for id in &carried {
        conn.execute(
            "UPDATE kept_files SET draft = ?2 WHERE id = ?1",
            params![id, draft.id],
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use engine::{AccountId, Address, AttachedFile};
    use tempfile::TempDir;

    use super::*;

    fn store() -> (TempDir, Store) {
        let dir = TempDir::new().unwrap();
        let store = crate::drafts::tests::store(&dir);
        (dir, store)
    }

    fn draft_carrying(id: u64, kept: &[u64]) -> LocalDraft {
        let me = Address {
            name: None,
            email: "me@example.com".into(),
        };
        LocalDraft {
            attachments: kept
                .iter()
                .map(|&kept| AttachedFile {
                    path: String::new(),
                    name: format!("{kept}.pdf"),
                    size: 1,
                    kept: Some(kept),
                })
                .collect(),
            ..LocalDraft::new(id, AccountId(1), me)
        }
    }

    #[test]
    fn a_kept_file_reads_back_byte_for_byte_across_chunks() {
        let (_dir, mut store) = store();
        let data: Vec<u8> = (0..CHUNK * 2 + 7)
            .map(|i| u8::try_from(i % 251).unwrap())
            .collect();
        let id = store.keep_file("application/pdf", data.as_slice()).unwrap();
        assert_eq!(
            store.kept_file(id).unwrap(),
            Some(("application/pdf".to_owned(), data))
        );
    }

    #[test]
    fn a_forgotten_kept_file_is_gone() {
        let (_dir, mut store) = store();
        let id = store.keep_file("text/plain", &b"hi"[..]).unwrap();
        store.forget_kept_file(id).unwrap();
        assert_eq!(store.kept_file(id).unwrap(), None);
    }

    #[test]
    fn a_drafts_kept_files_go_with_it() {
        let (_dir, mut store) = store();
        let id = store.keep_file("text/plain", &b"hi"[..]).unwrap();
        store.put_draft(&draft_carrying(7, &[id])).unwrap();
        let carried = store.kept_file(id).unwrap().is_some();
        store.remove_draft(7).unwrap();
        assert_eq!((carried, store.kept_file(id).unwrap()), (true, None));
    }

    #[test]
    fn a_kept_file_the_draft_no_longer_carries_is_forgotten() {
        let (_dir, mut store) = store();
        let old = store.keep_file("text/plain", &b"old"[..]).unwrap();
        let new = store.keep_file("text/plain", &b"new"[..]).unwrap();
        store.put_draft(&draft_carrying(7, &[old])).unwrap();
        store.put_draft(&draft_carrying(7, &[new])).unwrap();
        assert_eq!(
            (
                store.kept_file(old).unwrap().is_none(),
                store.kept_file(new).unwrap().is_some()
            ),
            (true, true)
        );
    }
}
