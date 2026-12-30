use std::time::{Duration, SystemTime, UNIX_EPOCH};

use engine::{AccountId, Address, Category, Mailbox, MailboxId, MessageId, ThreadId, Uid};
use rusqlite::{OptionalExtension as _, Rows, Statement, params, params_from_iter};

use crate::messages::{FLAGGED, MAILBOX_COLUMNS, SEEN, decode_addresses, non_zero, stored_mailbox};
use crate::{Result, Store};

/// Whether the copy `c` of a message is snoozed in its mailbox.
pub(crate) const SNOOZED: &str =
    "EXISTS (SELECT 1 FROM snoozed s WHERE s.message_id = c.message_id AND s.mailbox_id = c.mailbox_id)";

/// A mailbox's threads in [`Store::threads_in`] order, with what orders them, from the
/// `mailbox_threads_newest` index alone.
const NEWEST_THREADS: &str = "SELECT thread_id, newest_date, newest_id FROM mailbox_threads
     WHERE mailbox_id = ?1 ORDER BY newest_date DESC, newest_id DESC";

/// [`NEWEST_THREADS`] of one category, from the `mailbox_threads_by_category` index alone.
const NEWEST_IN_CATEGORY: &str = "SELECT thread_id, newest_date, newest_id FROM mailbox_threads
     WHERE mailbox_id = ?1 AND category = ?2 ORDER BY newest_date DESC, newest_id DESC";

/// The rows of `all` ([`NEWEST_THREADS`]) or `filed` ([`NEWEST_IN_CATEGORY`]) for one list.
fn newest<'s>(
    all: &'s mut Statement,
    filed: &'s mut Statement,
    (mailbox, category): (MailboxId, Option<Category>),
) -> rusqlite::Result<Rows<'s>> {
    match category {
        Some(category) => filed.query(params![mailbox.0, category.key()]),
        None => all.query([mailbox.0]),
    }
}

/// A thread and the mailbox it is listed in, with the date of its newest message there.
pub type DatedThread = ((MailboxId, ThreadId), Option<SystemTime>);

/// The date `mailbox_threads` keeps as seconds since the epoch, -1 for an undated message.
pub(crate) fn sent(seconds: i64) -> Option<SystemTime> {
    let seconds = u64::try_from(seconds).ok()?;
    Some(UNIX_EPOCH + Duration::from_secs(seconds))
}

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
    /// Who the newest message went to: its To, then its Cc.
    pub to: Vec<Address>,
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

