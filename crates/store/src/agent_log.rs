use std::collections::HashMap;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use engine::{AccountId, LocalDraft, Uid};
use rusqlite::{OptionalExtension, Row, Transaction, params};

use crate::drafts::{NOT_TRASHED, write_draft};
use crate::grants::{Agent, GrantName};
use crate::messages::unix_seconds;
use crate::outbox::first_free_in;
use crate::{Result, Store};

/// Drafts agents write are numbered from here, so they never take an id the app's one handle
/// hands out ([`Store::next_draft_id`]) while both run.
pub const AGENT_DRAFTS: u64 = 1 << 40;
const DRAFT_IDS_END: u64 = 1 << 62;

/// The most sends agents may ask for in an hour, and in a day (mcp-gateway `docs/MAIL.md`).
pub const AGENT_SENDS_PER_HOUR: usize = 10;
pub const AGENT_SENDS_PER_DAY: usize = 50;
pub(crate) const HOUR: Duration = Duration::from_secs(60 * 60);
pub(crate) const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// One MCP tool call, as the app's agent activity log shows it (ADR-0006).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentCall {
    pub at: SystemTime,
    /// The MCP client, as it named itself when it connected.
    pub client: Option<String>,
    /// Its grant, on a server.
    pub grant: Option<GrantName>,
    pub tool: String,
    /// The call's arguments as JSON, with long text cut and a draft's body left out.
    pub arguments: String,
    pub outcome: String,
    /// The account the call wrote to, its draft and that version's Message-ID.
    pub account: Option<AccountId>,
    pub draft: Option<u64>,
    pub message_id: Option<String>,
    /// The send the call asked for ([`Store::agent_send`]).
    pub send: Option<u64>,
    /// Where the draft is in the account's Drafts mailbox, once saved there; read, not logged.
    pub uid: Option<Uid>,
}

/// A send an agent asked for, waiting for the user or decided.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentSend {
    pub id: u64,
    pub draft: u64,
    pub account: AccountId,
    pub client: String,
    pub asked_at: SystemTime,
    pub state: AgentSendState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentSendState {
    Pending,
    /// Handed to the outbox, to go once its undo window is over.
    Approved,
    Rejected,
    /// Approved, then taken back during the undo window or not sent: given back to the limits.
    Returned,
    /// Not answered in time, on a server.
    Expired,
    /// Taken by the mail server, on a server.
    Sent,
    /// Approved on a server, and maybe sent: the mail server didn't confirm it.
    Unconfirmed,
}

/// Why a send was not taken for approval.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendRefused {
    /// Another send waits for the user: one approval at a time.
    AnotherWaits,
    /// On a server, as many wait as may.
    TooManyWait,
    HourlyLimit,
    DailyLimit,
}

/// A draft an agent wrote and may still change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentDraft {
    pub draft: u64,
    pub account: AccountId,
    pub agent: Agent,
    pub message_id: String,
}

const STATES: [(AgentSendState, &str); 7] = [
    (AgentSendState::Pending, "pending"),
    (AgentSendState::Approved, "approved"),
    (AgentSendState::Rejected, "rejected"),
    (AgentSendState::Returned, "returned"),
    (AgentSendState::Expired, "expired"),
    (AgentSendState::Sent, "sent"),
    (AgentSendState::Unconfirmed, "unconfirmed"),
];

/// The sends that count against the agents' limits.
pub(crate) const COUNTED: &str = "state IN ('pending', 'approved', 'sent', 'unconfirmed')";
/// The sends that wait in the app, rather than on a server's own page ([`Store::queue_send`]).
const WAITS_IN_APP: &str = "state = 'pending' AND digest IS NULL";

const LOG_COLUMNS: &str = "l.at, l.client, l.tool, l.arguments, l.outcome, l.account_id, l.draft, \
    l.message_id, l.send_id, (SELECT MAX(v.uid) FROM draft_versions v \
    WHERE v.account_id = l.account_id AND v.draft = l.draft), \
    l.grant_id, (SELECT g.label FROM agent_grants g WHERE g.id = l.grant_id)";

