//! Attachments downloaded from the server, kept decoded and encrypted with the rest of the
//! database (#24) until they are the least recently used past [`KEPT_PARTS_LIMIT`], go unused for
//! [`AGE`] or their message is gone.

use std::io::Read;
use std::time::{Duration, SystemTime};

use engine::MessageId;
use rusqlite::{OptionalExtension, Transaction, params};

use crate::messages::unix_seconds;
use crate::{Error, Result, Store};

const CHUNK: u64 = 1 << 20;
/// The most bytes of attachments kept: a larger one isn't worth keeping.
pub const KEPT_PARTS_LIMIT: u64 = 256 << 20;
const AGE: Duration = Duration::from_secs(30 * 24 * 60 * 60);

impl Store {
    /// Keeps `content`, the decoded `part` of `message`, in place of any copy kept before. Each
    /// chunk is a transaction of its own, so a large part doesn't hold the write lock from
    /// other connections; the part is found only once its last chunk is in.
    pub fn cache_part(&mut self, message: MessageId, part: &[u32], content: impl Read) -> Result<()> {
        let now = unix_seconds(SystemTime::now());
        let tx = self.write()?;
        tx.execute(
            "DELETE FROM cached_parts WHERE message_id = ?1 AND part = ?2",
            params![message.0, section(part)],
        )?;
        let id: i64 = tx.query_row(
            "INSERT INTO cached_parts (message_id, part, size, used_at) VALUES (?1, ?2, NULL, ?3)
             RETURNING id",
            params![message.0, section(part), now],
            |row| row.get(0),
        )?;
        tx.commit()?;
        let size = self.cache_chunks(id, content).inspect_err(|_| {
            drop(self.conn.execute("DELETE FROM cached_parts WHERE id = ?1", [id]));
        })?;
        let tx = self.write()?;
        tx.execute(
            "UPDATE cached_parts SET size = ?2 WHERE id = ?1",
            params![id, size],
        )?;
        evict(&tx, now, KEPT_PARTS_LIMIT)?;
        tx.commit()?;
        Ok(())
    }

    fn cache_chunks(&mut self, id: i64, mut content: impl Read) -> Result<usize> {
        let mut size = 0;
        let mut chunk = Vec::new();
        for seq in 0.. {
            chunk.clear();
            (&mut content)
                .take(CHUNK)
                .read_to_end(&mut chunk)
                .map_err(|error| Error::Database(format!("reading the attachment to keep: {error}")))?;
            if chunk.is_empty() {
                break;
            }
            self.conn.execute(
                "INSERT INTO cached_chunks (part_id, seq, bytes) VALUES (?1, ?2, ?3)",
                params![id, seq, chunk],
            )?;
            size += chunk.len();
        }
        Ok(size)
    }

    /// Whether `part` of `message` is kept, without counting as a use of it.
    pub fn has_cached_part(&self, message: MessageId, part: &[u32]) -> Result<bool> {
        Ok(self
            .conn
            .prepare_cached(
                "SELECT 1 FROM cached_parts WHERE message_id = ?1 AND part = ?2 AND size IS NOT NULL",
            )?
            .exists(params![message.0, section(part)])?)
    }

    /// Hands the kept `part` of `message` to `write` a chunk at a time; false when none is kept.
    pub fn cached_part<E: From<Error>>(
        &mut self,
        message: MessageId,
        part: &[u32],
        mut write: impl FnMut(&[u8]) -> std::result::Result<(), E>,
    ) -> std::result::Result<bool, E> {
        let failed = |error: rusqlite::Error| E::from(error.into());
        let id: Option<i64> = self
            .conn
            .query_row(
                "UPDATE cached_parts SET used_at = ?3
                 WHERE message_id = ?1 AND part = ?2 AND size IS NOT NULL RETURNING id",
                params![message.0, section(part), unix_seconds(SystemTime::now())],
                |row| row.get(0),
            )
            .optional()
            .map_err(failed)?;
        let Some(id) = id else {
            return Ok(false);
        };
        let mut chunks = self
            .conn
            .prepare_cached("SELECT bytes FROM cached_chunks WHERE part_id = ?1 ORDER BY seq")
            .map_err(failed)?;
        let mut rows = chunks.query([id]).map_err(failed)?;
        while let Some(row) = rows.next().map_err(failed)? {
            write(
                row.get_ref(0)
                    .and_then(|bytes| Ok(bytes.as_blob()?))
                    .map_err(failed)?,
            )?;
        }
        Ok(true)
    }
}