/// The query behind [`Store::rows`] for a page of `threads` threads.
fn rows_sql(threads: usize) -> String {
    let placeholders = vec!["?"; threads].join(", ");
    // SQLite fills the bare columns of an aggregate query with exactly one max() from the row
    // that holds the max (https://sqlite.org/lang_select.html#bareagg): the newest message, and of
    // those as new, the one with the lowest UID, one with none first.
    // CROSS JOIN keeps `messages` outermost, so a page costs its threads and not the mailbox.
    format!(
        "SELECT m.thread_id, m.id, c.uid, m.sender, m.subject, m.date,
         max(printf('%020d %010d', coalesce(m.date, -1) + 1, 4294967295 - coalesce(c.uid, 0))),
         count(*), sum(c.flags & {SEEN} = 0), sum(c.flags & {FLAGGED} != 0), m.snippet,
         m.recipients, m.cc
         FROM messages m CROSS JOIN mailbox_messages c ON c.message_id = m.id
         WHERE c.mailbox_id = ? AND {SNOOZED} = ? AND m.thread_id IN ({placeholders})
         GROUP BY m.thread_id"
    )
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
    /// sort last, and a thread as new in two mailboxes comes first in the higher mailbox id.
    pub fn threads_in(&self, mailboxes: &[MailboxId]) -> Result<Vec<(MailboxId, ThreadId)>> {
        let threads = self.dated_threads_in(mailboxes)?;
        Ok(threads.into_iter().map(|(thread, _)| thread).collect())
    }

    /// [`Store::threads_in`], each thread with the date of its newest message there.
    pub fn dated_threads_in(&self, mailboxes: &[MailboxId]) -> Result<Vec<DatedThread>> {
        let lists: Vec<_> = mailboxes.iter().map(|&mailbox| (mailbox, None)).collect();
        self.merged(&lists)
    }

    /// [`Store::dated_threads_in`], of the threads filed under any of `categories`: a thread goes by
    /// its newest message in the mailbox.
    pub fn threads_filed(
        &self,
        mailboxes: &[MailboxId],
        categories: &[Category],
    ) -> Result<Vec<DatedThread>> {
        let lists: Vec<_> = mailboxes
            .iter()
            .flat_map(|&mailbox| categories.iter().map(move |&category| (mailbox, Some(category))))
            .collect();
        self.merged(&lists)
    }

    /// The category `mailbox` lists `thread` under.
    pub fn thread_category(&self, mailbox: MailboxId, thread: ThreadId) -> Result<Category> {
        let category: Option<String> = self
            .conn
            .prepare_cached("SELECT category FROM mailbox_threads WHERE mailbox_id = ?1 AND thread_id = ?2")?
            .query_row([mailbox.0, thread.0], |row| row.get(0))
            .optional()?;
        Ok(category
            .as_deref()
            .and_then(Category::from_key)
            .unwrap_or_default())
    }

    /// The threads of `lists`, each a mailbox or one category of it, as one list.
    fn merged(&self, lists: &[(MailboxId, Option<Category>)]) -> Result<Vec<DatedThread>> {
        let mut all = self.conn.prepare_cached(NEWEST_THREADS)?;
        let mut filed = self.conn.prepare_cached(NEWEST_IN_CATEGORY)?;
        // One list comes in order from its index: reading only it keeps a 60,000-message
        // inbox within 10 ms.
        if let [list @ (mailbox, _)] = *lists {
            let mut rows = newest(&mut all, &mut filed, list)?;
            let mut threads = Vec::new();
            while let Some(row) = rows.next()? {
                threads.push(((mailbox, ThreadId(row.get(0)?)), sent(row.get(1)?)));
            }
            return Ok(threads);
        }
        let mut listed = Vec::new();
        for (i, &list) in lists.iter().enumerate() {
            if lists[..i].contains(&list) {
                continue;
            }
            let (mailbox, _) = list;
            let mut rows = newest(&mut all, &mut filed, list)?;
            while let Some(row) = rows.next()? {
                let newest: (i64, u64, u64) = (row.get(1)?, row.get(2)?, mailbox.0);
                listed.push((newest, (mailbox, ThreadId(row.get(0)?))));
            }
        }
        listed.sort_unstable_by(|(a, _), (b, _)| b.cmp(a));
        Ok(listed
            .into_iter()
            .map(|((date, ..), thread)| (thread, sent(date)))
            .collect())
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
        let mut stmt = self.conn.prepare_cached(&rows_sql(threads.len()))?;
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
                to: [row.get::<_, String>(11)?, row.get(12)?]
                    .iter()
                    .flat_map(|field| decode_addresses(field))
                    .collect(),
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

    /// The UIDs of the unread messages in `mailbox` whose threads are filed under `category`.
    pub fn unread_uids_filed(&self, mailbox: MailboxId, category: Category) -> Result<Vec<Uid>> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT c.uid FROM mailbox_messages c JOIN messages m ON m.id = c.message_id
             JOIN mailbox_threads t ON t.mailbox_id = c.mailbox_id AND t.thread_id = m.thread_id
             WHERE c.mailbox_id = ?1 AND c.uid IS NOT NULL AND c.flags & {SEEN} = 0 AND NOT {SNOOZED}
             AND t.category = ?2 ORDER BY c.uid"
        ))?;
        let rows = stmt.query_map(params![mailbox.0, category.key()], |row| {
            non_zero(Uid::new(row.get(0)?))
        })?;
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
            Ok((id, mailbox, row.get(9)?))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

