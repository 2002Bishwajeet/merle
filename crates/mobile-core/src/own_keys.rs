//! The user's own OpenPGP keys. A secret key leaves the store only as a backup under a passphrase, which nothing here
//! keeps.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::SystemTime;

use engine::Address;
use jiff::{Span, ZonedDateTime};
use mail_pgp::{Fingerprint, PublicKey};
use mail_service::keyring::{self, Backup, Certified, KeyState, KeyStep, OwnKey, OwnKeys, holds_secret_key};
use mail_service::openpgp::{Keys, own_keys};
use mail_service::smime::own_certificates;
use mail_store::Store;
use zeroize::Zeroizing;

use crate::filing::cannot;
use crate::protection::groups;
use crate::{MailError, MailStore, Person, count};

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum OwnKeyState {
    NoKey,
    /// Mail uses an S/MIME certificate instead.
    Certificate,
    /// A certificate that signs and can't encrypt.
    SigningCertificate,
    NotBackedUp,
    BackedUp,
    /// Within a month.
    Expires,
    SigningExpires,
    Expired,
    EncryptionExpired,
    SigningExpired,
    CannotEncrypt,
    CannotSign,
    Revoked,
    OtherAddress,
    Replaced,
}

/// What a key needs next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum OwnKeyStep {
    Make,
    BackUp,
    Extend,
}

/// An account and the key of its default identity, or another key of the user's.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct OwnKeyRow {
    /// The default identity of the account. None for any other key, one that mail from another identity uses
    /// included: `usage` says whether it is in use.
    pub owner: Option<Person>,
    pub key: Option<OwnKeyDetails>,
    pub state: OwnKeyState,
    /// The state in words: "Not backed up".
    pub words: String,
    /// The day that goes with the words: when it was backed up, expired or will expire.
    pub day: Option<SystemTime>,
    /// Whether mail uses the key: "In use".
    pub usage: String,
    /// What the state means and what to do.
    pub advice: String,
    pub next: Option<OwnKeyStep>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct OwnKeyDetails {
    /// What the other calls know it by.
    pub fingerprint: String,
    /// The fingerprint in fours, to compare.
    pub groups: Vec<String>,
    pub emails: Vec<String>,
    pub created: SystemTime,
    /// None when it never does.
    pub expires: Option<SystemTime>,
    pub backed_up: Option<SystemTime>,
}

/// What is lost when a key of the user's is deleted.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct KeyDeletion {
    /// The key it is about.
    pub fingerprint: String,
    /// Emails on this phone that no other key of the user's opens.
    pub emails: u64,
    /// Emails on this phone that don't say which key they need.
    pub unsure: u64,
    pub backed_up: bool,
    /// All of it in words, to ask with.
    pub words: String,
}

/// A backup of a key of the user's, for the app to save where the person picks.
#[derive(uniffi::Object)]
pub struct KeyBackup {
    mail: Arc<MailStore>,
    backup: Backup,
    name: String,
}

#[uniffi::export]
impl KeyBackup {
    /// The secret key as text, under the passphrase.
    pub fn armored(&self) -> String {
        self.backup.armored.clone()
    }

    /// What to call the file.
    pub fn file_name(&self) -> String {
        self.name.clone()
    }

    /// Records that the key is backed up. The app calls it once the text is where the person wanted it, and never
    /// before.
    pub fn saved(&self) -> Result<(), MailError> {
        Ok(self.backup.record(&mut self.mail.lock())?)
    }
}

#[uniffi::export]
impl MailStore {
    /// A row for each account, then one for each other key.
    pub fn own_keys(&self) -> Result<Vec<OwnKeyRow>, MailError> {
        let store = self.lock();
        let accounts = store.accounts()?;
        let identities = accounts.iter().flat_map(|account| account.identities.all());
        let addresses: Vec<String> = identities.map(|identity| identity.email).collect();
        let keys = own_keys(&store).map_err(keyring::Error::from)?;
        let mut backups = HashMap::new();
        for key in &keys {
            let fingerprint = key.fingerprint();
            if let Some(backup) = store.key_backup(&fingerprint.0)? {
                backups.insert(fingerprint, backup.at);
            }
        }
        let own = OwnKeys {
            keys: &keys,
            backups: &backups,
            addresses: &addresses,
            now: SystemTime::now(),
        };
        let rows = own.listed(&accounts, &own_certificates(&store)?).into_iter();
        Ok(rows.map(|own| row(&own, &backups)).collect())
    }