pub(crate) fn section(part: &[u32]) -> String {
    part.iter().map(u32::to_string).collect::<Vec<_>>().join(".")
}

fn evict(tx: &Transaction, now: u64, limit: u64) -> Result<()> {
    tx.execute(
        "DELETE FROM cached_parts WHERE used_at < ?1",
        [now.saturating_sub(AGE.as_secs())],
    )?;
    tx.execute(
        "DELETE FROM cached_parts WHERE id IN (
             SELECT id FROM (
                 SELECT id, sum(size) OVER (ORDER BY used_at DESC, id DESC) AS kept FROM cached_parts
                 WHERE size IS NOT NULL
             ) WHERE kept > ?1
         )",
        [limit],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use engine::{
        Account, AccountId, Envelope, Flags, Identities, Identity, Mailbox, MessageSummary, TlsMode, Uid,
    };
    use tempfile::TempDir;

    use super::*;
    use crate::{KeySource, TestKey};

    fn store_with_messages(count: u32) -> (TempDir, Store, Vec<MessageId>) {
        let dir = TempDir::new().unwrap();
        let mut store = Store::open_new(&dir.path().join("mail.db"), &TestKey.key().unwrap()).unwrap();
        let identity = Identity {
            name: None,
            email: "a@example.com".into(),
            reply_to: None,
            signature: String::new(),
        };
        let account = Account {
            id: AccountId(1),
            name: None,
            protocol: engine::Protocol::Imap,
            host: "localhost".into(),
            port: 993,
            tls: TlsMode::Implicit,
            username: "a".into(),
            smtp: engine::SmtpServer::named_like("localhost", "a"),
            identities: Identities::new(identity),
            oauth: None,
        };
        store.save_account(&account).unwrap();
        let inbox = Mailbox {
            name: "INBOX".into(),
            delimiter: None,
            role: None,
            spare_role: None,
            sync: None,
        };
        let inbox = store.save_mailbox(AccountId(1), &inbox).unwrap();
        let summaries: Vec<_> = (1..=count)
            .map(|uid| MessageSummary {
                uid: Uid::new(uid).unwrap(),
                flags: Flags::default(),
                envelope: Envelope::default(),
                modseq: None,
            })
            .collect();
        let ids = store.add_messages(inbox, &summaries).unwrap();
        (dir, store, ids)
    }

    fn kept(store: &mut Store, message: MessageId, part: &[u32]) -> Option<(Vec<u8>, usize)> {
        let mut content = Vec::new();
        let mut chunks = 0;
        let found = store
            .cached_part(message, part, |chunk| {
                content.extend_from_slice(chunk);
                chunks += 1;
                Ok::<_, Error>(())
            })
            .unwrap();
        found.then_some((content, chunks))
    }

    fn kept_parts(store: &Store) -> Vec<(u64, String)> {
        let mut parts = store
            .conn
            .prepare("SELECT message_id, part FROM cached_parts ORDER BY message_id, part")
            .unwrap();
        parts
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    #[test]
    fn a_kept_part_comes_back_a_mebibyte_at_a_time() {
        let (_dir, mut store, ids) = store_with_messages(1);
        let content: Vec<u8> = (0..(5 << 19)).map(|n: u32| n as u8).collect();
        store.cache_part(ids[0], &[1, 2], content.as_slice()).unwrap();
        assert_eq!(kept(&mut store, ids[0], &[1, 2]), Some((content, 3)));
    }

    /// `content` to keep, and once its first chunk is read, what `other`, a connection that
    /// gives up at once on a locked database, made of keeping another part and finding this one.
    struct Meanwhile<'a> {
        content: &'a [u8],
        other: Store,
        message: MessageId,
        saw: Option<(Result<()>, bool)>,
    }

    impl Read for Meanwhile<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if self.saw.is_none() && self.content.len() <= 2 << 20 {
                let wrote = self.other.cache_part(self.message, &[3], &b"meanwhile"[..]);
                let found = self
                    .other
                    .cached_part(self.message, &[2], |_| Ok::<_, Error>(()))
                    .map_err(std::io::Error::other)?;
                self.saw = Some((wrote, found));
            }
            self.content.read(buf)
        }
    }

    #[test]
    fn keeping_a_large_part_neither_locks_out_other_writers_nor_shows_it_half_kept() {
        let (dir, mut store, ids) = store_with_messages(1);
        let other = Store::open(&dir.path().join("mail.db"), &TestKey.key().unwrap()).unwrap();
        other.conn.busy_timeout(Duration::ZERO).unwrap();
        let content = vec![7; 3 << 20];
        let mut meanwhile = Meanwhile {
            content: &content,
            other,
            message: ids[0],
            saw: None,
        };
        store.cache_part(ids[0], &[2], &mut meanwhile).unwrap();
        assert_eq!(meanwhile.saw, Some((Ok(()), false)));
        assert_eq!(
            kept(&mut store, ids[0], &[2]).map(|(bytes, _)| bytes),
            Some(content)
        );
    }

    struct Fails;

    impl Read for Fails {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("connection reset"))
        }
    }

    #[test]
    fn a_part_that_fails_to_read_halfway_is_not_kept() {
        let (_dir, mut store, ids) = store_with_messages(1);
        let content = vec![7; 3 << 19];
        assert!(
            store
                .cache_part(ids[0], &[2], content.as_slice().chain(Fails))
                .is_err()
        );
        let chunks: u32 = store
            .conn
            .query_row("SELECT count(*) FROM cached_chunks", [], |row| row.get(0))
            .unwrap();
        assert_eq!(
            (kept(&mut store, ids[0], &[2]), kept_parts(&store), chunks),
            (None, vec![], 0)
        );
    }

    #[test]
    fn keeping_a_part_again_replaces_it_and_no_other_is_found() {
        let (_dir, mut store, ids) = store_with_messages(1);
        store.cache_part(ids[0], &[2], &b"first"[..]).unwrap();
        store.cache_part(ids[0], &[2], &b"second"[..]).unwrap();
        assert_eq!(kept(&mut store, ids[0], &[2]), Some((b"second".to_vec(), 1)));
        assert_eq!(kept(&mut store, ids[0], &[1, 2]), None);
    }

    #[test]
    fn kept_parts_go_with_their_message() {
        let (_dir, mut store, ids) = store_with_messages(2);
        store.cache_part(ids[0], &[2], &b"gone"[..]).unwrap();
        store.cache_part(ids[1], &[2], &b"stays"[..]).unwrap();
        store.remove_message(ids[0]).unwrap();
        let chunks: u32 = store
            .conn
            .query_row("SELECT count(*) FROM cached_chunks", [], |row| row.get(0))
            .unwrap();
        assert_eq!((kept_parts(&store), chunks), (vec![(ids[1].0, "2".into())], 1));
    }

    fn used_at(store: &mut Store, used: &[(u64, MessageId)]) {
        for (_, id) in used {
            store.cache_part(*id, &[2], &[0; 10][..]).unwrap();
        }
        for (seconds, id) in used {
            store
                .conn
                .execute(
                    "UPDATE cached_parts SET used_at = ?1 WHERE message_id = ?2",
                    params![seconds, id.0],
                )
                .unwrap();
        }
    }

    fn evict_at(store: &mut Store, now: u64, limit: u64) -> Vec<(u64, String)> {
        let tx = store.write().unwrap();
        evict(&tx, now, limit).unwrap();
        tx.commit().unwrap();
        kept_parts(store)
    }

    #[test]
    fn parts_unused_for_a_month_go_and_past_the_limit_the_least_recently_used() {
        let (_dir, mut store, ids) = store_with_messages(3);
        let part = |id: MessageId| (id.0, "2".to_owned());
        used_at(&mut store, &[(120, ids[0]), (99, ids[1]), (100, ids[2])]);
        let month_later = AGE.as_secs() + 100;
        assert_eq!(
            evict_at(&mut store, month_later, KEPT_PARTS_LIMIT),
            [part(ids[0]), part(ids[2])]
        );
        assert_eq!(evict_at(&mut store, month_later, 10), [part(ids[0])]);
    }
}