#[cfg(test)]
mod tests {
    use engine::{Envelope, Flags, MessageSummary};
    use proptest::prelude::*;
    use rusqlite::OptionalExtension;
    use tempfile::TempDir;

    use super::*;
    use crate::messages::move_copies;
    use crate::tests::{migrations_before, old_profile};
    use crate::{KeySource, TestKey, query_plan};

    const MAILBOXES: [MailboxId; 3] = [MailboxId(1), MailboxId(2), MailboxId(3)];

    fn store() -> (TempDir, Store) {
        let dir = TempDir::new().unwrap();
        let store = Store::open_new(&dir.path().join("mail.db"), &TestKey.key().unwrap()).unwrap();
        store
            .conn
            .execute_batch(
                "INSERT INTO accounts (id, host, port, tls, username) VALUES (1, 'h', 993, 'implicit', 'u');
                 INSERT INTO mailboxes (id, account_id, name) VALUES (1, 1, 'INBOX'), (2, 1, 'Archive'), (3, 1, 'Trash');",
            )
            .unwrap();
        (dir, store)
    }

    /// What `threads_in` should return, worked out without the `mailbox_threads` table.
    fn grouped(store: &Store, mailboxes: &[MailboxId]) -> Vec<(MailboxId, ThreadId)> {
        let placeholders = vec!["?"; mailboxes.len()].join(", ");
        let mut stmt = store
            .conn
            .prepare(&format!(
                "SELECT c.mailbox_id, m.thread_id FROM mailbox_messages c JOIN messages m ON m.id = c.message_id
                 WHERE c.mailbox_id IN ({placeholders}) AND NOT {SNOOZED} GROUP BY c.mailbox_id, m.thread_id
                 ORDER BY max(coalesce(m.date, -1)) DESC, max(m.id) DESC"
            ))
            .unwrap();
        stmt.query_map(params_from_iter(mailboxes.iter().map(|m| m.0)), |row| {
            Ok((MailboxId(row.get(0)?), ThreadId(row.get(1)?)))
        })
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
    }

    type Newest = (u64, u64, i64, u64);

    fn table(store: &Store) -> Vec<Newest> {
        newest(store, "SELECT * FROM mailbox_threads ORDER BY 1, 2")
    }

    fn recounted(store: &Store) -> Vec<Newest> {
        newest(
            store,
            &format!(
                "SELECT c.mailbox_id, m.thread_id, max(coalesce(m.date, -1)), max(m.id)
                 FROM mailbox_messages c JOIN messages m ON m.id = c.message_id
                 WHERE NOT {SNOOZED} GROUP BY 1, 2 ORDER BY 1, 2"
            ),
        )
    }

    fn newest(store: &Store, sql: &str) -> Vec<Newest> {
        let mut stmt = store.conn.prepare(sql).unwrap();
        stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    /// How many threads are under a category that no newest message of theirs has.
    fn misfiled(store: &Store) -> usize {
        let sql = format!(
            "SELECT count(*) FROM mailbox_threads t WHERE NOT EXISTS (
                 SELECT 1 FROM mailbox_messages c JOIN messages m ON m.id = c.message_id
                 WHERE c.mailbox_id = t.mailbox_id AND m.thread_id = t.thread_id AND NOT {SNOOZED}
                 AND coalesce(m.date, -1) = t.newest_date AND m.category = t.category)"
        );
        store.conn.query_row(&sql, [], |row| row.get(0)).unwrap()
    }

    fn message_id(n: u8) -> String {
        format!("{n}@example.com")
    }

    fn stored(store: &Store, n: u8) -> Option<(MessageId, ThreadId)> {
        store
            .conn
            .query_row(
                "SELECT id, thread_id FROM messages WHERE message_id = ?1",
                [message_id(n)],
                |row| Ok((MessageId(row.get(0)?), ThreadId(row.get(1)?))),
            )
            .optional()
            .unwrap()
    }

