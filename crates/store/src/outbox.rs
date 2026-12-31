use std::collections::{BTreeSet, HashSet};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use engine::{
    AccountId, Action, Flags, JUNK, MailboxId, MailboxRole, MessageId, Messages, NOT_JUNK, Queued, Reverse,
    SavedDraft, StoreMode, Uid, UidValidity, Undo, holds_junk,
};
use rusqlite::types::Type;
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};

use crate::agent_log::AGENT_DRAFTS;
use crate::drafts::OWED_SINCE_TRASH;
use crate::junk::{note_mark, note_swapped, take_back_mark};
use crate::messages::{
    PURPOSE, empty_mailbox, flag_bits, flags_from, move_copies, non_zero, parse_role, remove_copies,
    remove_orphan, role_name, set_flags, unix_seconds,
};
use crate::pop3::{is_local, number_local_copies, save_draft_local};
use crate::rules::follow_rename;
use crate::{Error, Result, Store};

/// A draft save the server refused, kept so the draft isn't lost.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailedDraft {
    pub draft: u64,
    pub message: Vec<u8>,
    /// Why the server refused it.
    pub error: String,
}

const MODES: [(StoreMode, &str); 3] = [
    (StoreMode::Add, "add"),
    (StoreMode::Remove, "remove"),
    (StoreMode::Replace, "replace"),
];

const ACTION_COLUMNS: &str = "o.id, o.action, o.mailbox, o.uid_validity, o.uids, o.mode, o.flags, o.keywords, \
    o.target, o.draft, o.message, o.message_ids, o.undoes";

/// How long what a copy made stays recorded for its undo, in seconds.
const COPIES_KEPT: u64 = 7 * 24 * 60 * 60;

impl Store {
    /// Applies `action` to the stored messages and queues it for the server, in one transaction,
    /// so the local change and the promise to make it on the server can't part. A draft save
    /// takes the place of a save of the same draft still queued. [`Store::undo`] takes the change
    /// back. The junk filter learns from [`Action::Junk`].
    pub fn queue(&mut self, account: AccountId, action: &Action) -> Result<Undo> {
        let tx = self.write()?;
        if let Action::Junk { messages, junk } = action {
            let mailbox = current_mailbox(&tx, account, messages)?;
            for message in distinct(&messages_at(&tx, mailbox, &messages.uids)?) {
                note_mark(&tx, message, *junk)?;
            }
        }
        let undo = queue_in(&tx, account, action)?;
        if matches!(action, Action::Junk { .. }) {
            tx.execute("UPDATE outbox SET noted = 1 WHERE id = ?1", [undo.queued])?;
        }
        tx.commit()?;
        Ok(undo)
    }

    /// Moves `messages` from Drafts to `trash`, or trashes them where the account has no such
    /// mailbox yet, as [`Store::queue`] does, and with them the drafts they are the saves of, except
    /// the one being written, `open`. [`Store::undo`] brings both back where it can take the action
    /// back, until [`Store::forget_trashed_drafts`].
    pub fn trash_drafts(
        &mut self,
        account: AccountId,
        messages: &Messages,
        trash: Option<&str>,
        open: Option<u64>,
    ) -> Result<Undo> {
        let tx = self.write()?;
        let mailbox = current_mailbox(&tx, account, messages)?;
        let mut saves = Vec::new();
        for (uid, message) in messages_at(&tx, mailbox, &messages.uids)? {
            let drafts = tx
                .prepare_cached(
                    "SELECT d.id FROM drafts d JOIN draft_versions v ON v.account_id = d.account_id AND v.draft = d.id
                     WHERE d.account_id = ?1 AND d.sending = 0 AND d.id IS NOT ?2
                     AND v.uid_validity = ?3 AND v.uid = ?4",
                )?
                .query_map(
                    params![account.0, open, messages.uid_validity.get(), uid.map(Uid::get)],
                    |row| row.get::<_, u64>(0),
                )?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            saves.extend(drafts.into_iter().map(|draft| (draft, message)));
        }
        let messages = messages.clone();
        let action = match trash {
            Some(trash) => Action::Move {
                messages,
                to: trash.to_owned(),
            },
            None => Action::Trash { messages },
        };
        let undo = queue_in(&tx, account, &action)?;
        for (draft, message) in saves {
            let unsaved = tx.execute(
                "DELETE FROM outbox WHERE account_id = ?1 AND action = 'draft' AND draft = ?2",
                params![account.0, draft],
            )?;
            if unsaved > 0 {
                tx.execute("UPDATE drafts SET owed = 1 WHERE id = ?1", [draft])?;
            }
            tx.execute(
                "INSERT OR REPLACE INTO trashed_drafts (draft, message, mailbox, action)
                 VALUES (?1, (SELECT id FROM messages WHERE id = ?2), ?3, NULLIF(?4, ?5))",
                params![draft, message, mailbox.0, undo.queued, NOT_QUEUED],
            )?;
        }
        tx.commit()?;
        Ok(undo)
    }

    /// Takes back the change `undo` came with, in one transaction: drops the queued action with
    /// its local change while the replay hasn't claimed it, and else queues its reverse.
    /// [`Error::Irreversible`] when the change can't be taken back: once claimed, as
    /// [`Reverse::Impossible`] says, and even before for a delete, a flag replace, a move back, a
    /// draft save, or a trash or archive that found no mailbox to file the messages in.
    pub fn undo(&mut self, undo: &Undo) -> Result<()> {
        let tx = self.write()?;
        undo_in(&tx, undo)?;
        tx.commit()?;
        Ok(())
    }

    /// Drops the draft saves queued for `draft`, e.g. once it has been sent, and returns the
    /// versions of it known to be on the server, which the caller should delete from Drafts.
    /// They stay recorded until [`Store::forget_draft`], so a delete that fails can be retried.
    pub fn cancel_draft(&mut self, account: AccountId, draft: u64) -> Result<Vec<SavedDraft>> {
        let tx = self.write()?;
        tx.execute(
            "DELETE FROM outbox WHERE account_id = ?1 AND action = 'draft' AND draft = ?2",
            params![account.0, draft],
        )?;
        tx.execute(
            "INSERT OR IGNORE INTO draft_cancelled (account_id, draft) VALUES (?1, ?2)",
            params![account.0, draft],
        )?;
        let versions = draft_versions(&tx, account, draft)?;
        tx.commit()?;
        Ok(versions)
    }

    /// Cancels `draft`'s saves as [`Store::cancel_draft`] does and queues deleting the versions
    /// of it already in the account's Drafts mailbox, so it goes from the server too, offline or
    /// not.
    pub fn delete_draft_saves(&mut self, account: AccountId, draft: u64) -> Result<()> {
        let saved = self.cancel_draft(account, draft)?;
        let drafts = self
            .mailboxes(account)?
            .into_iter()
            .find(|(_, mailbox)| mailbox.role == Some(MailboxRole::Drafts));
        if let Some((_, mailbox)) = drafts {
            let mut by_validity: Vec<(UidValidity, Vec<Uid>)> = Vec::new();
            for version in saved {
                match by_validity
                    .iter_mut()
                    .find(|(validity, _)| *validity == version.uid_validity)
                {
                    Some((_, uids)) => uids.push(version.uid),
                    None => by_validity.push((version.uid_validity, vec![version.uid])),
                }
            }
            for (uid_validity, uids) in by_validity {
                let messages = Messages {
                    mailbox: mailbox.name.clone(),
                    uid_validity,
                    uids,
                };
                self.queue(account, &Action::Delete { messages })?;
            }
        }
        self.forget_draft(account, draft)
    }

    /// Forgets the versions of `draft`, once they are deleted from Drafts.
    pub fn forget_draft(&mut self, account: AccountId, draft: u64) -> Result<()> {
        let tx = self.write()?;
        tx.execute(
            "DELETE FROM draft_versions WHERE account_id = ?1 AND draft = ?2",
            params![account.0, draft],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// The cancelled drafts of `account` whose versions are still recorded: deleting them from
    /// Drafts failed or was cut short. Ascending.
    pub fn cancelled_drafts(&self, account: AccountId) -> Result<Vec<u64>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT DISTINCT v.draft FROM draft_versions v
             JOIN draft_cancelled c ON c.account_id = v.account_id AND c.draft = v.draft
             WHERE v.account_id = ?1 ORDER BY v.draft",
        )?;
        let drafts = stmt.query_map([account.0], |row| row.get(0))?;
        Ok(drafts.collect::<rusqlite::Result<_>>()?)
    }