    /// Makes a key for the address `email` the user sends from, whose mail uses it from now on.
    pub fn make_key(&self, email: &str) -> Result<(), MailError> {
        let mut store = self.lock();
        let accounts = store.accounts()?;
        let mut sending = accounts.iter().filter_map(|of| of.identities.with_email(email));
        let owner: Option<Address> = sending.next().map(engine::Identity::address);
        let owner = owner.ok_or_else(|| cannot(&format!("No account sends from {email}.")))?;
        keyring::generate(&mut store, &owner)?;
        Ok(())
    }

    /// Has the key expire in so many `years`, or never. Its fingerprint stays the same.
    pub fn set_key_expiry(&self, fingerprint: String, years: Option<u32>) -> Result<(), MailError> {
        let until = years.map(in_years).transpose()?;
        Ok(keyring::set_expiry(
            &mut self.lock(),
            &Fingerprint(fingerprint),
            until,
        )?)
    }

    /// Has mail from the key's addresses use it rather than another key of the user's.
    pub fn put_key_first(&self, fingerprint: &str) -> Result<(), MailError> {
        Ok(self.lock().put_secret_key_first(fingerprint)?)
    }

    /// Keeps the armored secret key of the user's, without its `passphrase`, and gives its fingerprint. Mail goes on
    /// using the key it has until [`MailStore::put_key_first`]. It can take seconds.
    pub fn import_own_key(&self, armored: String, passphrase: String) -> Result<String, MailError> {
        let (armored, passphrase) = (Zeroizing::new(armored), Zeroizing::new(passphrase));
        if !holds_secret_key(&armored) {
            return Err(cannot(
                "That isn't a secret key. Paste the whole block, from its BEGIN line to its END line.",
            ));
        }
        let mut store = Store::open(&self.place.0, &self.place.1)?;
        let key = mail_pgp::import_secret_key(&armored, &passphrase, &mut Keys(&mut store));
        let key = key.map_err(|error| match error {
            mail_pgp::Error::OlderCopy => cannot(&error.to_string()),
            _ => {
                cannot("Couldn't import the key. Check its passphrase, and that it is an armored secret key.")
            }
        })?;
        Ok(key.fingerprint().0)
    }

    /// The public half of a key of the user's, armored, to give to anyone.
    pub fn own_public_key(&self, fingerprint: &str) -> Result<String, MailError> {
        let key = own_key(&self.lock(), fingerprint)?;
        Ok(key.to_armored().map_err(keyring::Error::from)?)
    }

    /// A copy of the secret key under `passphrase`. It counts as a backup once [`KeyBackup::saved`] says so. It can
    /// take seconds.
    pub fn back_up_key(
        self: Arc<Self>,
        fingerprint: &str,
        passphrase: String,
    ) -> Result<Arc<KeyBackup>, MailError> {
        let passphrase = Zeroizing::new(passphrase);
        if passphrase.is_empty() {
            return Err(cannot("Choose a passphrase to protect the file."));
        }
        let store = Store::open(&self.place.0, &self.place.1)?;
        let key = own_key(&store, fingerprint)?;
        let backup = keyring::back_up(&store, &key.fingerprint(), &passphrase)?;
        let called = key.emails().into_iter().next();
        let called = called.unwrap_or_else(|| fingerprint.to_owned());
        Ok(Arc::new(KeyBackup {
            mail: self,
            backup,
            name: format!("{called}-secret-key.asc"),
        }))
    }

    /// What is lost once the key is deleted, to ask before [`MailStore::delete_own_key`]. Both go through all mail on
    /// this phone, which can take a while.
    pub fn key_deletion(&self, fingerprint: &str) -> Result<KeyDeletion, MailError> {
        deletion(&Store::open(&self.place.0, &self.place.1)?, fingerprint)
    }

    /// Deletes a secret key of the user's for good, once the person agreed to lose what they were `shown`. Refused
    /// when it is more by now, or was about another key.
    pub fn delete_own_key(&self, fingerprint: &str, shown: &KeyDeletion) -> Result<(), MailError> {
        if shown.fingerprint != fingerprint {
            return Err(cannot(
                "That was about another key. Look again at what you would lose.",
            ));
        }
        let mut store = Store::open(&self.place.0, &self.place.1)?;
        let now = deletion(&store, fingerprint)?;
        if now.emails > shown.emails || now.unsure > shown.unsure {
            return Err(cannot(
                "More mail that needs this key has come since. Look again at what you would lose.",
            ));
        }
        store.remove_secret_key(fingerprint)?;
        Ok(())
    }
}

