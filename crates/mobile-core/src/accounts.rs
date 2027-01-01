//! An account in Settings: who it sends as, where it signs in, its photo, and what goes when it is removed.

use engine::AccountId;
use mail_service::account;

use crate::filing::cannot;
use crate::sync::{account_in, check};
use crate::{MailError, MailStore, Servers, count};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";

/// An account as its own screen shows it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AccountDetails {
    pub id: u64,
    /// The name others see; empty when its mail names only the address.
    pub name: String,
    pub email: String,
    pub servers: Servers,
}

/// What is only on this phone, and goes with an account that is removed. Its mail on the server stays, and so do
/// contacts and keys.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AccountRemoval {
    /// Messages being written that the server's Drafts doesn't have.
    pub drafts: u64,
    /// Messages that wait to be sent, now or at their time.
    pub to_send: u64,
}

#[uniffi::export]
impl MailStore {
    pub fn account_details(&self, account: u64) -> Result<AccountDetails, MailError> {
        let account = self.account(AccountId(account))?;
        let identity = account.identities.default_identity();
        Ok(AccountDetails {
            id: account.id.0,
            name: identity.name.unwrap_or_default(),
            email: identity.email,
            servers: Servers::of(&account),
        })
    }

    /// Has `account` send its mail as `name`, or as its address when `name` is blank.
    pub fn rename_account(&self, account: u64, name: &str) -> Result<(), MailError> {
        let mut store = self.lock();
        let mut account = account_in(&store, AccountId(account))?;
        account::rename(&mut account, name);
        Ok(store.save_account(&account)?)
    }

    /// Signs in to both of `servers` with `password`, new or as it was, then has `account` use them; the app keeps the
    /// password then. Elsewhere or as someone else, the account starts without the mail it had here, and gives the
    /// ids of that mail's notices, for the app to take away. The account's sync is stopped first, and started again
    /// after.
    pub fn change_servers(
        &self,
        account: u64,
        password: &str,
        servers: Servers,
    ) -> Result<Vec<u64>, MailError> {
        let mut changed = self.account(AccountId(account))?;
        servers.clone().apply_to(&mut changed);
        check(&changed, password)?;
        self.keep_servers(AccountId(account), servers)
    }

    /// The PNG `account` is drawn with, if it has one.
    pub fn account_photo(&self, account: u64) -> Result<Option<Vec<u8>>, MailError> {
        Ok(self.lock().account_photo(AccountId(account))?)
    }

    /// Draws `account` with `png`, a small square the app cropped, or without a photo.
    pub fn set_account_photo(&self, account: u64, png: Option<Vec<u8>>) -> Result<(), MailError> {
        let png = match png {
            Some(png) if !png.starts_with(PNG) => {
                return Err(cannot("Merle can't use this picture. Pick another one."));
            }
            png => png,
        };
        let mut store = self.lock();
        let account = account_in(&store, AccountId(account))?;
        Ok(store.set_account_photo(account.id, png.as_deref())?)
    }

    /// What [`MailStore::remove_account`] would delete for good, to say so first.
    pub fn account_removal(&self, account: u64) -> Result<AccountRemoval, MailError> {
        let (account, store) = (AccountId(account), self.lock());
        Ok(AccountRemoval {
            drafts: count(store.count_drafts_kept_here(account)?),
            to_send: count(store.count_drafts_to_send(account)?),
        })
    }
}

impl MailStore {
    /// Has `account` use `servers`, which took its password. What was done here that the old server wasn't told of yet
    /// is dropped with its mail when the account moves, as on the desktop.
    fn keep_servers(&self, account: AccountId, servers: Servers) -> Result<Vec<u64>, MailError> {
        // Held to the end: a sync that starts now waits, and reads the new servers.
        let syncing = self.shared.syncing.lock();
        let mut store = self.lock();
        let before = account_in(&store, account)?;
        let mut changed = before.clone();
        servers.apply_to(&mut changed);
        let moves = !before.same_login(&changed);
        if moves && syncing.contains(&account) {
            return Err(cannot(
                "Merle is still getting this account's mail. Try again in a moment.",
            ));
        }
        account::replace(&mut store, &before, &mut changed)?;
        // The account has moved whatever becomes of its notices, whose mail nothing finds any more.
        Ok(match moves {
            true => self.shared.notices.forget(account).unwrap_or_default(),
            false => Vec::new(),
        })
    }
}

#[cfg(all(test, feature = "sample"))]
mod tests {
    use std::sync::Arc;
    use std::time::{Duration, SystemTime};

    use super::*;
    use crate::notices::News;
    use crate::sync::Busy;
    use crate::testing::{Received, empty_inbox};

    impl Received {
        fn servers(&self) -> Servers {
            self.store.account_details(self.account()).unwrap().servers
        }

        /// A notice of an email in the Inbox, and its id.
        fn told(&self) -> u64 {
            self.store.set_notices_on(true).unwrap();
            self.arrive(1, "Hello");
            let news = News {
                arrived: Some((AccountId(self.account()), None)),
                ..News::default()
            };
            let store = self.store.lock();
            let told = self
                .store
                .shared
                .notices
                .tell(&store, SystemTime::now(), Some(&news));
            told.unwrap().raise[0].id
        }
    }