    /// A draft id above every one this store still tracks, never handed out before by this
    /// handle. Use it for [`Action::AppendDraft`] ids instead of numbering from 1 on each run, so
    /// a draft never takes over the saves or Drafts copies an earlier run left. Only the app's
    /// one handle should allocate.
    pub fn next_draft_id(&mut self) -> u64 {
        let id = self.next_draft;
        self.next_draft += 1;
        id
    }

    /// The oldest action queued for `account`, leaving out the draft saves kept as failed
    /// ([`Store::failed_drafts`]). A draft save replaces every version of the draft known to be
    /// on the server, and taking a copy back comes with what [`Store::copied`] recorded of it.
    pub fn next_action(&self, account: AccountId) -> Result<Option<Queued>> {
        let next = self
            .conn
            .query_row(
                &format!(
                    "SELECT {ACTION_COLUMNS}, o.deferrals, o.retry_at FROM outbox o
                     WHERE o.account_id = ?1 AND o.failed IS NULL ORDER BY o.id LIMIT 1"
                ),
                [account.0],
                |row| {
                    let retry_at: Option<u64> = row.get(14)?;
                    Ok(Queued {
                        id: row.get(0)?,
                        action: queued(row)?,
                        deferrals: row.get(13)?,
                        retry_at: retry_at.map(|secs| UNIX_EPOCH + Duration::from_secs(secs)),
                    })
                },
            )
            .optional()?;
        let Some(mut next) = next else {
            return Ok(None);
        };
        match &mut next.action {
            Action::AppendDraft { draft, replaces, .. } => {
                *replaces = draft_versions(&self.conn, account, *draft)?;
            }
            Action::Uncopy { from, copy, made, .. } => *made = copies_made(&self.conn, *copy, from)?,
            _ => {}
        }
        Ok(Some(next))
    }

    /// Marks `id` as being made on the server, so [`Store::undo`] reverses it from then on.
    /// `false` when it is no longer queued.
    pub fn claim(&mut self, id: u64) -> Result<bool> {
        Ok(self
            .conn
            .execute("UPDATE outbox SET claimed = 1 WHERE id = ?1", [id])?
            > 0)
    }

    pub fn dequeue(&mut self, id: u64) -> Result<()> {
        self.conn.execute("DELETE FROM outbox WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Dequeues `id`, an [`Action::Copy`], and records `copies`, those it made on the server, for a week:
    /// undoing it deletes only them.
    pub fn copied(&mut self, id: u64, copies: &Messages) -> Result<()> {
        let tx = self.write()?;
        let now = unix_seconds(SystemTime::now());
        tx.execute(
            "DELETE FROM copies_made WHERE made_at < ?1",
            [now.saturating_sub(COPIES_KEPT)],
        )?;
        tx.execute(
            "INSERT INTO copies_made (action, account_id, uid_validity, uids, made_at)
             SELECT id, account_id, ?2, ?3, ?4 FROM outbox WHERE id = ?1",
            params![id, copies.uid_validity.get(), listed(&copies.uids), now],
        )?;
        tx.execute("DELETE FROM outbox WHERE id = ?1", [id])?;
        tx.commit()?;
        Ok(())
    }

    /// Records that the server turned `id` away for now `deferrals` times, and holds it back
    /// until `retry_at`.
    pub fn defer(&mut self, id: u64, deferrals: u32, retry_at: SystemTime) -> Result<()> {
        self.conn.execute(
            "UPDATE outbox SET deferrals = ?2, retry_at = ?3 WHERE id = ?1",
            params![id, deferrals, unix_seconds(retry_at)],
        )?;
        Ok(())
    }

    /// Takes `id`, which the server refused for `error`, off the queue. A draft save stays, kept
    /// with its message for [`Store::failed_drafts`]. Its local change is taken back from each
    /// message no later queued action changes: flags change back, and a move's messages go back
    /// from its target to their UIDs in the mailbox they left, unless it was renumbered or holds
    /// such a UID again; then their copies in the target are dropped, and the mailbox's sync
    /// fetches them. A renamed folder and the rules that name it get the old name back.
    pub fn give_up(&mut self, id: u64, error: &str) -> Result<()> {
        let tx = self.write()?;
        let kept = tx.execute(
            "UPDATE outbox SET failed = ?2 WHERE id = ?1 AND action = 'draft'",
            params![id, error],
        )?;
        let refused = tx
            .query_row(
                &format!(
                    "SELECT {ACTION_COLUMNS}, o.moved, o.account_id, o.noted FROM outbox o WHERE o.id = ?1"
                ),
                [id],
                |row| {
                    let (target, changed): (Option<String>, Option<String>) = (row.get(8)?, row.get(13)?);
                    Ok((
                        (queued(row)?, row.get(15)?),
                        target,
                        changed,
                        AccountId(row.get(14)?),
                    ))
                },
            )
            .optional()?;
        if let Some(((action, noted), target, changed, account)) = refused.filter(|_| kept == 0) {
            tx.execute("DELETE FROM outbox WHERE id = ?1", [id])?;
            let later: HashSet<u64> = tx
                .prepare_cached("SELECT moved FROM outbox WHERE account_id = ?1 AND id > ?2")?
                .query_map(params![account.0, id], |row| row.get::<_, Option<String>>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?
                .iter()
                .flat_map(|changed| pairs(changed.as_deref()))
                .map(|(_, message)| message)
                .collect();
            let newest: Vec<_> = pairs(changed.as_deref())
                .into_iter()
                .filter(|(_, message)| !later.contains(message))
                .collect();
            revert(&tx, account, (&action, noted), target.as_deref(), &newest)?;
            restore_trashed_drafts(&tx, id)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// The draft saves of `account` the server refused, oldest first, each with its message.
    /// Queuing the draft again replaces its failed save, and [`Store::cancel_draft`] drops it.
    pub fn failed_drafts(&self, account: AccountId) -> Result<Vec<FailedDraft>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT draft, message, failed FROM outbox
             WHERE account_id = ?1 AND failed IS NOT NULL ORDER BY id",
        )?;
        let failed = stmt.query_map([account.0], |row| {
            Ok(FailedDraft {
                draft: row.get(0)?,
                message: row.get(1)?,
                error: row.get(2)?,
            })
        })?;
        Ok(failed.collect::<rusqlite::Result<_>>()?)
    }

    /// Dequeues `id`, a save of `draft` that left `versions` in the Drafts mailbox, and records
    /// them as the versions the next save of `draft` replaces. When the draft was cancelled
    /// meanwhile, `versions` come back for the caller to delete, then [`Store::forget_draft`]. When
    /// its earlier versions were moved to Trash meanwhile, `versions` are queued to follow them.
    pub fn draft_saved(
        &mut self,
        account: AccountId,
        id: u64,
        draft: u64,
        versions: &[SavedDraft],
    ) -> Result<Vec<SavedDraft>> {
        let tx = self.write()?;
        tx.execute("DELETE FROM outbox WHERE id = ?1", [id])?;
        let cancelled = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM draft_cancelled WHERE account_id = ?1 AND draft = ?2)",
            params![account.0, draft],
            |row| row.get::<_, bool>(0),
        )?;
        // Whether Drafts lists no older copy of the draft, nor will at its next sync.
        let alone = tx.query_row(
            "SELECT NOT EXISTS (SELECT 1 FROM draft_blind_saves WHERE draft = ?2)
             AND NOT EXISTS (SELECT 1 FROM draft_versions v
                 JOIN mailboxes b ON b.account_id = v.account_id AND b.uid_validity = v.uid_validity
                 LEFT JOIN mailbox_messages c ON c.mailbox_id = b.id AND c.uid = v.uid
                 WHERE v.account_id = ?1 AND v.draft = ?2 AND b.role = 'drafts'
                 AND (c.uid IS NOT NULL OR (v.alone = 0 AND v.uid >= b.uid_next)))",
            params![account.0, draft],
            |row| row.get::<_, bool>(0),
        )?;
        tx.execute(
            "DELETE FROM draft_versions WHERE account_id = ?1 AND draft = ?2",
            params![account.0, draft],
        )?;
        add_draft_versions(&tx, account, draft, versions)?;
        tx.execute(
            "UPDATE draft_versions SET alone = ?3 WHERE account_id = ?1 AND draft = ?2",
            params![account.0, draft, alone],
        )?;
        if versions.is_empty() {
            tx.execute(
                "INSERT OR IGNORE INTO draft_blind_saves (draft) SELECT id FROM drafts WHERE id = ?1",
                [draft],
            )?;
        } else {
            tx.execute("DELETE FROM draft_blind_saves WHERE draft = ?1", [draft])?;
        }
        follow_to_trash(&tx, account, draft, versions)?;
        tx.commit()?;
        Ok(if cancelled { versions.to_vec() } else { Vec::new() })
    }

    /// Drops the copies that queued moves put in `mailbox` ahead of the server, unless a move to
    /// it is still queued, along with any message then in no mailbox. Meant for when `mailbox` is
    /// in step with the server: its sync has then stored the copies the moves made. Notes the
    /// time as the mailbox's last sync ([`Store::synced_at`]).
    pub fn settle_moves(&mut self, mailbox: MailboxId) -> Result<()> {
        let tx = self.write()?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        tx.execute(
            "UPDATE mailboxes SET synced_at = ?2 WHERE id = ?1",
            params![mailbox.0, now],
        )?;
        if !files_queued(&tx, mailbox)? {
            let settled: Vec<u64> = tx
                .prepare(
                    "DELETE FROM mailbox_messages WHERE mailbox_id = ?1 AND uid IS NULL
                     RETURNING message_id",
                )?
                .query_map([mailbox.0], |row| row.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            for message in settled {
                remove_orphan(&tx, message)?;
            }
        }
        settle_trashed_drafts(&tx)?;
        tx.commit()?;
        Ok(())
    }
}

/// [`Store::undo`] in `tx`.
pub(crate) fn undo_in(tx: &Transaction, undo: &Undo) -> Result<()> {
    let unclaimed = tx
        .query_row(
            &format!(
                "SELECT {ACTION_COLUMNS}, o.moved, o.noted FROM outbox o WHERE o.id = ?1 AND o.claimed = 0"
            ),
            [undo.queued],
            |row| {
                Ok((
                    (queued(row)?, row.get(14)?),
                    row.get::<_, Option<String>>(8)?,
                    row.get::<_, Option<String>>(13)?,
                ))
            },
        )
        .optional()?;
    match (unclaimed, &undo.reverse) {
        (Some(((action, _), target, _)), _) if !reverts_locally(&action, target.as_deref()) => {
            return Err(Error::Irreversible);
        }
        (Some(((action, noted), target, changed)), _) => {
            tx.execute("DELETE FROM outbox WHERE id = ?1", [undo.queued])?;
            revert(
                tx,
                undo.account,
                (&action, noted),
                target.as_deref(),
                &pairs(changed.as_deref()),
            )?;
        }
        (None, Reverse::Queue(reverse)) => {
            queue_in(tx, undo.account, reverse)?;
        }
        (None, Reverse::Unmark { messages, actions }) => {
            for message in messages {
                take_back_mark(tx, message.0)?;
            }
            for action in actions {
                queue_in(tx, undo.account, action)?;
            }
        }
        (None, Reverse::Nothing) => {}
        (None, Reverse::Impossible) => return Err(Error::Irreversible),
    }
    restore_trashed_drafts(tx, undo.queued)
}

/// Brings back the drafts that went to Trash with the queued action `action`, now taken back.
fn restore_trashed_drafts(tx: &Transaction, action: u64) -> Result<()> {
    tx.execute(
        "UPDATE trashed_drafts SET restored = 1 WHERE action = ?1",
        [action],
    )?;
    tx.execute(
        "UPDATE draft_versions SET moved_out = 0 WHERE moved_out = 1 AND EXISTS (SELECT 1 FROM mailboxes b
             JOIN mailbox_messages c ON c.mailbox_id = b.id AND c.uid = draft_versions.uid
             WHERE b.account_id = draft_versions.account_id AND b.uid_validity = draft_versions.uid_validity
             AND b.role = 'drafts')",
        [],
    )?;
    settle_trashed_drafts(tx)
}

/// Notes that the copies of drafts among `messages` leave Drafts for another mailbox, so that they
/// aren't taken for deleted. Undoing the action brings them back.
fn mark_moved_out(tx: &Transaction, account: AccountId, messages: &Messages) -> Result<()> {
    let mut mark = tx.prepare_cached(
        "UPDATE draft_versions SET moved_out = 1 WHERE account_id = ?1 AND uid_validity = ?2 AND uid = ?3
         AND EXISTS (SELECT 1 FROM mailboxes WHERE account_id = ?1 AND name = ?4 AND role = 'drafts')",
    )?;
    for uid in &messages.uids {
        mark.execute(params![
            account.0,
            messages.uid_validity.get(),
            uid.get(),
            messages.mailbox
        ])?;
    }
    Ok(())
}

/// Brings back the drafts whose copy is in the mailbox it left again, as the version their next
/// save replaces, and stops waiting for a copy that an undo couldn't bring back.
fn settle_trashed_drafts(tx: &Transaction) -> Result<()> {
    tx.execute(
        "INSERT OR IGNORE INTO draft_versions (account_id, draft, uid_validity, uid)
         SELECT b.account_id, t.draft, b.uid_validity, c.uid FROM trashed_drafts t
         JOIN mailbox_messages c ON c.message_id = t.message AND c.mailbox_id = t.mailbox
         JOIN mailboxes b ON b.id = t.mailbox WHERE b.uid_validity IS NOT NULL AND c.uid IS NOT NULL",
        [],
    )?;
    let back = tx
        .prepare_cached(
            "DELETE FROM trashed_drafts WHERE coalesce(
                 (SELECT max(c.uid IS NOT NULL) FROM mailbox_messages c
                  WHERE c.message_id = trashed_drafts.message AND c.mailbox_id = trashed_drafts.mailbox), restored)
             RETURNING draft",
        )?
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<Vec<u64>>>()?;
    for draft in back {
        tx.execute(
            "UPDATE drafts SET owed = ?2 WHERE id = ?1 AND owed > 0",
            params![draft, OWED_SINCE_TRASH],
        )?;
    }
    Ok(())
}

