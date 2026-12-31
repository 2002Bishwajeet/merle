//! Snooze (#23): a thread leaves its mailbox's list until a chosen time, then comes back unread.
//! The snoozes are kept here, so they survive restarts; the server only sees the
//! [`engine::SNOOZED`] keyword, queued with each change in the same transaction.

use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use engine::{
    AccountId, Action, Flags, MailboxId, MessageId, Messages, SNOOZED, StoreMode, ThreadId, Uid, UidValidity,
};
use rusqlite::{Transaction, params};

use crate::listing::ThreadRow;
use crate::messages::unix_seconds;
use crate::outbox::queue_in;
use crate::{Result, Store};

/// The copies a snooze change applies to, as `account, mailbox name, UIDVALIDITY, uid, keywords`,
/// from a query that joins `mailbox_messages c` to `mailboxes b`.
const COPY_COLUMNS: &str = "b.account_id, b.name, b.uid_validity, c.uid, b.keywords";

/// The copies of the messages of a thread in a mailbox. The `+` keeps SQLite from going through the whole mailbox for
/// them.
const IN_THREAD: &str = "+c.mailbox_id = ?1 AND m.thread_id = ?2";

const SNOOZE: &str = "INSERT OR REPLACE INTO snoozed (message_id, mailbox_id, until)
     SELECT c.message_id, c.mailbox_id, ?3 FROM mailbox_messages c JOIN messages m ON m.id = c.message_id
     WHERE +c.mailbox_id = ?1 AND m.thread_id = ?2";

const SNOOZES: &str = "SELECT DISTINCT c.message_id, s.until
     FROM mailbox_messages c JOIN messages m ON m.id = c.message_id
     LEFT JOIN snoozed s ON s.message_id = c.message_id AND s.mailbox_id = c.mailbox_id
     WHERE +c.mailbox_id = ?1 AND m.thread_id = ?2 ORDER BY c.message_id";

/// A copy whose snooze changes, for the server to hear about.
pub(crate) struct Copy {
    account: AccountId,
    mailbox: String,
    uid_validity: Option<u32>,
    uid: Option<u32>,
    /// Whether its mailbox on the server keeps [`SNOOZED`].
    keywords: bool,
}

impl Store {
    /// Snoozes the messages of `thread` in `mailbox` until `until`: they leave its list for
    /// [`Store::snoozed`] and carry [`SNOOZED`] on the server. Snoozing again moves the time.
    pub fn snooze(&mut self, mailbox: MailboxId, thread: ThreadId, until: SystemTime) -> Result<()> {
        let tx = self.write()?;
        tx.execute(SNOOZE, params![mailbox.0, thread.0, unix_seconds(until)])?;
        let copies = copies(&tx, IN_THREAD, params![mailbox.0, thread.0])?;
        tell_server(&tx, &copies, StoreMode::Add, &snoozed_keyword())?;
        tx.commit()?;
        Ok(())
    }

    /// Brings the snoozed messages of `thread` in `mailbox` back now, read or unread as they were.
    pub fn unsnooze(&mut self, mailbox: MailboxId, thread: ThreadId) -> Result<()> {
        let tx = self.write()?;
        let copies = copies(
            &tx,
            "s.mailbox_id = ?1 AND m.thread_id = ?2",
            params![mailbox.0, thread.0],
        )?;
        tx.execute(
            "DELETE FROM snoozed WHERE mailbox_id = ?1
             AND message_id IN (SELECT id FROM messages WHERE thread_id = ?2)",
            params![mailbox.0, thread.0],
        )?;
        tell_server(&tx, &copies, StoreMode::Remove, &snoozed_keyword())?;
        tx.commit()?;
        Ok(())
    }

    /// The messages of `thread` in `mailbox`, each with when it comes back if it is snoozed there, for
    /// [`Store::restore_snoozes`].
    pub fn snoozes(
        &self,
        mailbox: MailboxId,
        thread: ThreadId,
    ) -> Result<Vec<(MessageId, Option<SystemTime>)>> {
        let mut stmt = self.conn.prepare_cached(SNOOZES)?;
        let snoozes = stmt.query_map(params![mailbox.0, thread.0], |row| {
            let until: Option<u64> = row.get(1)?;
            let until = until.map(|secs| UNIX_EPOCH + Duration::from_secs(secs));
            Ok((MessageId(row.get(0)?), until))
        })?;
        Ok(snoozes.collect::<rusqlite::Result<_>>()?)
    }