impl Store {
    pub fn log_agent_call(&mut self, call: &AgentCall) -> Result<()> {
        self.conn.execute(
            "INSERT INTO agent_log (at, client, tool, arguments, outcome, account_id, draft, message_id, send_id,
             grant_id) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                unix_seconds(call.at),
                call.client,
                call.tool,
                call.arguments,
                call.outcome,
                call.account.map(|account| account.0),
                call.draft,
                call.message_id,
                call.send,
                call.grant.as_ref().map(|grant| grant.id),
            ],
        )?;
        Ok(())
    }

    /// The newest `limit` logged calls, newest first.
    pub fn agent_log(&self, limit: usize) -> Result<Vec<AgentCall>> {
        let calls = self.agent_log_before(None, limit)?;
        Ok(calls.into_iter().map(|(_, call)| call).collect())
    }

    /// The newest `limit` calls logged before the one numbered `before`, or of all of them, newest
    /// first, each with its number.
    pub fn agent_log_before(&self, before: Option<u64>, limit: usize) -> Result<Vec<(u64, AgentCall)>> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT {LOG_COLUMNS}, l.id FROM agent_log l WHERE l.id < ?1 ORDER BY l.id DESC LIMIT ?2"
        ))?;
        let before = before.unwrap_or_else(|| i64::MAX.unsigned_abs());
        let rows = stmt.query_map(params![before, limit], |row| Ok((row.get(12)?, logged(row)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Deletes the calls logged over 365 days ago, the ones the log lets go of (docs/SECURITY-SERVER.md,
    /// LOG-4), and returns how many there were.
    pub fn forget_old_agent_calls(&mut self) -> Result<usize> {
        let sql = "DELETE FROM agent_log WHERE at <= unixepoch() - 365 * 86400";
        Ok(self.conn.execute(sql, [])?)
    }

    /// The id of the newest logged call, to tell whether agents did anything since.
    pub fn agent_log_end(&self) -> Result<u64> {
        Ok(self
            .conn
            .query_row("SELECT COALESCE(MAX(id), 0) FROM agent_log", [], |row| row.get(0))?)
    }

    /// How many calls were logged since `since`, and how many of them wrote a draft or a send.
    pub fn agent_calls_since(&self, since: SystemTime) -> Result<(usize, usize)> {
        Ok(self.conn.query_row(
            "SELECT COUNT(*), COUNT(draft) FROM agent_log WHERE at >= ?1",
            [unix_seconds(since)],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?)
    }

    /// As [`Store::agent_calls_since`], for each grant that made any.
    pub fn grant_calls_since(&self, since: SystemTime) -> Result<HashMap<u64, (usize, usize)>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT grant_id, COUNT(*), COUNT(draft) FROM agent_log
             WHERE at >= ?1 AND grant_id IS NOT NULL GROUP BY grant_id",
        )?;
        let rows = stmt.query_map([unix_seconds(since)], |row| {
            Ok((row.get(0)?, (row.get(1)?, row.get(2)?)))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Saves `draft` as written by `agent`, with `message_id` as its newest version's. A
    /// new draft (id 0) gets its id here. `false`, saving nothing, when the draft is no longer
    /// the agent's: the user edited, sent or discarded it.
    pub fn put_agent_draft(
        &mut self,
        draft: &mut LocalDraft,
        agent: impl Into<Agent>,
        message_id: &str,
    ) -> Result<bool> {
        let agent = agent.into();
        let tx = self.write()?;
        if draft.id == 0 {
            draft.id = first_free_in(&tx, AGENT_DRAFTS, DRAFT_IDS_END)?;
        } else if !owned(&tx, draft.id)? {
            return Ok(false);
        }
        // An agent names its images itself, so a new version may give an old name new bytes.
        tx.execute("DELETE FROM draft_images WHERE draft_id = ?1", [draft.id])?;
        write_draft(&tx, draft)?;
        tx.execute(
            "INSERT OR REPLACE INTO agent_drafts (draft, account_id, client, message_id, grant_id)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![draft.id, draft.account.0, agent.client, message_id, agent.grant],
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// Draft `id`, while it is still the agents' to change.
    pub fn agent_draft(&self, id: u64) -> Result<Option<(AgentDraft, LocalDraft)>> {
        if !owned(&self.conn, id)? {
            return Ok(None);
        }
        let owner = self
            .conn
            .query_row(
                "SELECT draft, account_id, client, message_id, grant_id FROM agent_drafts WHERE draft = ?1",
                [id],
                |row| {
                    Ok(AgentDraft {
                        draft: row.get(0)?,
                        account: AccountId(row.get(1)?),
                        agent: Agent {
                            client: row.get(2)?,
                            grant: row.get(4)?,
                        },
                        message_id: row.get(3)?,
                    })
                },
            )
            .optional()?;
        Ok(owner.zip(self.draft(id)?))
    }

    /// The agents' draft whose newest version has Message-ID `message_id`.
    pub fn agent_draft_with(&self, message_id: &str) -> Result<Option<u64>> {
        Ok(self
            .conn
            .query_row(
                "SELECT draft FROM agent_drafts WHERE message_id = ?1",
                [message_id.trim_start_matches('<').trim_end_matches('>')],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Keeps `draft`, an agent's message to send, for the user to approve, unless another send
    /// waits or agents asked for [`AGENT_SENDS_PER_HOUR`] in the hour before `now` or
    /// [`AGENT_SENDS_PER_DAY`] in the day. Counted in the same transaction, so sends asked for at
    /// once can't pass the limits together. The id of the send, as [`Store::agent_send`] takes it.
    pub fn ask_to_send(
        &mut self,
        draft: &mut LocalDraft,
        client: &str,
        now: SystemTime,
    ) -> Result<std::result::Result<u64, SendRefused>> {
        let tx = self.write()?;
        let counted = |since: SystemTime| {
            tx.query_row(
                &format!("SELECT COUNT(*) FROM agent_sends WHERE asked_at > ?1 AND {COUNTED}"),
                [unix_seconds(since)],
                |row| row.get::<_, usize>(0),
            )
        };
        let waiting: bool = tx.query_row(
            &format!("SELECT EXISTS (SELECT 1 FROM agent_sends WHERE {WAITS_IN_APP})"),
            [],
            |row| row.get(0),
        )?;
        let refused = if waiting {
            Some(SendRefused::AnotherWaits)
        } else if counted(now - HOUR)? >= AGENT_SENDS_PER_HOUR {
            Some(SendRefused::HourlyLimit)
        } else if counted(now - DAY)? >= AGENT_SENDS_PER_DAY {
            Some(SendRefused::DailyLimit)
        } else {
            None
        };
        if let Some(refused) = refused {
            return Ok(Err(refused));
        }
        let id = keep_send(&tx, draft, client, now)?;
        tx.commit()?;
        Ok(Ok(id))
    }

    pub fn agent_send(&self, id: u64) -> Result<Option<AgentSend>> {
        Ok(self
            .conn
            .query_row(
                "SELECT id, draft, account_id, client, asked_at, state FROM agent_sends WHERE id = ?1",
                [id],
                agent_send,
            )
            .optional()?)
    }

    /// How many sends wait for the user in the app.
    pub fn agent_sends_waiting(&self) -> Result<usize> {
        Ok(self.conn.query_row(
            &format!("SELECT COUNT(*) FROM agent_sends WHERE {WAITS_IN_APP}"),
            [],
            |row| row.get(0),
        )?)
    }

    /// Keeps `draft` to wait beside any that already does, which [`Store::ask_to_send`] refuses:
    /// for the tests of a store that holds several.
    #[cfg(any(test, feature = "testing"))]
    pub fn keep_waiting_send(&mut self, draft: &mut LocalDraft, client: &str) -> Result<u64> {
        let tx = self.write()?;
        let id = keep_send(&tx, draft, client, SystemTime::now())?;
        tx.commit()?;
        Ok(id)
    }

    /// The id of the oldest send waiting for the user, without its message.
    pub fn pending_agent_send_id(&self) -> Result<Option<u64>> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT id FROM agent_sends WHERE {WAITS_IN_APP} ORDER BY id LIMIT 1"),
                [],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// The oldest send waiting for the user, with its message.
    pub fn pending_agent_send(&self) -> Result<Option<(AgentSend, LocalDraft)>> {
        let pending = self
            .conn
            .query_row(
                &format!(
                    "SELECT id, draft, account_id, client, asked_at, state FROM agent_sends
                     WHERE {WAITS_IN_APP} ORDER BY id LIMIT 1"
                ),
                [],
                agent_send,
            )
            .optional()?;
        let Some(pending) = pending else {
            return Ok(None);
        };
        Ok(self.draft(pending.draft)?.map(|message| (pending, message)))
    }

    /// Records the user's decision in the app on send `id`, if it still waited there. A rejected send's message
    /// is dropped. Whether it waited.
    pub fn decide_agent_send(&mut self, id: u64, approved: bool) -> Result<bool> {
        let tx = self.write()?;
        let state = if approved { "approved" } else { "rejected" };
        let decided = tx.execute(
            &format!("UPDATE agent_sends SET state = ?2 WHERE id = ?1 AND {WAITS_IN_APP}"),
            params![id, state],
        )? > 0;
        if decided && !approved {
            tx.execute(
                "DELETE FROM drafts WHERE id = (SELECT draft FROM agent_sends WHERE id = ?1)",
                [id],
            )?;
        }
        tx.commit()?;
        Ok(decided)
    }
}

/// Keeps `draft`, an agent's message to send, and that it waits. The id of the send.
pub(crate) fn keep_send(
    tx: &Transaction,
    draft: &mut LocalDraft,
    client: &str,
    now: SystemTime,
) -> Result<u64> {
    draft.id = first_free_in(tx, AGENT_DRAFTS, DRAFT_IDS_END)?;
    draft.sending = false;
    tx.execute("DELETE FROM agent_drafts WHERE draft = ?1", [draft.id])?;
    write_draft(tx, draft)?;
    tx.execute(
        "INSERT INTO agent_sends (draft, account_id, client, asked_at) VALUES (?1, ?2, ?3, ?4)",
        params![draft.id, draft.account.0, client, unix_seconds(now)],
    )?;
    Ok(tx.last_insert_rowid().cast_unsigned())
}

/// The state named `name`; one that is not known counts as rejected.
pub(crate) fn state_named(name: &str) -> AgentSendState {
    let known = STATES.iter().find(|(_, known)| *known == name);
    known.map_or(AgentSendState::Rejected, |(state, _)| *state)
}

/// Gives the approved send of `draft` back to the agents' send limits, as it was taken back or not sent.
pub(crate) fn give_back(conn: &rusqlite::Connection, draft: u64) -> Result<()> {
    conn.execute(
        "UPDATE agent_sends SET state = 'returned' WHERE draft = ?1 AND state = 'approved'",
        [draft],
    )?;
    Ok(())
}

/// Whether draft `id` is still the agents': kept, not being sent, and not saved or moved to Trash
/// by the user since.
fn owned(conn: &rusqlite::Connection, id: u64) -> Result<bool> {
    Ok(conn.query_row(
        &format!(
            "SELECT EXISTS (SELECT 1 FROM agent_drafts a JOIN drafts d ON d.id = a.draft
             WHERE a.draft = ?1 AND d.sending = 0 AND {NOT_TRASHED})"
        ),
        [id],
        |row| row.get(0),
    )?)
}

fn logged(row: &Row) -> rusqlite::Result<AgentCall> {
    Ok(AgentCall {
        at: UNIX_EPOCH + Duration::from_secs(row.get(0)?),
        client: row.get(1)?,
        tool: row.get(2)?,
        arguments: row.get(3)?,
        outcome: row.get(4)?,
        account: row.get::<_, Option<u64>>(5)?.map(AccountId),
        draft: row.get(6)?,
        message_id: row.get(7)?,
        send: row.get(8)?,
        uid: row.get::<_, Option<u32>>(9)?.and_then(Uid::new),
        grant: row
            .get::<_, Option<u64>>(10)?
            .map(|id| {
                Ok::<_, rusqlite::Error>(GrantName {
                    id,
                    label: row.get(11)?,
                })
            })
            .transpose()?,
    })
}

fn agent_send(row: &Row) -> rusqlite::Result<AgentSend> {
    Ok(AgentSend {
        id: row.get(0)?,
        draft: row.get(1)?,
        account: AccountId(row.get(2)?),
        client: row.get(3)?,
        asked_at: UNIX_EPOCH + Duration::from_secs(row.get(4)?),
        state: state_named(&row.get::<_, String>(5)?),
    })
}