/// Queues moving `versions`, which a save of `draft` just left in Drafts, to Trash when its
/// earlier ones went there while the save was on its way.
fn follow_to_trash(tx: &Transaction, account: AccountId, draft: u64, versions: &[SavedDraft]) -> Result<()> {
    let drafts: Option<String> = tx
        .query_row(
            "SELECT b.name FROM trashed_drafts t JOIN mailboxes b ON b.account_id = ?1 AND b.role = 'drafts'
             WHERE t.draft = ?2 AND t.restored = 0",
            params![account.0, draft],
            |row| row.get(0),
        )
        .optional()?;
    let (Some(mailbox), Some(saved)) = (drafts, versions.first()) else {
        return Ok(());
    };
    let messages = Messages {
        mailbox,
        uid_validity: saved.uid_validity,
        uids: versions.iter().map(|version| version.uid).collect(),
    };
    insert(tx, account, &Action::Trash { messages }, None, &[])?;
    Ok(())
}

/// The first draft id above every one tracked in `[from, below)`: the app's ids lie under
/// [`AGENT_DRAFTS`], the agents' above it.
pub(crate) fn first_free_draft_id(conn: &Connection) -> Result<u64> {
    first_free_in(conn, 1, AGENT_DRAFTS)
}

pub(crate) fn first_free_in(conn: &Connection, from: u64, below: u64) -> Result<u64> {
    Ok(conn.query_row(
        "SELECT 1 + MAX(?1 - 1,
            COALESCE((SELECT MAX(draft) FROM outbox WHERE action = 'draft' AND draft >= ?1 AND draft < ?2), 0),
            COALESCE((SELECT MAX(draft) FROM draft_versions WHERE draft >= ?1 AND draft < ?2), 0),
            COALESCE((SELECT MAX(draft) FROM draft_cancelled WHERE draft >= ?1 AND draft < ?2), 0),
            COALESCE((SELECT MAX(draft) FROM agent_sends WHERE draft >= ?1 AND draft < ?2), 0),
            COALESCE((SELECT MAX(id) FROM drafts WHERE id >= ?1 AND id < ?2), 0))",
        params![from, below],
        |row| row.get(0),
    )?)
}

/// Whether a queued action files messages in `mailbox`.
pub(crate) fn files_queued(conn: &Connection, mailbox: MailboxId) -> Result<bool> {
    Ok(conn
        .prepare_cached(
            "SELECT 1 FROM outbox o JOIN mailboxes b ON b.account_id = o.account_id AND b.name = o.target
             WHERE b.id = ?1",
        )?
        .exists([mailbox.0])?)
}

