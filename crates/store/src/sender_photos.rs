//! What gravatar.com answered about the people who write to the user, and whom it may be asked about
//! (docs/DESIGN.md, "Photos"). Only the app asks: neither the MCP server nor `merle serve` calls any of
//! this (ADR-0008).

use std::time::{Duration, SystemTime};

use engine::{JUNK, MessageId, NOT_JUNK, SenderPhotos};
use rusqlite::{Connection, OptionalExtension as _, params};

use crate::junk::wrote_to;
use crate::messages::{decode_addresses, flags_from, in_junk, unix_seconds};
use crate::settings::sender_photos_on;
use crate::{Result, Store};

const DAY: u64 = 24 * 60 * 60;
/// How long an answer holds, "none" included.
const ASK_EVERY: u64 = 30 * DAY;
/// How long after a request that got no answer the next may follow.
const RETRY_AFTER: Duration = Duration::from_secs(60 * 60);
/// How many bytes of photos are kept.
const MAX_BYTES: u64 = 20 << 20;

impl Store {
    /// Whether `message` is in Junk, was called junk, or still waits for the junk filter.
    pub fn may_be_junk(&self, message: MessageId) -> Result<bool> {
        may_be_junk(&self.conn, message)
    }

    /// The photo gravatar.com had for `address`, noting that it is used at `now`.
    pub fn sender_photo(&mut self, address: &str, now: SystemTime) -> Result<Option<Vec<u8>>> {
        let (address, now) = (address.trim().to_lowercase(), unix_seconds(now));
        let kept: Option<(Vec<u8>, u64)> = self
            .conn
            .prepare_cached(
                "SELECT photo, used_at FROM sender_photos WHERE address = ?1 AND photo IS NOT NULL",
            )?
            .query_row([&address], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()?;
        let Some((photo, used_at)) = kept else {
            return Ok(None);
        };
        if used_at + DAY <= now {
            self.conn.execute(
                "UPDATE sender_photos SET used_at = ?2 WHERE address = ?1",
                params![address, now],
            )?;
        }
        Ok(Some(photo))
    }

    /// Whether gravatar.com may be asked about `address`, who wrote `message` or whom it went to, at
    /// `now`: the user's choice allows it, neither the message nor the address rules it out, and it
    /// wasn't asked lately.
    pub fn may_ask_for_photo(&self, message: MessageId, address: &str, now: SystemTime) -> Result<bool> {
        may_ask(
            &self.conn,
            message,
            &address.trim().to_lowercase(),
            unix_seconds(now),
        )
    }

    /// [`Store::may_ask_for_photo`], recording the request if so, which then has to be made. Until
    /// [`Store::keep_sender_photo`] has its answer it counts as failed.
    pub fn claim_sender_photo(&mut self, message: MessageId, address: &str, now: SystemTime) -> Result<bool> {
        let (address, now) = (address.trim().to_lowercase(), unix_seconds(now));
        let tx = self.write()?;
        if !may_ask(&tx, message, &address, now)? {
            return Ok(false);
        }
        tx.execute(
            "INSERT INTO sender_photos (address, ask_again, used_at) VALUES (?1, ?2, ?3)
             ON CONFLICT (address) DO UPDATE SET ask_again = ?2",
            params![address, now + RETRY_AFTER.as_secs(), now],
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// Keeps what gravatar.com answered at `now` about `address`, claimed before: a PNG, or `None` for
    /// no photo. A photo the user's choice no longer allows is left out.
    pub fn keep_sender_photo(&mut self, address: &str, photo: Option<&[u8]>, now: SystemTime) -> Result<()> {
        let (address, now) = (address.trim().to_lowercase(), unix_seconds(now));
        let tx = self.write()?;
        let allowed = allows(&tx, sender_photos_on(&tx)?, &address)?;
        tx.execute(
            "UPDATE sender_photos SET photo = ?2, ask_again = ?3, used_at = ?4 WHERE address = ?1",
            params![address, photo.filter(|_| allowed), now + ASK_EVERY, now],
        )?;
        tx.execute(
            "UPDATE sender_photos SET photo = NULL WHERE address IN (
                 SELECT address FROM (
                     SELECT address, sum(length(photo)) OVER (ORDER BY used_at DESC, address) AS held
                     FROM sender_photos WHERE photo IS NOT NULL
                 ) WHERE held > ?1)",
            [MAX_BYTES],
        )?;
        tx.execute(
            "DELETE FROM sender_photos WHERE photo IS NULL AND ask_again <= ?1",
            [now],
        )?;
        tx.commit()?;
        Ok(())
    }
}

/// Deletes the photos `choice` doesn't allow. That their addresses were asked about stays known, so
/// choosing back and forth asks nobody twice.
pub(crate) fn forget_disallowed(conn: &Connection, choice: SenderPhotos) -> Result<()> {
    let disallowed = match choice {
        SenderPhotos::Everyone => return Ok(()),
        SenderPhotos::KeysOnly => "photo IS NOT NULL",
        SenderPhotos::WrittenTo => {
            "photo IS NOT NULL AND address NOT IN (SELECT address FROM contacts WHERE sent_count > 0)"
        }
    };
    conn.execute(
        &format!("UPDATE sender_photos SET photo = NULL WHERE {disallowed}"),
        [],
    )?;
    Ok(())
}

/// Whether `choice` allows a photo from gravatar.com for `address`.
fn allows(conn: &Connection, choice: SenderPhotos, address: &str) -> Result<bool> {
    match choice {
        SenderPhotos::KeysOnly => Ok(false),
        SenderPhotos::WrittenTo => wrote_to(conn, address),
        SenderPhotos::Everyone => Ok(true),
    }
}

fn may_ask(conn: &Connection, message: MessageId, address: &str, now: u64) -> Result<bool> {
    let choice = sender_photos_on(conn)?;
    Ok(allows(conn, choice, address)?
        && (wrote(conn, message, address)? || wrote_to(conn, address)?)
        && !is_own(conn, address)?
        && !may_be_junk(conn, message)?
        && !asked_lately(conn, address, now)?)
}

fn wrote(conn: &Connection, message: MessageId, address: &str) -> Result<bool> {
    let senders: Option<String> = conn
        .prepare_cached("SELECT sender FROM messages WHERE id = ?1")?
        .query_row([message.0], |row| row.get(0))
        .optional()?;
    let senders = senders.map_or_default(|senders| decode_addresses(&senders));
    Ok(senders
        .iter()
        .any(|sender| sender.email.trim().to_lowercase() == address))
}

fn is_own(conn: &Connection, address: &str) -> Result<bool> {
    Ok(conn
        .prepare_cached("SELECT 1 FROM identities WHERE lower(email) = ?1")?
        .exists([address])?)
}

fn may_be_junk(conn: &Connection, message: MessageId) -> Result<bool> {
    let marked = conn
        .prepare_cached(
            "SELECT 1 FROM messages m LEFT JOIN junk_marks k ON k.message_id = m.id
             WHERE m.id = ?1 AND (m.junk_due > 0 OR k.marked = 1)",
        )?
        .exists([message.0])?;
    if marked || in_junk(conn, message.0)? {
        return Ok(true);
    }
    let mut copies = conn.prepare_cached("SELECT keywords FROM mailbox_messages WHERE message_id = ?1")?;
    let mut rows = copies.query([message.0])?;
    while let Some(row) = rows.next()? {
        let keywords = flags_from(0, &row.get::<_, String>(0)?).keywords;
        let has = |mark: &str| keywords.iter().any(|keyword| keyword.eq_ignore_ascii_case(mark));
        if has(JUNK) && !has(NOT_JUNK) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether `address` was asked about too lately to ask again at `now`. A date further off than an answer
/// holds was written under a wrong clock.
fn asked_lately(conn: &Connection, address: &str, now: u64) -> Result<bool> {
    Ok(conn
        .prepare_cached(
            "SELECT 1 FROM sender_photos WHERE address = ?1 AND ask_again > ?2 AND ask_again <= ?3",
        )?
        .exists(params![address, now, now + ASK_EVERY])?)
}
