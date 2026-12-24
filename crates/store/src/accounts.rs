//! What the app keeps about an account beside its servers: its photo, and since when it fails.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use engine::AccountId;
use rusqlite::{OptionalExtension as _, params};

use crate::{Result, Store};

impl Store {
    /// The PNG `account` is drawn with, if it has one.
    pub fn account_photo(&self, account: AccountId) -> Result<Option<Vec<u8>>> {
        let photo = self
            .conn
            .query_row("SELECT photo FROM accounts WHERE id = ?1", [account.0], |row| {
                row.get(0)
            })
            .optional()?;
        Ok(photo.flatten())
    }

    /// Keeps `png` as `account`'s photo, or none. It goes with the account.
    pub fn set_account_photo(&mut self, account: AccountId, png: Option<&[u8]>) -> Result<()> {
        self.conn.execute(
            "UPDATE accounts SET photo = ?2 WHERE id = ?1",
            params![account.0, png],
        )?;
        Ok(())
    }

    /// When `account`'s sync first failed after it last worked, or `None` while it works.
    pub fn failing_since(&self, account: AccountId) -> Result<Option<SystemTime>> {
        let seconds: Option<Option<u64>> = self
            .conn
            .query_row(
                "SELECT failing_since FROM accounts WHERE id = ?1",
                [account.0],
                |row| row.get(0),
            )
            .optional()?;
        Ok(seconds.flatten().map(|s| UNIX_EPOCH + Duration::from_secs(s)))
    }

    pub fn set_failing_since(&mut self, account: AccountId, since: Option<SystemTime>) -> Result<()> {
        let seconds = since.map(|at| at.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()));
        self.conn.execute(
            "UPDATE accounts SET failing_since = ?2 WHERE id = ?1",
            params![account.0, seconds],
        )?;
        Ok(())
    }
}