pub(crate) fn queued_on(conn: &Connection, mailbox: MailboxId) -> Result<Vec<Action>> {
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT {ACTION_COLUMNS} FROM outbox o JOIN mailboxes b ON b.account_id = o.account_id
         AND b.name = o.mailbox AND b.uid_validity = o.uid_validity WHERE b.id = ?1 ORDER BY o.id"
    ))?;
    let actions = stmt.query_map([mailbox.0], queued)?;
    Ok(actions.collect::<rusqlite::Result<_>>()?)
}

pub(crate) fn add_draft_versions(
    tx: &Transaction,
    account: AccountId,
    draft: u64,
    versions: &[SavedDraft],
) -> Result<()> {
    let mut add = tx.prepare_cached(
        "INSERT OR IGNORE INTO draft_versions (account_id, draft, uid_validity, uid) VALUES (?1, ?2, ?3, ?4)",
    )?;
    for version in versions {
        add.execute(params![
            account.0,
            draft,
            version.uid_validity.get(),
            version.uid.get()
        ])?;
    }
    Ok(())
}

pub(crate) fn draft_versions(conn: &Connection, account: AccountId, draft: u64) -> Result<Vec<SavedDraft>> {
    let mut stmt = conn.prepare_cached(
        "SELECT uid_validity, uid FROM draft_versions WHERE account_id = ?1 AND draft = ?2
         ORDER BY uid_validity, uid",
    )?;
    let versions = stmt.query_map(params![account.0, draft], |row| {
        Ok(SavedDraft {
            uid_validity: non_zero(UidValidity::new(row.get(0)?))?,
            uid: non_zero(Uid::new(row.get(1)?))?,
        })
    })?;
    Ok(versions.collect::<rusqlite::Result<_>>()?)
}

/// The stored mailbox `messages` name, unless its UIDVALIDITY is no longer the one the UIDs
/// were taken under.
fn current_mailbox(tx: &Transaction, account: AccountId, messages: &Messages) -> Result<MailboxId> {
    let (id, validity): (u64, Option<u32>) = tx
        .query_row(
            "SELECT id, uid_validity FROM mailboxes WHERE account_id = ?1 AND name = ?2",
            params![account.0, messages.mailbox],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?
        .ok_or_else(|| Error::NoSuchMailbox(messages.mailbox.clone()))?;
    if validity != Some(messages.uid_validity.get()) {
        return Err(Error::StaleUidValidity(messages.mailbox.clone()));
    }
    Ok(MailboxId(id))
}

fn mailbox_id(tx: &Transaction, account: AccountId, name: &str) -> Result<MailboxId> {
    tx.query_row(
        "SELECT id FROM mailboxes WHERE account_id = ?1 AND name = ?2",
        params![account.0, name],
        |row| Ok(MailboxId(row.get(0)?)),
    )
    .optional()?
    .ok_or_else(|| Error::NoSuchMailbox(name.to_owned()))
}

/// Shows `messages` as the server will file them: moved to the mailbox with `role`, or gone when
/// they are deleted from Trash, or when there is no such mailbox here yet. Returns the mailbox
/// moved to and the messages moved.
fn file_locally(
    tx: &Transaction,
    account: AccountId,
    messages: &Messages,
    role: MailboxRole,
) -> Result<(Option<String>, Vec<Changed>)> {
    let from = current_mailbox(tx, account, messages)?;
    let from_role: Option<String> =
        tx.query_row("SELECT role FROM mailboxes WHERE id = ?1", [from.0], |row| {
            row.get(0)
        })?;
    if from_role.as_deref().and_then(parse_role) == Some(role) {
        if role == MailboxRole::Trash {
            remove_copies(tx, from, &messages.uids)?;
        }
        return Ok((None, Vec::new()));
    }
    let target: Option<(MailboxId, String)> = tx
        .query_row(
            "SELECT id, name FROM mailboxes WHERE account_id = ?1 AND role = ?2",
            params![account.0, role_name(role)],
            |row| Ok((MailboxId(row.get(0)?), row.get(1)?)),
        )
        .optional()?;
    match target {
        Some((to, name)) => {
            let moved = messages_at(tx, from, &messages.uids)?;
            move_copies(tx, from, to, &messages.uids)?;
            Ok((Some(name), moved))
        }
        None => {
            remove_copies(tx, from, &messages.uids)?;
            Ok((None, Vec::new()))
        }
    }
}

/// Applies `action` to the stored messages and queues it, in `tx`. The mailboxes of a POP3
/// account are local, so its actions are only applied (SPEC §3.2a), and its undo applies the
/// reverse.
pub(crate) fn queue_in(tx: &Transaction, account: AccountId, action: &Action) -> Result<Undo> {
    let local = is_local(tx, account)?;
    let mut filed_under = None;
    if let Action::Move { messages, .. }
    | Action::Archive { messages, .. }
    | Action::Junk { messages, .. }
    | Action::Trash { messages } = action
    {
        mark_moved_out(tx, account, messages)?;
    }
    let (changed, mut reverse) = match action {
        Action::Flag {
            messages,
            mode,
            flags,
        } => {
            let mailbox = current_mailbox(tx, account, messages)?;
            let mut changed = Vec::new();
            for &uid in &messages.uids {
                if let Some((message, mut stored)) = copy_at(tx, mailbox, uid)?
                    && stored.apply(*mode, flags)
                {
                    set_flags(tx, mailbox, uid, &stored, None)?;
                    changed.push((Some(uid), message));
                }
            }
            let uids: Vec<Uid> = changed.iter().filter_map(|(uid, _)| *uid).collect();
            let reverse = match opposite(*mode) {
                _ if uids.is_empty() => Reverse::Nothing,
                Some(mode) => Reverse::Queue(Action::Flag {
                    messages: Messages {
                        uids,
                        ..messages.clone()
                    },
                    mode,
                    flags: flags.clone(),
                }),
                None => Reverse::Impossible,
            };
            (changed, reverse)
        }
        Action::Move { messages, to } => {
            let from = current_mailbox(tx, account, messages)?;
            let target = mailbox_id(tx, account, to)?;
            let moved = messages_at(tx, from, &messages.uids)?;
            move_copies(tx, from, target, &messages.uids)?;
            let reverse = move_back(tx, &moved, to, &messages.mailbox)?;
            (moved, reverse)
        }
        Action::Copy { messages, to } => {
            let from = current_mailbox(tx, account, messages)?;
            let target = mailbox_id(tx, account, to)?;
            let mut copy = tx.prepare_cached(
                "INSERT INTO mailbox_messages (message_id, mailbox_id, flags, keywords)
                 SELECT message_id, ?2, flags, keywords FROM mailbox_messages c
                 WHERE mailbox_id = ?1 AND uid = ?3 AND NOT EXISTS (SELECT 1 FROM mailbox_messages
                     WHERE mailbox_id = ?2 AND message_id = c.message_id)",
            )?;
            let mut copied = Vec::new();
            for changed in messages_at(tx, from, &messages.uids)? {
                if copy.execute(params![from.0, target.0, changed.0.map(Uid::get)])? > 0 {
                    copied.push(changed);
                }
            }
            let reverse = match header_ids(tx, &copied)? {
                None => Reverse::Impossible,
                Some(ids) if ids.is_empty() => Reverse::Nothing,
                Some(message_ids) => Reverse::Queue(Action::Uncopy {
                    from: to.clone(),
                    message_ids,
                    copy: NOT_QUEUED,
                    made: None,
                }),
            };
            (copied, reverse)
        }
        Action::Uncopy {
            from: name,
            message_ids,
            copy,
            ..
        } => {
            let from = mailbox_id(tx, account, name)?;
            for id in message_ids {
                let removed: Option<u64> = tx
                    .prepare_cached(
                        "DELETE FROM mailbox_messages WHERE rowid = (
                             SELECT c.rowid FROM mailbox_messages c JOIN messages m ON m.id = c.message_id
                             WHERE c.mailbox_id = ?1 AND m.account_id = ?2 AND m.message_id = ?3
                             AND (?4 OR c.uid IS NULL) ORDER BY c.uid DESC LIMIT 1) RETURNING message_id",
                    )?
                    .query_row(params![from.0, account.0, id, local], |row| row.get(0))
                    .optional()?;
                if let Some(message) = removed {
                    remove_orphan(tx, message)?;
                }
            }
            if let Some(made) = copies_made(tx, *copy, name)?
                && current_mailbox(tx, account, &made).is_ok()
            {
                remove_copies(tx, from, &made.uids)?;
            }
            (Vec::new(), Reverse::Nothing)
        }
        Action::Unflag {
            messages,
            message_ids,
            flags,
        } => {
            let mailbox = current_mailbox(tx, account, messages)?;
            for (copy, mut stored) in copies_to_unflag(tx, account, mailbox, messages, message_ids)? {
                if stored.apply(StoreMode::Remove, flags) {
                    tx.prepare_cached(
                        "UPDATE mailbox_messages SET flags = ?2, keywords = ?3 WHERE rowid = ?1",
                    )?
                    .execute(params![
                        copy,
                        flag_bits(&stored),
                        stored.keywords.join(" ")
                    ])?;
                }
            }
            (Vec::new(), Reverse::Nothing)
        }
        Action::MoveBack {
            from,
            message_ids,
            to,
            keyword,
            restored,
        } => {
            let from = mailbox_id(tx, account, from)?;
            let to = mailbox_id(tx, account, to)?;
            let moved = move_found(tx, account, (from, to), message_ids)?;
            if let Some(keyword) = keyword {
                for (_, message) in &moved {
                    swap_keywords(tx, to, *message, keyword, restored.as_deref())?;
                }
            }
            (moved, Reverse::Nothing)
        }
        Action::Delete { messages } => {
            let mailbox = current_mailbox(tx, account, messages)?;
            remove_copies(tx, mailbox, &messages.uids)?;
            (Vec::new(), Reverse::Impossible)
        }
        Action::CreateMailbox { name } => {
            tx.execute(
                "INSERT OR IGNORE INTO mailboxes (account_id, name, delimiter) VALUES (?1, ?2,
                 (SELECT delimiter FROM mailboxes WHERE account_id = ?1 AND delimiter IS NOT NULL LIMIT 1))",
                params![account.0, name],
            )?;
            (Vec::new(), Reverse::Impossible)
        }
        Action::RenameMailbox { from, to } => {
            rename_locally(tx, account, from, to)?;
            follow_rename(tx, account, from, to)?;
            (Vec::new(), Reverse::Impossible)
        }
        Action::DeleteMailbox { name } => {
            let id = mailbox_id(tx, account, name)?;
            empty_mailbox(tx, id)?;
            tx.execute("DELETE FROM mailboxes WHERE id = ?1", [id.0])?;
            (Vec::new(), Reverse::Impossible)
        }
        Action::Trash { messages } | Action::Archive { messages } => {
            let role = match action {
                Action::Trash { .. } => MailboxRole::Trash,
                _ => MailboxRole::Archive,
            };
            let moved;
            (filed_under, moved) = file_locally(tx, account, messages, role)?;
            let reverse = match &filed_under {
                Some(to) => move_back(tx, &moved, to, &messages.mailbox)?,
                None => Reverse::Impossible,
            };
            (moved, reverse)
        }
        Action::Junk { messages, junk } => {
            let from = current_mailbox(tx, account, messages)?;
            let marked = messages_at(tx, from, &messages.uids)?;
            let swapped = mark(tx, from, &messages.uids, *junk)?;
            let target = junk_target(tx, account, from, *junk)?;
            if let Some((to, _)) = &target {
                move_copies(tx, from, *to, &messages.uids)?;
            }
            filed_under = target.map(|(_, name)| name);
            let reverse = unmarking(
                tx,
                (messages, *junk),
                &marked,
                swapped.as_deref(),
                filed_under.as_deref(),
            )?;
            (marked, reverse)
        }
        Action::AppendDraft {
            draft,
            message,
            replaces,
        } if local => {
            save_draft_local(tx, account, *draft, message, replaces)?;
            (Vec::new(), Reverse::Nothing)
        }
        Action::AppendDraft { draft, replaces, .. } => {
            tx.execute(
                "DELETE FROM outbox WHERE account_id = ?1 AND action = 'draft' AND draft = ?2",
                params![account.0, draft],
            )?;
            tx.execute(
                "DELETE FROM draft_cancelled WHERE account_id = ?1 AND draft = ?2",
                params![account.0, draft],
            )?;
            add_draft_versions(tx, account, *draft, replaces)?;
            (Vec::new(), Reverse::Nothing)
        }
    };
    let queued = if local {
        number_local_copies(tx, account)?;
        NOT_QUEUED
    } else {
        insert(tx, account, action, filed_under.as_deref(), &changed)?
    };
    if let Reverse::Queue(Action::Uncopy { copy, .. }) = &mut reverse {
        *copy = queued;
    }
    Ok(Undo {
        account,
        queued,
        reverse,
    })
}

