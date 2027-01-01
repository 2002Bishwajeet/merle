use std::collections::HashSet;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use engine::document::{Block, Mark, Style};
use engine::{
    AccountId, Answer, AttachedFile, Document, InlineImage, LocalDraft, MessageId, SavedDraft, Uid,
    UidValidity,
};
use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::messages::{FIELD, RECORD, decode_addresses, encode_addresses, unix_seconds};
use crate::outbox::add_draft_versions;
use crate::{Result, Store};

const ANSWERS: [(Answer, &str); 3] = [
    (Answer::Reply, "reply"),
    (Answer::ReplyAll, "reply-all"),
    (Answer::Forward, "forward"),
];

/// The undo-send window unless the user chose another.
pub const UNDO_SEND_SECONDS: u32 = 10;
pub const UNDO_SEND_MIN: u32 = 5;
pub const UNDO_SEND_MAX: u32 = 30;

const DRAFT_COLUMNS: &str = "id, account_id, answers_message, answer, sender, recipients, cc, bcc, \
    subject, body, quoted, in_reply_to, refs, attachments, sending, encrypt, sign, plain, quoted_html, written_html, \
    formatting";

/// The drafts of account `?1` whose latest version has no copy in the server's Drafts, unless a
/// copy of an older one is listed there. Those to be encrypted are never saved there, so they are
/// all here unless a save from before is still queued or listed.
///
/// A plain draft is here while a save of it is queued or was refused, or one is still to be queued,
/// or its saved copy was deleted since; one this computer moved out of Drafts isn't deleted. With
/// none of those, the server saved it without saying its UID, or renumbered Drafts since, so it is
/// there, and a plain draft stays out while a newer version waits.
const KEPT_HERE: &str = "account_id = ?1 AND sending = 0
    AND id NOT IN (SELECT draft FROM agent_sends WHERE state = 'pending')
    AND id NOT IN (SELECT draft FROM trashed_drafts)
    AND (encrypt = 0 OR NOT EXISTS (SELECT 1 FROM outbox o WHERE o.account_id = drafts.account_id
        AND o.action = 'draft' AND o.draft = drafts.id AND o.failed IS NULL))
    AND NOT EXISTS (SELECT 1 FROM draft_versions v
        JOIN mailboxes b ON b.account_id = v.account_id AND b.uid_validity = v.uid_validity
        LEFT JOIN mailbox_messages c ON c.mailbox_id = b.id AND c.uid = v.uid
        WHERE v.account_id = drafts.account_id AND v.draft = drafts.id AND b.role = 'drafts'
        AND (c.uid IS NOT NULL OR (v.uid >= b.uid_next AND NOT (drafts.encrypt = 0 AND v.alone = 1
            AND (drafts.owed > 0 OR EXISTS (SELECT 1 FROM outbox o WHERE o.account_id = drafts.account_id
                AND o.action = 'draft' AND o.draft = drafts.id))))))
    AND (encrypt = 1 OR (id NOT IN (SELECT draft FROM draft_blind_saves)
        AND NOT EXISTS (SELECT 1 FROM draft_versions v
            JOIN mailboxes b ON b.account_id = v.account_id AND b.role = 'drafts'
            WHERE v.account_id = drafts.account_id AND v.draft = drafts.id
            AND v.uid_validity != b.uid_validity)))
    AND (encrypt = 1
        OR owed > 0
        OR EXISTS (SELECT 1 FROM outbox o WHERE o.account_id = drafts.account_id
            AND o.action = 'draft' AND o.draft = drafts.id)
        OR EXISTS (SELECT 1 FROM draft_versions v
            JOIN mailboxes b ON b.account_id = v.account_id AND b.uid_validity = v.uid_validity
            WHERE v.account_id = drafts.account_id AND v.draft = drafts.id AND b.role = 'drafts'
            AND v.moved_out = 0))";

/// Leaves out the drafts in Trash with their copy ([`Store::trash_drafts`]).
pub(crate) const NOT_TRASHED: &str = "id NOT IN (SELECT draft FROM trashed_drafts WHERE restored = 0)";

/// `drafts.owed` of a draft back from Trash whose latest version no save was queued for, until it is
/// kept again. A draft kept since its last save has 1.
pub(crate) const OWED_SINCE_TRASH: u8 = 2;

/// `drafts.sending` of a draft handed over to be sent.
const HELD: u8 = 1;
/// The sender took it: it is on its way, or was when the sender stopped.
const TAKEN: u8 = 2;
/// The sender let it go again ([`Store::leave_waiting`]): it goes once the server is reachable.
const WAITING: u8 = 3;

/// When a draft handed over to be sent goes ([`Store::scheduled_drafts`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Departure {
    /// At a time the user chose.
    At(SystemTime),
    /// It is due, and goes as soon as the server can be reached.
    WhenOnline,
    /// The sender has it: it can no longer be taken back.
    OnItsWay,
}

impl Store {
    /// Saves `draft` in place of the version saved before. Saved this way, by the user, an
    /// agent's draft is no longer the agent's to change.
    /// The draft is owed to the server until a save of this version is queued.
    pub fn put_draft(&mut self, draft: &LocalDraft) -> Result<()> {
        let tx = self.write()?;
        put_draft(&tx, draft)?;
        tx.commit()?;
        Ok(())
    }

    /// Puts `draft`, which was handed over to be sent, back among those being written, as not sent or, with
    /// `maybe_sent`, as one the mail server didn't confirm. An agent's send of it is over in the same transaction:
    /// until then only what was approved may leave ([`Store::may_leave`]).
    pub fn back_in_drafts(&mut self, draft: &mut LocalDraft, maybe_sent: bool) -> Result<()> {
        draft.sending = false;
        let tx = self.write()?;
        put_draft(&tx, draft)?;
        if maybe_sent {
            crate::sends::left(&tx, draft.id, "unconfirmed")?;
        } else {
            crate::agent_log::give_back(&tx, draft.id)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// A save of `draft`, with its images, to the server is queued: it is no longer owed, unless it was kept
    /// again since it was built. The images are compared by Content-ID, without reading them.
    pub fn draft_queued_for_server(&mut self, draft: &LocalDraft) -> Result<()> {
        let without_images = LocalDraft {
            inline: Vec::new(),
            ..draft.clone()
        };
        let images: HashSet<&str> = draft.inline.iter().map(|image| &*image.content_id).collect();
        let kept = image_ids(&self.conn, draft.id)?;
        if images == kept.iter().map(String::as_str).collect()
            && self.draft_without_images(draft.id)? == Some(without_images)
        {
            self.conn
                .execute("UPDATE drafts SET owed = 0 WHERE id = ?1", [draft.id])?;
        }
        Ok(())
    }

    /// The drafts being written whose latest version no save to the server was queued for, and
    /// that may go there: not those to be encrypted, or whose copy there is on its way to Trash or
    /// back.
    pub fn drafts_owed(&self) -> Result<Vec<u64>> {
        self.owed_from(1)
    }

    /// Those of [`Store::drafts_owed`] that came back from Trash and weren't kept again since, so
    /// that no editor is about to save them.
    pub fn drafts_owed_since_trash(&self) -> Result<Vec<u64>> {
        self.owed_from(OWED_SINCE_TRASH)
    }

    fn owed_from(&self, least: u8) -> Result<Vec<u64>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT id FROM drafts WHERE owed >= ?1 AND sending = 0 AND encrypt = 0
             AND id NOT IN (SELECT draft FROM trashed_drafts) ORDER BY id",
        )?;
        let drafts = stmt.query_map([least], |row| row.get(0))?;
        Ok(drafts.collect::<rusqlite::Result<_>>()?)
    }

    /// Keeps `draft`, written from `copy` in the Drafts mailbox, as a draft whose next save to the
    /// server replaces `copy`. The copy holds it, so it isn't owed to the server.
    pub fn adopt_draft(&mut self, draft: &LocalDraft, copy: SavedDraft) -> Result<()> {
        let tx = self.write()?;
        write_draft(&tx, draft)?;
        add_draft_versions(&tx, draft.account, draft.id, &[copy])?;
        tx.commit()?;
        Ok(())
    }