    #[derive(Debug, Clone)]
    enum Op {
        Add {
            mailbox: usize,
            message: u8,
            subject: &'static str,
            date: Option<u8>,
            in_reply_to: Option<u8>,
            reference: Option<u8>,
        },
        Remove {
            mailbox: usize,
            pick: usize,
        },
        Move {
            from: usize,
            to: usize,
            pick: usize,
        },
        Settle {
            mailbox: usize,
        },
        Snooze {
            mailbox: usize,
            message: u8,
            early: bool,
        },
        Unsnooze {
            mailbox: usize,
            message: u8,
        },
        Wake,
        File {
            message: u8,
            category: Category,
        },
        RemoveMessage {
            message: u8,
        },
        RemoveMailbox {
            mailbox: usize,
        },
    }

    fn op() -> impl Strategy<Value = Op> {
        let mailbox = 0..MAILBOXES.len();
        let message = 0..16u8;
        prop_oneof![
            6 => (
                mailbox.clone(),
                message.clone(),
                prop::sample::select(vec!["Lunch", "Re: Lunch", "Plans"]),
                prop::option::of(0..4u8),
                prop::option::of(message.clone()),
                prop::option::of(message.clone()),
            )
                .prop_map(|(mailbox, message, subject, date, in_reply_to, reference)| Op::Add {
                    mailbox,
                    message,
                    subject,
                    date,
                    in_reply_to,
                    reference,
                }),
            2 => (mailbox.clone(), any::<usize>()).prop_map(|(mailbox, pick)| Op::Remove { mailbox, pick }),
            3 => (mailbox.clone(), mailbox.clone(), any::<usize>())
                .prop_map(|(from, to, pick)| Op::Move { from, to, pick }),
            1 => mailbox.clone().prop_map(|mailbox| Op::Settle { mailbox }),
            2 => (mailbox.clone(), message.clone(), any::<bool>())
                .prop_map(|(mailbox, message, early)| Op::Snooze { mailbox, message, early }),
            1 => (mailbox.clone(), message.clone()).prop_map(|(mailbox, message)| Op::Unsnooze { mailbox, message }),
            1 => Just(Op::Wake),
            2 => (message.clone(), prop::sample::select(Category::BUILT_IN.to_vec()))
                .prop_map(|(message, category)| Op::File { message, category }),
            1 => message.prop_map(|message| Op::RemoveMessage { message }),
            1 => mailbox.prop_map(|mailbox| Op::RemoveMailbox { mailbox }),
        ]
    }