/// The [`Undo::queued`] of a local action: no outbox row has rowid 0, so undo applies the reverse.
const NOT_QUEUED: u64 = 0;

/// A message an action changed, as the `moved` column lists them: with its UID where the action
/// took it by UID.
type Changed = (Option<Uid>, u64);

/// The messages in `changed`, each once though the mailbox held several copies of it.
fn distinct(changed: &[Changed]) -> BTreeSet<u64> {
    changed.iter().map(|&(_, message)| message).collect()
}

/// The move that takes `moved` back from `from` to `to` on the server, finding them by
/// Message-ID: impossible when one of them has none.
fn move_back(tx: &Transaction, moved: &[Changed], from: &str, to: &str) -> Result<Reverse> {
    Ok(match header_ids(tx, moved)? {
        None => Reverse::Impossible,
        Some(ids) if ids.is_empty() => Reverse::Nothing,
        Some(message_ids) => Reverse::Queue(Action::MoveBack {
            from: from.to_owned(),
            message_ids,
            to: to.to_owned(),
            keyword: None,
            restored: None,
        }),
    })
}

/// What takes back marking `messages`, found as `marked`, junk or not junk: `swapped` are those
/// whose keyword [`mark`] exchanged, `None` where the server keeps no keywords, and `filed_under` is
/// where they moved.
fn unmarking(
    tx: &Transaction,
    (messages, junk): (&Messages, bool),
    marked: &[Changed],
    swapped: Option<&[Changed]>,
    filed_under: Option<&str>,
) -> Result<Reverse> {
    let (on, off) = (keyword_of(junk), keyword_of(!junk));
    let rest: Vec<Changed> = marked
        .iter()
        .filter(|changed| !swapped.unwrap_or_default().contains(changed))
        .copied()
        .collect();
    let mut actions = Vec::new();
    if let Some(from) = filed_under {
        for (moved, restored) in [(rest.as_slice(), None), (swapped.unwrap_or_default(), Some(off))] {
            let Some(message_ids) = header_ids(tx, moved)? else {
                return Ok(Reverse::Impossible);
            };
            if !message_ids.is_empty() {
                actions.push(Action::MoveBack {
                    from: from.to_owned(),
                    message_ids,
                    to: messages.mailbox.clone(),
                    keyword: Some(on.to_owned()),
                    restored: restored.map(str::to_owned),
                });
            }
        }
    } else if let Some(swapped) = swapped {
        for (changed, mode, keyword) in [(marked, StoreMode::Remove, on), (swapped, StoreMode::Add, off)] {
            if !changed.is_empty() {
                actions.push(Action::Flag {
                    messages: Messages {
                        uids: changed.iter().filter_map(|(uid, _)| *uid).collect(),
                        ..messages.clone()
                    },
                    mode,
                    flags: keywords(keyword),
                });
            }
        }
    }
    Ok(Reverse::Unmark {
        messages: distinct(marked).into_iter().map(MessageId).collect(),
        actions,
    })
}

fn keyword_of(junk: bool) -> &'static str {
    if junk { JUNK } else { NOT_JUNK }
}

pub(crate) fn keywords(keyword: &str) -> Flags {
    Flags {
        keywords: vec![keyword.to_owned()],
        ..Flags::default()
    }
}

/// Puts the keyword for `junk` on the copies at `uids` in `mailbox` and takes the opposite one off
/// them, where the server keeps keywords: `None` where it doesn't, and else the messages that had
/// the opposite one.
fn mark(tx: &Transaction, mailbox: MailboxId, uids: &[Uid], junk: bool) -> Result<Option<Vec<Changed>>> {
    let kept: bool = tx.query_row(
        "SELECT keywords FROM mailboxes WHERE id = ?1",
        [mailbox.0],
        |row| row.get(0),
    )?;
    if !kept {
        return Ok(None);
    }
    let mut swapped = Vec::new();
    for &uid in uids {
        if let Some((message, mut flags)) = copy_at(tx, mailbox, uid)? {
            if flags.apply(StoreMode::Remove, &keywords(keyword_of(!junk))) {
                note_swapped(tx, message)?;
                swapped.push((Some(uid), message));
            }
            flags.apply(StoreMode::Add, &keywords(keyword_of(junk)));
            set_flags(tx, mailbox, uid, &flags, None)?;
        }
    }
    Ok(Some(swapped))
}