fn own_key(store: &Store, fingerprint: &str) -> Result<PublicKey, MailError> {
    let keys = own_keys(store).map_err(keyring::Error::from)?;
    let mut keys = keys.into_iter();
    keys.find(|key| key.fingerprint().0 == fingerprint)
        .ok_or_else(|| cannot("This key isn't on this phone anymore."))
}

fn deletion(store: &Store, fingerprint: &str) -> Result<KeyDeletion, MailError> {
    let key = own_key(store, fingerprint)?.fingerprint();
    let lost = keyring::mail_lost_without(store, &key)?;
    let backed_up = store.key_backup(fingerprint)?.is_some();
    let here = match lost.messages {
        0 => "No email on this phone needs this key alone.".to_owned(),
        1 => "1 email on this phone can only be read with this key.".to_owned(),
        emails => format!("{emails} emails on this phone can only be read with this key."),
    };
    let unsure = match lost.unsure {
        0 => "",
        1 => " 1 email doesn't say which key it needs.",
        emails => &format!(" {emails} emails don't say which key they need."),
    };
    let backup = match backed_up {
        true => "Only your backup can bring the key back.",
        false => "It was never backed up, so nothing can bring the key back.",
    };
    Ok(KeyDeletion {
        fingerprint: key.0,
        emails: count(lost.messages),
        unsure: count(lost.unsure),
        backed_up,
        words: format!(
            "{here}{unsure} There may be more on the server that this phone hasn't downloaded. {backup}"
        ),
    })
}

fn in_years(years: u32) -> Result<SystemTime, MailError> {
    let span = Span::new().try_years(years).ok();
    let until = span.and_then(|span| ZonedDateTime::now().checked_add(span).ok());
    until
        .and_then(|until| until.try_into().ok())
        .ok_or_else(|| cannot("Pick an earlier day."))
}

fn row(own: &OwnKey, backups: &HashMap<Fingerprint, SystemTime>) -> OwnKeyRow {
    let (state, words) = standing(own.state);
    let day = match own.state {
        KeyState::BackedUp(at) => Some(at),
        state => state.ends(),
    };
    OwnKeyRow {
        owner: own.owner.as_ref().map(|owner| Person::of(Some(owner))),
        key: own.key.map(|key| {
            let fingerprint = key.fingerprint();
            OwnKeyDetails {
                groups: groups(&fingerprint.0),
                emails: key.emails(),
                created: key.created(),
                expires: key.expires(SystemTime::now()),
                backed_up: backups.get(&fingerprint).copied(),
                fingerprint: fingerprint.0,
            }
        }),
        state,
        words: words.to_owned(),
        day,
        usage: usage(own.state).to_owned(),
        advice: advice(own).to_owned(),
        next: own.state.next().map(|step| match step {
            KeyStep::Create => OwnKeyStep::Make,
            KeyStep::BackUp => OwnKeyStep::BackUp,
            KeyStep::Extend => OwnKeyStep::Extend,
        }),
    }
}

fn standing(state: KeyState) -> (OwnKeyState, &'static str) {
    match state {
        KeyState::NoKey => (OwnKeyState::NoKey, "No key"),
        KeyState::Certificate(Certified::SignsAndEncrypts) => {
            (OwnKeyState::Certificate, "S/MIME certificate")
        }
        KeyState::Certificate(Certified::Signs) => {
            (OwnKeyState::SigningCertificate, "S/MIME certificate, signs only")
        }
        KeyState::NotBackedUp => (OwnKeyState::NotBackedUp, "Not backed up"),
        KeyState::BackedUp(_) => (OwnKeyState::BackedUp, "Backed up"),
        KeyState::Expires(_) => (OwnKeyState::Expires, "Expires"),
        KeyState::SigningExpires(_) => (OwnKeyState::SigningExpires, "Expires"),
        KeyState::Expired(_) => (OwnKeyState::Expired, "Expired"),
        KeyState::EncryptionExpired(_) => (OwnKeyState::EncryptionExpired, "Expired"),
        KeyState::SigningExpired(_) => (OwnKeyState::SigningExpired, "Expired"),
        KeyState::CannotEncrypt => (OwnKeyState::CannotEncrypt, "Can't encrypt"),
        KeyState::CannotSign => (OwnKeyState::CannotSign, "Can't sign"),
        KeyState::Revoked => (OwnKeyState::Revoked, "Revoked"),
        KeyState::OtherAddress => (OwnKeyState::OtherAddress, "Key for another address"),
        KeyState::Replaced => (OwnKeyState::Replaced, "Not in use"),
    }
}