    /// The draft saved on the server as message `uid` of the mailbox with `uid_validity`, whether
    /// it is being written or was handed over to be sent. Its images are left out.
    pub fn draft_saved_as(
        &self,
        account: AccountId,
        uid_validity: UidValidity,
        uid: Uid,
    ) -> Result<Option<LocalDraft>> {
        let sql = format!(
            "SELECT {DRAFT_COLUMNS} FROM drafts WHERE account_id = ?1 AND {NOT_TRASHED} AND id IN
             (SELECT draft FROM draft_versions WHERE account_id = ?1 AND uid_validity = ?2 AND uid = ?3)"
        );
        let found = self
            .conn
            .query_row(&sql, params![account.0, uid_validity.get(), uid.get()], draft)
            .optional()?;
        Ok(found)
    }

    /// `draft` with its images, which its row doesn't hold.
    fn with_images(&self, draft: LocalDraft) -> Result<LocalDraft> {
        Ok(LocalDraft {
            inline: self.draft_images(draft.id)?,
            ..draft
        })
    }

    /// Whether draft `id` has images, told without reading them.
    pub fn has_draft_images(&self, id: u64) -> Result<bool> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT 1 FROM draft_images WHERE draft_id = ?1")?;
        Ok(stmt.exists([id])?)
    }

    /// The images of draft `id`. They can come to many megabytes: read them off the UI thread.
    pub fn draft_images(&self, id: u64) -> Result<Vec<InlineImage>> {
        Ok(self
            .conn
            .prepare_cached(
                "SELECT content_id, name, content_type, data FROM draft_images WHERE draft_id = ?1
                 ORDER BY content_id",
            )?
            .query_map([id], |row| {
                Ok(InlineImage {
                    content_id: row.get(0)?,
                    name: row.get(1)?,
                    content_type: row.get(2)?,
                    data: row.get::<_, Vec<u8>>(3)?.into(),
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn draft(&self, id: u64) -> Result<Option<LocalDraft>> {
        let found = self.draft_without_images(id)?;
        found.map(|found| self.with_images(found)).transpose()
    }

    pub fn draft_without_images(&self, id: u64) -> Result<Option<LocalDraft>> {
        let sql = format!("SELECT {DRAFT_COLUMNS} FROM drafts WHERE id = ?1 AND {NOT_TRASHED}");
        Ok(self.conn.query_row(&sql, [id], draft).optional()?)
    }

    /// Whether draft `id` is being sent and whether it goes out encrypted, read without its
    /// text and images; `None` when it isn't kept.
    pub fn draft_state(&self, id: u64) -> Result<Option<(bool, bool)>> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT sending, encrypt FROM drafts WHERE id = ?1 AND {NOT_TRASHED}"),
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?)
    }

    /// The draft of `account` that answers `answers` that way, or the newest new message when
    /// `answers` is `None`, unless it is being sent. Its images are left out.
    pub fn draft_for(
        &self,
        account: AccountId,
        answers: Option<(MessageId, Answer)>,
    ) -> Result<Option<LocalDraft>> {
        let (message, answer) = match answers {
            Some((message, answer)) => (Some(message.0), Some(answer_name(answer))),
            None => (None, None),
        };
        let sql = format!(
            "SELECT {DRAFT_COLUMNS} FROM drafts WHERE account_id = ?1 AND sending = 0
             AND answers_message IS ?2 AND answer IS ?3 AND {NOT_TRASHED}
             AND id NOT IN (SELECT draft FROM agent_drafts)
             AND id NOT IN (SELECT draft FROM agent_sends WHERE state = 'pending')
             ORDER BY saved_at DESC, id DESC LIMIT 1"
        );
        let found = self
            .conn
            .query_row(&sql, params![account.0, message, answer], draft)
            .optional()?;
        Ok(found)
    }

    /// The drafts of `account` handed over to be sent, oldest first.
    pub fn drafts_to_send(&self, account: AccountId) -> Result<Vec<LocalDraft>> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT {DRAFT_COLUMNS} FROM drafts WHERE account_id = ?1 AND sending != 0 ORDER BY saved_at, id"
        ))?;
        let drafts = stmt.query_map([account.0], draft)?;
        let drafts: Vec<LocalDraft> = drafts.collect::<rusqlite::Result<_>>()?;
        self.all_with_images(drafts)
    }

    /// How many [`Store::drafts_to_send`] lists.
    pub fn count_drafts_to_send(&self, account: AccountId) -> Result<usize> {
        let sql = "SELECT COUNT(*) FROM drafts WHERE account_id = ?1 AND sending != 0";
        let mut stmt = self.conn.prepare_cached(sql)?;
        Ok(stmt.query_row([account.0], |row| row.get(0))?)
    }

    /// The drafts of `account` being written that only this computer has, newest first, each with
    /// when it was saved. Their images are left out.
    pub fn drafts_kept_here(&self, account: AccountId) -> Result<Vec<(LocalDraft, SystemTime)>> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT {DRAFT_COLUMNS}, saved_at FROM drafts WHERE {KEPT_HERE} ORDER BY saved_at DESC, id DESC"
        ))?;
        let drafts = stmt.query_map([account.0], |row| {
            let at: u64 = row.get("saved_at")?;
            Ok((draft(row)?, UNIX_EPOCH + Duration::from_secs(at)))
        })?;
        Ok(drafts.collect::<rusqlite::Result<_>>()?)
    }

    /// How many [`Store::drafts_kept_here`] lists.
    pub fn count_drafts_kept_here(&self, account: AccountId) -> Result<usize> {
        let sql = format!("SELECT COUNT(*) FROM drafts WHERE {KEPT_HERE}");
        let mut stmt = self.conn.prepare_cached(&sql)?;
        Ok(stmt.query_row([account.0], |row| row.get(0))?)
    }

    fn all_with_images(&self, drafts: Vec<LocalDraft>) -> Result<Vec<LocalDraft>> {
        drafts.into_iter().map(|draft| self.with_images(draft)).collect()
    }

    /// Hands `draft` over to be sent, held until `at` if given: until then [`Store::unsend`]
    /// takes it back.
    pub fn hand_over(&mut self, draft: u64, at: Option<SystemTime>) -> Result<()> {
        self.hold(draft, at, false)
    }

    /// Hands `draft` over to be sent at `at`, as [`Store::hand_over`] does, but quitting doesn't
    /// send it early ([`Store::send_held_now`]): it is listed in [`Store::scheduled_drafts`].
    pub fn schedule(&mut self, draft: u64, at: SystemTime) -> Result<()> {
        self.hold(draft, Some(at), true)
    }

    fn hold(&mut self, draft: u64, at: Option<SystemTime>, scheduled: bool) -> Result<()> {
        hold(&self.conn, draft, at, scheduled)
    }

    /// Takes `draft` back from being sent, unless the sender has it. Whether it did.
    pub fn unsend(&mut self, draft: u64) -> Result<bool> {
        let tx = self.write()?;
        let taken_back = unsend(&tx, draft)?;
        tx.commit()?;
        Ok(taken_back)
    }

    /// Gives `draft`, handed over before, another time to be sent at, or none to send it as soon as the
    /// server can be reached, unless the sender has it. Whether it did. It keeps its time if this fails.
    pub fn reschedule(&mut self, draft: u64, at: Option<SystemTime>) -> Result<bool> {
        let tx = self.write()?;
        let taken_back = unsend(&tx, draft)?;
        if taken_back {
            hold(&tx, draft, at, at.is_some())?;
        }
        tx.commit()?;
        Ok(taken_back)
    }

    /// The drafts of every account on their way or waiting for the server, then those scheduled
    /// with [`Store::schedule`], the soonest first. One waiting out its undo-send window isn't
    /// among them.
    pub fn scheduled_drafts(&self) -> Result<Vec<(LocalDraft, Departure)>> {
        let now = SystemTime::now();
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT {DRAFT_COLUMNS}, send_at FROM drafts WHERE sending IN ({TAKEN}, {WAITING})
             OR (sending = {HELD} AND (scheduled = 1 OR send_at IS NULL OR send_at <= ?1))
             ORDER BY send_at, id"
        ))?;
        let drafts = stmt.query_map([unix_seconds(now)], |row| {
            let at: Option<u64> = row.get("send_at")?;
            let at = at.map(|secs| UNIX_EPOCH + Duration::from_secs(secs));
            let departure = match (row.get("sending")?, at) {
                (TAKEN, _) => Departure::OnItsWay,
                (HELD, Some(at)) if at > now => Departure::At(at),
                _ => Departure::WhenOnline,
            };
            Ok((draft(row)?, departure))
        })?;
        Ok(drafts.collect::<rusqlite::Result<_>>()?)
    }

    /// Whether [`Store::take_drafts_due`] would take any draft of `account` at `now`.
    pub fn any_draft_due(&self, account: AccountId, now: SystemTime) -> Result<bool> {
        Ok(self.conn.query_row(
            &format!("SELECT EXISTS (SELECT 1 FROM drafts WHERE {})", due()),
            params![account.0, unix_seconds(now)],
            |row| row.get(0),
        )?)
    }

    /// Whether a draft of `account` is on its way at `now`: the sender took it, or its hold is over. One
    /// that waits for the server to be tried again isn't.
    pub fn any_draft_going_out(&self, account: AccountId, now: SystemTime) -> Result<bool> {
        Ok(self.conn.query_row(
            &format!(
                "SELECT EXISTS (SELECT 1 FROM drafts WHERE account_id = ?1 AND (sending = {TAKEN}
                 OR (sending = {HELD} AND (send_at IS NULL OR send_at <= ?2))))"
            ),
            params![account.0, unix_seconds(now)],
            |row| row.get(0),
        )?)
    }

    /// The drafts of `account` for the sender to send at `now`, oldest first: it takes those
    /// whose hold ([`Store::hand_over`]) is over, so they can no longer be unsent, along with the
    /// ones it took before. Drafts that may have gone out ([`Store::uncertain_drafts`]) aren't
    /// among them.
    pub fn take_drafts_due(&mut self, account: AccountId, now: SystemTime) -> Result<Vec<LocalDraft>> {
        let tx = self.write()?;
        tx.execute(
            &format!("UPDATE drafts SET sending = {TAKEN} WHERE {}", due()),
            params![account.0, unix_seconds(now)],
        )?;
        let due = tx
            .prepare_cached(&format!(
                "SELECT {DRAFT_COLUMNS} FROM drafts WHERE account_id = ?1 AND sending = {TAKEN} AND uncertain = 0
                 ORDER BY saved_at, id"
            ))?
            .query_map([account.0], draft)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        tx.commit()?;
        self.all_with_images(due)
    }

    /// Lets go of the drafts of `account` the sender took and didn't send, those that may have
    /// gone out aside: they are due whenever it next looks, and until then can be unsent.
    pub fn leave_waiting(&mut self, account: AccountId) -> Result<()> {
        self.conn.execute(
            &format!(
                "UPDATE drafts SET sending = {WAITING}
                 WHERE account_id = ?1 AND sending = {TAKEN} AND uncertain = 0"
            ),
            [account.0],
        )?;
        Ok(())
    }

    /// The drafts of `account` the sender took at least once and nobody unsent since, so they
    /// are as it saw them.
    pub fn drafts_taken_before(&self, account: AccountId) -> Result<Vec<u64>> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT id FROM drafts WHERE account_id = ?1 AND sending IN ({TAKEN}, {WAITING})"
        ))?;
        let ids = stmt.query_map([account.0], |row| row.get(0))?;
        Ok(ids.collect::<rusqlite::Result<_>>()?)
    }

    /// When the next draft of `account` held by [`Store::hand_over`] is due.
    pub fn next_send_at(&self, account: AccountId) -> Result<Option<SystemTime>> {
        let at: Option<u64> = self.conn.query_row(
            &format!("SELECT MIN(send_at) FROM drafts WHERE account_id = ?1 AND sending = {HELD}"),
            [account.0],
            |row| row.get(0),
        )?;
        Ok(at.map(|secs| UNIX_EPOCH + Duration::from_secs(secs)))
    }

    /// Ends the hold on every draft waiting out its undo-send window, as quitting does, and
    /// returns how many there were. Scheduled drafts keep their time.
    pub fn send_held_now(&mut self) -> Result<usize> {
        Ok(self.conn.execute(
            &format!("UPDATE drafts SET send_at = NULL WHERE sending = {HELD} AND scheduled = 0"),
            [],
        )?)
    }

    /// Notes that the end of `draft`'s data is about to go to the SMTP server (`true`), or that
    /// its answer came (`false`). Kept until then, the message may have gone out.
    pub fn set_uncertain(&mut self, draft: u64, uncertain: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE drafts SET uncertain = ?2 WHERE id = ?1",
            params![draft, uncertain],
        )?;
        Ok(())
    }

    /// The drafts of `account` that may have gone out: the sender stopped, as by a crash, after
    /// their data ended and before the server answered.
    pub fn uncertain_drafts(&self, account: AccountId) -> Result<Vec<LocalDraft>> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT {DRAFT_COLUMNS} FROM drafts WHERE account_id = ?1 AND uncertain = 1 ORDER BY saved_at, id"
        ))?;
        let drafts = stmt.query_map([account.0], draft)?;
        let drafts: Vec<LocalDraft> = drafts.collect::<rusqlite::Result<_>>()?;
        self.all_with_images(drafts)
    }

    /// How long a sent message waits to be unsent, 5 to 30 seconds: by default 10. A stored value
    /// outside that is read as the nearest one inside it.
    pub fn undo_send_seconds(&self) -> Result<u32> {
        let seconds: Option<String> = self
            .conn
            .query_row("SELECT value FROM settings WHERE name = 'undo_send'", [], |row| {
                row.get(0)
            })
            .optional()?;
        let seconds = seconds.and_then(|s| s.parse().ok()).unwrap_or(UNDO_SEND_SECONDS);
        Ok(seconds.clamp(UNDO_SEND_MIN, UNDO_SEND_MAX))
    }

    pub fn set_undo_send_seconds(&mut self, seconds: u32) -> Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO settings (name, value) VALUES ('undo_send', ?1)",
            [seconds.to_string()],
        )?;
        Ok(())
    }

    pub fn remove_draft(&mut self, id: u64) -> Result<()> {
        self.conn.execute("DELETE FROM drafts WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Removes for good the drafts [`Store::trash_drafts`] kept for undo, once none is on offer. Their ids
    /// stay taken, as a cancelled draft's does: a reused one would be an agent's to change.
    pub fn forget_trashed_drafts(&mut self) -> Result<()> {
        let tx = self.write()?;
        tx.execute_batch(
            "INSERT OR IGNORE INTO draft_cancelled (account_id, draft)
                 SELECT account_id, id FROM drafts WHERE id IN (SELECT draft FROM trashed_drafts WHERE restored = 0);
             DELETE FROM agent_drafts WHERE draft IN (SELECT draft FROM trashed_drafts WHERE restored = 0);
             DELETE FROM draft_versions WHERE draft IN (SELECT draft FROM trashed_drafts WHERE restored = 0);
             DELETE FROM drafts WHERE id IN (SELECT draft FROM trashed_drafts WHERE restored = 0);",
        )?;
        tx.commit()?;
        Ok(())
    }
}

/// Picks the drafts of account `?1` the sender may take at `?2`.
fn due() -> String {
    format!(
        "account_id = ?1 AND uncertain = 0 AND (sending IN ({TAKEN}, {WAITING})
         OR (sending = {HELD} AND (send_at IS NULL OR send_at <= ?2)))"
    )
}

