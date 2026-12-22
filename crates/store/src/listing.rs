use std::time::{Duration, SystemTime, UNIX_EPOCH};

use engine::{AccountId, Address, Mailbox, MailboxId, MessageId, ThreadId, Uid};
use rusqlite::params_from_iter;

use crate::messages::{FLAGGED, MAILBOX_COLUMNS, SEEN, decode_addresses, non_zero, stored_mailbox};
use crate::{Result, Store};

/// Whether the copy `c` of a message is snoozed in its mailbox.
pub(crate) const SNOOZED: &str =
    "EXISTS (SELECT 1 FROM snoozed s WHERE s.message_id = c.message_id AND s.mailbox_id = c.mailbox_id)";

/// A thread as one mailbox lists it: its newest message there, and what its messages there are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadRow {
    pub thread: ThreadId,
    pub mailbox: MailboxId,
    /// The newest message of the thread in the mailbox.
    pub message: MessageId,
    /// `None` while a queued move has yet to put the newest message in the mailbox on the server.
    pub uid: Option<Uid>,
    pub from: Vec<Address>,
    pub subject: Option<String>,
    pub date: Option<SystemTime>,
    /// Messages of the thread in the mailbox.
    pub count: usize,
    /// Whether any of them is unread.
    pub unread: bool,
    /// Whether any of them is flagged.
    pub flagged: bool,
    /// The start of the newest message's text, empty until its body is stored.
    pub snippet: String,
}

impl Store {
    /// The threads with a message in `mailbox` that isn't snoozed, newest first by their newest
    /// message there; undated messages sort last.
    pub fn threads(&self, mailbox: MailboxId) -> Result<Vec<ThreadId>> {
        let threads = self.threads_in(&[mailbox])?;
        Ok(threads.into_iter().map(|(_, thread)| thread).collect())
    }

    /// The threads with a message in any of `mailboxes` that isn't snoozed, each with the mailbox
    /// it is listed in, newest first by their newest message there, as one list; undated messages
    /// sort last.
    pub fn threads_in(&self, mailboxes: &[MailboxId]) -> Result<Vec<(MailboxId, ThreadId)>> {
        let placeholders = vec!["?"; mailboxes.len()].join(", ");
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT c.mailbox_id, m.thread_id FROM mailbox_messages c JOIN messages m ON m.id = c.message_id
             WHERE c.mailbox_id IN ({placeholders}) AND NOT {SNOOZED} GROUP BY c.mailbox_id, m.thread_id
             ORDER BY max(coalesce(m.date, -1)) DESC, max(m.id) DESC"
        ))?;
        let rows = stmt.query_map(
            params_from_iter(mailboxes.iter().map(|mailbox| mailbox.0)),
            |row| Ok((MailboxId(row.get(0)?), ThreadId(row.get(1)?))),
        )?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The rows of `threads` in `mailbox`, in the order given. A thread with no message there is
    /// left out, and so are snoozed messages.
    pub fn thread_rows(&self, mailbox: MailboxId, threads: &[ThreadId]) -> Result<Vec<ThreadRow>> {
        self.rows(mailbox, threads, false)
    }

    /// The rows of `threads` in `mailbox` made of its snoozed messages, or of the others.
    pub(crate) fn rows(
        &self,
        mailbox: MailboxId,
        threads: &[ThreadId],
        snoozed: bool,
    ) -> Result<Vec<ThreadRow>> {
        if threads.is_empty() {
            return Ok(Vec::new());
        }
        let placeholders = vec!["?"; threads.len()].join(", ");
        // SQLite fills the bare columns of an aggregate query with exactly one max() from the row
        // that holds the max (https://sqlite.org/lang_select.html#bareagg): the newest message.
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT m.thread_id, m.id, c.uid, m.sender, m.subject, m.date, max(coalesce(m.date, -1)),
             count(*), sum(c.flags & {SEEN} = 0), sum(c.flags & {FLAGGED} != 0), m.snippet
             FROM mailbox_messages c JOIN messages m ON m.id = c.message_id
             WHERE c.mailbox_id = ? AND {SNOOZED} = ? AND m.thread_id IN ({placeholders})
             GROUP BY m.thread_id"
        ))?;
        let arguments = [mailbox.0, u64::from(snoozed)]
            .into_iter()
            .chain(threads.iter().map(|thread| thread.0));
        let rows = stmt.query_map(params_from_iter(arguments), |row| {
            Ok(ThreadRow {
                thread: ThreadId(row.get(0)?),
                mailbox,
                message: MessageId(row.get(1)?),
                uid: row
                    .get::<_, Option<u32>>(2)?
                    .map(|uid| non_zero(Uid::new(uid)))
                    .transpose()?,
                from: decode_addresses(&row.get::<_, String>(3)?),
                subject: row.get(4)?,
                date: row
                    .get::<_, Option<u64>>(5)?
                    .map(|secs| UNIX_EPOCH + Duration::from_secs(secs)),
                count: row.get(7)?,
                unread: row.get::<_, usize>(8)? > 0,
                flagged: row.get::<_, usize>(9)? > 0,
                snippet: row.get(10)?,
            })
        })?;
        let mut found: Vec<ThreadRow> = rows.collect::<rusqlite::Result<_>>()?;
        found.sort_by_key(|row| threads.iter().position(|&thread| thread == row.thread));
        Ok(found)
    }

    /// The UIDs of the unread messages in `mailbox`, ascending.
    pub fn unread_uids(&self, mailbox: MailboxId) -> Result<Vec<Uid>> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT uid FROM mailbox_messages
             WHERE mailbox_id = ?1 AND uid IS NOT NULL AND flags & {SEEN} = 0 ORDER BY uid"
        ))?;
        let rows = stmt.query_map([mailbox.0], |row| non_zero(Uid::new(row.get(0)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// How many messages `mailbox` holds, read or not, snoozed ones aside.
    pub fn message_count(&self, mailbox: MailboxId) -> Result<usize> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT count(*) FROM mailbox_messages c WHERE c.mailbox_id = ?1 AND NOT {SNOOZED}"
        ))?;
        Ok(stmt.query_row([mailbox.0], |row| row.get(0))?)
    }

    /// The mailboxes of `account` by name, each with how many of its messages are unread.
    pub fn mailboxes_with_unread(&self, account: AccountId) -> Result<Vec<(MailboxId, Mailbox, usize)>> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT {MAILBOX_COLUMNS}, (SELECT count(*) FROM mailbox_messages c
                 WHERE c.mailbox_id = b.id AND c.flags & {SEEN} = 0 AND NOT {SNOOZED})
             FROM mailboxes b WHERE b.account_id = ?1 ORDER BY b.name"
        ))?;
        let rows = stmt.query_map([account.0], |row| {
            let (id, mailbox) = stored_mailbox(row)?;
            Ok((id, mailbox, row.get(8)?))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}