fn usage(state: KeyState) -> &'static str {
    match state {
        KeyState::NotBackedUp
        | KeyState::BackedUp(_)
        | KeyState::Expires(_)
        | KeyState::SigningExpires(_) => "In use",
        KeyState::NoKey | KeyState::Certificate(_) | KeyState::Replaced => "Not in use",
        KeyState::OtherAddress => "For another address",
        KeyState::Expired(_) => "Expired",
        KeyState::EncryptionExpired(_) | KeyState::CannotEncrypt => "Can't encrypt",
        KeyState::SigningExpired(_) | KeyState::CannotSign => "Can't sign",
        KeyState::Revoked => "Revoked",
    }
}

fn advice(own: &OwnKey) -> &'static str {
    match (own.state, own.certificate) {
        (KeyState::NoKey, _) => {
            "With a key, people can send you mail only you can read, and check that yours is from you."
        }
        (KeyState::Certificate(Certified::SignsAndEncrypts), _) => {
            "Mail from this address is signed and encrypted with your S/MIME certificate. If you create a key, mail \
             uses the key instead."
        }
        (KeyState::Certificate(Certified::Signs), _) => {
            "Mail from this address is signed with your S/MIME certificate, but the certificate can't encrypt. If you \
             create a key, mail uses the key instead."
        }
        (KeyState::NotBackedUp, _) => {
            "Without a copy, losing this phone means losing the mail sealed to this key."
        }
        (KeyState::BackedUp(_), _) => {
            "Every message you send offers your public key, so people can encrypt their answer."
        }
        (KeyState::Expires(_), _) => {
            "After that day nobody can encrypt to it. Extended, it is still the same key to everyone who has it."
        }
        (KeyState::SigningExpires(_), _) => {
            "After that day it can't sign your mail. Extended, it is still the same key to everyone who has it."
        }
        (KeyState::Expired(_), None) => {
            "Nobody can encrypt to it any more, and your mail goes out unsigned. Extended, it works again."
        }
        (KeyState::Expired(_), Some(Certified::Signs)) => {
            "Nobody can encrypt to it any more. Until it is extended, your mail is signed with your S/MIME certificate \
             but can't be encrypted."
        }
        (KeyState::Expired(_), Some(Certified::SignsAndEncrypts)) => {
            "Nobody can encrypt to it any more. Until it is extended, your mail is signed and encrypted with your \
             S/MIME certificate."
        }
        (KeyState::EncryptionExpired(_), _) => {
            "Nobody can encrypt to it any more, though it still signs your mail. Extended, it works again."
        }
        (KeyState::SigningExpired(_), _) => {
            "It can't sign your mail any more, though people can still encrypt to it. Extended, it works again."
        }
        (KeyState::CannotEncrypt, _) => {
            "People can't send you encrypted mail with this key. Create a new one, and this one stays to open old mail."
        }
        (KeyState::CannotSign, _) => {
            "This key can't sign your mail. Create a new one, and this one stays to open old mail."
        }
        (KeyState::Revoked, None) => {
            "A revoked key can't be used again. Create a new one, and this one stays to open old mail."
        }
        (KeyState::Revoked, Some(Certified::Signs)) => {
            "A revoked key can't be used again. Until you create a new one, your mail is signed with your S/MIME \
             certificate but can't be encrypted."
        }
        (KeyState::Revoked, Some(Certified::SignsAndEncrypts)) => {
            "A revoked key can't be used again. Until you create a new one, your mail is signed and encrypted with \
             your S/MIME certificate."
        }
        (KeyState::OtherAddress, _) if own.owner.is_none() => {
            "None of your accounts uses this address. The key stays to open mail encrypted to it."
        }
        (KeyState::OtherAddress, _) => {
            "Your key is for another address, so mail from this one can't use it. With a key of its own, people can \
             send you mail only you can read, and check that yours is from you."
        }
        (KeyState::Replaced, _) => "Your mail uses another key. This one stays to open mail encrypted to it.",
    }
}

impl From<keyring::Error> for MailError {
    fn from(error: keyring::Error) -> Self {
        match error {
            keyring::Error::ChangedSince => Self::KeyChanged,
            keyring::Error::Store(error) => error.into(),
            keyring::Error::Key(error) => cannot(&format!("The key can't be used: {error}.")),
            other => cannot(&other.to_string()),
        }
    }
}