pub(crate) fn hold(conn: &Connection, draft: u64, at: Option<SystemTime>, scheduled: bool) -> Result<()> {
    let at = at.and_then(|at| at.duration_since(UNIX_EPOCH).ok());
    let at = at.map(|at| at.as_secs() + u64::from(at.subsec_nanos() > 0));
    conn.execute(
        &format!("UPDATE drafts SET sending = {HELD}, send_at = ?2, scheduled = ?3 WHERE id = ?1"),
        params![draft, at, scheduled],
    )?;
    Ok(())
}

fn unsend(conn: &Connection, draft: u64) -> Result<bool> {
    let taken_back = conn.execute(
        &format!(
            "UPDATE drafts SET sending = 0, send_at = NULL, scheduled = 0
             WHERE id = ?1 AND sending IN ({HELD}, {WAITING})"
        ),
        [draft],
    )? > 0;
    if taken_back {
        crate::agent_log::give_back(conn, draft)?;
    }
    Ok(taken_back)
}

/// As [`Store::put_draft`], in `tx`.
fn put_draft(tx: &Connection, draft: &LocalDraft) -> Result<()> {
    write_draft(tx, draft)?;
    tx.execute("DELETE FROM agent_drafts WHERE draft = ?1", [draft.id])?;
    tx.execute("UPDATE drafts SET owed = 1 WHERE id = ?1", [draft.id])?;
    Ok(())
}