    /// Snoozes each of `messages` still in `mailbox` until its time again, or brings it back now without
    /// one, read or unread as it is.
    pub fn restore_snoozes(
        &mut self,
        mailbox: MailboxId,
        messages: &[(MessageId, Option<SystemTime>)],
    ) -> Result<()> {
        let tx = self.write()?;
        let (mut away, mut back) = (Vec::new(), Vec::new());
        for (message, until) in messages {
            let place = params![mailbox.0, message.0];
            match until {
                Some(until) => {
                    tx.execute(
                        "INSERT OR REPLACE INTO snoozed (message_id, mailbox_id, until)
                         SELECT DISTINCT message_id, mailbox_id, ?3 FROM mailbox_messages
                         WHERE mailbox_id = ?1 AND message_id = ?2",
                        params![mailbox.0, message.0, unix_seconds(*until)],
                    )?;
                    away.extend(copies(&tx, "c.mailbox_id = ?1 AND c.message_id = ?2", place)?);
                }
                None => {
                    back.extend(copies(&tx, "s.mailbox_id = ?1 AND s.message_id = ?2", place)?);
                    tx.execute(
                        "DELETE FROM snoozed WHERE mailbox_id = ?1 AND message_id = ?2",
                        place,
                    )?;
                }
            }
        }
        tell_server(&tx, &away, StoreMode::Add, &snoozed_keyword())?;
        tell_server(&tx, &back, StoreMode::Remove, &snoozed_keyword())?;
        tx.commit()?;
        Ok(())
    }

    /// Brings back, unread, the snoozed messages due at `now`, overdue ones included, and returns
    /// the accounts whose server has changes queued. Takes no write lock while nothing is due.
    pub fn wake_snoozed(&mut self, now: SystemTime) -> Result<Vec<AccountId>> {
        if self.next_wake()?.is_none_or(|at| at > now) {
            return Ok(Vec::new());
        }
        let tx = self.write()?;
        let now = unix_seconds(now);
        let copies = copies(&tx, "s.until <= ?1", [now])?;
        tx.execute("DELETE FROM snoozed WHERE until <= ?1", [now])?;
        let unread = Flags {
            seen: true,
            ..Flags::default()
        };
        // Apart, so a server that refuses keywords doesn't refuse the unread mark with them.
        let accounts = tell_server(&tx, &copies, StoreMode::Remove, &unread)?;
        tell_server(&tx, &copies, StoreMode::Remove, &snoozed_keyword())?;
        tx.commit()?;
        Ok(accounts)
    }

    /// When the next snoozed message is due.
    pub fn next_wake(&self) -> Result<Option<SystemTime>> {
        let at: Option<u64> = self
            .conn
            .query_row("SELECT min(until) FROM snoozed", [], |row| row.get(0))?;
        Ok(at.map(|secs| UNIX_EPOCH + Duration::from_secs(secs)))
    }

    /// The snoozed threads, the soonest due first, each with when it is due. A row has only the
    /// thread's snoozed messages.
    pub fn snoozed(&self) -> Result<Vec<(ThreadRow, SystemTime)>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT m.thread_id, s.mailbox_id, min(s.until) FROM snoozed s
             JOIN mailbox_messages c ON c.message_id = s.message_id AND c.mailbox_id = s.mailbox_id
             JOIN messages m ON m.id = s.message_id
             GROUP BY m.thread_id, s.mailbox_id ORDER BY 3, 1",
        )?;
        let due: Vec<(ThreadId, MailboxId, u64)> = stmt
            .query_map([], |row| {
                Ok((ThreadId(row.get(0)?), MailboxId(row.get(1)?), row.get(2)?))
            })?
            .collect::<rusqlite::Result<_>>()?;
        let mut by_mailbox: BTreeMap<MailboxId, Vec<ThreadId>> = BTreeMap::new();
        for (thread, mailbox, _) in &due {
            by_mailbox.entry(*mailbox).or_default().push(*thread);
        }
        let mut rows = HashMap::new();
        for (mailbox, threads) in by_mailbox {
            let there = self.rows(mailbox, &threads, true)?.into_iter();
            rows.extend(there.map(|row| ((row.thread, row.mailbox), row)));
        }
        Ok(due
            .into_iter()
            .filter_map(|(thread, mailbox, until)| {
                let row = rows.remove(&(thread, mailbox))?;
                Some((row, UNIX_EPOCH + Duration::from_secs(until)))
            })
            .collect())
    }

    /// How many threads are snoozed in each mailbox that has any.
    pub fn snoozed_counts(&self) -> Result<BTreeMap<MailboxId, usize>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT s.mailbox_id, count(DISTINCT m.thread_id) FROM snoozed s
             JOIN mailbox_messages c ON c.message_id = s.message_id AND c.mailbox_id = s.mailbox_id
             JOIN messages m ON m.id = s.message_id GROUP BY s.mailbox_id",
        )?;
        let counts = stmt.query_map([], |row| Ok((MailboxId(row.get(0)?), row.get(1)?)))?;
        Ok(counts.collect::<rusqlite::Result<_>>()?)
    }
}

