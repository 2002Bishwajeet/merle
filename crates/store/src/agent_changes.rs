use std::time::{Duration, SystemTime, UNIX_EPOCH};

use engine::{AccountId, Action, Reverse, Undo};
use rusqlite::{OptionalExtension, Row, Transaction, params};

use crate::messages::unix_seconds;
use crate::outbox::{columns, queue_in, queued, undo_in};
use crate::{Error, Result, Store};

/// The most changes to mail one agent may make in a minute, and in a day. Apart from the send
/// limits ([`crate::AGENT_SENDS_PER_HOUR`]).
pub const AGENT_CHANGES_PER_MINUTE: usize = 20;
pub const AGENT_CHANGES_PER_DAY: usize = 500;
const MINUTE: Duration = Duration::from_secs(60);
const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// A change an agent makes to mail: an action per mailbox, with its account, and the state of
/// the messages before and after it, for the action log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentChange {
    /// The MCP client, as it named itself when it connected.
    pub client: String,
    pub tool: String,
    pub actions: Vec<(AccountId, Action)>,
    pub before: String,
    pub after: String,
}

/// A change agents made, as the action log keeps it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoggedChange {
    pub id: u64,
    pub at: SystemTime,
    pub client: String,
    pub tool: String,
    pub before: String,
    pub after: String,
    pub undone_at: Option<SystemTime>,
}

/// Why a change was not made: the agent made as many as it may in the minute or the day, and
/// may try again at `retry_at`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeRefused {
    MinuteLimit { retry_at: SystemTime },
    DayLimit { retry_at: SystemTime },
}

/// What [`Store::undo_agent_change`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Undone {
    Undone,
    /// The agent made no change with that id.
    NoSuchChange,
    AlreadyUndone,
    /// The server made the change and it can't be taken back there: a moved message has no
    /// Message-ID to find it by, or its mailbox was rebuilt since. Nothing was changed.
    Irreversible,
}

impl Store {
    /// Applies the actions of `change` and queues them for the server, as [`Store::queue`] does,
    /// and logs the change, in one transaction, unless its agent made [`AGENT_CHANGES_PER_MINUTE`]
    /// in the minute before `now` or [`AGENT_CHANGES_PER_DAY`] in the day. The id of the logged
    /// change, which [`Store::undo_agent_change`] takes.
    pub fn queue_agent_change(
        &mut self,
        change: &AgentChange,
        now: SystemTime,
    ) -> Result<std::result::Result<u64, ChangeRefused>> {
        let tx = self.write()?;
        if let Some(refused) = over_limit(&tx, &change.client, now)? {
            return Ok(Err(refused));
        }
        let id: u64 = tx.query_row(
            "INSERT INTO agent_changes (at, client, tool, before, after) VALUES (?1, ?2, ?3, ?4, ?5)
             RETURNING id",
            params![
                unix_seconds(now),
                change.client,
                change.tool,
                change.before,
                change.after
            ],
            |row| row.get(0),
        )?;
        for (account, action) in &change.actions {
            let undo = queue_in(&tx, *account, action)?;
            let (kind, reverse) = match &undo.reverse {
                Reverse::Queue(reverse) => ("queue", Some(columns(reverse, None))),
                Reverse::Nothing => ("nothing", None),
                // Agents can't mark junk, whose undo is the app's alone.
                Reverse::Unmark { .. } | Reverse::Impossible => ("impossible", None),
            };
            let reverse = reverse.as_ref();
            tx.execute(
                "INSERT INTO agent_change_actions (change_id, account_id, queued, reverse, action, mailbox,
                 uid_validity, uids, mode, flags, keywords, target, message_ids)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
                params![
                    id,
                    account.0,
                    undo.queued,
                    kind,
                    reverse.map(|c| c.kind),
                    reverse.and_then(|c| c.mailbox),
                    reverse.and_then(|c| c.uid_validity),
                    reverse.and_then(|c| c.uids.as_deref()),
                    reverse.and_then(|c| c.mode),
                    reverse.and_then(|c| c.flags),
                    reverse.and_then(|c| c.keywords.as_deref()),
                    reverse.and_then(|c| c.target),
                    reverse.and_then(|c| c.message_ids.as_deref()),
                ],
            )?;
        }
        tx.commit()?;
        Ok(Ok(id))
    }

    /// Takes back change `id` that agent `client` made, as [`Store::undo`] takes back each of its
    /// actions, all in one transaction: either every action is taken back or none.
    pub fn undo_agent_change(&mut self, id: u64, client: &str, now: SystemTime) -> Result<Undone> {
        let tx = self.write()?;
        let undone_at: Option<Option<u64>> = tx
            .query_row(
                "SELECT undone_at FROM agent_changes WHERE id = ?1 AND client = ?2",
                params![id, client],
                |row| row.get(0),
            )
            .optional()?;
        match undone_at {
            None => return Ok(Undone::NoSuchChange),
            Some(Some(_)) => return Ok(Undone::AlreadyUndone),
            Some(None) => {}
        }
        let undos: Vec<Undo> = tx
            .prepare(
                "SELECT queued, action, mailbox, uid_validity, uids, mode, flags, keywords, target, NULL,
                 NULL, message_ids, reverse, account_id
                 FROM agent_change_actions WHERE change_id = ?1 ORDER BY rowid DESC",
            )?
            .query_map([id], undo_of)?
            .collect::<rusqlite::Result<_>>()?;
        for undo in &undos {
            match undo_in(&tx, undo) {
                Ok(()) => {}
                Err(Error::Irreversible | Error::StaleUidValidity(_) | Error::NoSuchMailbox(_)) => {
                    return Ok(Undone::Irreversible);
                }
                Err(error) => return Err(error),
            }
        }
        tx.execute(
            "UPDATE agent_changes SET undone_at = ?2 WHERE id = ?1",
            params![id, unix_seconds(now)],
        )?;
        tx.commit()?;
        Ok(Undone::Undone)
    }

    /// The newest `limit` changes agents made, newest first.
    pub fn agent_changes(&self, limit: usize) -> Result<Vec<LoggedChange>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT id, at, client, tool, before, after, undone_at FROM agent_changes
             ORDER BY id DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map([limit], logged)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Change `id`, if agent `client` made it.
    pub fn agent_change(&self, id: u64, client: &str) -> Result<Option<LoggedChange>> {
        Ok(self
            .conn
            .query_row(
                "SELECT id, at, client, tool, before, after, undone_at FROM agent_changes
                 WHERE id = ?1 AND client = ?2",
                params![id, client],
                logged,
            )
            .optional()?)
    }
}