/// Takes the keyword `off` the copy of `message` in `mailbox`, and puts `on` back on it.
fn swap_keywords(
    tx: &Transaction,
    mailbox: MailboxId,
    message: u64,
    off: &str,
    on: Option<&str>,
) -> Result<()> {
    let flags = tx
        .prepare_cached(
            "SELECT flags, keywords FROM mailbox_messages WHERE mailbox_id = ?1 AND message_id = ?2",
        )?
        .query_row(params![mailbox.0, message], |row| {
            Ok(flags_from(row.get(0)?, &row.get::<_, String>(1)?))
        })
        .optional()?;
    let Some(mut flags) = flags else {
        return Ok(());
    };
    flags.apply(StoreMode::Remove, &keywords(off));
    if let Some(on) = on {
        flags.apply(StoreMode::Add, &keywords(on));
    }
    tx.prepare_cached("UPDATE mailbox_messages SET keywords = ?3 WHERE mailbox_id = ?1 AND message_id = ?2")?
        .execute(params![mailbox.0, message, flags.keywords.join(" ")])?;
    Ok(())
}

/// Where marking mail in `from` junk, or not junk, moves it: to the account's Junk mailbox, made
/// here when it has none yet, as the replay makes it on the server; or from there to the Inbox.
/// `None` when it stays.
fn junk_target(
    tx: &Transaction,
    account: AccountId,
    from: MailboxId,
    junk: bool,
) -> Result<Option<(MailboxId, String)>> {
    let mailboxes: Vec<(MailboxId, String, Option<MailboxRole>)> = tx
        .prepare_cached(&format!(
            "SELECT b.id, b.name, {PURPOSE} FROM mailboxes b WHERE b.account_id = ?1 ORDER BY b.role IS NULL"
        ))?
        .query_map([account.0], |row| {
            let role: Option<String> = row.get(2)?;
            Ok((
                MailboxId(row.get(0)?),
                row.get(1)?,
                role.as_deref().and_then(parse_role),
            ))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let in_junk = mailboxes
        .iter()
        .any(|(id, name, role)| *id == from && holds_junk(name, *role));
    if in_junk == junk {
        return Ok(None);
    }
    let target = mailboxes.into_iter().find(|(_, name, role)| {
        if junk {
            holds_junk(name, *role)
        } else {
            *role == Some(MailboxRole::Inbox)
        }
    });
    Ok(match target {
        Some((id, name, _)) => Some((id, name)),
        None if junk => Some(create_junk(tx, account)?),
        None => None,
    })
}

fn create_junk(tx: &Transaction, account: AccountId) -> Result<(MailboxId, String)> {
    let name = "Junk";
    let id = tx.query_row(
        "INSERT INTO mailboxes (account_id, name, delimiter, role) VALUES (?1, ?2,
         (SELECT delimiter FROM mailboxes WHERE account_id = ?1 AND delimiter IS NOT NULL LIMIT 1), 'junk')
         ON CONFLICT (account_id, name) DO UPDATE SET name = ?2 RETURNING id",
        params![account.0, name],
        |row| row.get(0),
    )?;
    Ok((MailboxId(id), name.to_owned()))
}

/// Takes back the local change `action` made to the messages in `changed`; `filed_under` is
/// where a trash or archive put them. With `noted`, [`Store::queue`] noted the user's junk mark
/// with it, which the junk filter's own moves have none of.
fn revert(
    tx: &Transaction,
    account: AccountId,
    (action, noted): (&Action, bool),
    filed_under: Option<&str>,
    changed: &[Changed],
) -> Result<()> {
    match action {
        Action::Flag {
            messages,
            mode,
            flags,
        } => {
            let (Some(mode), Ok(mailbox)) = (opposite(*mode), current_mailbox(tx, account, messages)) else {
                return Ok(());
            };
            for uid in changed.iter().filter_map(|(uid, _)| *uid) {
                if let Some((_, mut stored)) = copy_at(tx, mailbox, uid)?
                    && stored.apply(mode, flags)
                {
                    set_flags(tx, mailbox, uid, &stored, None)?;
                }
            }
        }
        Action::Move { messages, to } => {
            put_back(
                tx,
                account,
                (&messages.mailbox, messages.uid_validity.get()),
                to,
                changed,
            )?;
        }
        Action::Copy { to, .. } => {
            let Ok(to) = mailbox_id(tx, account, to) else {
                return Ok(());
            };
            for &(_, message) in changed {
                tx.prepare_cached(
                    "DELETE FROM mailbox_messages WHERE mailbox_id = ?1 AND uid IS NULL AND message_id = ?2",
                )?
                .execute(params![to.0, message])?;
                remove_orphan(tx, message)?;
            }
        }
        Action::Trash { messages } | Action::Archive { messages } => {
            if let Some(to) = filed_under {
                put_back(
                    tx,
                    account,
                    (&messages.mailbox, messages.uid_validity.get()),
                    to,
                    changed,
                )?;
            }
        }
        Action::Junk { messages, junk } => {
            if let Some(to) = filed_under {
                put_back(
                    tx,
                    account,
                    (&messages.mailbox, messages.uid_validity.get()),
                    to,
                    changed,
                )?;
            }
            let mailbox = current_mailbox(tx, account, messages).ok();
            for message in distinct(changed) {
                let swapped = noted && take_back_mark(tx, message)?;
                if let Some(mailbox) = mailbox {
                    let restored = swapped.then(|| keyword_of(!*junk));
                    swap_keywords(tx, mailbox, message, keyword_of(*junk), restored)?;
                }
            }
        }
        Action::RenameMailbox { from, to } => {
            if mailbox_id(tx, account, from).is_err() {
                match rename_locally(tx, account, to, from) {
                    Err(Error::MailboxExists(_)) => {}
                    renamed => renamed?,
                }
            }
            follow_rename(tx, account, to, from)?;
        }
        Action::MoveBack { .. }
        | Action::Uncopy { .. }
        | Action::Unflag { .. }
        | Action::Delete { .. }
        | Action::AppendDraft { .. }
        | Action::CreateMailbox { .. }
        | Action::DeleteMailbox { .. } => {}
    }
    Ok(())
}

/// Renames the folder `from`, and those in it.
fn rename_locally(tx: &Transaction, account: AccountId, from: &str, to: &str) -> Result<()> {
    let renamed = tx
        .execute(
            "UPDATE mailboxes SET name = ?3 || substr(name, length(?2) + 1)
             WHERE account_id = ?1 AND delimiter IS NOT NULL
               AND substr(name, 1, length(?2) + length(delimiter)) = ?2 || delimiter",
            params![account.0, from, to],
        )
        .and_then(|_| {
            tx.execute(
                "UPDATE mailboxes SET name = ?3, role = NULL WHERE account_id = ?1 AND name = ?2",
                params![account.0, from, to],
            )
        });
    if let Err(rusqlite::Error::SqliteFailure(failure, _)) = &renamed
        && failure.code == rusqlite::ErrorCode::ConstraintViolation
    {
        return Err(Error::MailboxExists(to.to_owned()));
    }
    renamed?;
    Ok(())
}

/// Whether [`revert`] can take back the local change `action` made.
fn reverts_locally(action: &Action, filed_under: Option<&str>) -> bool {
    match action {
        Action::Flag { mode, .. } => opposite(*mode).is_some(),
        Action::Move { .. } | Action::Copy { .. } | Action::Junk { .. } => true,
        Action::Trash { .. } | Action::Archive { .. } => filed_under.is_some(),
        Action::MoveBack { .. }
        | Action::Uncopy { .. }
        | Action::Unflag { .. }
        | Action::Delete { .. }
        | Action::AppendDraft { .. }
        | Action::CreateMailbox { .. }
        | Action::RenameMailbox { .. }
        | Action::DeleteMailbox { .. } => false,
    }
}

/// The STORE mode that takes back one made with `mode`; `None` for a replace.
fn opposite(mode: StoreMode) -> Option<StoreMode> {
    match mode {
        StoreMode::Add => Some(StoreMode::Remove),
        StoreMode::Remove => Some(StoreMode::Add),
        StoreMode::Replace => None,
    }
}

/// The stored message at `uid` in `mailbox`, and its flags there.
fn copy_at(tx: &Transaction, mailbox: MailboxId, uid: Uid) -> Result<Option<(u64, Flags)>> {
    Ok(tx
        .prepare_cached(
            "SELECT message_id, flags, keywords FROM mailbox_messages WHERE mailbox_id = ?1 AND uid = ?2",
        )?
        .query_row(params![mailbox.0, uid.get()], |row| {
            Ok((row.get(0)?, flags_from(row.get(1)?, &row.get::<_, String>(2)?)))
        })
        .optional()?)
}

/// The copies in `mailbox` at the UIDs of `messages`, and those of the messages with `message_ids`, each
/// by its rowid with its flags.
fn copies_to_unflag(
    tx: &Transaction,
    account: AccountId,
    mailbox: MailboxId,
    messages: &Messages,
    message_ids: &[String],
) -> Result<Vec<(i64, Flags)>> {
    let mut find = tx.prepare_cached(
        "SELECT c.rowid, c.flags, c.keywords FROM mailbox_messages c JOIN messages m ON m.id = c.message_id
         WHERE c.mailbox_id = ?1 AND (c.uid = ?2 OR (m.account_id = ?3 AND m.message_id = ?4))",
    )?;
    let by_uid = messages.uids.iter().map(|uid| (Some(uid.get()), None));
    let by_id = message_ids.iter().map(|id| (None, Some(id)));
    let mut found = Vec::new();
    for (uid, id) in by_uid.chain(by_id) {
        let copies = find.query_map(params![mailbox.0, uid, account.0, id], |row| {
            Ok((row.get(0)?, flags_from(row.get(1)?, &row.get::<_, String>(2)?)))
        })?;
        for copy in copies {
            found.push(copy?);
        }
    }
    Ok(found)
}

/// The stored message at each of `uids` in `mailbox`.
pub(crate) fn messages_at(tx: &Transaction, mailbox: MailboxId, uids: &[Uid]) -> Result<Vec<Changed>> {
    let mut at =
        tx.prepare_cached("SELECT message_id FROM mailbox_messages WHERE mailbox_id = ?1 AND uid = ?2")?;
    let mut found = Vec::new();
    for &uid in uids {
        let message: Option<u64> = at
            .query_row(params![mailbox.0, uid.get()], |row| row.get(0))
            .optional()?;
        found.extend(message.map(|message| (Some(uid), message)));
    }
    Ok(found)
}

/// The Message-IDs of the stored messages in `messages`; `None` when one has none.
pub(crate) fn header_ids(tx: &Transaction, messages: &[Changed]) -> Result<Option<Vec<String>>> {
    let mut id_of = tx.prepare_cached("SELECT message_id FROM messages WHERE id = ?1")?;
    let mut ids = Vec::new();
    for (_, message) in messages {
        let id: Option<String> = id_of.query_row([message], |row| row.get(0)).optional()?.flatten();
        let Some(id) = id else { return Ok(None) };
        ids.push(id);
    }
    Ok(Some(ids))
}

/// Moves a copy in `from` of the message with each of `message_ids` to `to`, without a UID until
/// `to` syncs, and returns those messages. Of several copies the last to come goes first: one a move
/// put there ahead of the server, then the highest UID. A message `to` holds already just leaves `from`.
fn move_found(
    tx: &Transaction,
    account: AccountId,
    (from, to): (MailboxId, MailboxId),
    message_ids: &[String],
) -> Result<Vec<Changed>> {
    let mut find = tx.prepare_cached(
        "SELECT c.rowid, c.message_id, EXISTS (SELECT 1 FROM mailbox_messages t
             WHERE t.mailbox_id = ?2 AND t.message_id = c.message_id)
         FROM mailbox_messages c JOIN messages m ON m.id = c.message_id
         WHERE c.mailbox_id = ?1 AND m.account_id = ?3 AND m.message_id = ?4
         ORDER BY c.uid IS NULL DESC, c.uid DESC LIMIT 1",
    )?;
    let mut move_copy = tx.prepare_cached(
        "UPDATE mailbox_messages SET mailbox_id = ?2, uid = NULL, modseq = NULL WHERE rowid = ?1",
    )?;
    let mut leave = tx.prepare_cached("DELETE FROM mailbox_messages WHERE rowid = ?1")?;
    let mut moved = Vec::new();
    for id in message_ids {
        let found: Option<(i64, u64, bool)> = find
            .query_row(params![from.0, to.0, account.0, id], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .optional()?;
        let Some((copy, message, there)) = found else {
            continue;
        };
        if there {
            leave.execute([copy])?;
        } else {
            move_copy.execute(params![copy, to.0])?;
        }
        moved.push((None, message));
    }
    Ok(moved)
}

fn pairs(changed: Option<&str>) -> Vec<Changed> {
    changed
        .unwrap_or_default()
        .split_whitespace()
        .filter_map(|pair| {
            let (uid, message) = pair.split_once(':')?;
            Some((uid.parse().ok().and_then(Uid::new), message.parse().ok()?))
        })
        .collect()
}

/// The copy of a message that a move put in a mailbox ahead of the server. The `+` keeps SQLite from going through
/// all that were moved with it.
const PUT_BACK: &str = "UPDATE OR IGNORE mailbox_messages SET mailbox_id = ?1, uid = ?2
     WHERE +mailbox_id = ?3 AND uid IS NULL AND message_id = ?4";

/// The same of what [`PUT_BACK`] couldn't move.
const LEAVE: &str = "DELETE FROM mailbox_messages WHERE +mailbox_id = ?1 AND uid IS NULL AND message_id = ?2";

/// Puts the messages of a move, as [`messages_at`] found them, back from `to` into `from`, a
/// mailbox name and the UIDVALIDITY the move was made under. A copy the move dropped, as `to` had
/// the message already, is made again, so the next sync doesn't take it for new mail.
fn put_back(
    tx: &Transaction,
    account: AccountId,
    from: (&str, u32),
    to: &str,
    moved: &[Changed],
) -> Result<()> {
    let id_of = |name: &str| {
        tx.query_row(
            "SELECT id, uid_validity FROM mailboxes WHERE account_id = ?1 AND name = ?2",
            params![account.0, name],
            |row| Ok((row.get::<_, u64>(0)?, row.get::<_, Option<u32>>(1)?)),
        )
        .optional()
    };
    let Some((to, _)) = id_of(to)? else {
        return Ok(());
    };
    let from = id_of(from.0)?.filter(|(_, validity)| *validity == Some(from.1));
    let mut back = tx.prepare_cached(PUT_BACK)?;
    let mut again = tx.prepare_cached(
        "INSERT OR IGNORE INTO mailbox_messages (message_id, mailbox_id, uid, flags, keywords)
         SELECT message_id, ?1, ?2, flags, keywords FROM mailbox_messages
         WHERE message_id = ?4 AND mailbox_id IN (?1, ?3) LIMIT 1",
    )?;
    let mut left = tx.prepare_cached(LEAVE)?;
    for &(uid, message) in moved {
        if let (Some((from, _)), Some(uid)) = (from, uid)
            && back.execute(params![from, uid.get(), to, message])? == 0
        {
            again.execute(params![from, uid.get(), to, message])?;
        }
        if left.execute(params![to, message])? > 0 {
            remove_orphan(tx, message)?;
        }
    }
    Ok(())
}

/// An action in the outbox's columns, as [`queued`] reads them back.
pub(crate) struct ActionColumns<'a> {
    pub kind: &'static str,
    pub mailbox: Option<&'a str>,
    pub uid_validity: Option<u32>,
    pub uids: Option<String>,
    pub mode: Option<&'static str>,
    pub flags: Option<u8>,
    pub keywords: Option<String>,
    pub target: Option<&'a str>,
    pub draft: Option<u64>,
    pub message: Option<&'a [u8]>,
    pub message_ids: Option<String>,
    pub undoes: Option<u64>,
}

