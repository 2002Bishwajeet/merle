//! What Merle keeps about an account beside its servers: its photo, and since when and why it fails.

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

    /// `None` also forgets a refused sign-in: the account works.
    pub fn set_failing_since(&mut self, account: AccountId, since: Option<SystemTime>) -> Result<()> {
        let seconds = since.map(|at| at.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()));
        self.conn.execute(
            "UPDATE accounts SET failing_since = ?2, login_refused = login_refused AND ?2 IS NOT NULL
             WHERE id = ?1",
            params![account.0, seconds],
        )?;
        Ok(())
    }

    /// Whether `account` needs signing in again before it can work.
    pub fn login_refused(&self, account: AccountId) -> Result<bool> {
        let refused = self
            .conn
            .query_row(
                "SELECT login_refused FROM accounts WHERE id = ?1",
                [account.0],
                |row| row.get(0),
            )
            .optional()?;
        Ok(refused.unwrap_or_default())
    }

    /// Keeps that `account`'s server refused how it signs in.
    pub fn set_login_refused(&mut self, account: AccountId) -> Result<()> {
        self.conn
            .execute("UPDATE accounts SET login_refused = 1 WHERE id = ?1", [account.0])?;
        Ok(())
    }
}