fn logged(row: &Row) -> rusqlite::Result<LoggedChange> {
    Ok(LoggedChange {
        id: row.get(0)?,
        at: UNIX_EPOCH + Duration::from_secs(row.get(1)?),
        client: row.get(2)?,
        tool: row.get(3)?,
        before: row.get(4)?,
        after: row.get(5)?,
        undone_at: row
            .get::<_, Option<u64>>(6)?
            .map(|secs| UNIX_EPOCH + Duration::from_secs(secs)),
    })
}

/// Why `client` may make no change at `now`: the day's limit is checked first, as it lasts longer.
fn over_limit(tx: &Transaction, client: &str, now: SystemTime) -> Result<Option<ChangeRefused>> {
    let retry_at = |window: Duration, limit: usize| -> Result<Option<SystemTime>> {
        let (count, oldest): (usize, Option<u64>) = tx.query_row(
            "SELECT COUNT(*), MIN(at) FROM agent_changes WHERE client = ?1 AND at > ?2",
            params![client, unix_seconds(now - window)],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        Ok((count >= limit).then(|| UNIX_EPOCH + Duration::from_secs(oldest.unwrap_or_default()) + window))
    };
    if let Some(retry_at) = retry_at(DAY, AGENT_CHANGES_PER_DAY)? {
        return Ok(Some(ChangeRefused::DayLimit { retry_at }));
    }
    Ok(retry_at(MINUTE, AGENT_CHANGES_PER_MINUTE)?.map(|retry_at| ChangeRefused::MinuteLimit { retry_at }))
}

fn undo_of(row: &Row) -> rusqlite::Result<Undo> {
    let reverse: String = row.get(12)?;
    Ok(Undo {
        account: AccountId(row.get(13)?),
        queued: row.get(0)?,
        reverse: match reverse.as_str() {
            "queue" => Reverse::Queue(queued(row)?),
            "nothing" => Reverse::Nothing,
            _ => Reverse::Impossible,
        },
    })
}
