use std::collections::{HashMap, HashSet};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use engine::{
    Account, AccountId, Action, Address, Envelope, FlagUpdate, Flags, HeaderMarks, Identities, Identity,
    Mailbox, MailboxId, MailboxRole, MessageId, MessageSummary, ModSeq, Protocol, Provider, SmtpServer,
    StoreMode, SyncState, ThreadId, TlsMode, Uid, UidValidity, WantedBody, holds_junk,
};
use mail_mime::Attachment;
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};

use crate::outbox::{files_queued, queued_on};
use crate::parts::section;
use crate::places::encoding_name;
use crate::{Error, Result, Store, address_book, contacts, meetings, pop3, thread};

/// A stored message with one of its mailbox copies: the first one stored. `uid`, `flags` and
/// `modseq` are that copy's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredMessage {
    pub id: MessageId,
    pub mailbox: MailboxId,
    /// `None` while a queued move has yet to put the message in `mailbox` on the server.
    pub uid: Option<Uid>,
    pub thread: ThreadId,
    /// Whether its body is stored, whole or without its attachments.
    pub body_fetched: bool,
    /// Whether the raw message is stored whole, as [`Store::source`] reads it.
    pub complete: bool,
    /// How often in a row the background fetch of its body failed.
    pub body_failures: u32,
    /// When that fetch is tried again at the earliest, while it is held off.
    pub body_retry_at: Option<SystemTime>,
    pub flags: Flags,
    pub modseq: Option<ModSeq>,
    pub envelope: Envelope,
    /// The start of its text, on one line, for the message list; empty until its body is stored.
    pub snippet: String,
}

#[cfg(any(test, feature = "testing"))]
static BODIES_LOADED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// How many stored bodies this process has loaded whole, so a test can tell reading a part by
/// its place from loading the message it is in.
#[cfg(any(test, feature = "testing"))]
pub fn bodies_loaded() -> usize {
    BODIES_LOADED.load(std::sync::atomic::Ordering::Relaxed)
}

pub(crate) const MESSAGE_COLUMNS: &str = "m.id, c.mailbox_id, m.thread_id, m.body_fetched, c.uid, c.modseq, \
    c.flags, c.keywords, m.sender, m.recipients, m.cc, m.subject, m.date, m.message_id, \
    m.in_reply_to, m.refs, m.snippet, m.header_marks, m.list_id, \
    coalesce((SELECT complete FROM bodies WHERE message_id = m.id), 0), m.body_failures, m.body_retry_at";

pub(crate) const FIRST_COPY: &str = "JOIN mailbox_messages c ON c.rowid = \
    (SELECT min(rowid) FROM mailbox_messages WHERE message_id = m.id)";

pub(crate) const MAILBOX_COLUMNS: &str = "b.id, b.name, b.delimiter, b.role, b.uid_validity, b.uid_next, \
    IIF((SELECT protocol FROM accounts WHERE id = b.account_id) != 'imap', \
        (SELECT count(*) FROM mailbox_messages WHERE mailbox_id = b.id), b.message_count), \
    b.highest_modseq, b.spare_role";

/// What the mailbox `b` holds, as [`Mailbox::purpose`] says it.
pub(crate) const PURPOSE: &str = "coalesce(b.role, b.spare_role)";

fn save_account_on(tx: &Transaction<'_>, account: &Account) -> Result<()> {
    let (protocol, delete_after_days) = match account.protocol {
        Protocol::Imap => ("imap", None),
        Protocol::Pop3 { delete_after_days } => ("pop3", delete_after_days),
    };
    address_book::end_sync_of_another_login(tx, account)?;
    tx.execute(
        "INSERT INTO accounts (id, host, port, tls, username, name, smtp_host, smtp_port, smtp_tls,
         smtp_username, protocol, pop3_delete_after_days, oauth)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
         ON CONFLICT (id) DO UPDATE SET host = ?2, port = ?3, tls = ?4, username = ?5, name = ?6,
         smtp_host = ?7, smtp_port = ?8, smtp_tls = ?9, smtp_username = ?10, protocol = ?11,
         pop3_delete_after_days = ?12, oauth = ?13",
        params![
            account.id.0,
            account.host,
            account.port,
            tls_name(account.tls),
            account.username,
            account.name,
            account.smtp.host,
            account.smtp.port,
            tls_name(account.smtp.tls),
            account.smtp.username,
            protocol,
            delete_after_days,
            account.oauth.map(Provider::key),
        ],
    )?;
    if matches!(account.protocol, Protocol::Pop3 { .. }) {
        pop3::create_local_mailboxes(tx, account.id)?;
    }
    tx.execute("DELETE FROM identities WHERE account_id = ?1", [account.id.0])?;
    let default = account.identities.default_identity();
    for (position, identity) in account.identities.all().iter().enumerate() {
        let reply_to = identity.reply_to.as_ref();
        tx.execute(
            "INSERT INTO identities (account_id, position, name, email, reply_to_name,
             reply_to_email, signature, is_default) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                account.id.0,
                position,
                identity.name,
                identity.email,
                reply_to.and_then(|a| a.name.as_deref()),
                reply_to.map(|a| &a.email),
                identity.signature,
                *identity == default,
            ],
        )?;
    }
    Ok(())
}

impl Store {
    /// Inserts or replaces the account and its identities. A POP3 account gets its local
    /// mailboxes. An account new to the store starts closed to agents. One that signs in as another from now
    /// on no longer syncs its contacts.
    pub fn save_account(&mut self, account: &Account) -> Result<()> {
        let tx = self.write()?;
        save_account_on(&tx, account)?;
        tx.commit()?;
        Ok(())
    }