fn snoozed_keyword() -> Flags {
    Flags {
        keywords: vec![SNOOZED.to_owned()],
        ..Flags::default()
    }
}

fn copies_sql(filter: &str) -> String {
    format!(
        "SELECT {COPY_COLUMNS} FROM mailbox_messages c
         JOIN messages m ON m.id = c.message_id JOIN mailboxes b ON b.id = c.mailbox_id
         LEFT JOIN snoozed s ON s.message_id = c.message_id AND s.mailbox_id = c.mailbox_id
         WHERE {filter} ORDER BY b.id, c.uid"
    )
}

/// The snoozed copies matching `filter`, over `snoozed s`, `mailbox_messages c` and `messages m`
/// (`s` joined on the left, so `filter` may name copies not snoozed yet).
pub(crate) fn copies(tx: &Transaction, filter: &str, arguments: impl rusqlite::Params) -> Result<Vec<Copy>> {
    let mut stmt = tx.prepare_cached(&copies_sql(filter))?;
    let copies = stmt.query_map(arguments, |row| {
        Ok(Copy {
            account: AccountId(row.get(0)?),
            mailbox: row.get(1)?,
            uid_validity: row.get(2)?,
            uid: row.get(3)?,
            keywords: row.get(4)?,
        })
    })?;
    Ok(copies.collect::<rusqlite::Result<_>>()?)
}

/// Applies `flags` with `mode` to `copies` and queues the change for the server, one action per
/// mailbox. Copies still being moved, with no UID yet, are left out, and so are copies in
/// mailboxes that don't keep keywords when `flags` has some. Returns the accounts with changes
/// queued.
pub(crate) fn tell_server(
    tx: &Transaction,
    copies: &[Copy],
    mode: StoreMode,
    flags: &Flags,
) -> Result<Vec<AccountId>> {
    let mut batches: BTreeMap<(u64, String), (UidValidity, Vec<Uid>)> = BTreeMap::new();
    for copy in copies
        .iter()
        .filter(|copy| copy.keywords || flags.keywords.is_empty())
    {
        let validity = copy.uid_validity.and_then(UidValidity::new);
        let (Some(validity), Some(uid)) = (validity, copy.uid.and_then(Uid::new)) else {
            continue;
        };
        let (_, uids) = batches
            .entry((copy.account.0, copy.mailbox.clone()))
            .or_insert((validity, Vec::new()));
        uids.push(uid);
    }
    let mut accounts = Vec::new();
    for ((account, mailbox), (uid_validity, uids)) in batches {
        let account = AccountId(account);
        let action = Action::Flag {
            messages: Messages {
                mailbox,
                uid_validity,
                uids,
            },
            mode,
            flags: flags.clone(),
        };
        queue_in(tx, account, &action)?;
        if !accounts.contains(&account) {
            accounts.push(account);
        }
    }
    Ok(accounts)
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;
    use crate::{KeySource, TestKey, query_plan};

    #[test]
    fn waking_with_nothing_due_waits_on_no_other_writer() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("mail.db");
        let key = TestKey.key().unwrap();
        let mut store = Store::open_new(&path, &key).unwrap();
        store
            .conn
            .execute_batch(
                "INSERT INTO accounts (id, host, port, tls, username) VALUES (1, 'h', 993, 'implicit', 'u');
                 INSERT INTO mailboxes (id, account_id, name) VALUES (1, 1, 'INBOX');
                 INSERT INTO messages (id, account_id, sender, recipients, cc, refs) VALUES (1, 1, '', '', '', '');
                 INSERT INTO mailbox_messages (message_id, mailbox_id, uid, flags, keywords) VALUES (1, 1, 1, 0, '');
                 INSERT INTO snoozed (message_id, mailbox_id, until) VALUES (1, 1, 2000);",
            )
            .unwrap();
        store.conn.busy_timeout(Duration::ZERO).unwrap();
        let mut sync = Store::open(&path, &key).unwrap();
        let _writing = sync.write().unwrap();
        assert!(
            store
                .wake_snoozed(UNIX_EPOCH + Duration::from_secs(1000))
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn snoozing_a_thread_reads_its_messages_and_not_the_mailbox() {
        let dir = TempDir::new().unwrap();
        let store = Store::open_new(&dir.path().join("mail.db"), &TestKey.key().unwrap()).unwrap();
        for (sql, parameters) in [
            (SNOOZE.to_owned(), 3),
            (SNOOZES.to_owned(), 2),
            (copies_sql(IN_THREAD), 2),
        ] {
            let plan = query_plan(&store, &sql, vec![1u64; parameters]);
            assert!(
                plan[0].ends_with("INDEX messages_by_thread (thread_id=?)"),
                "{plan:?}"
            );
        }
    }
}
