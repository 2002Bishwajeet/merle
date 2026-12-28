//! The sends that agents asked a server for, which wait for the owner on Merle's own page (docs/SECURITY-SERVER.md,
//! AGENT-4). The table is the one of the sends that wait in the app.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use engine::{AccountId, LocalDraft};
use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::agent_changes::GRANTS_COUNT_AS;
use crate::agent_log::{
    AGENT_SENDS_PER_DAY, AGENT_SENDS_PER_HOUR, AgentSendState, COUNTED, DAY, HOUR, SendRefused, keep_send,
    state_named,
};
use crate::grants::GrantName;
use crate::messages::unix_seconds;
use crate::{ClientAction, Result, Store};

/// How long a send waits for the owner (docs/MCP.md).
pub const SEND_WAITS: Duration = Duration::from_secs(24 * 60 * 60);
/// The most sends of one grant that wait at a time.
pub const SENDS_WAITING: usize = 10;

/// A digest of everything a send sends.
pub type SendDigest = [u8; 32];

/// Who asks a server to send, and from where.
#[derive(Debug, Clone, Copy)]
pub struct AskedBy<'a> {
    pub grant: u64,
    /// The name the client gives itself, for display.
    pub client: &'a str,
    pub source: &'a str,
}

/// A send that an agent asked a server for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedSend {
    pub id: u64,
    pub draft: u64,
    pub account: AccountId,
    pub grant: GrantName,
    /// The address of the document its client describes itself with, for an agent elsewhere.
    pub client: Option<String>,
    pub source: String,
    pub digest: SendDigest,
    pub asked_at: SystemTime,
    pub expires_at: SystemTime,
    pub state: AgentSendState,
}

impl QueuedSend {
    /// The line of the client log that says what `source` did with this send (LOG-2).
    pub fn client_action(&self, action: &str, outcome: &str, source: &str) -> ClientAction {
        ClientAction {
            at: SystemTime::now(),
            action: action.to_owned(),
            account: Some(self.account),
            mailbox: None,
            grant: Some(self.grant.id),
            outcome: format!("{outcome}, send {}", self.id),
            source: source.to_owned(),
            count: 1,
        }
    }
}

/// Whether a draft may leave.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Leave {
    /// No agent asked a server for it, or it is the owner's again.
    Free,
    /// The owner approved what has this digest, and nothing else.
    Approved(SendDigest),
    Refused,
}

const COLUMNS: &str = "s.id, s.draft, s.account_id, s.grant_id, g.label, g.client_id, s.source, s.digest, \
    s.asked_at, s.expires_at, s.state";
const TABLES: &str = "agent_sends s JOIN agent_grants g ON g.id = s.grant_id";

impl Store {
    /// Keeps `draft`, which has `digest`, for the owner to approve, unless too many wait or its grant or all of them
    /// together asked for too many lately. The id of the send.
    pub fn queue_send(
        &mut self,
        draft: &mut LocalDraft,
        by: AskedBy,
        digest: &SendDigest,
        now: SystemTime,
    ) -> Result<std::result::Result<u64, SendRefused>> {
        let tx = self.write()?;
        let counted = |state: &str, since: SystemTime| {
            let sql = format!(
                "SELECT COUNT(*) FILTER (WHERE grant_id = ?1), COUNT(*) FROM agent_sends
                 WHERE asked_at > ?2 AND {state}"
            );
            tx.query_row(&sql, params![by.grant, unix_seconds(since)], |row| {
                Ok((row.get::<_, usize>(0)?, row.get::<_, usize>(1)?))
            })
        };
        let is_over = |(its, all): (usize, usize), limit| its >= limit || all >= GRANTS_COUNT_AS * limit;
        let refused = if is_over(counted("state = 'pending'", now - SEND_WAITS)?, SENDS_WAITING) {
            Some(SendRefused::TooManyWait)
        } else if is_over(counted(COUNTED, now - HOUR)?, AGENT_SENDS_PER_HOUR) {
            Some(SendRefused::HourlyLimit)
        } else if is_over(counted(COUNTED, now - DAY)?, AGENT_SENDS_PER_DAY) {
            Some(SendRefused::DailyLimit)
        } else {
            None
        };
        if let Some(refused) = refused {
            return Ok(Err(refused));
        }
        let id = keep_send(&tx, draft, by.client, now)?;
        tx.execute(
            "UPDATE agent_sends SET grant_id = ?2, source = ?3, digest = ?4, expires_at = ?5 WHERE id = ?1",
            params![id, by.grant, by.source, digest, unix_seconds(now + SEND_WAITS)],
        )?;
        tx.commit()?;
        Ok(Ok(id))
    }

    /// The send `id`, which counts as rejected once its time is over at `now`.
    pub fn queued_send(&self, id: u64, now: SystemTime) -> Result<Option<QueuedSend>> {
        let sql = format!("SELECT {COLUMNS} FROM {TABLES} WHERE s.id = ?1");
        let send = self.conn.query_row(&sql, [id], queued).optional()?;
        Ok(send.map(|mut send| {
            if send.state == AgentSendState::Pending && send.expires_at <= now {
                send.state = AgentSendState::Expired;
            }
            send
        }))
    }