    #[test]
    fn an_account_moved_to_another_server_keeps_nothing_of_the_old_ones_mail() {
        let phone = empty_inbox();
        let account = phone.account();
        phone.store.rename_account(account, "Bea").unwrap();
        let notice = phone.told();
        let elsewhere = Servers {
            imap_host: "imap.example.net".to_owned(),
            ..phone.servers()
        };
        let withdrawn = phone
            .store
            .keep_servers(AccountId(account), elsewhere.clone())
            .unwrap();
        assert_eq!(withdrawn, [notice]);
        assert_eq!(phone.store.folders().unwrap(), []);
        let details = phone.store.account_details(account).unwrap();
        assert_eq!(
            (details.name.as_str(), details.email.as_str(), details.servers),
            ("Bea", "bea@example.org", elsewhere)
        );
        // The new server numbers its folders and mail as the old one did, and what comes there is news.
        let kept = std::fs::read_to_string(phone.directory.path().join("notifications")).unwrap();
        assert_eq!(kept.lines().count(), 2, "{kept}");
    }

    #[test]
    fn an_account_moves_though_its_notices_cannot_be_written_down_and_they_go_later() {
        let phone = empty_inbox();
        let account = AccountId(phone.account());
        let notice = phone.told();
        let blocked = phone.directory.path().join("notifications.new");
        std::fs::create_dir(&blocked).unwrap();
        let elsewhere = Servers {
            imap_host: "imap.example.net".to_owned(),
            ..phone.servers()
        };
        let withdrawn = phone.store.keep_servers(account, elsewhere.clone()).unwrap();
        assert_eq!((withdrawn, phone.servers()), (Vec::new(), elsewhere));
        std::fs::remove_dir(&blocked).unwrap();
        assert_eq!(phone.store.set_in_front(true, "UTC").unwrap(), [notice]);
    }

    #[test]
    fn another_user_of_the_same_server_starts_without_mail_too() {
        let phone = empty_inbox();
        let servers = Servers {
            username: "nora@example.org".to_owned(),
            ..phone.servers()
        };
        phone
            .store
            .keep_servers(AccountId(phone.account()), servers)
            .unwrap();
        assert_eq!(phone.store.folders().unwrap(), []);
    }

    #[test]
    fn an_account_with_another_smtp_server_keeps_its_mail_and_notices() {
        let phone = empty_inbox();
        let account = AccountId(phone.account());
        phone.told();
        let folders = phone.store.folders().unwrap();
        let servers = Servers {
            smtp_host: "smtp.example.net".to_owned(),
            smtp_port: 587,
            smtp_starttls: true,
            ..phone.servers()
        };
        // Even while it syncs, as that goes on at the same place.
        let _busy = Busy::with(&phone.store.shared.syncing, account);
        assert_eq!(
            phone.store.keep_servers(account, servers.clone()).unwrap(),
            [0; 0]
        );
        assert_eq!(phone.store.folders().unwrap(), folders);
        assert_eq!(phone.servers(), servers);
    }

    #[test]
    fn an_account_that_still_syncs_does_not_move_and_a_sync_waits_for_one_that_moves() {
        let mut phone = empty_inbox();
        let account = AccountId(phone.account());
        let before = phone.servers();
        let elsewhere = Servers {
            imap_host: "imap.example.net".to_owned(),
            ..before.clone()
        };
        // One that another store of this process runs counts too.
        let busy = Busy::with(&phone.beside().shared.syncing, account);
        let refused = phone.store.keep_servers(account, elsewhere.clone());
        assert!(matches!(refused, Err(MailError::CannotDo { .. })), "{refused:?}");
        assert_eq!(phone.servers(), before);
        drop(busy);
        phone.store.keep_servers(account, elsewhere).unwrap();
        phone.restart();

        let store = Arc::new(phone.store);
        let moving = store.shared.syncing.lock();
        let syncing = store.clone();
        let sync = std::thread::spawn(move || Busy::with(&syncing.shared.syncing, account));
        std::thread::sleep(Duration::from_millis(100));
        assert!(!sync.is_finished());
        drop(moving);
        sync.join().unwrap();
    }

    #[test]
    fn servers_that_cannot_be_reached_change_nothing_and_the_password_is_said_nowhere() {
        let phone = empty_inbox();
        let account = phone.account();
        let before = phone.store.account_details(account).unwrap();
        let closed = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let away = Servers {
            imap_host: fixture::HOST.to_owned(),
            imap_port: closed,
            ..before.servers.clone()
        };
        let password = "correct-horse-battery";
        let error = phone.store.change_servers(account, password, away).unwrap_err();
        assert!(matches!(error, MailError::Unreachable { .. }), "{error:?}");
        assert!(!format!("{error} {error:?}").contains(password));
        assert_eq!(phone.store.account_details(account).unwrap(), before);
        assert_eq!(phone.store.folders().unwrap().len(), 6);
        for file in std::fs::read_dir(phone.directory.path()).unwrap() {
            let kept = std::fs::read(file.unwrap().path()).unwrap();
            assert!(
                !kept
                    .windows(password.len())
                    .any(|part| part == password.as_bytes())
            );
        }
    }

    #[test]
    fn removing_an_account_takes_its_notices_away() {
        let phone = empty_inbox();
        let notice = phone.told();
        assert_eq!(phone.store.remove_account(phone.account()).unwrap(), [notice]);
        assert_eq!(phone.store.set_in_front(true, "UTC").unwrap(), [0; 0]);
    }
}