/// Writes `draft`'s row and images in `tx`, in place of its earlier version.
pub(crate) fn write_draft(tx: &Connection, draft: &LocalDraft) -> Result<()> {
    let (answers_message, answer) = match draft.answers {
        Some((message, answer)) => (Some(message.0), Some(answer_name(answer))),
        None => (None, None),
    };
    tx.prepare_cached(&format!(
        "INSERT OR REPLACE INTO drafts ({DRAFT_COLUMNS}, saved_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22)"
    ))?
    .execute(params![
        draft.id,
        draft.account.0,
        answers_message,
        answer,
        encode_addresses(std::slice::from_ref(&draft.from)),
        encode_addresses(&draft.to),
        encode_addresses(&draft.cc),
        encode_addresses(&draft.bcc),
        draft.subject,
        draft.text.as_str(),
        draft.quoted,
        draft.in_reply_to,
        draft.references.join(" "),
        encode_files(&draft.attachments),
        draft.sending,
        draft.encrypt,
        draft.sign,
        draft.plain,
        draft.quoted_html,
        draft.written_html,
        encode_formatting(&draft.text),
        unix_seconds(SystemTime::now()),
    ])?;
    put_images(tx, draft)?;
    crate::files::link_kept_files(tx, draft)
}

/// Stores the images new to `draft` and forgets those it no longer has; one kept before is
/// not written again.
fn put_images(conn: &Connection, draft: &LocalDraft) -> Result<()> {
    let kept = image_ids(conn, draft.id)?;
    let has = |content_id: &str| draft.inline.iter().any(|image| image.content_id == content_id);
    for gone in kept.iter().filter(|content_id| !has(content_id)) {
        conn.execute(
            "DELETE FROM draft_images WHERE draft_id = ?1 AND content_id = ?2",
            params![draft.id, gone],
        )?;
    }
    for image in draft
        .inline
        .iter()
        .filter(|image| !kept.contains(&image.content_id))
    {
        conn.prepare_cached(
            "INSERT INTO draft_images (draft_id, content_id, name, content_type, data)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
        )?
        .execute(params![
            draft.id,
            image.content_id,
            image.name,
            image.content_type,
            &*image.data
        ])?;
    }
    Ok(())
}

