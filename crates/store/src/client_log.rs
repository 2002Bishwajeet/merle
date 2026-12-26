//! What the owner and their clients did on a server (docs/SECURITY-SERVER.md, LOG-2 to LOG-4).

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use engine::{AccountId, MailboxId};
use rusqlite::params;

use crate::{Result, Store};

/// One line of the client log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientAction {
    pub at: SystemTime,
    pub action: String,
    pub account: Option<AccountId>,
    pub mailbox: Option<MailboxId>,
    pub grant: Option<u64>,
    /// `ok`, or the kind of failure. Never what a mail server said, which can repeat a password.
    pub outcome: String,
    /// `cli` for the server's own command line, or an address.
    pub source: String,
    /// How many requests this stands for.
    pub count: u64,
}

impl Store {
    pub fn log_client_action(&mut self, action: &ClientAction) -> Result<()> {
        let at = action.at.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        self.conn.execute(
            "INSERT INTO client_log (at, action, account_id, mailbox_id, outcome, source, grant_id, count)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                at,
                action.action,
                action.account.map(|account| account.0),
                action.mailbox.map(|mailbox| mailbox.0),
                action.outcome,
                action.source,
                action.grant,
                action.count,
            ],
        )?;
        Ok(())
    }

    /// The id of the newest logged action, to tell whether anything was done since.
    pub fn client_log_end(&self) -> Result<u64> {
        let newest = "SELECT COALESCE(MAX(id), 0) FROM client_log";
        Ok(self.conn.query_row(newest, [], |row| row.get(0))?)
    }

    /// The newest `limit` logged actions, newest first.
    pub fn client_log(&self, limit: usize) -> Result<Vec<ClientAction>> {
        let mut stmt = self.conn.prepare(
            "SELECT at, action, account_id, mailbox_id, outcome, source, grant_id, count FROM client_log
             ORDER BY id DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map([limit], |row| {
            Ok(ClientAction {
                at: UNIX_EPOCH + Duration::from_secs(row.get(0)?),
                action: row.get(1)?,
                account: row.get::<_, Option<u64>>(2)?.map(AccountId),
                mailbox: row.get::<_, Option<u64>>(3)?.map(MailboxId),
                outcome: row.get(4)?,
                source: row.get(5)?,
                grant: row.get(6)?,
                count: row.get(7)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Deletes the actions logged over 365 days ago, the ones the log lets go of, and returns how many
    /// there were.
    pub fn forget_old_client_actions(&mut self) -> Result<usize> {
        let sql = "DELETE FROM client_log WHERE at <= unixepoch() - 365 * 86400";
        Ok(self.conn.execute(sql, [])?)
    }
}