pub(crate) fn columns<'a>(action: &'a Action, filed_under: Option<&'a str>) -> ActionColumns<'a> {
    let (kind, messages, mode, flags, target, draft, message) = match action {
        Action::CreateMailbox { name } => ("create", None, None, None, Some(name.as_str()), None, None),
        Action::RenameMailbox { to, .. } => ("rename", None, None, None, Some(to.as_str()), None, None),
        Action::DeleteMailbox { name } => ("remove", None, None, None, Some(name.as_str()), None, None),
        Action::Flag {
            messages,
            mode,
            flags,
        } => ("flag", Some(messages), Some(*mode), Some(flags), None, None, None),
        Action::Move { messages, to } => ("move", Some(messages), None, None, Some(to.as_str()), None, None),
        Action::Copy { messages, to } => ("copy", Some(messages), None, None, Some(to.as_str()), None, None),
        Action::Uncopy { .. } => ("uncopy", None, None, None, None, None, None),
        Action::Unflag { messages, flags, .. } => {
            ("unflag", Some(messages), None, Some(flags), None, None, None)
        }
        Action::MoveBack { to, .. } => ("moveback", None, None, None, Some(to.as_str()), None, None),
        Action::Junk { messages, junk } => (
            if *junk { "junk" } else { "notjunk" },
            Some(messages),
            None,
            None,
            filed_under,
            None,
            None,
        ),
        Action::Delete { messages } => ("delete", Some(messages), None, None, None, None, None),
        Action::Trash { messages } => ("trash", Some(messages), None, None, filed_under, None, None),
        Action::Archive { messages } => ("archive", Some(messages), None, None, filed_under, None, None),
        Action::AppendDraft { draft, message, .. } => (
            "draft",
            None,
            None,
            None,
            None,
            Some(*draft),
            Some(message.as_slice()),
        ),
    };
    let (mailbox, message_ids) = match action {
        Action::MoveBack {
            from, message_ids, ..
        }
        | Action::Uncopy {
            from, message_ids, ..
        } => (Some(from.as_str()), Some(message_ids.join(" "))),
        Action::Unflag {
            messages,
            message_ids,
            ..
        } => (Some(messages.mailbox.as_str()), Some(message_ids.join(" "))),
        Action::RenameMailbox { from, .. } => (Some(from.as_str()), None),
        _ => (messages.map(|m| m.mailbox.as_str()), None),
    };
    ActionColumns {
        kind,
        mailbox,
        uid_validity: messages.map(|m| m.uid_validity.get()),
        uids: messages.map(|m| listed(&m.uids)),
        mode: mode.and_then(|mode| MODES.iter().find(|(m, _)| *m == mode).map(|(_, name)| *name)),
        flags: flags.map(flag_bits),
        keywords: match action {
            Action::MoveBack {
                keyword, restored, ..
            } => keyword.as_ref().map(|keyword| match restored {
                Some(restored) => format!("{keyword} {restored}"),
                None => keyword.clone(),
            }),
            _ => flags.map(|f| f.keywords.join(" ")),
        },
        target,
        draft,
        message,
        message_ids,
        undoes: match action {
            Action::Uncopy { copy, .. } => Some(*copy),
            _ => None,
        },
    }
}

