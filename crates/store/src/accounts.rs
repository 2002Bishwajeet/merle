//! What Merle keeps about an account beside its servers: its photo and where that comes from, what
//! Gravatar has for it, and since when and why it fails.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use engine::AccountId;
use rusqlite::{OptionalExtension as _, params};

use crate::messages::unix_seconds;
use crate::{Result, Store};

/// How long after Google was asked for a photo it is asked again.
const ASK_GOOGLE_EVERY: u64 = 24 * 60 * 60;

/// What gravatar.com last said about an address: the picture it has, as the PNG kept of it, or none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GravatarAnswer {
    pub address: String,
    pub png: Option<Vec<u8>>,
}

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

    /// Keeps `png` as the photo the user chose for `account`, or the choice to have none. It goes with
    /// the account.
    pub fn set_account_photo(&mut self, account: AccountId, png: Option<&[u8]>) -> Result<()> {
        self.conn.execute(
            "UPDATE accounts SET photo = ?2, photo_chosen = TRUE WHERE id = ?1",
            params![account.0, png],
        )?;
        Ok(())
    }

    /// Keeps `png`, from Google, as `account`'s photo, unless the user chose one or none and doesn't want
    /// it `instead`. Whether it was kept.
    pub fn set_google_photo(&mut self, account: AccountId, png: &[u8], instead: bool) -> Result<bool> {
        let kept = self.conn.execute(
            "UPDATE accounts SET photo = ?2, photo_chosen = FALSE WHERE id = ?1 AND (?3 OR NOT photo_chosen)",
            params![account.0, png, instead],
        )?;
        Ok(kept == 1)
    }

    /// Whether the user chose `account`'s photo, or chose to have none.
    pub fn photo_is_chosen(&self, account: AccountId) -> Result<bool> {
        self.account_flag("photo_chosen", account)
    }

    /// Whether Google gave Merle the permission to ask for `account`'s photo, as far as is known.
    pub fn may_ask_google(&self, account: AccountId) -> Result<bool> {
        self.account_flag("google_asked_at IS NOT NULL", account)
    }

    /// Whether Google may be asked again for `account`'s photo: it was a day ago, and the user chose none.
    pub fn google_photo_is_due(&self, account: AccountId, now: SystemTime) -> Result<bool> {
        let before = unix_seconds(now).saturating_sub(ASK_GOOGLE_EVERY);
        self.account_flag(
            &format!("NOT photo_chosen AND coalesce(google_asked_at <= {before}, FALSE)"),
            account,
        )
    }

    /// Whether `condition` holds for `account`; not for one that was removed.
    fn account_flag(&self, condition: &str, account: AccountId) -> Result<bool> {
        let sql = format!("SELECT {condition} FROM accounts WHERE id = ?1");
        let holds = self
            .conn
            .query_row(&sql, [account.0], |row| row.get(0))
            .optional()?;
        Ok(holds.unwrap_or(false))
    }

    /// Records when Google was asked for `account`'s photo, or `None` when it refuses the permission.
    pub fn set_google_asked(&mut self, account: AccountId, at: Option<SystemTime>) -> Result<()> {
        self.conn.execute(
            "UPDATE accounts SET google_asked_at = ?2 WHERE id = ?1",
            params![account.0, at.map(unix_seconds)],
        )?;
        Ok(())
    }

    /// Whether the name Google has was offered for `account`'s empty one, so an empty one is the user's choice.
    pub fn google_name_offered(&self, account: AccountId) -> Result<bool> {
        self.account_flag("google_name_offered", account)
    }

    pub fn set_google_name_offered(&mut self, account: AccountId) -> Result<()> {
        self.conn.execute(
            "UPDATE accounts SET google_name_offered = TRUE WHERE id = ?1",
            [account.0],
        )?;
        Ok(())
    }

    /// Whether the user said no thanks to the offer of a photo for `account`.
    pub fn photo_offer_declined(&self, account: AccountId) -> Result<bool> {
        self.account_flag("photo_offer_declined", account)
    }

    /// Stops offering a photo for `account`, for good.
    pub fn decline_photo_offer(&mut self, account: AccountId) -> Result<()> {
        self.conn.execute(
            "UPDATE accounts SET photo_offer_declined = TRUE WHERE id = ?1",
            [account.0],
        )?;
        Ok(())
    }

    /// What gravatar.com last answered for `account`, or `None` while it was never asked.
    pub fn gravatar_answer(&self, account: AccountId) -> Result<Option<GravatarAnswer>> {
        let answer = self
            .conn
            .query_row(
                "SELECT gravatar_address, gravatar FROM accounts
                 WHERE id = ?1 AND gravatar_address IS NOT NULL",
                [account.0],
                |row| {
                    Ok(GravatarAnswer {
                        address: row.get(0)?,
                        png: row.get(1)?,
                    })
                },
            )
            .optional()?;
        Ok(answer)
    }

    pub fn set_gravatar_answer(&mut self, account: AccountId, answer: &GravatarAnswer) -> Result<()> {
        self.conn.execute(
            "UPDATE accounts SET gravatar_address = ?2, gravatar = ?3 WHERE id = ?1",
            params![account.0, answer.address, answer.png],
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{KeySource as _, TestKey, tests as store};

    #[test]
    fn a_photo_from_before_googles_counts_as_chosen() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("mail.db");
        let old = store::old_profile(&path, store::migrations_before("photo_chosen"));
        for (id, photo) in [(1, Some(b"png")), (2, None)] {
            old.execute(
                "INSERT INTO accounts (id, host, port, tls, username, photo) \
                 VALUES (?1, 'imap.example.org', 993, 'implicit', ?1, ?2)",
                params![id, photo],
            )
            .unwrap();
        }
        drop(old);
        let store = Store::open(&path, &TestKey.key().unwrap()).unwrap();
        let chosen = [1, 2].map(|id| store.photo_is_chosen(AccountId(id)).unwrap());
        assert_eq!(chosen, [true, false]);
    }

    #[test]
    fn an_account_google_was_asked_about_before_counts_as_offered_its_name() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("mail.db");
        let old = store::old_profile(&path, store::migrations_before("google_name_offered"));
        for (id, asked) in [(1, Some(1_796_925_600)), (2, None)] {
            old.execute(
                "INSERT INTO accounts (id, host, port, tls, username, google_asked_at) \
                 VALUES (?1, 'imap.example.org', 993, 'implicit', ?1, ?2)",
                params![id, asked],
            )
            .unwrap();
        }
        drop(old);
        let mut store = Store::open(&path, &TestKey.key().unwrap()).unwrap();
        let offered = |store: &Store| [1, 2].map(|id| store.google_name_offered(AccountId(id)).unwrap());
        let before = offered(&store);
        store.set_google_name_offered(AccountId(2)).unwrap();
        assert_eq!((before, offered(&store)), ([true, false], [true; 2]));
    }

    #[test]
    fn a_declined_photo_offer_is_kept_for_its_account_alone() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("mail.db");
        let old = store::old_profile(&path, store::migrations_before("photo_offer_declined"));
        for id in [1, 2] {
            old.execute(
                "INSERT INTO accounts (id, host, port, tls, username) \
                 VALUES (?1, 'imap.example.org', 993, 'implicit', ?1)",
                [id],
            )
            .unwrap();
        }
        drop(old);
        let mut store = Store::open(&path, &TestKey.key().unwrap()).unwrap();
        let declined = |store: &Store| [1, 2].map(|id| store.photo_offer_declined(AccountId(id)).unwrap());
        let before = declined(&store);
        store.decline_photo_offer(AccountId(2)).unwrap();
        drop(store);
        let store = Store::open(&path, &TestKey.key().unwrap()).unwrap();
        assert_eq!((before, declined(&store)), ([false; 2], [false, true]));
    }
}