    /// Saves `account` as a new one, under an id past every one stored or in the
    /// [client log](Self::client_log), and returns it: one that was removed must not stand for another.
    pub fn add_account(&mut self, account: &Account) -> Result<AccountId> {
        let tx = self.write()?;
        let last: u64 = tx.query_row(
            "SELECT max(coalesce((SELECT max(id) FROM accounts), 0),
                 coalesce((SELECT max(account_id) FROM client_log), 0))",
            [],
            |row| row.get(0),
        )?;
        let id = AccountId(last + 1);
        save_account_on(
            &tx,
            &Account {
                id,
                ..account.clone()
            },
        )?;
        tx.commit()?;
        Ok(id)
    }

    /// The identities `account` sends as.
    pub fn identities(&self, account: AccountId) -> Result<Identities> {
        let mut identities = self.conn.prepare_cached(
            "SELECT name, email, reply_to_name, reply_to_email, signature, is_default
             FROM identities WHERE account_id = ?1 ORDER BY position",
        )?;
        let mut list = identities.query_map([account.0], |row| {
            let reply_to = match row.get::<_, Option<String>>(3)? {
                Some(email) => Some(Address {
                    name: row.get(2)?,
                    email,
                }),
                None => None,
            };
            let identity = Identity {
                name: row.get(0)?,
                email: row.get(1)?,
                reply_to,
                signature: row.get(4)?,
            };
            Ok((identity, row.get::<_, bool>(5)?))
        })?;
        let Some((first, _)) = list.next().transpose()? else {
            return Err(Error::Database(format!("account {} has no identity", account.0)));
        };
        let mut all = Identities::new(first);
        for entry in list {
            let (identity, is_default) = entry?;
            let email = identity.email.clone();
            all.add(identity);
            if is_default {
                all.set_default(&email);
            }
        }
        Ok(all)
    }

    /// The accounts with a server, which leaves out the owner of [imported](crate::IMPORTED) mail.
    pub fn accounts(&self) -> Result<Vec<Account>> {
        let mut accounts = self.conn.prepare(
            "SELECT id, host, port, tls, username, name, smtp_host, smtp_port, smtp_tls, smtp_username,
             protocol, pop3_delete_after_days, oauth FROM accounts WHERE protocol != 'import' ORDER BY id",
        )?;
        let rows = accounts.query_map([], |row| {
            let protocol = match row.get_ref(10)?.as_str()? {
                "pop3" => Protocol::Pop3 {
                    delete_after_days: row.get(11)?,
                },
                _ => Protocol::Imap,
            };
            Ok((
                (
                    AccountId(row.get(0)?),
                    row.get::<_, String>(1)?,
                    row.get(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, Option<String>>(5)?,
                ),
                (
                    row.get::<_, String>(6)?,
                    row.get(7)?,
                    row.get::<_, String>(8)?,
                    row.get::<_, String>(9)?,
                ),
                (protocol, row.get::<_, Option<String>>(12)?),
            ))
        })?;
        let mut result = Vec::new();
        for row in rows {
            let (
                (id, host, port, tls, username, name),
                (smtp_host, smtp_port, smtp_tls, smtp_username),
                (protocol, oauth),
            ) = row?;
            let oauth = match oauth.as_deref() {
                None => None,
                Some(key) => Some(
                    Provider::from_key(key)
                        .ok_or_else(|| Error::Database(format!("account {} signs in with {key}", id.0)))?,
                ),
            };
            result.push(Account {
                id,
                name,
                protocol,
                host,
                port,
                tls: parse_tls(&tls)?,
                username,
                smtp: SmtpServer {
                    host: smtp_host,
                    port: smtp_port,
                    tls: parse_tls(&smtp_tls)?,
                    username: smtp_username,
                },
                identities: self.identities(id)?,
                oauth,
            });
        }
        Ok(result)
    }

    /// Inserts the mailbox, or updates the one with the same name in `account`. A mailbox with no
    /// sync state (as LIST reports it) keeps the stored one. A new
    /// UIDVALIDITY drops every stored copy in the mailbox, since its old UIDs no longer name the
    /// same messages (RFC 9051 §2.3.1.1), and every message left with no copy.
    pub fn save_mailbox(&mut self, account: AccountId, mailbox: &Mailbox) -> Result<MailboxId> {
        let sync = mailbox.sync.as_ref();
        let tx = self.write()?;
        let stored: Option<(u64, Option<u32>)> = tx
            .query_row(
                "SELECT id, uid_validity FROM mailboxes WHERE account_id = ?1 AND name = ?2",
                params![account.0, mailbox.name],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        if let (Some((id, Some(old))), Some(new)) = (stored, sync)
            && old != new.uid_validity.get()
        {
            empty_mailbox(&tx, MailboxId(id))?;
            tx.execute(
                "UPDATE mailboxes SET ruled_up_to = history_below - 1 WHERE id = ?1",
                [id],
            )?;
        }
        let id = tx.query_row(
            "INSERT INTO mailboxes (account_id, name, delimiter, role, uid_validity, uid_next,
             message_count, highest_modseq, spare_role) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?10)
             ON CONFLICT (account_id, name) DO UPDATE SET delimiter = ?3, role = ?4, spare_role = ?10,
             uid_validity = IIF(?9, ?5, uid_validity), uid_next = IIF(?9, ?6, uid_next),
             message_count = IIF(?9, ?7, message_count),
             highest_modseq = IIF(?9, ?8, highest_modseq)
             RETURNING id",
            params![
                account.0,
                mailbox.name,
                mailbox.delimiter.map(String::from),
                mailbox.role.map(role_name),
                sync.map(|s| s.uid_validity.get()),
                sync.map(|s| s.uid_next.get()),
                sync.map(|s| s.message_count),
                sync.and_then(|s| s.highest_modseq).map(ModSeq::get),
                sync.is_some(),
                mailbox.spare_role.map(role_name),
            ],
            |row| row.get(0),
        )?;
        tx.commit()?;
        Ok(MailboxId(id))
    }

    /// Deletes the mailbox with its copies, and every message left with no copy. One that a queued
    /// action files messages in stays: the replay may have yet to make it on the server.
    pub fn remove_mailbox(&mut self, mailbox: MailboxId) -> Result<()> {
        let tx = self.write()?;
        if files_queued(&tx, mailbox)? {
            return Ok(());
        }
        empty_mailbox(&tx, mailbox)?;
        tx.execute("DELETE FROM mailboxes WHERE id = ?1", [mailbox.0])?;
        tx.commit()?;
        Ok(())
    }

    pub fn mailboxes(&self, account: AccountId) -> Result<Vec<(MailboxId, Mailbox)>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {MAILBOX_COLUMNS} FROM mailboxes b WHERE b.account_id = ?1 ORDER BY b.name"
        ))?;
        let rows = stmt.query_map([account.0], stored_mailbox)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// When `mailbox` was last in step with the server; `None` before its first sync.
    pub fn synced_at(&self, mailbox: MailboxId) -> Result<Option<SystemTime>> {
        let seconds: Option<u64> = self
            .conn
            .prepare_cached("SELECT synced_at FROM mailboxes WHERE id = ?1")?
            .query_row([mailbox.0], |row| row.get(0))
            .optional()?
            .flatten();
        Ok(seconds.map(|s| UNIX_EPOCH + Duration::from_secs(s)))
    }

    /// The UIDs stored in `mailbox`, ascending.
    pub fn uids(&self, mailbox: MailboxId) -> Result<Vec<Uid>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT uid FROM mailbox_messages WHERE mailbox_id = ?1 AND uid IS NOT NULL ORDER BY uid",
        )?;
        let rows = stmt.query_map([mailbox.0], |row| non_zero(Uid::new(row.get(0)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub(crate) fn known_uids(&self, mailbox: MailboxId) -> Result<Vec<Uid>> {
        let mut uids = self.uids(mailbox)?;
        for action in queued_on(&self.conn, mailbox)? {
            if let Action::Move { messages, .. }
            | Action::Delete { messages }
            | Action::Trash { messages }
            | Action::Archive { messages }
            | Action::Junk { messages, .. } = action
            {
                uids.extend(messages.uids);
            }
        }
        uids.sort_unstable();
        uids.dedup();
        Ok(uids)
    }

    /// The UID below which `mailbox`'s older messages are still to be fetched; `None` when none are.
    pub fn history_below(&self, mailbox: MailboxId) -> Result<Option<Uid>> {
        let below: Option<u32> = self.conn.query_row(
            "SELECT history_below FROM mailboxes WHERE id = ?1",
            [mailbox.0],
            |row| row.get(0),
        )?;
        Ok(below.and_then(Uid::new))
    }

    pub(crate) fn set_history_below(&mut self, mailbox: MailboxId, below: Option<Uid>) -> Result<()> {
        self.conn.execute(
            "UPDATE mailboxes SET history_below = ?2, ruled_up_to = coalesce(ruled_up_to, ?2 - 1) WHERE id = ?1",
            params![mailbox.0, below.map(Uid::get)],
        )?;
        Ok(())
    }

    pub(crate) fn full_compare_owed(&self, mailbox: MailboxId) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT full_compare_owed FROM mailboxes WHERE id = ?1",
            [mailbox.0],
            |row| row.get(0),
        )?)
    }

    pub(crate) fn set_full_compare_owed(&mut self, mailbox: MailboxId, owed: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE mailboxes SET full_compare_owed = ?2 WHERE id = ?1",
            params![mailbox.0, owed],
        )?;
        Ok(())
    }

    /// Records whether the server keeps keywords a client makes up in `mailbox`; until told
    /// otherwise the store assumes it does.
    pub fn set_keywords_allowed(&mut self, mailbox: MailboxId, allowed: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE mailboxes SET keywords = ?2 WHERE id = ?1 AND keywords != ?2",
            params![mailbox.0, allowed],
        )?;
        Ok(())
    }

    /// Sets the flags of the stored copies among `updates`, with the flag changes still queued
    /// for them made again on top; other UIDs are skipped. Returns the UIDs of the copies that
    /// were unread and not deleted, and are now read or deleted.
    pub fn update_flags(&mut self, mailbox: MailboxId, updates: &[FlagUpdate]) -> Result<Vec<Uid>> {
        let tx = self.write()?;
        let queued = queued_on(&tx, mailbox)?;
        let mut changes: HashMap<Uid, Vec<(StoreMode, &Flags)>> = HashMap::new();
        for action in &queued {
            let (messages, mode, flags) = match action {
                Action::Flag {
                    messages,
                    mode,
                    flags,
                } => (messages, *mode, flags),
                Action::Unflag { messages, flags, .. } => (messages, StoreMode::Remove, flags),
                _ => continue,
            };
            for &uid in &messages.uids {
                changes.entry(uid).or_default().push((mode, flags));
            }
        }
        let mut gone = Vec::new();
        let mut unread = tx.prepare_cached(&format!(
            "SELECT 1 FROM mailbox_messages
             WHERE mailbox_id = ?1 AND uid = ?2 AND flags & {} = 0",
            SEEN | DELETED
        ))?;
        for update in updates {
            let mut flags = update.flags.clone();
            for &(mode, change) in changes.get(&update.uid).into_iter().flatten() {
                flags.apply(mode, change);
            }
            if (flags.seen || flags.deleted) && unread.exists(params![mailbox.0, update.uid.get()])? {
                gone.push(update.uid);
            }
            set_flags(&tx, mailbox, update.uid, &flags, update.modseq)?;
        }
        drop(unread);
        tx.commit()?;
        Ok(gone)
    }

    /// Takes `uids` out of `mailbox`, and deletes every message left in no mailbox.
    pub fn remove_messages(&mut self, mailbox: MailboxId, uids: &[Uid]) -> Result<()> {
        let tx = self.write()?;
        remove_copies(&tx, mailbox, uids)?;
        tx.commit()?;
        Ok(())
    }

    /// The mailbox of the first stored copy of `message` that has a UID, and that UID.
    pub fn copy_of(&self, message: MessageId) -> Result<Option<(MailboxId, Mailbox, Uid)>> {
        let sql = format!(
            "SELECT {MAILBOX_COLUMNS}, c.uid FROM mailbox_messages c
             JOIN mailboxes b ON b.id = c.mailbox_id WHERE c.message_id = ?1 AND c.uid IS NOT NULL
             ORDER BY c.rowid LIMIT 1"
        );
        let copy = self.conn.query_row(&sql, [message.0], |row| {
            let (id, mailbox) = stored_mailbox(row)?;
            Ok((id, mailbox, non_zero(Uid::new(row.get(9)?))?))
        });
        Ok(copy.optional()?)
    }

    /// Every mailbox holding a copy of `message`.
    pub fn mailboxes_holding(&self, message: MessageId) -> Result<Vec<MailboxId>> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT DISTINCT mailbox_id FROM mailbox_messages WHERE message_id = ?1")?;
        let mailboxes = stmt.query_map([message.0], |row| Ok(MailboxId(row.get(0)?)))?;
        Ok(mailboxes.collect::<rusqlite::Result<_>>()?)
    }

    /// Stores new messages of one mailbox. A UID the mailbox already has is skipped: a
    /// concurrent sync may have stored it first. A message whose Message-ID the account already
    /// has becomes another copy of that message, replacing the copy a queued move put in the
    /// mailbox; any other is threaded and added to the search index.
    pub fn add_messages(
        &mut self,
        mailbox: MailboxId,
        messages: &[MessageSummary],
    ) -> Result<Vec<MessageId>> {
        Ok(self.add_copies(mailbox, messages)?.0)
    }

    /// [`Store::add_messages`], with the UIDs among `messages` that replaced the copy a queued
    /// move put in the mailbox.
    pub(crate) fn add_copies(
        &mut self,
        mailbox: MailboxId,
        messages: &[MessageSummary],
    ) -> Result<(Vec<MessageId>, Vec<Uid>)> {
        let tx = self.write()?;
        let copies = add_messages(&tx, mailbox, messages)?;
        tx.commit()?;
        Ok(copies)
    }

    pub fn message(&self, id: MessageId) -> Result<Option<StoredMessage>> {
        load(&self.conn, id)
    }

    /// The message stored as `uid` in `mailbox`, with that copy's flags and modseq.
    pub fn message_at(&self, mailbox: MailboxId, uid: Uid) -> Result<Option<StoredMessage>> {
        let sql = format!(
            "SELECT {MESSAGE_COLUMNS} FROM mailbox_messages c JOIN messages m ON m.id = c.message_id
             WHERE c.mailbox_id = ?1 AND c.uid = ?2"
        );
        let message = self
            .conn
            .query_row(&sql, params![mailbox.0, uid.get()], stored_message);
        Ok(message.optional()?)
    }

    /// The messages of a thread, oldest first.
    pub fn thread(&self, thread: ThreadId) -> Result<Vec<StoredMessage>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {MESSAGE_COLUMNS} FROM messages m {FIRST_COPY}
             WHERE m.thread_id = ?1 ORDER BY m.date, m.id"
        ))?;
        let rows = stmt.query_map([thread.0], stored_message)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The messages of `thread` in `mailbox`, oldest first, each with its copy there. Undated
    /// messages sort first.
    pub fn thread_messages(&self, mailbox: MailboxId, thread: ThreadId) -> Result<Vec<StoredMessage>> {
        // CROSS JOIN keeps `messages` outermost, so a thread costs its messages and not the mailbox.
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT {MESSAGE_COLUMNS} FROM messages m CROSS JOIN mailbox_messages c ON c.message_id = m.id
             WHERE c.mailbox_id = ?1 AND m.thread_id = ?2 ORDER BY coalesce(m.date, -1), m.id"
        ))?;
        let rows = stmt.query_map(params![mailbox.0, thread.0], stored_message)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Deletes the message with every mailbox copy, its body, attachments and search entry.
    pub fn remove_message(&mut self, id: MessageId) -> Result<()> {
        self.conn.execute("DELETE FROM messages WHERE id = ?1", [id.0])?;
        Ok(())
    }

    /// Stores the raw message compressed and indexes `text`, its readable body, as a message
    /// without attachments.
    pub fn set_body(&mut self, id: MessageId, raw: &[u8], text: &str) -> Result<()> {
        let tx = self.write()?;
        write_body(&tx, id, raw, text, &[], false, true)?;
        tx.commit()?;
        Ok(())
    }

    /// Whether bodies stored before messages had a snippet may still lack one, for
    /// [`Store::fill_owed_snippets`] to fill.
    pub fn owes_snippets(&self) -> Result<bool> {
        still_owed(&self.conn, SNIPPETS_OWED)
    }

    /// Fills the snippets of up to `limit` messages whose bodies were stored before messages had
    /// one (#252), decompressing and parsing one body at a time, and answers how many it went
    /// through; a body that does not inflate keeps no snippet. Store open only marks them owed,
    /// since parsing every stored body there would hold up the first open after an upgrade: call
    /// this off the UI thread until it answers fewer than `limit`. Other connections can write
    /// while it parses; pause between calls so that they also get in between its own writes.
    pub fn fill_owed_snippets(&mut self, limit: usize) -> Result<usize> {
        self.fill_owed_snippets_with(limit, |raw| snippet(&mail_mime::parse(raw).agent_text().text))
    }

    pub(crate) fn fill_owed_snippets_with(
        &mut self,
        limit: usize,
        mut snippet_of: impl FnMut(&[u8]) -> String,
    ) -> Result<usize> {
        let Some(after) = owed_after(&self.conn, SNIPPETS_OWED)? else {
            return Ok(0);
        };
        let ids: Vec<u64> = self
            .conn
            .prepare(
                "SELECT m.id FROM messages m JOIN bodies b ON b.message_id = m.id
                 WHERE m.id > ?1 AND m.snippet = '' ORDER BY m.id LIMIT ?2",
            )?
            .query_map(params![after, limit], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let mut snippets = Vec::with_capacity(ids.len());
        for &id in &ids {
            if let Some(raw) = stored_body(&self.conn, id)? {
                snippets.push((id, snippet_of(&raw)));
            }
        }

        let tx = self.write()?;
        {
            let mut write = tx.prepare(
                "UPDATE messages SET snippet = ?2 WHERE id = ?1 AND snippet = ''
                 AND EXISTS (SELECT 1 FROM bodies WHERE message_id = ?1)",
            )?;
            for (id, snippet) in &snippets {
                write.execute(params![id, snippet])?;
            }
        }
        settle_owed(&tx, SNIPPETS_OWED, &ids, limit)?;
        tx.commit()?;
        Ok(ids.len())
    }

    /// Forgets every snippet and marks them owed, as in a store from before messages had one.
    #[cfg(any(test, feature = "testing"))]
    pub fn forget_snippets(&mut self) -> Result<()> {
        self.conn.execute("UPDATE messages SET snippet = ''", [])?;
        mark_snippets_owed(&self.conn)
    }

    /// Stores the raw message compressed, indexes its readable text and lists its attachments.
    pub fn save_body(&mut self, id: MessageId, raw: &[u8]) -> Result<()> {
        self.save_parsed(id, raw, true)
    }

    /// Stores `readable`, the message without its attachments, indexes its text and lists its
    /// attachments, unless the raw message is stored already.
    pub fn save_text_parts(&mut self, id: MessageId, readable: &[u8]) -> Result<()> {
        self.save_parsed(id, readable, false)
    }

    fn save_parsed(&mut self, id: MessageId, body: &[u8], complete: bool) -> Result<()> {
        let parsed = mail_mime::parse(body);
        let text = parsed.agent_text().text;
        let tx = self.write()?;
        write_body(
            &tx,
            id,
            body,
            &text,
            &parsed.attachments,
            parsed.is_encrypted(),
            complete,
        )?;
        if let Some(invitation) = &parsed.invitation {
            meetings::note(&tx, id, invitation)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// The stored message to read: the raw message, or the message without its attachments.
    pub fn body(&self, id: MessageId) -> Result<Option<Vec<u8>>> {
        inflated_body(&self.conn, id)
    }

    /// Up to `limit` messages after `after` whose body is stored, and which their header or the start of their
    /// text says are encrypted.
    pub fn encrypted_bodies(&self, after: MessageId, limit: usize) -> Result<Vec<MessageId>> {
        let encrypted = mark_bits(HeaderMarks {
            encrypted: true,
            ..HeaderMarks::default()
        });
        let mut stmt = self.conn.prepare_cached(
            "SELECT id FROM messages m WHERE id > ?1
                 AND (header_marks & ?2 OR snippet LIKE '%-----BEGIN PGP MESSAGE-----%')
                 AND EXISTS (SELECT 1 FROM bodies WHERE message_id = m.id)
             ORDER BY id LIMIT ?3",
        )?;
        let ids = stmt.query_map(params![after.0, encrypted, limit], |row| {
            row.get(0).map(MessageId)
        })?;
        Ok(ids.collect::<rusqlite::Result<_>>()?)
    }

    /// The raw message, if it is stored whole.
    pub fn source(&self, id: MessageId) -> Result<Option<Vec<u8>>> {
        let sql = "SELECT raw FROM bodies WHERE message_id = ?1 AND complete";
        inflated(&self.conn, id, sql)
    }

    /// Up to `limit` messages of `mailbox` without a body whose next background fetch is due at
    /// `now`, the highest UID first.
    pub fn bodies_wanted(
        &self,
        mailbox: MailboxId,
        now: SystemTime,
        limit: usize,
    ) -> Result<Vec<WantedBody>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT m.id, c.uid, m.body_failures FROM mailbox_messages c
             JOIN messages m ON m.id = c.message_id
             WHERE c.mailbox_id = ?1 AND c.uid IS NOT NULL AND NOT m.body_fetched
             AND (m.body_retry_at IS NULL OR m.body_retry_at <= ?2)
             ORDER BY c.uid DESC LIMIT ?3",
        )?;
        let rows = stmt.query_map(params![mailbox.0, unix_seconds(now), limit], |row| {
            Ok(WantedBody {
                message: MessageId(row.get(0)?),
                uid: non_zero(Uid::new(row.get(1)?))?,
                failures: row.get(2)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Records `failures` failed background fetches of the body, the next not before `retry_at`.
    pub fn body_failed(&mut self, id: MessageId, failures: u32, retry_at: SystemTime) -> Result<()> {
        self.conn.execute(
            "UPDATE messages SET body_failures = ?2, body_retry_at = ?3 WHERE id = ?1",
            params![id.0, failures, unix_seconds(retry_at)],
        )?;
        Ok(())
    }
}

/// [`Store::body`], in a transaction or out of one.
pub(crate) fn inflated_body(conn: &Connection, id: MessageId) -> Result<Option<Vec<u8>>> {
    inflated(conn, id, "SELECT raw FROM bodies WHERE message_id = ?1")
}

fn inflated(conn: &Connection, id: MessageId, sql: &str) -> Result<Option<Vec<u8>>> {
    #[cfg(any(test, feature = "testing"))]
    BODIES_LOADED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let compressed: Option<Vec<u8>> = conn.query_row(sql, [id.0], |row| row.get(0)).optional()?;
    compressed
        .map(|data| {
            miniz_oxide::inflate::decompress_to_vec(&data)
                .map_err(|e| Error::Database(format!("corrupt body of message {}: {e}", id.0)))
        })
        .transpose()
}

/// Lists the `attachments` of message `id` in place of those listed before, with where each
/// sits; `sealed` when the message is encrypted.
pub(crate) fn list_attachments(
    tx: &Transaction,
    id: MessageId,
    attachments: &[Attachment],
    sealed: bool,
) -> Result<()> {
    tx.prepare_cached("DELETE FROM attachments WHERE message_id = ?1")?
        .execute([id.0])?;
    for (position, attachment) in (1..).zip(attachments) {
        let body = attachment.stored.then_some(&attachment.body);
        tx.execute(
            "INSERT INTO attachments (message_id, part, filename, mime_type, size, section, encoding,
                 sealed, body_start, body_end, charset)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                id.0,
                position.to_string(),
                attachment.name,
                attachment.content_type,
                attachment.size,
                section(&attachment.part),
                encoding_name(attachment.encoding),
                sealed,
                body.map(|range| range.start),
                body.map(|range| range.end),
                attachment.charset,
            ],
        )?;
    }
    Ok(())
}

fn add_messages(
    tx: &Transaction,
    mailbox: MailboxId,
    messages: &[MessageSummary],
) -> Result<(Vec<MessageId>, Vec<Uid>)> {
    let (account, name, role) = owner(tx, mailbox)?;
    let mut ids = Vec::with_capacity(messages.len());
    let mut moved = Vec::new();
    // A move of several copies of a message leaves one copy here to stand for them all.
    let mut settled = HashSet::new();
    for message in messages {
        let envelope = &message.envelope;
        if let Some(id) = copy_at(tx, mailbox, message.uid)? {
            ids.push(MessageId(id));
            continue;
        }
        let (id, settles_move) = match existing(tx, account, envelope)? {
            Some(id) => {
                let placeholders = tx
                    .prepare_cached(
                        "DELETE FROM mailbox_messages WHERE mailbox_id = ?1 AND message_id = ?2
                         AND uid IS NULL",
                    )?
                    .execute(params![mailbox.0, id])?;
                if placeholders > 0 {
                    settled.insert(id);
                }
                (id, settled.contains(&id))
            }
            None => (new_message(tx, account, envelope)?, false),
        };
        if settles_move {
            moved.push(message.uid);
        } else if role == Some(MailboxRole::Inbox) && !message.flags.seen {
            junk_due(tx, mailbox, message.uid, id)?;
        }
        contacts::record_envelope(tx, (&name, role), envelope)?;
        insert_copy(tx, id, mailbox, message, settles_move)?;
        ids.push(MessageId(id));
    }
    Ok((ids, moved))
}

/// Leaves the message arriving as `uid` in the Inbox `mailbox` for the junk filter, unless it is
/// history, mail that was there before the account was, or was judged already: by the filter, by
/// the user, or by whoever filed it in Junk. One that the filter or the user put in Junk is junk
/// again when it arrives again.
pub(crate) fn junk_due(tx: &Transaction, mailbox: MailboxId, uid: Uid, id: u64) -> Result<()> {
    tx.prepare_cached(
        "UPDATE messages SET junk_due = iif(junk_due > 0, min(junk_due, ?3), ?3) WHERE id = ?1
         AND CASE WHEN ?4 THEN coalesce((SELECT marked FROM junk_marks WHERE message_id = ?1), junk_due = 0)
             ELSE (junk_due IS NULL OR junk_due > 0)
                 AND NOT EXISTS (SELECT 1 FROM junk_marks WHERE message_id = ?1) END
         AND EXISTS (SELECT 1 FROM mailboxes
             WHERE id = ?2 AND (history_below IS NULL OR history_below <= ?3))",
    )?
    .execute(params![id, mailbox.0, uid.get(), in_junk(tx, id)?])?;
    Ok(())
}

pub(crate) fn in_junk(conn: &Connection, id: u64) -> Result<bool> {
    let mut mailboxes = conn.prepare_cached(&format!(
        "SELECT b.name, {PURPOSE} FROM mailbox_messages c JOIN mailboxes b ON b.id = c.mailbox_id
         WHERE c.message_id = ?1"
    ))?;
    let mut rows = mailboxes.query([id])?;
    while let Some(row) = rows.next()? {
        let (name, role): (String, Option<String>) = (row.get(0)?, row.get(1)?);
        if holds_junk(&name, role.as_deref().and_then(parse_role)) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Stores `message` in `mailbox` as a message of its own, even when the account has another with
/// its Message-ID: a local copy is all there is of it, so it must not replace another's body.
pub(crate) fn add_own_message(
    tx: &Transaction,
    mailbox: MailboxId,
    message: &MessageSummary,
) -> Result<MessageId> {
    let (account, name, role) = owner(tx, mailbox)?;
    let id = new_message(tx, account, &message.envelope)?;
    contacts::record_envelope(tx, (&name, role), &message.envelope)?;
    insert_copy(tx, id, mailbox, message, false)?;
    Ok(MessageId(id))
}

/// The account `mailbox` is in, its name and its purpose.
fn owner(tx: &Transaction, mailbox: MailboxId) -> Result<(AccountId, String, Option<MailboxRole>)> {
    Ok(tx.query_row(
        &format!("SELECT b.account_id, b.name, {PURPOSE} FROM mailboxes b WHERE b.id = ?1"),
        [mailbox.0],
        |row| {
            let role: Option<String> = row.get(2)?;
            Ok((
                AccountId(row.get(0)?),
                row.get(1)?,
                role.as_deref().and_then(parse_role),
            ))
        },
    )?)
}

fn new_message(tx: &Transaction, account: AccountId, envelope: &Envelope) -> Result<u64> {
    let id = insert_message(tx, account, envelope)?;
    let mut add_ref = tx.prepare_cached("INSERT INTO message_refs (message_id, ref) VALUES (?1, ?2)")?;
    for reference in envelope.in_reply_to.iter().chain(&envelope.references) {
        add_ref.execute(params![id, reference])?;
    }
    thread::assign(tx, account, id, envelope)?;
    index(tx, id, envelope, "")?;
    Ok(id)
}

pub(crate) fn write_body(
    tx: &Transaction,
    id: MessageId,
    body: &[u8],
    text: &str,
    attachments: &[Attachment],
    sealed: bool,
    complete: bool,
) -> Result<()> {
    let message = load(tx, id)?.ok_or(Error::NoSuchMessage(id.0))?;
    let written = tx
        .prepare_cached(
            "INSERT INTO bodies (message_id, raw, complete) VALUES (?1, ?2, ?3)
             ON CONFLICT (message_id) DO UPDATE SET raw = ?2, complete = ?3 WHERE ?3 OR NOT complete",
        )?
        .execute(params![
            id.0,
            miniz_oxide::deflate::compress_to_vec(body, 6),
            complete
        ])?;
    if written > 0 {
        tx.prepare_cached(
            "UPDATE messages SET body_fetched = 1, body_failures = 0, body_retry_at = NULL,
             snippet = ?2 WHERE id = ?1",
        )?
        .execute(params![id.0, snippet(text)])?;
        index(tx, id.0, &message.envelope, text)?;
        list_attachments(tx, id, attachments, sealed)?;
    }
    Ok(())
}

pub(crate) fn load(conn: &Connection, id: MessageId) -> Result<Option<StoredMessage>> {
    Ok(conn
        .query_row(
            &format!("SELECT {MESSAGE_COLUMNS} FROM messages m {FIRST_COPY} WHERE m.id = ?1"),
            [id.0],
            stored_message,
        )
        .optional()?)
}

fn existing(tx: &Transaction, account: AccountId, envelope: &Envelope) -> Result<Option<u64>> {
    let Some(message_id) = &envelope.message_id else {
        return Ok(None);
    };
    Ok(tx
        .prepare_cached("SELECT id FROM messages WHERE account_id = ?1 AND message_id = ?2")?
        .query_row(params![account.0, message_id], |row| row.get(0))
        .optional()?)
}

pub(crate) fn copy_at(tx: &Transaction, mailbox: MailboxId, uid: Uid) -> Result<Option<u64>> {
    Ok(tx
        .prepare_cached("SELECT message_id FROM mailbox_messages WHERE mailbox_id = ?1 AND uid = ?2")?
        .query_row(params![mailbox.0, uid.get()], |row| row.get(0))
        .optional()?)
}

/// Stores a copy of message `id`; `moved` when a queued move put it in `mailbox`.
fn insert_copy(
    tx: &Transaction,
    id: u64,
    mailbox: MailboxId,
    message: &MessageSummary,
    moved: bool,
) -> Result<()> {
    tx.prepare_cached(
        "INSERT INTO mailbox_messages (message_id, mailbox_id, uid, modseq, flags, keywords, ruled)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    )?
    .execute(params![
        id,
        mailbox.0,
        message.uid.get(),
        message.modseq.map(ModSeq::get),
        flag_bits(&message.flags),
        message.flags.keywords.join(" "),
        moved,
    ])?;
    Ok(())
}

pub(crate) fn set_flags(
    tx: &Transaction,
    mailbox: MailboxId,
    uid: Uid,
    flags: &Flags,
    modseq: Option<ModSeq>,
) -> Result<()> {
    tx.prepare_cached(
        "UPDATE mailbox_messages SET flags = ?3, keywords = ?4, modseq = coalesce(?5, modseq)
         WHERE mailbox_id = ?1 AND uid = ?2
         AND (flags != ?3 OR keywords != ?4 OR modseq IS NOT coalesce(?5, modseq))",
    )?
    .execute(params![
        mailbox.0,
        uid.get(),
        flag_bits(flags),
        flags.keywords.join(" "),
        modseq.map(ModSeq::get),
    ])?;
    Ok(())
}

pub(crate) fn empty_mailbox(tx: &Transaction, mailbox: MailboxId) -> Result<()> {
    tx.execute(
        "DELETE FROM messages WHERE id IN
         (SELECT message_id FROM mailbox_messages WHERE mailbox_id = ?1)
         AND NOT EXISTS (SELECT 1 FROM mailbox_messages c
             WHERE c.message_id = messages.id AND c.mailbox_id != ?1)",
        [mailbox.0],
    )?;
    tx.execute("DELETE FROM mailbox_messages WHERE mailbox_id = ?1", [mailbox.0])?;
    Ok(())
}

pub(crate) fn remove_copies(tx: &Transaction, mailbox: MailboxId, uids: &[Uid]) -> Result<()> {
    let mut remove = tx.prepare_cached(
        "DELETE FROM mailbox_messages WHERE mailbox_id = ?1 AND uid = ?2 RETURNING message_id",
    )?;
    for uid in uids {
        let message: Option<u64> = remove
            .query_row(params![mailbox.0, uid.get()], |row| row.get(0))
            .optional()?;
        if let Some(message) = message {
            remove_orphan(tx, message)?;
        }
    }
    Ok(())
}

pub(crate) fn move_copies(tx: &Transaction, from: MailboxId, to: MailboxId, uids: &[Uid]) -> Result<()> {
    let mut move_copy = tx.prepare_cached(
        "UPDATE mailbox_messages SET mailbox_id = ?2, uid = NULL, modseq = NULL
         WHERE mailbox_id = ?1 AND uid = ?3 AND NOT EXISTS (SELECT 1 FROM mailbox_messages c
             WHERE c.mailbox_id = ?2 AND c.message_id = mailbox_messages.message_id
             AND c.rowid != mailbox_messages.rowid)",
    )?;
    for uid in uids {
        move_copy.execute(params![from.0, to.0, uid.get()])?;
    }
    remove_copies(tx, from, uids)
}

pub(crate) fn remove_orphan(tx: &Transaction, message: u64) -> Result<()> {
    tx.prepare_cached(
        "DELETE FROM messages WHERE id = ?1
         AND NOT EXISTS (SELECT 1 FROM mailbox_messages WHERE message_id = ?1)",
    )?
    .execute([message])?;
    Ok(())
}

fn insert_message(tx: &Transaction, account: AccountId, envelope: &Envelope) -> Result<u64> {
    let mut stmt = tx.prepare_cached(
        "INSERT INTO messages (account_id, sender, recipients, cc, subject, date, message_id,
         in_reply_to, refs, header_marks, list_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11) RETURNING id",
    )?;
    Ok(stmt.query_row(
        params![
            account.0,
            encode_addresses(&envelope.from),
            encode_addresses(&envelope.to),
            encode_addresses(&envelope.cc),
            envelope.subject,
            envelope
                .date
                .and_then(|d| d.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs()),
            envelope.message_id,
            envelope.in_reply_to,
            envelope.references.join(" "),
            mark_bits(envelope.marks),
            envelope.list_id.as_deref().unwrap_or_default(),
        ],
        |row| row.get(0),
    )?)
}

fn index(tx: &Transaction, id: u64, envelope: &Envelope, body: &str) -> Result<()> {
    let recipients: Vec<Address> = envelope.to.iter().chain(&envelope.cc).cloned().collect();
    tx.prepare_cached(
        "INSERT OR REPLACE INTO search (rowid, sender, recipients, subject, body)
         VALUES (?1, ?2, ?3, ?4, ?5)",
    )?
    .execute(params![
        id,
        address_text(&envelope.from),
        address_text(&recipients),
        envelope.subject.as_deref().unwrap_or(""),
        body,
    ])?;
    Ok(())
}

pub(crate) fn stored_mailbox(row: &Row) -> rusqlite::Result<(MailboxId, Mailbox)> {
    let sync = match (row.get(4)?, row.get(5)?) {
        (Some(validity), Some(next)) => Some(SyncState {
            uid_validity: non_zero(UidValidity::new(validity))?,
            uid_next: non_zero(Uid::new(next))?,
            message_count: row.get(6)?,
            highest_modseq: row.get::<_, Option<u64>>(7)?.and_then(ModSeq::new),
        }),
        _ => None,
    };
    let mailbox = Mailbox {
        name: row.get(1)?,
        delimiter: row.get::<_, Option<String>>(2)?.and_then(|d| d.chars().next()),
        role: row.get::<_, Option<String>>(3)?.as_deref().and_then(parse_role),
        spare_role: row.get::<_, Option<String>>(8)?.as_deref().and_then(parse_role),
        sync,
    };
    Ok((MailboxId(row.get(0)?), mailbox))
}

pub(crate) fn stored_message(row: &Row) -> rusqlite::Result<StoredMessage> {
    let refs: String = row.get(15)?;
    Ok(StoredMessage {
        id: MessageId(row.get(0)?),
        mailbox: MailboxId(row.get(1)?),
        uid: row
            .get::<_, Option<u32>>(4)?
            .map(|uid| non_zero(Uid::new(uid)))
            .transpose()?,
        thread: ThreadId(row.get(2)?),
        body_fetched: row.get(3)?,
        complete: row.get(19)?,
        body_failures: row.get(20)?,
        body_retry_at: row
            .get::<_, Option<u64>>(21)?
            .map(|secs| UNIX_EPOCH + Duration::from_secs(secs)),
        flags: flags_from(row.get(6)?, &row.get::<_, String>(7)?),
        modseq: row.get::<_, Option<u64>>(5)?.and_then(ModSeq::new),
        envelope: Envelope {
            from: decode_addresses(&row.get::<_, String>(8)?),
            to: decode_addresses(&row.get::<_, String>(9)?),
            cc: decode_addresses(&row.get::<_, String>(10)?),
            subject: row.get(11)?,
            date: row
                .get::<_, Option<u64>>(12)?
                .map(|secs| UNIX_EPOCH + Duration::from_secs(secs)),
            message_id: row.get(13)?,
            in_reply_to: row.get(14)?,
            references: refs.split_whitespace().map(String::from).collect(),
            marks: row.get::<_, Option<u8>>(17)?.map_or_default(marks_from),
            list_id: row.get::<_, Option<String>>(18)?.filter(|list| !list.is_empty()),
        },
        snippet: row.get(16)?,
    })
}

pub(crate) const SEEN: u8 = 1;
/// The most characters of a message's text a thread row carries as its snippet: more than one
/// line of the widest message list shows.
pub const SNIPPET_CHARS: usize = 140;

/// The `settings` row naming the message after which bodies stored before messages had a snippet
/// (#252) may still lack one. Opening a store from before then adds it; filling the last of them
/// removes it.
const SNIPPETS_OWED: &str = "snippets_owed";

pub(crate) fn mark_snippets_owed(conn: &Connection) -> Result<()> {
    conn.execute(
        "INSERT OR REPLACE INTO settings (name, value) VALUES (?1, '0')",
        [SNIPPETS_OWED],
    )?;
    Ok(())
}

/// Whether the work on older bodies that the `settings` row `owed` stands for isn't done.
pub(crate) fn still_owed(conn: &Connection, owed: &str) -> Result<bool> {
    let row = conn.query_row("SELECT 1 FROM settings WHERE name = ?1", [owed], |_| Ok(()));
    Ok(row.optional()?.is_some())
}

/// The message after which the work `owed` goes on; `None` once it is done.
pub(crate) fn owed_after(conn: &Connection, owed: &str) -> Result<Option<u64>> {
    let after: Option<String> = conn
        .query_row("SELECT value FROM settings WHERE name = ?1", [owed], |row| {
            row.get(0)
        })
        .optional()?;
    Ok(after.and_then(|after| after.parse().ok()))
}

/// Has the work `owed` go on after the messages `ids`, or ends it when they are fewer than the `limit` asked for.
pub(crate) fn settle_owed(tx: &Transaction, owed: &str, ids: &[u64], limit: usize) -> Result<()> {
    match ids.last() {
        Some(last) if ids.len() == limit => tx.execute(
            "UPDATE settings SET value = ?2 WHERE name = ?1",
            params![owed, last.to_string()],
        )?,
        _ => tx.execute("DELETE FROM settings WHERE name = ?1", [owed])?,
    };
    Ok(())
}

/// The body stored of message `id`; `None` too when it does not inflate.
pub(crate) fn stored_body(conn: &Connection, id: u64) -> Result<Option<Vec<u8>>> {
    let compressed: Option<Vec<u8>> = conn
        .prepare_cached("SELECT raw FROM bodies WHERE message_id = ?1")?
        .query_row([id], |row| row.get(0))
        .optional()?;
    Ok(compressed.and_then(|raw| miniz_oxide::inflate::decompress_to_vec(&raw).ok()))
}

/// The start of `text` for the message list: its lines other than quoted ones and those that are
/// only an image's or a link's text in brackets (a newsletter's logo), without the `#` an HTML
/// heading becomes, on one line with runs of whitespace as one space.
fn snippet(text: &str) -> String {
    let words = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.starts_with('>') && !(line.starts_with('[') && line.ends_with(']')))
        .map(|line| {
            let heading = line.trim_start_matches('#');
            if heading.len() < line.len() && heading.starts_with(' ') {
                heading
            } else {
                line
            }
        })
        .flat_map(str::split_whitespace);
    let mut snippet = String::new();
    for word in words {
        if !snippet.is_empty() {
            snippet.push(' ');
        }
        snippet.push_str(word);
        if snippet.len() >= SNIPPET_CHARS {
            break;
        }
    }
    snippet.chars().take(SNIPPET_CHARS).collect()
}

const ANSWERED: u8 = 2;
pub(crate) const FLAGGED: u8 = 4;
const DELETED: u8 = 8;
const DRAFT: u8 = 16;

pub(crate) fn flags_from(bits: u8, keywords: &str) -> Flags {
    Flags {
        seen: bits & SEEN != 0,
        answered: bits & ANSWERED != 0,
        flagged: bits & FLAGGED != 0,
        deleted: bits & DELETED != 0,
        draft: bits & DRAFT != 0,
        keywords: keywords.split_whitespace().map(String::from).collect(),
    }
}

pub(crate) fn flag_bits(flags: &Flags) -> u8 {
    [
        (flags.seen, SEEN),
        (flags.answered, ANSWERED),
        (flags.flagged, FLAGGED),
        (flags.deleted, DELETED),
        (flags.draft, DRAFT),
    ]
    .into_iter()
    .filter(|&(set, _)| set)
    .fold(0, |bits, (_, bit)| bits | bit)
}

/// `header_marks` as bits, in the order of the fields.
pub(crate) fn mark_bits(marks: HeaderMarks) -> u8 {
    [
        marks.discussion,
        marks.unsubscribe,
        marks.bulk,
        marks.automatic,
        marks.campaign,
        marks.encrypted,
    ]
    .into_iter()
    .rev()
    .fold(0, |bits, set| bits << 1 | u8::from(set))
}

pub(crate) fn marks_from(bits: u8) -> HeaderMarks {
    let set = |at: u8| bits >> at & 1 == 1;
    HeaderMarks {
        discussion: set(0),
        unsubscribe: set(1),
        bulk: set(2),
        automatic: set(3),
        campaign: set(4),
        encrypted: set(5),
    }
}

pub(crate) const FIELD: char = '\u{1f}';
pub(crate) const RECORD: char = '\u{1e}';

pub(crate) fn encode_addresses(list: &[Address]) -> String {
    let records: Vec<String> = list
        .iter()
        .map(|a| format!("{}{FIELD}{}", a.name.as_deref().unwrap_or(""), a.email))
        .collect();
    records.join(&RECORD.to_string())
}

pub(crate) fn decode_addresses(text: &str) -> Vec<Address> {
    text.split(RECORD)
        .filter_map(|record| record.split_once(FIELD))
        .map(|(name, email)| Address {
            name: (!name.is_empty()).then(|| name.to_owned()),
            email: email.to_owned(),
        })
        .collect()
}

fn address_text(list: &[Address]) -> String {
    let words: Vec<&str> = list
        .iter()
        .flat_map(|a| a.name.as_deref().into_iter().chain([a.email.as_str()]))
        .collect();
    words.join(" ")
}

pub(crate) fn unix_seconds(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

pub(crate) fn non_zero<T>(value: Option<T>) -> rusqlite::Result<T> {
    value.ok_or_else(|| rusqlite::Error::IntegralValueOutOfRange(0, 0))
}

const TLS_MODES: [(TlsMode, &str); 3] = [
    (TlsMode::Implicit, "implicit"),
    (TlsMode::StartTls, "starttls"),
    (TlsMode::Plain, "plain"),
];

const ROLES: [(MailboxRole, &str); 6] = [
    (MailboxRole::Inbox, "inbox"),
    (MailboxRole::Sent, "sent"),
    (MailboxRole::Drafts, "drafts"),
    (MailboxRole::Trash, "trash"),
    (MailboxRole::Archive, "archive"),
    (MailboxRole::Junk, "junk"),
];

fn tls_name(tls: TlsMode) -> &'static str {
    TLS_MODES
        .iter()
        .find(|(t, _)| *t == tls)
        .map_or("", |(_, name)| name)
}

fn parse_tls(name: &str) -> Result<TlsMode> {
    TLS_MODES
        .iter()
        .find(|(_, n)| *n == name)
        .map(|(t, _)| *t)
        .ok_or_else(|| Error::Database(format!("unknown TLS mode {name:?}")))
}

pub(crate) fn role_name(role: MailboxRole) -> &'static str {
    ROLES
        .iter()
        .find(|(r, _)| *r == role)
        .map_or("", |(_, name)| name)
}

pub(crate) fn parse_role(name: &str) -> Option<MailboxRole> {
    ROLES.iter().find(|(_, n)| *n == name).map(|(r, _)| *r)
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;
    use crate::{KeySource, TestKey};

    fn store_with_one_message() -> (TempDir, Store, MailboxId, MessageId) {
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
            protocol: Protocol::Imap,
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
        let inbox = store.save_mailbox(account.id, &inbox).unwrap();
        let summary = MessageSummary {
            uid: Uid::new(1).unwrap(),
            flags: Flags::default(),
            envelope: Envelope::default(),
            modseq: None,
        };
        let id = store.add_messages(inbox, &[summary]).unwrap()[0];
        (dir, store, inbox, id)
    }

    #[test]
    fn bodies_are_stored_compressed() {
        let (_dir, mut store, _, id) = store_with_one_message();
        let raw = b"All work and no play makes Jack a dull boy.\r\n".repeat(100);
        store.set_body(id, &raw, "").unwrap();
        let stored: usize = store
            .conn
            .query_row(
                "SELECT length(raw) FROM bodies WHERE message_id = ?1",
                [id.0],
                |row| row.get(0),
            )
            .unwrap();
        assert!(stored < raw.len() / 10, "{stored} of {}", raw.len());
    }

    #[test]
    fn search_results_carry_the_stored_snippet() {
        let (_dir, mut store, _, id) = store_with_one_message();
        store.set_body(id, b"raw", "Noon works for me.").unwrap();
        let found = store
            .search(&engine::Query::parse("noon"), crate::Order::Newest, 10)
            .unwrap();
        let snippets: Vec<&str> = found.messages.iter().map(|m| m.snippet.as_str()).collect();
        assert_eq!(snippets, ["Noon works for me."]);
    }

    #[test]
    fn unchanged_flags_are_not_written_again() {
        let (_dir, mut store, inbox, _) = store_with_one_message();
        let unchanged = FlagUpdate {
            uid: Uid::new(1).unwrap(),
            flags: Flags::default(),
            modseq: None,
        };
        let before = store.conn.total_changes();
        store.update_flags(inbox, &[unchanged]).unwrap();
        assert_eq!(store.conn.total_changes(), before);
    }
}