    /// Applies `op`; one that names a message or mailbox no longer there does nothing.
    fn apply(store: &mut Store, op: &Op, next_uid: &mut u32) {
        let at = |seconds: u8| UNIX_EPOCH + Duration::from_secs(u64::from(seconds) * 100);
        match *op {
            Op::Add {
                mailbox,
                message,
                subject,
                date,
                in_reply_to,
                reference,
            } => {
                *next_uid += 1;
                let summary = MessageSummary {
                    uid: Uid::new(*next_uid).unwrap(),
                    flags: Flags::default(),
                    envelope: Envelope {
                        subject: Some(subject.into()),
                        date: date.map(at),
                        message_id: Some(message_id(message)),
                        in_reply_to: in_reply_to.map(message_id),
                        references: reference.map(message_id).into_iter().collect(),
                        ..Envelope::default()
                    },
                    modseq: None,
                };
                store.add_messages(MAILBOXES[mailbox], &[summary]).ok();
            }
            Op::Remove { mailbox, pick } => {
                let uids = store.uids(MAILBOXES[mailbox]).unwrap();
                if !uids.is_empty() {
                    store
                        .remove_messages(MAILBOXES[mailbox], &[uids[pick % uids.len()]])
                        .unwrap();
                }
            }
            Op::Move { from, to, pick } => {
                let uids = store.uids(MAILBOXES[from]).unwrap();
                if !uids.is_empty() && from != to {
                    let tx = store.write().unwrap();
                    if move_copies(&tx, MAILBOXES[from], MAILBOXES[to], &[uids[pick % uids.len()]]).is_ok() {
                        tx.commit().unwrap();
                    }
                }
            }
            Op::Settle { mailbox } => store.settle_moves(MAILBOXES[mailbox]).unwrap(),
            Op::Snooze {
                mailbox,
                message,
                early,
            } => {
                if let Some((_, thread)) = stored(store, message) {
                    let until = if early { at(1) } else { at(3) };
                    store.snooze(MAILBOXES[mailbox], thread, until).unwrap();
                }
            }
            Op::Unsnooze { mailbox, message } => {
                if let Some((_, thread)) = stored(store, message) {
                    store.unsnooze(MAILBOXES[mailbox], thread).unwrap();
                }
            }
            Op::Wake => {
                store.wake_snoozed(at(2)).unwrap();
            }
            Op::File { message, category } => {
                if let Some((id, _)) = stored(store, message) {
                    store.move_to_category(&[id], category).unwrap();
                }
            }
            Op::RemoveMessage { message } => {
                if let Some((id, _)) = stored(store, message) {
                    store.remove_message(id).unwrap();
                }
            }
            Op::RemoveMailbox { mailbox } => store.remove_mailbox(MAILBOXES[mailbox]).unwrap(),
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]

        #[test]
        fn the_thread_table_lists_what_the_messages_say_after_every_write(ops in prop::collection::vec(op(), 1..40)) {
            let (_dir, mut store) = store();
            let mut next_uid = 0;
            for op in &ops {
                apply(&mut store, op, &mut next_uid);
                prop_assert_eq!(table(&store), recounted(&store), "after {:?}", op);
                prop_assert_eq!(misfiled(&store), 0, "after {:?}", op);
                for mailboxes in [&MAILBOXES[..1], &MAILBOXES[1..2], &MAILBOXES] {
                    let listed = store.threads_in(mailboxes).unwrap();
                    prop_assert_eq!(listed, grouped(&store, mailboxes), "after {:?}", op);
                }
            }
        }
    }

    #[test]
    fn deleting_a_message_or_mailbox_takes_its_threads_out_of_the_table() {
        let (_dir, mut store) = store();
        let mut next_uid = 0;
        for (mailbox, message) in [(0, 1), (0, 2), (1, 1), (1, 3), (2, 4)] {
            let add = Op::Add {
                mailbox,
                message,
                subject: "Lunch",
                date: Some(message),
                in_reply_to: None,
                reference: None,
            };
            apply(&mut store, &add, &mut next_uid);
        }
        apply(&mut store, &Op::RemoveMessage { message: 1 }, &mut next_uid);
        apply(&mut store, &Op::RemoveMailbox { mailbox: 1 }, &mut next_uid);
        store
            .conn
            .execute("DELETE FROM accounts WHERE id = 1", [])
            .unwrap();
        assert_eq!((table(&store), recounted(&store).len()), (Vec::new(), 0));
    }

    #[test]
    fn listing_reads_only_the_thread_tables_index() {
        let (_dir, store) = store();
        assert_eq!(
            query_plan(&store, NEWEST_THREADS, [1]),
            ["SEARCH mailbox_threads USING COVERING INDEX mailbox_threads_newest (mailbox_id=?)"]
        );
    }

    #[test]
    fn listing_a_category_reads_only_the_thread_tables_index() {
        let (_dir, store) = store();
        assert_eq!(
            query_plan(&store, NEWEST_IN_CATEGORY, ["1", "social"]),
            [
                "SEARCH mailbox_threads USING COVERING INDEX mailbox_threads_by_category (mailbox_id=? AND category=?)"
            ]
        );
    }

