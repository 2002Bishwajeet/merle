//! Where a profile keeps its mail: the encrypted database and its key, the account passwords,
//! the certificates TLS trusts, and how accounts log in to submit mail.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use engine::autoconfig::Net;
use engine::oauth::Client;
use engine::{Credential, Provider};
use keyring_core::CredentialStore;
use mail_pgp::{HttpsKeys, KeyClient};
use mail_smtp::{Smtp, SmtpServer};
use mail_store::{Key, KeySource as _, KeyringKey, Store};
use rustls::ClientConfig;

use crate::autoconfig::{HttpNet, Offline};

pub use mail_store::HOME_VARIABLE;
use mail_store::{DATABASE, KEYRING_SERVICE, PROFILE, password_login, profile_directory};

pub struct Profile {
    pub database: PathBuf,
    pub key: Key,
    pub passwords: Passwords,
    pub tls: Arc<ClientConfig>,
    /// Logs in to an SMTP server with an account's password or OAuth grant.
    pub smtp: fn(&SmtpServer, &Credential) -> engine::Result<Smtp>,
    /// The OAuth client each provider's accounts sign in with, if this build has one.
    pub oauth: Arc<dyn Fn(Provider) -> Option<Client> + Send + Sync>,
    /// Where account setup looks up an address's server.
    pub autoconfig: Arc<dyn Net>,
    /// Where recipients' OpenPGP keys are looked up.
    pub keys: Arc<dyn KeyClient + Send + Sync>,
}

impl Profile {
    /// The user's profile: the database in the platform's data directory (or `$RUST_MAIL_HOME`),
    /// its key and the account passwords in the OS keyring, and TLS that trusts the web's root
    /// certificates.
    pub fn user() -> Result<Profile, String> {
        let directory = profile_directory().ok_or("There is no data directory to keep mail in.")?;
        std::fs::create_dir_all(&directory).map_err(|error| format!("{}: {error}", directory.display()))?;
        let database = directory.join(DATABASE);
        let keys = KeyringKey::new(PROFILE);
        Store::open_with(&database, &keys).map_err(|error| error.to_string())?;
        let key = keys.key().map_err(|error| error.to_string())?;
        keyring::Entry::store_status()
            .as_ref()
            .map_err(|error| format!("The system keyring is unavailable: {error}"))?;
        let passwords = keyring_core::get_default_store().ok_or("The system keyring is unavailable.")?;
        Ok(Profile {
            database,
            key,
            passwords: Passwords(passwords),
            tls: imap::web_tls(),
            smtp: Smtp::new,
            oauth: Arc::new(Provider::client),
            autoconfig: Arc::new(HttpNet::new()),
            keys: Arc::new(HttpsKeys::default()),
        })
    }

    /// A profile in `directory` for tests and scripted runs: a fixed database key, passwords
    /// kept in memory only, and no OAuth clients, autoconfig or key lookups.
    pub fn scratch(directory: &Path) -> Profile {
        let passwords: Arc<CredentialStore> =
            keyring_core::mock::Store::new().expect("the in-memory keyring always opens");
        Profile {
            database: directory.join(DATABASE),
            key: Key::from_bytes([0x5a; 32]),
            passwords: Passwords(passwords),
            tls: imap::web_tls(),
            smtp: Smtp::new,
            oauth: Arc::new(|_| None),
            autoconfig: Arc::new(Offline),
            keys: Arc::new(Offline),
        }
    }
}

/// Account passwords in a keyring, by login: every profile shares the OS keyring, and account
/// ids are only unique within one profile.
#[derive(Clone)]
pub struct Passwords(Arc<CredentialStore>);

impl Passwords {
    pub fn get(&self, host: &str, username: &str) -> Option<String> {
        self.entry(host, username).ok()?.get_password().ok()
    }

    pub fn set(&self, host: &str, username: &str, password: &str) -> Result<(), String> {
        self.entry(host, username)
            .and_then(|entry| entry.set_password(password))
            .map_err(|error| format!("The keyring didn't save the password: {error}"))
    }

    pub fn delete(&self, host: &str, username: &str) -> Result<(), String> {
        match self
            .entry(host, username)
            .and_then(|entry| entry.delete_credential())
        {
            Ok(()) | Err(keyring_core::Error::NoEntry) => Ok(()),
            Err(error) => Err(format!("The keyring didn't remove the password: {error}")),
        }
    }

    fn entry(&self, host: &str, username: &str) -> keyring_core::Result<keyring_core::Entry> {
        keyring_core::Entry::new_in_store(&self.0, KEYRING_SERVICE, &password_login(host, username))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passwords_are_kept_per_login_whatever_the_account_id() {
        let directory = tempfile::tempdir().unwrap();
        let passwords = Profile::scratch(directory.path()).passwords;
        passwords.set("imap.example.org", "ada", "one").unwrap();
        passwords.set("imap.example.org", "grace", "two").unwrap();
        assert_eq!(
            (
                passwords.get("IMAP.example.org", "ada"),
                passwords.get("imap.example.org", "grace"),
                passwords.get("imap.example.com", "ada")
            ),
            (Some("one".to_owned()), Some("two".to_owned()), None)
        );
    }

    #[test]
    fn a_deleted_password_is_gone_and_deleting_it_again_is_fine() {
        let directory = tempfile::tempdir().unwrap();
        let passwords = Profile::scratch(directory.path()).passwords;
        passwords.set("imap.example.org", "ada", "one").unwrap();
        passwords.delete("imap.example.org", "ada").unwrap();
        assert_eq!(
            (
                passwords.get("imap.example.org", "ada"),
                passwords.delete("imap.example.org", "ada")
            ),
            (None, Ok(()))
        );
    }
}
