//! Where a profile keeps its mail: the encrypted database and its key, the account passwords,
//! the certificates TLS trusts, and how accounts log in to submit mail.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use engine::autoconfig::Net;
use engine::oauth::Client;
use engine::{Credential, Provider};
use mail_pgp::{HttpsKeys, KeyClient};
use mail_service::autoconfig::HttpNet;
use mail_service::homebase::{Homebase, Online};
use mail_smtp::{Smtp, SmtpServer};
use mail_store::{Backend, DATABASE, Key, OpenedProfile, open_profile, profile_directory};
use rustls::ClientConfig;

use crate::autoconfig::Offline;
use crate::google::Google;
use crate::gravatar::Gravatar;

pub use mail_store::{HOME_VARIABLE, Passwords};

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
    /// How a Homebase identity is asked for its mailbox.
    pub homebase: Arc<dyn Homebase>,
    /// Where the user's own photo is looked up when they ask.
    pub(crate) gravatar: Gravatar,
    /// Where the photo and the name of an account signed in with Google come from.
    pub(crate) google: Google,
}

impl Profile {
    /// The user's profile: the database in the platform's data directory (or `$RUST_MAIL_HOME`),
    /// its key and the account passwords in the OS keyring, and TLS that trusts the web's root
    /// certificates.
    pub fn user() -> Result<Profile, String> {
        let (OpenedProfile { database, key, .. }, passwords) =
            open_profile(profile_directory(), Backend::Keyring, true).map_err(|error| error.to_string())?;
        Ok(Profile {
            database,
            key,
            passwords: passwords.map_err(|error| error.to_string())?,
            tls: imap::web_tls(),
            smtp: Smtp::new,
            oauth: Arc::new(Provider::client),
            autoconfig: Arc::new(HttpNet::new()),
            keys: Arc::new(HttpsKeys::default()),
            homebase: Arc::new(Online),
            gravatar: Gravatar::default(),
            google: Google::default(),
        })
    }

    /// A profile in `directory` for tests and scripted runs: a fixed database key, passwords
    /// kept in memory only, and no OAuth clients, autoconfig, key, Homebase or photo lookups.
    pub fn scratch(directory: &Path) -> Profile {
        Profile {
            database: directory.join(DATABASE),
            key: Key::from_bytes([0x5a; 32]),
            passwords: Passwords::in_memory(),
            tls: imap::web_tls(),
            #[cfg(not(test))]
            smtp: Smtp::new,
            #[cfg(test)]
            smtp: crate::fake_smtp::connect,
            oauth: Arc::new(|_| None),
            autoconfig: Arc::new(Offline),
            keys: Arc::new(Offline),
            homebase: Arc::new(Offline),
            gravatar: Gravatar::offline(),
            google: Google::offline(),
        }
    }
}
