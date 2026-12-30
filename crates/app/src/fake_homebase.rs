//! Homebase identities for tests and scripted runs. What each does is in its name, and a login is that name,
//! so no login or key of a real one is ever used.

use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use engine::oauth::Loopback;
use engine::{Address, Identity, Secret};
use mail_mime::Draft;
use mail_pgp::testing::TestKey;
use mail_pgp::{Protection, protect};
use mail_service::homebase::{AppPassword, Approval, Error, Homebase, Keyring, Mailbox, Mode};
use mail_store::{Key, Store};

use crate::openpgp::Keys;

/// An identity with an encrypted mailbox that has had two keys.
pub(crate) const FRODO: &str = "frodo.example.com";
/// [`FRODO`] after its mailbox got a third key.
pub(crate) const REPLACED: &str = "replaced.example.com";
/// [`FRODO`], whose browser never comes back.
pub(crate) const WAITS: &str = "waits.example.com";
/// [`FRODO`], which doesn't revoke app passwords.
pub(crate) const KEEPS: &str = "keeps.example.com";
/// [`FRODO`], which takes a while to revoke app passwords.
pub(crate) const SLOW: &str = "slow.example.com";
/// [`REPLACED`], once Merle is approved there again.
pub(crate) const FORGOT: &str = "forgot.example.com";
/// A mailbox that isn't encrypted and has no keys.
pub(crate) const STANDARD: &str = "standard.example.com";

/// One whose owner declines.
pub(crate) const DECLINES: &str = "declines.example.com";
/// One where email isn't set up.
pub(crate) const NO_EMAIL: &str = "no-email.example.com";
/// One that can't be reached.
pub(crate) const OFFLINE: &str = "offline.example.com";

pub(crate) const PASSWORD_ID: &str = "7/a";
pub(crate) const PASSWORD_LABEL: &str = "Merle on Bag End";

pub(crate) struct FakeHomebase {
    address: String,
    password: String,
    /// The oldest first; the last came after the mailbox was set up.
    keys: [TestKey; 3],
    asked: Mutex<Vec<String>>,
}

impl FakeHomebase {
    /// Every identity's mailbox has this `address`, and its app passwords are `password`.
    pub(crate) fn new(address: &str, password: &str) -> Self {
        Self {
            address: address.into(),
            password: password.into(),
            keys: std::array::from_fn(|_| TestKey::new(&[address])),
            asked: Mutex::default(),
        }
    }

    /// What was asked since the last time, but for what a mailbox holds.
    #[cfg(test)]
    pub(crate) fn asked(&self) -> Vec<String> {
        std::mem::take(&mut self.asked.lock().unwrap_or_else(PoisonError::into_inner))
    }

    fn note(&self, asked: String) {
        let mut noted = self.asked.lock().unwrap_or_else(PoisonError::into_inner);
        noted.push(asked);
    }

    /// Mail to the mailbox, encrypted to its key number `key`.
    pub(crate) fn mail_to(&self, key: usize) -> Result<Vec<u8>, String> {
        let directory = tempfile::tempdir().map_err(|error| error.to_string())?;
        let root = Key::from_bytes([1; 32]);
        let mut store =
            Store::open(&directory.path().join("mail.db"), &root).map_err(|error| error.to_string())?;
        let sam = "sam@example.org";
        TestKey::new(&[sam]).save(&mut Keys(&mut store));
        let draft = Draft {
            to: vec![Address {
                name: None,
                email: self.address.clone(),
            }],
            subject: "The spare key".into(),
            text: "It is under the third flowerpot from the left.".into(),
            ..Draft::new(&Identity {
                name: Some("Sam Gamgee".into()),
                email: sam.into(),
                reply_to: None,
                signature: String::new(),
            })
        };
        let keys = [(self.address.clone(), self.keys[key].public_key())];
        protect(&draft, Protection::Encrypt, &keys, &Keys(&mut store)).map_err(|error| error.to_string())
    }
}

impl Homebase for FakeHomebase {
    fn approve(&self, identity: &str, _: &str) -> Result<Approval, Error> {
        self.note(format!("approve {identity}"));
        match identity {
            OFFLINE => return Err(Error::Network("connection refused".into())),
            FRODO | REPLACED | WAITS | KEEPS | SLOW | FORGOT | STANDARD | DECLINES | NO_EMAIL => {}
            _ => return Err(Error::NotAnIdentity),
        }
        let canceller = Loopback::open("localhost")?.canceller();
        let (name, cancelled) = (identity.to_owned(), canceller.clone());
        Ok(Approval {
            url: format!("https://{identity}/approve"),
            canceller,
            finish: Box::new(move || {
                while name == WAITS && !cancelled.is_cancelled() {
                    std::thread::sleep(Duration::from_millis(5));
                }
                match name.as_str() {
                    WAITS | DECLINES => Err(Error::Declined),
                    FORGOT => Ok(REPLACED.into()),
                    name => Ok(name.into()),
                }
            }),
        })
    }

    fn mailbox(&self, login: &Secret) -> Result<Mailbox, Error> {
        let (mode, keys) = match login.expose() {
            NO_EMAIL => return Err(Error::EmailNotSetUp),
            FORGOT => return Err(Error::SignInAgain),
            STANDARD => (Mode::Standard, 0),
            REPLACED => (Mode::Encrypted, 3),
            _ => (Mode::Encrypted, 2),
        };
        let keyrings = self.keys[..keys].iter().enumerate().map(|(at, key)| Keyring {
            fingerprint: key.public_key().fingerprint().0,
            secret_key: key.to_armored().into(),
            is_current: at + 1 == keys,
        });
        Ok(Mailbox {
            address: self.address.clone(),
            mode,
            keyrings: keyrings.collect(),
        })
    }

    fn make_app_password(&self, _: &Secret, address: &str, _: &str) -> Result<AppPassword, Error> {
        self.note(format!("password for {address}"));
        Ok(AppPassword {
            id: PASSWORD_ID.into(),
            label: PASSWORD_LABEL.into(),
            secret: self.password.as_str().into(),
        })
    }

    fn revoke_app_password(&self, login: &Secret, id: &str) -> Result<(), Error> {
        if login.expose() == SLOW {
            std::thread::sleep(Duration::from_millis(200));
        }
        self.note(format!("revoke {id}"));
        match login.expose() {
            KEEPS => Err(Error::Network("connection refused".into())),
            FORGOT => Err(Error::SignInAgain),
            _ => Ok(()),
        }
    }
}