/// `uids` as a column holds them, which [`uids_in`] reads back.
fn listed(uids: &[Uid]) -> String {
    let uids: Vec<String> = uids.iter().map(|uid| uid.get().to_string()).collect();
    uids.join(" ")
}

fn uids_in(listed: &str) -> rusqlite::Result<Vec<Uid>> {
    listed
        .split_whitespace()
        .map(|n| non_zero(n.parse().ok().and_then(Uid::new)))
        .collect()
}

/// What [`Store::copied`] recorded of the queued action `copy`, which copied to `to`.
fn copies_made(conn: &Connection, copy: u64, to: &str) -> Result<Option<Messages>> {
    Ok(conn
        .prepare_cached("SELECT uid_validity, uids FROM copies_made WHERE action = ?1")?
        .query_row([copy], |row| {
            Ok(Messages {
                mailbox: to.to_owned(),
                uid_validity: non_zero(UidValidity::new(row.get(0)?))?,
                uids: uids_in(&row.get::<_, String>(1)?)?,
            })
        })
        .optional()?)
}

fn insert(
    tx: &Transaction,
    account: AccountId,
    action: &Action,
    filed_under: Option<&str>,
    changed: &[Changed],
) -> Result<u64> {
    let columns = columns(action, filed_under);
    let changed: Vec<String> = changed
        .iter()
        .map(|(uid, message)| match uid {
            Some(uid) => format!("{}:{message}", uid.get()),
            None => format!(":{message}"),
        })
        .collect();
    Ok(tx.query_row(
        "INSERT INTO outbox (account_id, action, mailbox, uid_validity, uids, mode, flags, keywords,
         target, draft, message, moved, message_ids, undoes)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14) RETURNING id",
        params![
            account.0,
            columns.kind,
            columns.mailbox,
            columns.uid_validity,
            columns.uids,
            columns.mode,
            columns.flags,
            columns.keywords,
            columns.target,
            columns.draft,
            columns.message,
            (!changed.is_empty()).then(|| changed.join(" ")),
            columns.message_ids,
            columns.undoes,
        ],
        |row| row.get(0),
    )?)
}

/// The action in a row of [`ACTION_COLUMNS`], whose first is the row's id.
pub(crate) fn queued(row: &Row) -> rusqlite::Result<Action> {
    let kind: String = row.get(1)?;
    let message_ids = || -> rusqlite::Result<Vec<String>> {
        let ids: String = row.get(11)?;
        Ok(ids.split_whitespace().map(str::to_owned).collect())
    };
    match kind.as_str() {
        "uncopy" => {
            return Ok(Action::Uncopy {
                from: row.get(2)?,
                message_ids: message_ids()?,
                copy: row.get(12)?,
                made: None,
            });
        }
        "draft" => {
            return Ok(Action::AppendDraft {
                draft: row.get(9)?,
                message: row.get(10)?,
                replaces: Vec::new(),
            });
        }
        "moveback" => {
            let keywords: Option<String> = row.get(7)?;
            let mut keywords = keywords.iter().flat_map(|k| k.split(' ')).map(str::to_owned);
            return Ok(Action::MoveBack {
                from: row.get(2)?,
                message_ids: message_ids()?,
                to: row.get(8)?,
                keyword: keywords.next(),
                restored: keywords.next(),
            });
        }
        _ => {}
    }
    match kind.as_str() {
        "create" => return Ok(Action::CreateMailbox { name: row.get(8)? }),
        "remove" => return Ok(Action::DeleteMailbox { name: row.get(8)? }),
        "rename" => {
            return Ok(Action::RenameMailbox {
                from: row.get(2)?,
                to: row.get(8)?,
            });
        }
        _ => {}
    }
    let messages = Messages {
        mailbox: row.get(2)?,
        uid_validity: non_zero(UidValidity::new(row.get(3)?))?,
        uids: uids_in(&row.get::<_, String>(4)?)?,
    };
    match kind.as_str() {
        "flag" => {
            let mode: String = row.get(5)?;
            Ok(Action::Flag {
                messages,
                mode: MODES
                    .iter()
                    .find(|(_, name)| *name == mode)
                    .map(|(m, _)| *m)
                    .ok_or_else(|| unknown(5, &mode))?,
                flags: flags_from(row.get(6)?, &row.get::<_, String>(7)?),
            })
        }
        "move" => Ok(Action::Move {
            messages,
            to: row.get(8)?,
        }),
        "copy" => Ok(Action::Copy {
            messages,
            to: row.get(8)?,
        }),
        "unflag" => Ok(Action::Unflag {
            messages,
            message_ids: message_ids()?,
            flags: flags_from(row.get(6)?, &row.get::<_, String>(7)?),
        }),
        "delete" => Ok(Action::Delete { messages }),
        "trash" => Ok(Action::Trash { messages }),
        "archive" => Ok(Action::Archive { messages }),
        "junk" | "notjunk" => Ok(Action::Junk {
            messages,
            junk: kind == "junk",
        }),
        _ => Err(unknown(1, &kind)),
    }
}

fn unknown(column: usize, value: &str) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(column, Type::Text, format!("unknown {value:?}").into())
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;
    use crate::{KeySource, Store, TestKey, query_plan};

    #[test]
    fn a_message_is_put_back_without_going_through_those_moved_with_it() {
        let dir = TempDir::new().unwrap();
        let store = Store::open_new(&dir.path().join("mail.db"), &TestKey.key().unwrap()).unwrap();
        for (sql, parameters) in [(PUT_BACK, 4), (LEAVE, 2)] {
            let plan = query_plan(&store, sql, vec![1u64; parameters]);
            assert!(
                plan[0].ends_with("INDEX mailbox_messages_by_message (message_id=?)"),
                "{plan:?}"
            );
        }
    }
}
