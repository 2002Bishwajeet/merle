//! Files agents attach to their drafts and sends (#416), kept decoded in chunks and encrypted with
//! the rest of the database until the draft that carries them goes.

use std::io::{Read, Seek as _, Write};
use std::time::{Duration, SystemTime};

use engine::{AccountId, Action, LocalDraft, Undo};
use rusqlite::blob::ZeroBlob;
use rusqlite::{Connection, MAIN_DB, OptionalExtension, params};

use crate::messages::unix_seconds;
use crate::outbox::queue_in;
use crate::pop3::is_local;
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
        kept_file(&self.conn, id)
    }

    /// [`Store::kept_file`] as building a message reads a file: one that is gone is `NotFound`.
    pub fn read_kept_file(&self, id: u64) -> std::io::Result<(String, Vec<u8>)> {
        read_kept_file(&self.conn, id)
    }

    /// Queues saving draft `draft` in `account`'s Drafts mailbox as [`Store::queue`] does an
    /// [`Action::AppendDraft`], with the message `write` writes, reading the files this store
    /// keeps with the reader it is given. The message is written twice, to measure it and then
    /// into the outbox, so it is never whole in memory, and `write` must write the same bytes
    /// each time. A local account's Drafts copy is parsed, so it is written whole.
    pub fn queue_draft_written(
        &mut self,
        account: AccountId,
        draft: u64,
        mut write: impl FnMut(&mut dyn Write, &mut ReadKept<'_>) -> std::io::Result<()>,
    ) -> Result<Undo> {
        let failed = |error: std::io::Error| Error::Database(format!("writing draft {draft}: {error}"));
        let local = is_local(&self.conn, account)?;
        let mut size = Measured(0);
        if !local {
            write(&mut size, &mut |id| read_kept_file(&self.conn, id)).map_err(failed)?;
        }
        let tx = self.write()?;
        let mut message = Vec::new();
        if local {
            write(&mut message, &mut |id| read_kept_file(&tx, id)).map_err(failed)?;
        }
        let save = Action::AppendDraft {
            draft,
            message,
            replaces: Vec::new(),
        };
        let undo = queue_in(&tx, account, &save)?;
        if !local {
            tx.execute(
                "UPDATE outbox SET message = ?2 WHERE id = ?1",
                params![undo.queued, ZeroBlob(size.0)],
            )?;
            let row = i64::try_from(undo.queued).map_err(|error| Error::Database(error.to_string()))?;
            let mut blob = tx.blob_open(MAIN_DB, "outbox", "message", row, false)?;
            write(&mut blob, &mut |id| read_kept_file(&tx, id)).map_err(failed)?;
            if blob.stream_position().map_err(failed)? != size.0 {
                return Err(failed(std::io::ErrorKind::UnexpectedEof.into()));
            }
        }
        tx.commit()?;
        Ok(undo)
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

/// What reads a file the store keeps, as [`Store::read_kept_file`] does.
pub type ReadKept<'a> = dyn FnMut(u64) -> std::io::Result<(String, Vec<u8>)> + 'a;

/// How many bytes were written, of what is written to measure it.
struct Measured(u64);

impl Write for Measured {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0 = self
            .0
            .saturating_add(u64::try_from(bytes.len()).unwrap_or(u64::MAX));
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn kept_file(conn: &Connection, id: u64) -> Result<Option<(String, Vec<u8>)>> {
    let content_type: Option<String> = conn
        .query_row(
            "SELECT content_type FROM kept_files WHERE id = ?1 AND size IS NOT NULL",
            [id],
            |row| row.get(0),
        )
        .optional()?;
    let Some(content_type) = content_type else {
        return Ok(None);
    };
    let mut chunks =
        conn.prepare_cached("SELECT bytes FROM kept_file_chunks WHERE file_id = ?1 ORDER BY seq")?;
    let mut data = Vec::new();
    let mut rows = chunks.query([id])?;
    while let Some(row) = rows.next()? {
        data.extend_from_slice(row.get_ref(0)?.as_blob().map_err(rusqlite::Error::from)?);
    }
    Ok(Some((content_type, data)))
}

fn read_kept_file(conn: &Connection, id: u64) -> std::io::Result<(String, Vec<u8>)> {
    kept_file(conn, id)
        .map_err(std::io::Error::other)?
        .ok_or_else(|| std::io::ErrorKind::NotFound.into())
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
    use engine::{Address, AttachedFile};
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

    /// Writes "head", then each of `files` as the store keeps it, as a draft's message.
    fn write_files(
        files: &[u64],
    ) -> impl FnMut(&mut dyn Write, &mut ReadKept<'_>) -> std::io::Result<()> + '_ {
        move |out, kept| {
            out.write_all(b"head")?;
            for &id in files {
                out.write_all(&kept(id)?.1)?;
            }
            Ok(())
        }
    }

    #[test]
    fn a_draft_written_from_kept_files_is_queued_byte_for_byte() {
        let (_dir, mut store) = store();
        let data: Vec<u8> = (0..CHUNK + 3).map(|i| u8::try_from(i % 241).unwrap()).collect();
        let files = [
            store.keep_file("image/png", data.as_slice()).unwrap(),
            store.keep_file("text/plain", &b"tail"[..]).unwrap(),
        ];
        store
            .queue_draft_written(AccountId(1), 7, write_files(&files))
            .unwrap();
        let queued = store.next_action(AccountId(1)).unwrap().map(|next| next.action);
        let expected = [&b"head"[..], &data, b"tail"].concat();
        assert_eq!(
            queued,
            Some(Action::AppendDraft {
                draft: 7,
                message: expected,
                replaces: Vec::new(),
            })
        );
    }

    #[test]
    fn a_draft_written_differently_the_second_time_is_not_queued() {
        let (_dir, mut store) = store();
        let mut writes = 0;
        let error = store.queue_draft_written(AccountId(1), 7, |out, _| {
            writes += 1;
            out.write_all(&b"longer than the second"[..if writes == 1 { 22 } else { 6 }])
        });
        assert_eq!(
            (error.is_err(), store.next_action(AccountId(1)).unwrap()),
            (true, None)
        );
    }

    #[test]
    fn a_draft_whose_kept_file_is_gone_is_not_queued() {
        let (_dir, mut store) = store();
        let id = store.keep_file("text/plain", &b"hi"[..]).unwrap();
        store.forget_kept_file(id).unwrap();
        let files = [id];
        let error = store.queue_draft_written(AccountId(1), 7, write_files(&files));
        assert_eq!(
            (error.is_err(), store.next_action(AccountId(1)).unwrap()),
            (true, None)
        );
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