    /// The sends that wait for the owner, the oldest first.
    pub fn waiting_sends(&self, now: SystemTime) -> Result<Vec<u64>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT id FROM agent_sends WHERE state = 'pending' AND expires_at > ?1 ORDER BY id",
        )?;
        let ids = stmt.query_map([unix_seconds(now)], |row| row.get(0))?;
        Ok(ids.collect::<rusqlite::Result<_>>()?)
    }

    /// The sends that were approved and didn't leave yet, each with its account.
    pub fn approved_sends(&self) -> Result<Vec<(u64, AccountId)>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT id, account_id FROM agent_sends WHERE state = 'approved' AND digest IS NOT NULL",
        )?;
        let sends = stmt.query_map([], |row| Ok((row.get(0)?, AccountId(row.get(1)?))))?;
        Ok(sends.collect::<rusqlite::Result<_>>()?)
    }

    /// Hands the send `id` over to be sent, as the owner approved what has `digest`. Whether it still waited and
    /// is what they approved.
    pub fn approve_send(&mut self, id: u64, digest: &SendDigest, now: SystemTime) -> Result<bool> {
        let tx = self.write()?;
        let approved = tx.execute(
            "UPDATE agent_sends SET state = 'approved'
             WHERE id = ?1 AND digest = ?2 AND state = 'pending' AND expires_at > ?3",
            params![id, digest, unix_seconds(now)],
        )? > 0;
        if approved {
            let draft = tx.query_row("SELECT draft FROM agent_sends WHERE id = ?1", [id], |row| {
                row.get(0)
            })?;
            crate::drafts::hold(&tx, draft, None, false)?;
        }
        tx.commit()?;
        Ok(approved)
    }

    /// Drops the message of the send `id`, as the owner rejected it. Whether it still waited.
    pub fn reject_send(&mut self, id: u64, now: SystemTime) -> Result<bool> {
        let tx = self.write()?;
        let rejected = tx.execute(
            "UPDATE agent_sends SET state = 'rejected' WHERE id = ?1 AND state = 'pending' AND expires_at > ?2",
            params![id, unix_seconds(now)],
        )? > 0;
        if rejected {
            drop_message(&tx, id)?;
        }
        tx.commit()?;
        Ok(rejected)
    }

    /// Drops the messages of the sends whose time is over at `now`, and returns those sends.
    pub fn expire_sends(&mut self, now: SystemTime) -> Result<Vec<QueuedSend>> {
        let over = "s.state = 'pending' AND s.expires_at <= ?1";
        let sql = format!("SELECT {COLUMNS} FROM {TABLES} WHERE {over} ORDER BY s.id");
        let tx = self.write()?;
        let mut expired = tx
            .prepare_cached(&sql)?
            .query_map([unix_seconds(now)], queued)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for send in &mut expired {
            send.state = AgentSendState::Expired;
            tx.execute(
                "UPDATE agent_sends SET state = 'expired' WHERE id = ?1",
                [send.id],
            )?;
            drop_message(&tx, send.id)?;
        }
        tx.commit()?;
        Ok(expired)
    }

    /// Whether the message of `draft` may leave.
    pub fn may_leave(&self, draft: u64) -> Result<Leave> {
        let asked = self
            .conn
            .query_row(
                "SELECT state, digest FROM agent_sends WHERE draft = ?1 AND digest IS NOT NULL",
                [draft],
                |row| Ok((row.get::<_, String>(0)?, row.get(1)?)),
            )
            .optional()?;
        Ok(match asked {
            None => Leave::Free,
            Some((state, digest)) => match state_named(&state) {
                AgentSendState::Returned | AgentSendState::Unconfirmed => Leave::Free,
                AgentSendState::Approved => Leave::Approved(digest),
                _ => Leave::Refused,
            },
        })
    }

    /// Keeps that the approved send of `draft`, if a server was asked for it, left. One that may have left goes
    /// [`Store::back_in_drafts`].
    pub fn send_left(&mut self, draft: u64) -> Result<()> {
        left(&self.conn, draft, "sent")
    }

    /// The send whose message is `draft`, if a server was asked for it.
    pub fn send_of_draft(&self, draft: u64) -> Result<Option<QueuedSend>> {
        let sql = format!("SELECT {COLUMNS} FROM {TABLES} WHERE s.draft = ?1");
        Ok(self.conn.query_row(&sql, [draft], queued).optional()?)
    }
}

/// Puts the approved send of `draft`, if a server was asked for it, in `state`.
pub(crate) fn left(conn: &Connection, draft: u64, state: &str) -> Result<()> {
    conn.execute(
        "UPDATE agent_sends SET state = ?2 WHERE draft = ?1 AND state = 'approved' AND digest IS NOT NULL",
        params![draft, state],
    )?;
    Ok(())
}

fn drop_message(conn: &Connection, send: u64) -> Result<()> {
    conn.execute(
        "DELETE FROM drafts WHERE id = (SELECT draft FROM agent_sends WHERE id = ?1)",
        [send],
    )?;
    Ok(())
}

fn queued(row: &Row) -> rusqlite::Result<QueuedSend> {
    let time = |index| Ok::<_, rusqlite::Error>(UNIX_EPOCH + Duration::from_secs(row.get(index)?));
    Ok(QueuedSend {
        id: row.get(0)?,
        draft: row.get(1)?,
        account: AccountId(row.get(2)?),
        grant: GrantName {
            id: row.get(3)?,
            label: row.get(4)?,
        },
        client: row.get(5)?,
        source: row.get(6)?,
        digest: row.get(7)?,
        asked_at: time(8)?,
        expires_at: time(9)?,
        state: state_named(&row.get::<_, String>(10)?),
    })
}
