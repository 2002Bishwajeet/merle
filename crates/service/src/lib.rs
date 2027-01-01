//! The account service, shared by the app, the MCP server and whatever else runs accounts without
//! a UI: a [`Worker`] for each account that syncs it, downloads its bodies and attachments and
//! sends its mail, each on a connection and a store connection of its own. What becomes of the
//! work comes back as [`Report`]s.

pub mod account;
pub mod approval;
pub mod autoconfig;
pub mod avatar;
pub mod compose;
pub mod contacts;
pub mod correspondents;
pub mod dav;
pub mod diagnostics;
mod download;
mod fetch;
pub mod homebase;
mod inbox;
pub mod keyring;
pub mod later;
pub mod meeting;
pub mod notice;
pub mod openpgp;
mod outbox;
pub mod rules;
#[cfg(not(any(target_os = "ios", target_os = "android")))]
mod senders;
pub mod smime;
#[cfg(test)]
mod tests;
pub mod trust;
pub mod unsubscribe;
mod worker;

pub use download::{Download, Downloads, Transfer, kept, put_in_place, staged, stream_to_file, write_kept};
pub use fetch::{NotFetched, fetch_missing, stream_part};
pub use inbox::run_rules_now;
pub use outbox::{NotSent, Sending, SmtpLogin, draft_save, wait_for_rounds};
#[cfg(feature = "testing")]
pub use worker::next_page;
pub use worker::{
    BATCH_PAUSE, IDLE_STORE, Login, Report, Status, Stopped, Worker, next_page_on, runtime, wait_for,
};

/// Why a message can't be protected as its draft asks, worded to follow "Couldn't send …:".
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Unprotected {
    #[error("there's no key to encrypt to {0}")]
    NoPublicKey(String),
    #[error("there's no key of yours for {0} that can be used now")]
    NoSecretKey(String),
    #[error("one of the keys can't encrypt")]
    NoEncryptionSubkey,
    #[error("there's no certificate to encrypt to {0}")]
    NoCertificate(String),
    #[error(transparent)]
    OpenPgp(mail_pgp::Error),
    #[error(transparent)]
    Smime(mail_smime::Error),
}

impl From<mail_pgp::Error> for Unprotected {
    fn from(error: mail_pgp::Error) -> Self {
        match error {
            mail_pgp::Error::NoPublicKey(email) => Self::NoPublicKey(email),
            mail_pgp::Error::NoSecretKey(email) => Self::NoSecretKey(email),
            mail_pgp::Error::NoEncryptionSubkey(_) => Self::NoEncryptionSubkey,
            other => Self::OpenPgp(other),
        }
    }
}

impl From<mail_smime::Error> for Unprotected {
    fn from(error: mail_smime::Error) -> Self {
        match error {
            mail_smime::Error::NoCertificate(email) => Self::NoCertificate(email),
            other => Self::Smime(other),
        }
    }
}