    #[test]
    fn paging_rows_reads_the_threads_messages_and_not_the_mailbox() {
        let (_dir, mut store) = store();
        assert_eq!(
            query_plan(&store, &rows_sql(64), [1u64; 66]),
            [
                "SEARCH m USING INDEX messages_by_thread (thread_id=?)",
                "SEARCH c USING INDEX mailbox_messages_by_message (message_id=?)",
                "CORRELATED SCALAR SUBQUERY 1",
                "SEARCH s USING PRIMARY KEY (message_id=? AND mailbox_id=?)",
            ]
        );

        // The rows that plan reads, for threads in two mailboxes, snoozed mail and undated messages.
        let [inbox, archive, _] = MAILBOXES;
        let at = |seconds| Some(UNIX_EPOCH + Duration::from_secs(seconds));
        let message = |uid: u32, subject: &str, date, parent: Option<u32>| MessageSummary {
            uid: Uid::new(uid).unwrap(),
            flags: Flags::default(),
            envelope: Envelope {
                subject: Some(subject.into()),
                date,
                message_id: Some(format!("{uid}@example.com")),
                in_reply_to: parent.map(|parent| format!("{parent}@example.com")),
                ..Envelope::default()
            },
            modseq: None,
        };
        let mut add = |mailbox, messages: &[_]| store.add_messages(mailbox, messages).unwrap();
        // The higher UID is stored first: of messages as new, the lowest UID is the row's.
        let undated = add(
            inbox,
            &[
                message(5, "Lunch", None, None),
                message(2, "Lunch", None, Some(5)),
            ],
        );
        let tied = add(
            inbox,
            &[
                message(9, "Tied", at(100), None),
                message(8, "Re: Tied", at(100), Some(9)),
            ],
        );
        add(archive, &[message(7, "Re: Tied", at(300), Some(9))]);
        let dozing = add(inbox, &[message(3, "Later", at(200), None)]);
        let thread = |store: &Store, id| store.message(id).unwrap().unwrap().thread;
        let dozing = thread(&store, dozing[0]);
        store
            .snooze(inbox, dozing, UNIX_EPOCH + Duration::from_secs(1_000))
            .unwrap();
        let woken = store
            .add_messages(inbox, &[message(4, "Re: Later", at(400), Some(3))])
            .unwrap();

        let threads = [undated[0], tied[0], woken[0]].map(|id| thread(&store, id));
        let listed = store.thread_rows(inbox, &threads).unwrap();
        let brief = |row: &ThreadRow| (row.message, row.uid, row.count);
        assert_eq!(
            listed.iter().map(brief).collect::<Vec<_>>(),
            [
                (undated[1], Uid::new(2), 2),
                (tied[1], Uid::new(8), 2),
                (woken[0], Uid::new(4), 1),
            ]
        );
        assert_eq!(listed[0].date, None);
        let snoozed = store.snoozed().unwrap();
        let snoozed: Vec<_> = snoozed.iter().map(|(row, _)| (row.uid, row.count)).collect();
        assert_eq!(snoozed, [(Uid::new(3), 1)]);
    }

    #[test]
    fn a_store_from_before_the_thread_table_lists_the_threads_it_held() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("mail.db");
        let conn = old_profile(&path, migrations_before("CREATE TABLE mailbox_threads"));
        conn.execute_batch(
            "INSERT INTO accounts (id, host, port, tls, username) VALUES (1, 'h', 993, 'implicit', 'u');
             INSERT INTO mailboxes (id, account_id, name) VALUES (1, 1, 'INBOX');
             INSERT INTO messages (id, account_id, sender, recipients, cc, refs, date, thread_id) VALUES
                 (1, 1, '', '', '', '', 10, 1), (2, 1, '', '', '', '', 30, 1),
                 (3, 1, '', '', '', '', 20, 3), (4, 1, '', '', '', '', NULL, 4), (5, 1, '', '', '', '', 40, 5);
             INSERT INTO mailbox_messages (message_id, mailbox_id, uid, flags, keywords) VALUES
                 (1, 1, 1, 0, ''), (2, 1, 2, 0, ''), (3, 1, 3, 0, ''), (4, 1, 4, 0, ''), (5, 1, 5, 0, '');
             INSERT INTO snoozed (message_id, mailbox_id, until) VALUES (5, 1, 2000);",
        )
        .unwrap();
        drop(conn);
        let store = Store::open(&path, &TestKey.key().unwrap()).unwrap();
        assert_eq!(
            store.threads(MailboxId(1)).unwrap(),
            [ThreadId(1), ThreadId(3), ThreadId(4)]
        );
    }
}