/// The Content-IDs of the images kept for `draft`.
fn image_ids(conn: &Connection, draft: u64) -> Result<Vec<String>> {
    Ok(conn
        .prepare_cached("SELECT content_id FROM draft_images WHERE draft_id = ?1")?
        .query_map([draft], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

fn answer_name(answer: Answer) -> &'static str {
    ANSWERS
        .iter()
        .find(|(known, _)| *known == answer)
        .map_or("reply", |(_, name)| name)
}

fn draft(row: &Row) -> rusqlite::Result<LocalDraft> {
    let answer: Option<String> = row.get(3)?;
    let answer = ANSWERS
        .iter()
        .find(|(_, name)| Some(*name) == answer.as_deref())
        .map(|(answer, _)| *answer);
    let answers = row
        .get::<_, Option<u64>>(2)?
        .zip(answer)
        .map(|(message, answer)| (MessageId(message), answer));
    let refs: String = row.get(12)?;
    Ok(LocalDraft {
        id: row.get(0)?,
        account: AccountId(row.get(1)?),
        answers,
        from: decode_addresses(&row.get::<_, String>(4)?)
            .into_iter()
            .next()
            .unwrap_or(engine::Address {
                name: None,
                email: String::new(),
            }),
        to: decode_addresses(&row.get::<_, String>(5)?),
        cc: decode_addresses(&row.get::<_, String>(6)?),
        bcc: decode_addresses(&row.get::<_, String>(7)?),
        subject: row.get(8)?,
        text: document(row.get(9)?, &row.get::<_, String>(20)?),
        quoted: row.get(10)?,
        in_reply_to: row.get(11)?,
        references: refs.split_whitespace().map(String::from).collect(),
        attachments: decode_files(&row.get::<_, String>(13)?),
        sending: row.get(14)?,
        encrypt: row.get(15)?,
        sign: row.get(16)?,
        plain: row.get(17)?,
        quoted_html: row.get(18)?,
        written_html: row.get(19)?,
        inline: Vec::new(),
    })
}

const BLOCKS: [(Block, char); 4] = [
    (Block::Paragraph, 'p'),
    (Block::Bullet, 'b'),
    (Block::Number, 'n'),
    (Block::Quote, 'q'),
];

/// The formatting of `text`: a letter for each line up to the last that is no paragraph, then its marks.
fn encode_formatting(text: &Document) -> String {
    if !text.is_formatted() {
        return String::new();
    }
    let letter = |block: &Block| {
        BLOCKS
            .iter()
            .find(|(known, _)| known == block)
            .map(|(_, letter)| letter)
    };
    let blocks: String = text.blocks().iter().filter_map(letter).collect();
    let marks = text.marks().iter().map(|mark| {
        let (style, value, name) = match &mark.style {
            Style::Bold => ("bold", "", ""),
            Style::Italic => ("italic", "", ""),
            Style::Link(address) => ("link", address.as_str(), ""),
            Style::Image { content_id, name } => ("image", content_id.as_str(), name.as_str()),
        };
        format!(
            "{}{FIELD}{}{FIELD}{style}{FIELD}{value}{FIELD}{name}",
            mark.start, mark.end
        )
    });
    let records: Vec<String> = [blocks].into_iter().chain(marks).collect();
    records.join(&RECORD.to_string())
}

/// `text` with the formatting [`encode_formatting`] wrote.
fn document(text: String, formatting: &str) -> Document {
    let mut records = formatting.split(RECORD);
    let block = |letter: char| {
        BLOCKS
            .iter()
            .find(|(_, known)| *known == letter)
            .map(|(block, _)| *block)
    };
    let blocks = records
        .next()
        .unwrap_or_default()
        .chars()
        .filter_map(block)
        .collect();
    let marks = records.filter_map(|record| {
        let mut fields = record.split(FIELD);
        let (start, end) = (fields.next()?.parse().ok()?, fields.next()?.parse().ok()?);
        let style = match (fields.next()?, fields.next()?, fields.next()?) {
            ("bold", ..) => Style::Bold,
            ("italic", ..) => Style::Italic,
            ("link", address, _) => Style::Link(address.to_owned()),
            ("image", content_id, name) => Style::Image {
                content_id: content_id.to_owned(),
                name: name.to_owned(),
            },
            _ => return None,
        };
        Some(Mark { start, end, style })
    });
    Document::from_parts(text, blocks, marks.collect())
}

/// Turns the drafts written as Markdown into the documents they describe. A plain one, and the text of one an agent
/// wrote as HTML, was never Markdown.
pub(crate) fn backfill_formatting(tx: &Connection) -> Result<()> {
    let drafts: Vec<(u64, String)> = tx
        .prepare("SELECT id, body FROM drafts WHERE plain = 0 AND written_html = '' AND body != ''")?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (id, markdown) in drafts {
        let text = mail_mime::markdown_to_document(&markdown);
        tx.execute(
            "UPDATE drafts SET body = ?2, formatting = ?3 WHERE id = ?1",
            params![id, text.as_str(), encode_formatting(&text)],
        )?;
    }
    Ok(())
}

fn encode_files(files: &[AttachedFile]) -> String {
    let records: Vec<String> = files
        .iter()
        .map(|file| match file.kept {
            Some(kept) => format!(
                "{}{FIELD}{}{FIELD}{}{FIELD}{kept}",
                file.path, file.name, file.size
            ),
            None => format!("{}{FIELD}{}{FIELD}{}", file.path, file.name, file.size),
        })
        .collect();
    records.join(&RECORD.to_string())
}

fn decode_files(text: &str) -> Vec<AttachedFile> {
    text.split(RECORD)
        .filter_map(|record| {
            let mut fields = record.split(FIELD);
            Some(AttachedFile {
                path: fields.next()?.to_owned(),
                name: fields.next()?.to_owned(),
                size: fields.next()?.parse().ok()?,
                kept: fields.next().and_then(|kept| kept.parse().ok()),
            })
        })
        .collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use engine::{Account, Address, Identities, Identity, InlineImage, TlsMode};
    use tempfile::TempDir;

    use super::*;
    use crate::{KeySource, TestKey};

    fn image(content_id: &str) -> InlineImage {
        InlineImage {
            content_id: content_id.into(),
            name: "a.png".into(),
            content_type: "image/png".into(),
            data: vec![0x89, b'P', b'N', b'G', 0].into(),
        }
    }

    #[test]
    fn a_draft_kept_since_it_was_queued_for_the_server_is_owed_to_it() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        let first = LocalDraft {
            encrypt: false,
            ..draft(1, None)
        };
        let owed = |store: &Store| store.drafts_owed().unwrap();
        store.put_draft(&first).unwrap();
        let kept = owed(&store);
        store.draft_queued_for_server(&first).unwrap();
        let queued = owed(&store);
        store
            .put_draft(&LocalDraft {
                subject: "Edited".into(),
                ..first.clone()
            })
            .unwrap();
        store.draft_queued_for_server(&first).unwrap();
        assert_eq!((kept, queued, owed(&store)), (vec![1], vec![], vec![1]));
    }

    #[test]
    fn only_a_save_with_its_images_settles_what_a_draft_owes_the_server() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        // As they were pasted, which isn't how the store orders them.
        let kept = LocalDraft {
            encrypt: false,
            inline: vec![image("b@x"), image("a@x")],
            ..draft(1, None)
        };
        store.put_draft(&kept).unwrap();
        let without_images = store.draft_without_images(1);
        let mut owed = Vec::new();
        for saved in [without_images, store.draft(1), Ok(Some(kept.clone()))] {
            store.put_draft(&kept).unwrap();
            store.draft_queued_for_server(&saved.unwrap().unwrap()).unwrap();
            owed.push(store.drafts_owed().unwrap());
        }
        assert_eq!(owed, [vec![1], vec![], vec![]]);
    }

    #[test]
    fn a_draft_to_be_encrypted_or_being_sent_is_not_owed_to_the_server() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        store.put_draft(&draft(1, None)).unwrap();
        store
            .put_draft(&LocalDraft {
                encrypt: false,
                sending: true,
                ..draft(2, None)
            })
            .unwrap();
        assert!(store.drafts_owed().unwrap().is_empty());
    }

    #[test]
    fn a_scheduled_draft_whose_new_time_cannot_be_kept_goes_at_its_old_one() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        store.put_draft(&draft(1, None)).unwrap();
        let hour = |n: u64| UNIX_EPOCH + Duration::from_secs(4_000_000_000 + n * 3600);
        store.schedule(1, hour(1)).unwrap();
        assert!(store.reschedule(1, Some(hour(2))).unwrap());
        store
            .conn
            .execute_batch(&format!(
                "CREATE TEMP TRIGGER full BEFORE UPDATE ON drafts WHEN NEW.sending = {HELD}
                 BEGIN SELECT RAISE(ABORT, 'full'); END"
            ))
            .unwrap();
        store.reschedule(1, Some(hour(3))).unwrap_err();
        assert_eq!(store.next_send_at(AccountId(1)).unwrap(), Some(hour(2)));
    }

    fn kept_here(store: &Store) -> Vec<u64> {
        let kept = store.drafts_kept_here(AccountId(1)).unwrap();
        assert_eq!(store.count_drafts_kept_here(AccountId(1)).unwrap(), kept.len());
        kept.into_iter().map(|(draft, _)| draft.id).collect()
    }

    #[test]
    fn every_unfinished_draft_is_kept_here_until_it_is_handed_over() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        for id in [1, 2, 3] {
            store
                .put_draft(&LocalDraft {
                    encrypt: id != 2,
                    ..draft(id, None)
                })
                .unwrap();
        }
        store
            .conn
            .execute("UPDATE drafts SET saved_at = 5000 - id", [])
            .unwrap();
        let mut asked = draft(0, None);
        store
            .ask_to_send(&mut asked, "claude-code", SystemTime::now())
            .unwrap()
            .unwrap();
        let kept = store.drafts_kept_here(AccountId(1)).unwrap();
        let written = kept_here(&store);
        store.hand_over(1, None).unwrap();
        assert_eq!((written, kept_here(&store)), (vec![1, 2, 3], vec![2, 3]));
        assert_eq!(kept[0].1, UNIX_EPOCH + Duration::from_secs(4999));
    }

    #[test]
    fn a_draft_kept_here_is_left_out_while_drafts_holds_a_save_of_it() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        let copy = SavedDraft {
            uid_validity: UidValidity::new(1).unwrap(),
            uid: Uid::new(7).unwrap(),
        };
        store.adopt_draft(&draft(4, None), copy).unwrap();
        let recorded = kept_here(&store);
        store
            .conn
            .execute_batch(
                "INSERT INTO mailboxes (id, account_id, name, role, uid_validity) VALUES (9, 1, 'Drafts', 'drafts', 1);",
            )
            .unwrap();
        let summary = engine::MessageSummary {
            uid: copy.uid,
            flags: engine::Flags::default(),
            envelope: engine::Envelope::default(),
            modseq: None,
        };
        store.add_messages(engine::MailboxId(9), &[summary]).unwrap();
        let saved = kept_here(&store);
        let messages = engine::Messages {
            mailbox: "Drafts".into(),
            uid_validity: copy.uid_validity,
            uids: vec![copy.uid],
        };
        store.trash_drafts(AccountId(1), &messages, None, None).unwrap();
        assert_eq!((recorded, saved, kept_here(&store)), (vec![4], vec![], vec![]));
    }

    fn drafts_synced(store: &mut Store, uid_next: u32) {
        let mailbox = engine::Mailbox {
            name: "Drafts".into(),
            delimiter: None,
            role: Some(engine::MailboxRole::Drafts),
            spare_role: None,
            sync: Some(engine::SyncState {
                uid_validity: UidValidity::new(1).unwrap(),
                uid_next: Uid::new(uid_next).unwrap(),
                message_count: 0,
                highest_modseq: None,
            }),
        };
        store.save_mailbox(AccountId(1), &mailbox).unwrap();
    }

    fn copy_at(uid: u32) -> SavedDraft {
        SavedDraft {
            uid_validity: UidValidity::new(1).unwrap(),
            uid: Uid::new(uid).unwrap(),
        }
    }

    /// Syncs the message `uid` of Drafts in, the first mailbox saved.
    fn drafts_holds(store: &mut Store, uid: u32) {
        let mailbox = store.mailboxes(AccountId(1)).unwrap()[0].0;
        let summary = engine::MessageSummary {
            uid: copy_at(uid).uid,
            flags: engine::Flags::default(),
            envelope: engine::Envelope::default(),
            modseq: None,
        };
        store.add_messages(mailbox, &[summary]).unwrap();
    }

    fn plain(id: u64) -> LocalDraft {
        LocalDraft {
            encrypt: false,
            ..draft(id, None)
        }
    }

    /// Queues a save of draft 1 and returns it as the replay would take it.
    fn queue_save(store: &mut Store) -> u64 {
        let save = engine::Action::AppendDraft {
            draft: 1,
            message: b"Subject: x\r\n\r\nx".to_vec(),
            replaces: Vec::new(),
        };
        store.queue(AccountId(1), &save).unwrap();
        store.draft_queued_for_server(&plain(1)).unwrap();
        store.next_action(AccountId(1)).unwrap().unwrap().id
    }

    #[test]
    fn a_plain_draft_is_kept_here_until_the_server_has_it() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        drafts_synced(&mut store, 7);
        store.put_draft(&plain(1)).unwrap();
        let unqueued = kept_here(&store);
        let id = queue_save(&mut store);
        let queued = kept_here(&store);
        store.give_up(id, "refused").unwrap();
        let refused = kept_here(&store);
        let id = queue_save(&mut store);
        store.draft_saved(AccountId(1), id, 1, &[copy_at(7)]).unwrap();
        drafts_holds(&mut store, 7);
        drafts_synced(&mut store, 8);
        assert_eq!(
            (unqueued, queued, refused, kept_here(&store)),
            (vec![1], vec![1], vec![1], vec![])
        );
    }

    #[test]
    fn a_newer_version_of_a_copy_in_drafts_is_listed_once() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        drafts_synced(&mut store, 6);
        drafts_holds(&mut store, 5);
        store.adopt_draft(&plain(1), copy_at(5)).unwrap();
        store.put_draft(&plain(1)).unwrap();
        let unqueued = kept_here(&store);
        let id = queue_save(&mut store);
        let queued = kept_here(&store);
        store.give_up(id, "refused").unwrap();
        let refused = kept_here(&store);
        let id = queue_save(&mut store);
        store.draft_saved(AccountId(1), id, 1, &[copy_at(6)]).unwrap();
        let saved_not_synced = kept_here(&store);
        assert_eq!(
            (unqueued, queued, refused, saved_not_synced),
            (vec![], vec![], vec![], vec![])
        );
    }

    #[test]
    fn a_plain_draft_the_server_saved_without_saying_its_uid_is_not_kept_here() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        drafts_synced(&mut store, 7);
        store.put_draft(&plain(1)).unwrap();
        let id = queue_save(&mut store);
        store.draft_saved(AccountId(1), id, 1, &[]).unwrap();
        let saved = kept_here(&store);
        store.put_draft(&plain(1)).unwrap();
        let typed = kept_here(&store);
        queue_save(&mut store);
        assert_eq!((saved, typed, kept_here(&store)), (vec![], vec![], vec![]));
    }

    #[test]
    fn a_plain_draft_whose_copy_drafts_renumbered_is_not_kept_here() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        drafts_synced(&mut store, 6);
        store.adopt_draft(&plain(1), copy_at(5)).unwrap();
        let mut drafts = store.mailboxes(AccountId(1)).unwrap()[0].1.clone();
        drafts.sync = drafts.sync.map(|sync| engine::SyncState {
            uid_validity: UidValidity::new(2).unwrap(),
            ..sync
        });
        store.save_mailbox(AccountId(1), &drafts).unwrap();
        store.put_draft(&plain(1)).unwrap();
        assert_eq!(kept_here(&store), Vec::<u64>::new());
    }

    #[test]
    fn a_first_save_drafts_has_not_synced_is_kept_here_once_typed_on() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        drafts_synced(&mut store, 7);
        store.put_draft(&plain(1)).unwrap();
        let id = queue_save(&mut store);
        store.draft_saved(AccountId(1), id, 1, &[copy_at(7)]).unwrap();
        let saved = kept_here(&store);
        store.put_draft(&plain(1)).unwrap();
        let typed = kept_here(&store);
        let id = queue_save(&mut store);
        store.draft_saved(AccountId(1), id, 1, &[copy_at(8)]).unwrap();
        store.put_draft(&plain(1)).unwrap();
        let typed_again = kept_here(&store);
        drafts_holds(&mut store, 8);
        drafts_synced(&mut store, 9);
        assert_eq!(
            (saved, typed, typed_again, kept_here(&store)),
            (vec![], vec![1], vec![1], vec![])
        );
    }

    #[test]
    fn a_plain_draft_moved_out_of_drafts_is_not_kept_here() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        drafts_synced(&mut store, 6);
        drafts_holds(&mut store, 5);
        store.adopt_draft(&plain(1), copy_at(5)).unwrap();
        let archive = engine::Mailbox {
            name: "Archive".into(),
            delimiter: None,
            role: Some(engine::MailboxRole::Archive),
            spare_role: None,
            sync: None,
        };
        store.save_mailbox(AccountId(1), &archive).unwrap();
        let moved = engine::Action::Move {
            messages: engine::Messages {
                mailbox: "Drafts".into(),
                uid_validity: copy_at(5).uid_validity,
                uids: vec![copy_at(5).uid],
            },
            to: "Archive".into(),
        };
        let undo = store.queue(AccountId(1), &moved).unwrap();
        let queued = kept_here(&store);
        store.undo(&undo).unwrap();
        let undone = kept_here(&store);
        store.queue(AccountId(1), &moved).unwrap();
        let id = store.next_action(AccountId(1)).unwrap().unwrap().id;
        store.dequeue(id).unwrap();
        assert_eq!((queued, undone, kept_here(&store)), (vec![], vec![], vec![]));
    }

    #[test]
    fn a_plain_draft_brought_back_from_trash_is_listed_once() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        drafts_synced(&mut store, 6);
        drafts_holds(&mut store, 5);
        store.adopt_draft(&plain(1), copy_at(5)).unwrap();
        store.put_draft(&plain(1)).unwrap();
        queue_save(&mut store);
        let messages = engine::Messages {
            mailbox: "Drafts".into(),
            uid_validity: copy_at(5).uid_validity,
            uids: vec![copy_at(5).uid],
        };
        let trash = engine::Mailbox {
            name: "Trash".into(),
            delimiter: None,
            role: Some(engine::MailboxRole::Trash),
            spare_role: None,
            sync: None,
        };
        store.save_mailbox(AccountId(1), &trash).unwrap();
        let undo = store
            .trash_drafts(AccountId(1), &messages, Some("Trash"), None)
            .unwrap();
        let trashed = kept_here(&store);
        store.undo(&undo).unwrap();
        let back = kept_here(&store);
        let drafts = store.mailboxes(AccountId(1)).unwrap()[0].0;
        let rows = store.message_count(drafts).unwrap();
        assert_eq!((trashed, back, rows), (vec![], vec![], 1));
    }

    #[test]
    fn a_draft_whose_save_is_on_its_way_to_the_server_is_not_kept_here() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        let synced = |store: &mut Store, uid_next| {
            let mailbox = engine::Mailbox {
                name: "Drafts".into(),
                delimiter: None,
                role: Some(engine::MailboxRole::Drafts),
                spare_role: None,
                sync: Some(engine::SyncState {
                    uid_validity: UidValidity::new(1).unwrap(),
                    uid_next: Uid::new(uid_next).unwrap(),
                    message_count: 0,
                    highest_modseq: None,
                }),
            };
            store.save_mailbox(AccountId(1), &mailbox).unwrap();
        };
        synced(&mut store, 7);
        store.put_draft(&draft(1, None)).unwrap();
        let save = engine::Action::AppendDraft {
            draft: 1,
            message: b"Subject: x\r\n\r\nx".to_vec(),
            replaces: Vec::new(),
        };
        store.queue(AccountId(1), &save).unwrap();
        let queued = kept_here(&store);
        let id = store.next_action(AccountId(1)).unwrap().unwrap().id;
        store.give_up(id, "refused").unwrap();
        let refused = kept_here(&store);
        let copy = SavedDraft {
            uid_validity: UidValidity::new(1).unwrap(),
            uid: Uid::new(7).unwrap(),
        };
        store.draft_saved(AccountId(1), id, 1, &[copy]).unwrap();
        let saved = kept_here(&store);
        synced(&mut store, 8);
        let deleted_elsewhere = kept_here(&store);
        assert_eq!(
            (queued, refused, saved, deleted_elsewhere),
            (vec![], vec![1], vec![], vec![1])
        );
    }

    #[test]
    fn an_agents_encrypted_draft_with_no_save_is_kept_here() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        let mut written = draft(0, None);
        store
            .put_agent_draft(&mut written, "claude-code", "a@example.org")
            .unwrap();
        assert_eq!(kept_here(&store), vec![written.id]);
    }

    #[test]
    fn a_draft_adopted_from_its_copy_on_the_server_replaces_it_when_saved() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        let copy = SavedDraft {
            uid_validity: UidValidity::new(7).unwrap(),
            uid: Uid::new(3).unwrap(),
        };
        let adopted = LocalDraft {
            encrypt: false,
            ..draft(1, None)
        };
        store.adopt_draft(&adopted, copy).unwrap();
        let save = engine::Action::AppendDraft {
            draft: 1,
            message: b"Subject: x\r\n\r\nx".to_vec(),
            replaces: Vec::new(),
        };
        store.queue(AccountId(1), &save).unwrap();
        let replaces = match store.next_action(AccountId(1)).unwrap().map(|next| next.action) {
            Some(engine::Action::AppendDraft { replaces, .. }) => replaces,
            _ => Vec::new(),
        };
        assert_eq!((replaces, store.drafts_owed().unwrap().len()), (vec![copy], 0));
    }

    #[test]
    fn a_draft_is_found_by_the_message_that_holds_its_save_on_the_server() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        store.put_draft(&draft(1, None)).unwrap();
        store.put_draft(&draft(2, None)).unwrap();
        let saved = |uid| SavedDraft {
            uid_validity: UidValidity::new(7).unwrap(),
            uid: Uid::new(uid).unwrap(),
        };
        store.draft_saved(AccountId(1), 0, 1, &[saved(5)]).unwrap();
        store.draft_saved(AccountId(1), 0, 2, &[saved(6)]).unwrap();
        let found = |uid| {
            store
                .draft_saved_as(AccountId(1), UidValidity::new(7).unwrap(), Uid::new(uid).unwrap())
                .unwrap()
                .map(|draft| draft.id)
        };
        assert_eq!([found(5), found(6), found(8)], [Some(1), Some(2), None]);
    }

    #[test]
    fn a_draft_handed_over_is_still_found_by_its_save_on_the_server() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        let copy = SavedDraft {
            uid_validity: UidValidity::new(7).unwrap(),
            uid: Uid::new(5).unwrap(),
        };
        store.put_draft(&draft(1, None)).unwrap();
        store.draft_saved(AccountId(1), 0, 1, &[copy]).unwrap();
        let sending = |store: &Store| {
            store
                .draft_saved_as(AccountId(1), copy.uid_validity, copy.uid)
                .unwrap()
                .map(|draft| draft.sending)
        };
        let written = sending(&store);
        store.schedule(1, SystemTime::now()).unwrap();
        let scheduled = sending(&store);
        store.take_drafts_due(AccountId(1), SystemTime::now()).unwrap();
        assert_eq!(
            [written, scheduled, sending(&store)],
            [Some(false), Some(true), Some(true)]
        );
    }

    pub(crate) fn store(dir: &TempDir) -> Store {
        let mut store = Store::open_new(&dir.path().join("mail.db"), &TestKey.key().unwrap()).unwrap();
        store
            .save_account(&Account {
                id: AccountId(1),
                name: None,
                protocol: engine::Protocol::Imap,
                host: "localhost".into(),
                port: 993,
                tls: TlsMode::Implicit,
                username: "me".into(),
                smtp: engine::SmtpServer::named_like("localhost", "me"),
                identities: Identities::new(Identity {
                    name: None,
                    email: "me@example.com".into(),
                    reply_to: None,
                    signature: String::new(),
                }),
                oauth: None,
            })
            .unwrap();
        store
    }

    fn person(email: &str) -> Address {
        Address {
            name: Some("Someone, Else".into()),
            email: email.into(),
        }
    }

    fn draft(id: u64, answers: Option<(MessageId, Answer)>) -> LocalDraft {
        LocalDraft {
            id,
            account: AccountId(1),
            answers,
            from: person("me@example.com"),
            to: vec![person("to@example.com")],
            cc: vec![person("cc@example.com")],
            bcc: vec![person("bcc@example.com"), person("bcc2@example.com")],
            subject: "Re: plans".into(),
            text: formatted(),
            plain: false,
            quoted: "\n\nOn Monday, Bob wrote:\n> Lunch?".into(),
            quoted_html: "<p>On Monday, Bob wrote:</p><blockquote>Lunch?</blockquote>".into(),
            written_html: "<p>Sounds <strong>good</strong>.</p>".into(),
            inline: vec![image("a@x"), image("b@x")],
            in_reply_to: Some("m1@example.com".into()),
            references: vec!["m0@example.com".into(), "m1@example.com".into()],
            attachments: vec![
                AttachedFile {
                    path: "/home/ada/notes, final.pdf".into(),
                    name: "notes, final.pdf".into(),
                    size: 2_400_000,
                    kept: None,
                },
                AttachedFile {
                    path: "/tmp/a.png".into(),
                    name: "a.png".into(),
                    size: 7,
                    kept: Some(3),
                },
            ],
            sending: false,
            encrypt: true,
            sign: true,
        }
    }

    /// Every kind of line and mark.
    fn formatted() -> Document {
        mail_mime::markdown_to_document(
            "Sounds **good**, *Bob*:\n- one\n1. two\n> three\n\n[more](https://example.org)\n![a.png](cid:a@x)",
        )
    }

    #[test]
    fn a_markdown_draft_of_an_older_version_opens_as_a_document() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("mail.db");
        let conn = crate::tests::old_profile(&path, crate::tests::migrations_before("ADD COLUMN formatting"));
        conn.execute_batch(
            "INSERT INTO accounts (id, host, port, tls, username) VALUES (1, 'h', 993, 'implicit', 'u');",
        )
        .unwrap();
        let markdown = "Hi **Bob**,\n\n- one\n- two";
        for (id, plain, html) in [(1, false, ""), (2, true, ""), (3, false, "<p>Hi</p>")] {
            conn.execute(
                "INSERT INTO drafts (id, account_id, sender, recipients, cc, bcc, subject, body, quoted, refs,
                     attachments, plain, written_html, saved_at)
                 VALUES (?1, 1, 'me@example.com', '', '', '', '', ?2, '', '', '', ?3, ?4, 0)",
                params![id, markdown, plain, html],
            )
            .unwrap();
        }
        drop(conn);

        let store = Store::open(&path, &crate::tests::test_key()).unwrap();
        let text = |id| store.draft(id).unwrap().unwrap().text;
        let read = text(1);
        assert_eq!(read, mail_mime::markdown_to_document(markdown));
        assert_eq!(read.as_str(), "Hi Bob,\n\none\ntwo");
        // Neither was Markdown.
        assert_eq!([text(2), text(3)], [markdown.into(), markdown.into()]);
    }

    #[test]
    fn images_are_read_apart_from_the_draft() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        let saved = draft(4, None);
        store.put_draft(&saved).unwrap();
        let without = LocalDraft {
            inline: Vec::new(),
            ..saved.clone()
        };
        assert_eq!(store.draft_without_images(4).unwrap(), Some(without));
        assert_eq!(store.draft_images(4).unwrap(), saved.inline);
        assert_eq!(store.draft(4).unwrap(), Some(saved));
        assert_eq!(
            [4, 5].map(|id| store.has_draft_images(id).unwrap()),
            [true, false]
        );
    }

    #[test]
    fn a_draft_reads_back_whole_until_it_is_replaced_or_removed() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        let saved = draft(4, Some((MessageId(9), Answer::ReplyAll)));
        store.put_draft(&saved).unwrap();
        assert_eq!(store.draft(4).unwrap(), Some(saved));
        let edited = LocalDraft {
            text: "Edited".into(),
            attachments: Vec::new(),
            inline: vec![image("b@x"), image("c@x")],
            ..draft(4, None)
        };
        store.put_draft(&edited).unwrap();
        assert_eq!(store.draft(4).unwrap(), Some(edited));
        store.remove_draft(4).unwrap();
        let images: u32 = store
            .conn
            .query_row("SELECT COUNT(*) FROM draft_images", [], |row| row.get(0))
            .unwrap();
        assert_eq!((store.draft(4).unwrap(), images), (None, 0));
    }

    #[test]
    fn the_draft_for_a_message_is_the_one_answering_it_that_way() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        store
            .put_draft(&draft(1, Some((MessageId(9), Answer::Reply))))
            .unwrap();
        store
            .put_draft(&draft(2, Some((MessageId(9), Answer::Forward))))
            .unwrap();
        store
            .put_draft(&draft(3, Some((MessageId(8), Answer::Reply))))
            .unwrap();
        store.put_draft(&draft(4, None)).unwrap();
        let id = |answers| store.draft_for(AccountId(1), answers).unwrap().map(|d| d.id);
        assert_eq!(
            [
                id(Some((MessageId(9), Answer::Reply))),
                id(Some((MessageId(9), Answer::ReplyAll))),
                id(None)
            ],
            [Some(1), None, Some(4)]
        );
    }

    #[test]
    fn a_draft_being_sent_is_not_offered_for_editing() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        let sending = LocalDraft {
            sending: true,
            ..draft(1, None)
        };
        store.put_draft(&sending).unwrap();
        assert_eq!(
            (
                store.draft_for(AccountId(1), None).unwrap(),
                store.drafts_to_send(AccountId(1)).unwrap()
            ),
            (None, vec![sending])
        );
    }

    #[test]
    fn the_state_of_a_draft_reads_without_the_draft() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        store.put_draft(&draft(1, None)).unwrap();
        let before = store.draft_state(1).unwrap();
        store.hand_over(1, None).unwrap();
        assert_eq!(
            [
                before,
                store.draft_state(1).unwrap(),
                store.draft_state(2).unwrap()
            ],
            [Some((false, true)), Some((true, true)), None]
        );
    }

    #[test]
    fn draft_ids_handed_out_later_are_above_every_kept_draft() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        store.put_draft(&draft(41, None)).unwrap();
        drop(store);
        let mut store = Store::open(&dir.path().join("mail.db"), &TestKey.key().unwrap()).unwrap();
        assert_eq!(store.next_draft_id(), 42);
    }

    fn handed_over(store: &mut Store, id: u64, hold: Option<Duration>) {
        store.put_draft(&draft(id, None)).unwrap();
        let at = hold.map(|hold| SystemTime::now() + hold);
        store.hand_over(id, at).unwrap();
    }

    fn ids(drafts: Vec<LocalDraft>) -> Vec<u64> {
        drafts.into_iter().map(|draft| draft.id).collect()
    }

    const HOLD: Duration = Duration::from_secs(10);

    #[test]
    fn a_held_draft_is_not_due_until_its_hold_ends() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        handed_over(&mut store, 1, Some(HOLD));
        handed_over(&mut store, 2, None);
        let now = SystemTime::now();
        assert_eq!(
            (
                ids(store.take_drafts_due(AccountId(1), now).unwrap()),
                ids(store
                    .take_drafts_due(AccountId(1), now + HOLD + Duration::from_secs(1))
                    .unwrap()),
            ),
            (vec![2], vec![1, 2])
        );
    }

    #[test]
    fn a_draft_is_on_its_way_once_due_and_until_it_waits_to_be_tried_again() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        let account = AccountId(1);
        handed_over(&mut store, 1, Some(HOLD));
        let now = SystemTime::now();
        let due = now + HOLD + Duration::from_secs(1);
        let going = |store: &Store, at| store.any_draft_going_out(account, at).unwrap();
        let held = going(&store, now);
        let came_due = going(&store, due);
        store.take_drafts_due(account, due).unwrap();
        let taken = going(&store, now);
        store.leave_waiting(account).unwrap();
        let waiting = going(&store, due);
        assert_eq!([held, came_due, taken, waiting], [false, true, true, false]);
    }

    #[test]
    fn a_draft_the_sender_took_can_no_longer_be_unsent() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        handed_over(&mut store, 1, None);
        store.take_drafts_due(AccountId(1), SystemTime::now()).unwrap();
        assert!(!store.unsend(1).unwrap());
    }

    #[test]
    fn the_next_hold_to_end_is_the_earliest() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        handed_over(&mut store, 1, Some(HOLD * 2));
        handed_over(&mut store, 2, Some(HOLD));
        let next = store.next_send_at(AccountId(1)).unwrap().unwrap();
        let expected = SystemTime::now() + HOLD;
        let near = |at: SystemTime| at + Duration::from_secs(2);
        assert!(next < near(expected) && expected < near(next), "{next:?}");
    }

    #[test]
    fn quitting_ends_every_hold_and_leaves_scheduled_drafts_to_their_time() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        let now = SystemTime::now();
        handed_over(&mut store, 1, Some(HOLD));
        scheduled(&mut store, 2, now + DAY);
        let ended = store.send_held_now().unwrap();
        let due = ids(store.take_drafts_due(AccountId(1), SystemTime::now()).unwrap());
        assert_eq!((ended, due), (1, vec![1]));
    }

    #[test]
    fn a_draft_that_may_have_gone_out_is_never_due_again() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        handed_over(&mut store, 1, None);
        store.take_drafts_due(AccountId(1), SystemTime::now()).unwrap();
        store.set_uncertain(1, true).unwrap();
        assert_eq!(
            (
                ids(store.take_drafts_due(AccountId(1), SystemTime::now()).unwrap()),
                ids(store.uncertain_drafts(AccountId(1)).unwrap())
            ),
            (vec![], vec![1])
        );
    }

    /// A fixed "now", so the tests run on a clock of their own.
    fn noon() -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(1_796_904_000)
    }

    const DAY: Duration = Duration::from_secs(24 * 60 * 60);

    fn scheduled(store: &mut Store, id: u64, at: SystemTime) {
        store.put_draft(&draft(id, None)).unwrap();
        store.schedule(id, at).unwrap();
    }

    #[test]
    fn a_scheduled_draft_survives_a_restart_and_goes_once_overdue() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        scheduled(&mut store, 1, noon() + DAY);
        drop(store);
        let mut store = Store::open(&dir.path().join("mail.db"), &TestKey.key().unwrap()).unwrap();
        let next = store.next_send_at(AccountId(1)).unwrap();
        let early = ids(store.take_drafts_due(AccountId(1), noon()).unwrap());
        let due = ids(store.take_drafts_due(AccountId(1), noon() + DAY * 2).unwrap());
        assert_eq!((next, early, due), (Some(noon() + DAY), vec![], vec![1]));
    }

    fn departures(store: &Store) -> Vec<(u64, Departure)> {
        let listed = store.scheduled_drafts().unwrap();
        listed.into_iter().map(|(draft, goes)| (draft.id, goes)).collect()
    }

    #[test]
    fn waiting_mail_is_listed_before_the_scheduled_as_going_once_online() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        let today = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
        let tomorrow = UNIX_EPOCH + Duration::from_secs(today) + DAY;
        scheduled(&mut store, 1, tomorrow + DAY);
        scheduled(&mut store, 2, tomorrow);
        handed_over(&mut store, 3, Some(HOLD));
        scheduled(&mut store, 4, SystemTime::now() - DAY);
        store.put_draft(&draft(5, None)).unwrap();
        store.hand_over(5, Some(SystemTime::now() - HOLD)).unwrap();
        store.take_drafts_due(AccountId(1), SystemTime::now()).unwrap();
        store.leave_waiting(AccountId(1)).unwrap();
        handed_over(&mut store, 6, None);
        assert_eq!(
            departures(&store),
            [
                (6, Departure::WhenOnline),
                (4, Departure::WhenOnline),
                (5, Departure::WhenOnline),
                (2, Departure::At(tomorrow)),
                (1, Departure::At(tomorrow + DAY)),
            ]
        );
    }

    #[test]
    fn mail_waiting_for_the_server_can_be_taken_back_and_stays_due() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        handed_over(&mut store, 1, None);
        handed_over(&mut store, 2, None);
        store.take_drafts_due(AccountId(1), SystemTime::now()).unwrap();
        store.leave_waiting(AccountId(1)).unwrap();
        let wakes_at = store.next_send_at(AccountId(1)).unwrap();
        let unsent = store.unsend(1).unwrap();
        assert_eq!(
            (
                wakes_at,
                unsent,
                store.draft_for(AccountId(1), None).unwrap().map(|draft| draft.id),
                store.any_draft_due(AccountId(1), SystemTime::now()).unwrap(),
                ids(store.take_drafts_due(AccountId(1), SystemTime::now()).unwrap()),
            ),
            (None, true, Some(1), true, vec![2])
        );
    }

    #[test]
    fn mail_that_may_have_gone_out_is_not_left_waiting() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        handed_over(&mut store, 1, None);
        store.take_drafts_due(AccountId(1), SystemTime::now()).unwrap();
        store.set_uncertain(1, true).unwrap();
        store.leave_waiting(AccountId(1)).unwrap();
        assert!(!store.unsend(1).unwrap());
    }

    #[test]
    fn a_draft_unsent_in_its_hold_or_before_its_time_is_back_among_the_drafts_being_written() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        let unsend = |store: &mut Store| {
            assert!(store.unsend(1).unwrap());
            let writing = store.draft_for(AccountId(1), None).unwrap();
            assert_eq!(writing.map(|draft| draft.id), Some(1));
            assert_eq!(store.drafts_to_send(AccountId(1)).unwrap(), []);
            assert_eq!(store.scheduled_drafts().unwrap(), []);
        };
        handed_over(&mut store, 1, Some(HOLD));
        unsend(&mut store);
        scheduled(&mut store, 1, noon() + DAY);
        unsend(&mut store);
    }

    #[test]
    fn a_draft_the_sender_took_is_listed_as_on_its_way() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        scheduled(&mut store, 1, noon());
        store.take_drafts_due(AccountId(1), noon()).unwrap();
        assert_eq!(departures(&store), [(1, Departure::OnItsWay)]);
    }

    #[test]
    fn undo_send_waits_10_seconds_until_set_to_5_to_30() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        assert_eq!(store.undo_send_seconds().unwrap(), 10);
        for (set, read) in [(15, 15), (0, 5), (4, 5), (5, 5), (30, 30), (31, 30), (600, 30)] {
            store.set_undo_send_seconds(set).unwrap();
            assert_eq!(store.undo_send_seconds().unwrap(), read, "{set}");
        }
    }
}
