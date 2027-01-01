//! The user's own OpenPGP keys and those kept for other people, as the apps' settings show and change them.
//! Secret keys leave the encrypted store only as a backup under a passphrase (ADR-0003).

use std::collections::HashMap;
use std::time::{Duration, SystemTime};

use engine::{Acceptance, Account, Address, KeyOrigin, MessageId};
use mail_pgp::{
    Fingerprint, PublicKey, ReadOnlyKeys, Unusable, encrypted_to, own_encryption_key, own_signing_key,
};
use mail_smime::Certificate;
use mail_store::{KeptKey, Store};

use crate::openpgp::{Keys, contact_key, decide, own_keys};

/// Why something asked of a key wasn't done.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("their mail has offered another key since. Compare it again.")]
    ChangedSince,
    #[error("No key is kept for {0}.")]
    NoneKept(String),
    #[error("That isn't an armored public key.")]
    NotAPublicKey,
    #[error("The key names no email address.")]
    NamesNobody,
    /// Each of these addresses already has another key.
    #[error("Nothing imported: {} already have other keys.", .0.join(", "))]
    NothingImported(Vec<String>),
    #[error(transparent)]
    Key(#[from] mail_pgp::Error),
    #[error(transparent)]
    Store(#[from] mail_store::Error),
}

/// Whether `armored` is a secret key by its armor header.
pub fn holds_secret_key(armored: &str) -> bool {
    armored.contains("PRIVATE KEY BLOCK")
}

/// A contact's key as Settings lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContactKey {
    /// The address it is kept for.
    pub email: String,
    pub fingerprint: Fingerprint,
    pub origin: KeyOrigin,
    pub acceptance: Acceptance,
    /// When the user verified it, if they did and the date was kept.
    pub checked_at: Option<SystemTime>,
    /// The fingerprint of a different key Autocrypt offered since, until the user reviews it.
    pub pending: Option<Fingerprint>,
    /// Whether mail to the address was encrypted to it when it was read.
    pub encrypts: bool,
}

/// Every contact's key. Reads and checks each one, and Autocrypt adds one for every sender that
/// offers a key: call it off the UI thread.
pub fn contact_keys(store: &Store) -> mail_store::Result<Vec<ContactKey>> {
    let now = SystemTime::now();
    Ok(store
        .public_keys()?
        .into_iter()
        .filter_map(|(email, kept)| read_contact_key(email, kept, now))
        .collect())
}

/// The key `kept` for `email`, read and checked, or `None` when it can't be.
pub(crate) fn read_contact_key(email: String, kept: KeptKey, now: SystemTime) -> Option<ContactKey> {
    let key = PublicKey::from_bytes(&kept.key).ok()?;
    Some(ContactKey {
        encrypts: kept.acceptance.encrypts(kept.origin) && key.encrypts_for(&email, now),
        email,
        fingerprint: key.fingerprint(),
        origin: kept.origin,
        acceptance: kept.acceptance,
        checked_at: kept.checked_at,
        pending: kept
            .pending
            .and_then(|pending| Some(PublicKey::from_bytes(&pending).ok()?.fingerprint())),
    })
}

/// Records what the user decided about the key kept for `email`, whose fingerprint is `shown`.
pub fn set_acceptance(
    store: &mut Store,
    email: &str,
    shown: &Fingerprint,
    acceptance: Acceptance,
) -> Result<(), Error> {
    was_decided(decide(store, email, shown, acceptance))
}

/// Uses the key pending for `email`, whose fingerprint is `shown`, in place of the one kept: the user
/// compared it, so it is verified. Or drops it.
pub fn decide_pending_key(
    store: &mut Store,
    email: &str,
    shown: &Fingerprint,
    use_it: bool,
) -> Result<(), Error> {
    let kept = store.public_key(email)?;
    let pending = still_shown(kept.and_then(|kept| kept.pending), shown)?;
    was_decided(match use_it {
        true => store.use_pending_key(email, &pending),
        false => store.dismiss_pending_key(email, &pending),
    })
}

/// Refuses a decision on a key that isn't the one `shown`: mail read since it was may have offered
/// another.
fn still_shown(key: Option<Vec<u8>>, shown: &Fingerprint) -> Result<Vec<u8>, Error> {
    key.filter(|key| PublicKey::from_bytes(key).is_ok_and(|key| key.fingerprint() == *shown))
        .ok_or(Error::ChangedSince)
}

/// What a decision on a key came to: the store takes none on a key that mail replaced since it was read.
fn was_decided(decided: mail_store::Result<bool>) -> Result<(), Error> {
    match decided? {
        true => Ok(()),
        false => Err(Error::ChangedSince),
    }
}

/// The key kept for a contact's `email`, armored.
pub fn armored_contact_key(store: &Store, email: &str) -> Result<String, Error> {
    let contact = contact_key(store, email).ok_or_else(|| Error::NoneKept(email.to_owned()))?;
    Ok(contact.key.to_armored()?)
}

/// For whom an armored public key was imported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedKey {
    pub addresses: Vec<String>,
    /// The other addresses it names, which kept another key.
    pub others: Vec<String>,
}

/// The armored public key, if it names an address. Whether it is theirs is for the user to say.
pub fn read_public_key(armored: &str) -> Result<PublicKey, Error> {
    let key = PublicKey::from_armored(armored).map_err(|_| Error::NotAPublicKey)?;
    match key.emails().is_empty() {
        true => Err(Error::NamesNobody),
        false => Ok(key),
    }
}

/// Keeps an armored public key for the addresses in its user IDs and says which. Anyone can put
/// any address in a user ID, so a key naming several is kept only for those without another key;
/// a key naming one address replaces that address's key.
pub fn import_public_key(store: &mut Store, armored: &str) -> Result<ImportedKey, Error> {
    let key = read_public_key(armored)?;
    let emails = key.emails();
    let (addresses, others): (Vec<String>, Vec<String>) = emails.iter().cloned().partition(|email| {
        emails.len() == 1
            || contact_key(store, email).is_none_or(|other| other.key.fingerprint() == key.fingerprint())
    });
    if addresses.is_empty() {
        return Err(Error::NothingImported(others));
    }
    let bytes = key.to_bytes()?;
    for email in &addresses {
        store.import_public_key(email, &bytes)?;
    }
    Ok(ImportedKey { addresses, others })
}

/// Generates a key for `owner`, keeping its secret key in the store. Their mail uses it from now on, even
/// when an older key that can't be used is extended later.
pub fn generate(store: &mut Store, owner: &Address) -> Result<PublicKey, Error> {
    let key = mail_pgp::generate_key(owner, &mut Keys(store))?;
    store.put_secret_key_first(&key.fingerprint().0)?;
    Ok(key)
}

/// Makes the user's key with `fingerprint` expire at `until`, or never. Mail that uses another key goes on
/// using that one. The key signs itself again: call it off the UI thread.
pub fn set_expiry(
    store: &mut Store,
    fingerprint: &Fingerprint,
    until: Option<SystemTime>,
) -> Result<(), Error> {
    if !mail_uses(&own_keys(store)?, fingerprint, SystemTime::now()) {
        store.put_secret_key_last(&fingerprint.0)?;
    }
    mail_pgp::set_expiry(fingerprint, until, &mut Keys(store))?;
    Ok(())
}

/// A backup of one of the user's secret keys, to be put where they choose.
pub struct Backup {
    /// The secret key, armored and protected with the passphrase.
    pub armored: String,
    held: PublicKey,
}

/// Backs up the secret key with `fingerprint` under `passphrase`. Protecting it runs the key's S2K: call it
/// off the UI thread.
pub fn back_up(store: &Store, fingerprint: &Fingerprint, passphrase: &str) -> Result<Backup, Error> {
    let keys = ReadOnlyKeys(store.secret_keys()?);
    let armored = mail_pgp::export_secret_key(fingerprint, passphrase, &keys)?;
    let held = mail_pgp::public_keys(&keys)?
        .into_iter()
        .find(|key| key.fingerprint() == *fingerprint)
        .ok_or_else(|| mail_pgp::Error::NoSecretKey(fingerprint.0.clone()))?;
    Ok(Backup { armored, held })
}

impl Backup {
    /// Records it as the key's last backup: only once it is where the user wanted it.
    pub fn record(&self, store: &mut Store) -> Result<(), Error> {
        let held = self.held.to_bytes()?;
        Ok(store.record_key_backup(&self.held.fingerprint().0, &held)?)
    }
}

/// What of the mail here can't be read again once a secret key of the user's is deleted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MailLost {
    /// Messages encrypted to it and to no other key of the user's.
    pub messages: usize,
    /// Messages that hide who they are encrypted to, which it may open.
    pub unsure: usize,
}

/// How many messages are looked for at a time.
const BODIES_PER_PAGE: usize = 100;

/// What of the mail stored here only the secret key `fingerprint` opens, by what the messages say of
/// themselves. Reads every one, one after another, as only its parsed text tells whether an encrypted block
/// is in it: call it off the UI thread.
pub fn mail_lost_without(store: &Store, fingerprint: &Fingerprint) -> Result<MailLost, Error> {
    let own = own_keys(store)?;
    let mut lost = MailLost::default();
    let mut after = MessageId(0);
    loop {
        let page = store.messages_with_body(after, BODIES_PER_PAGE)?;
        let Some(last) = page.last() else {
            return Ok(lost);
        };
        after = *last;
        for id in page {
            let body = store.body(id)?;
            let Some(to) = body.and_then(|raw| encrypted_to(&raw, &own)) else {
                continue;
            };
            if to.keys == [fingerprint.clone()] {
                lost.messages += 1;
            } else if to.keys.is_empty() && to.hidden {
                lost.unsure += 1;
            }
        }
    }
}

/// How long before a key expires its owner is asked to extend it.
const EXPIRES_SOON: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// What the user's S/MIME certificates that are valid now do for the mail of an address.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Certified {
    Signs,
    SignsAndEncrypts,
}

/// How it stands with the key of one of the user's addresses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyState {
    NoKey,
    /// No key, but an S/MIME certificate instead.
    Certificate(Certified),
    NotBackedUp,
    /// The last backup was written then.
    BackedUp(SystemTime),
    /// In use, but for 30 days at most.
    Expires(SystemTime),
    /// In use, but what it signs with is for 30 days at most.
    SigningExpires(SystemTime),
    Expired(SystemTime),
    /// It still signs, but what it encrypts with expired then.
    EncryptionExpired(SystemTime),
    /// Mail can still be encrypted to it, but what it signs with expired then.
    SigningExpired(SystemTime),
    CannotEncrypt,
    CannotSign,
    Revoked,
    /// The key is for an address the user has no account for.
    OtherAddress,
    /// Mail from the key's address uses another one.
    Replaced,
}

/// What to do first about a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyStep {
    Create,
    BackUp,
    Extend,
}

impl KeyState {
    /// What the key needs, if anything.
    pub fn next(self) -> Option<KeyStep> {
        match self {
            Self::NoKey
            | Self::Certificate(Certified::Signs)
            | Self::CannotEncrypt
            | Self::CannotSign
            | Self::Revoked
            | Self::OtherAddress => Some(KeyStep::Create),
            Self::NotBackedUp => Some(KeyStep::BackUp),
            Self::Expires(_)
            | Self::SigningExpires(_)
            | Self::Expired(_)
            | Self::EncryptionExpired(_)
            | Self::SigningExpired(_) => Some(KeyStep::Extend),
            Self::BackedUp(_) | Self::Certificate(Certified::SignsAndEncrypts) | Self::Replaced => None,
        }
    }

    /// The day the state is about, when the key or a part of it expires or did.
    pub fn ends(self) -> Option<SystemTime> {
        match self {
            Self::Expires(at)
            | Self::SigningExpires(at)
            | Self::Expired(at)
            | Self::EncryptionExpired(at)
            | Self::SigningExpired(at) => Some(at),
            _ => None,
        }
    }
}

/// Whether mail from an address of the key with `fingerprint`, one of the user's `own`, uses it at `now`.
pub fn mail_uses(own: &[PublicKey], fingerprint: &Fingerprint, now: SystemTime) -> bool {
    let Some(key) = own.iter().find(|key| key.fingerprint() == *fingerprint) else {
        return false;
    };
    key.emails().iter().any(|email| {
        own_signing_key(own, email, now) == Some(key) || own_encryption_key(own, email, now) == Some(key)
    })
}

/// The user's keys, and what tells how each stands.
pub struct OwnKeys<'k, 'a> {
    pub keys: &'k [PublicKey],
    /// When the last backup of each was written.
    pub backups: &'a HashMap<Fingerprint, SystemTime>,
    /// Every address the user sends from.
    pub addresses: &'a [String],
    pub now: SystemTime,
}

/// One of the user's keys as the apps list them: an account's, or one that no account uses.
pub struct OwnKey<'k> {
    /// Who a new key would be for; `None` for a key no account uses.
    pub owner: Option<Address>,
    pub key: Option<&'k PublicKey>,
    pub state: KeyState,
    /// What S/MIME does for each of the user's addresses it is for, while no key can be used.
    pub certificate: Option<Certified>,
}

impl<'k> OwnKeys<'k, '_> {
    /// The key of each of `accounts`, one for those with the same address, then the user's other keys.
    /// `certificates` are their S/MIME certificates.
    pub fn listed<'c>(
        &self,
        accounts: impl IntoIterator<Item = &'c Account>,
        certificates: &[Certificate],
    ) -> Vec<OwnKey<'k>> {
        let mut listed: Vec<OwnKey> = Vec::new();
        for account in accounts {
            let owner = account.identities.default_identity().address();
            let has_row = |row: &OwnKey| row.owner.as_ref().is_some_and(|other| other.email == owner.email);
            if listed.iter().any(has_row) {
                continue;
            }
            let certificate = self.certified(certificates, &owner.email);
            let (state, key) = self.of(&owner.email, certificate);
            listed.push(OwnKey {
                owner: Some(owner),
                key,
                state,
                certificate,
            });
        }
        let used: Vec<_> = listed.iter().filter_map(|row| row.key).collect();
        for key in self.keys.iter().filter(|key| !used.contains(key)) {
            listed.push(OwnKey {
                owner: None,
                key: Some(key),
                state: self.spare(key),
                certificate: self
                    .addresses
                    .iter()
                    .filter(|email| key.has_email(email))
                    .map(|email| self.certified(certificates, email))
                    .min()
                    .flatten(),
            });
        }
        listed
    }

    /// What those of `certificates` that are valid now do for mail from `email`.
    fn certified(&self, certificates: &[Certificate], email: &str) -> Option<Certified> {
        let has = |usable: fn(&Certificate) -> bool| {
            certificates
                .iter()
                .any(|cert| cert.has_email(email) && cert.valid_at(self.now) && usable(cert))
        };
        has(Certificate::signs).then(|| match has(Certificate::encrypts) {
            true => Certified::SignsAndEncrypts,
            false => Certified::Signs,
        })
    }

    /// The key of the user's address `email` and how it stands: the one its mail uses, or else the one
    /// that could last. `certificate` is what its S/MIME certificates do.
    pub fn of(&self, email: &str, certificate: Option<Certified>) -> (KeyState, Option<&'k PublicKey>) {
        let signs = own_signing_key(self.keys, email, self.now);
        match (signs, own_encryption_key(self.keys, email, self.now)) {
            (Some(signer), Some(key)) => (self.in_use(key, signer == key), Some(key)),
            (Some(key), None) => (self.only_signs(key, email), Some(key)),
            (None, Some(key)) => {
                let state = key
                    .signs_until(self.now)
                    .filter(|until| *until <= self.now)
                    .map_or(KeyState::CannotSign, KeyState::SigningExpired);
                (state, Some(key))
            }
            (None, None) => match (self.lapsed(email), certificate) {
                (Some((state, key)), _) => (state, Some(key)),
                (None, Some(does)) => (KeyState::Certificate(does), None),
                (None, None) if self.keys.iter().any(|key| self.is_foreign(key)) => {
                    (KeyState::OtherAddress, None)
                }
                (None, None) => (KeyState::NoKey, None),
            },
        }
    }

    /// How it stands with `key`, which [`Self::of`] gives for none of the accounts. It may still sign their
    /// mail, when another key encrypts it.
    pub fn spare(&self, key: &PublicKey) -> KeyState {
        let used = self.addresses.iter().find_map(|email| {
            let (state, theirs) = self.of(email, None);
            (theirs == Some(key)).then_some(state)
        });
        let signs = || {
            let signed = |email: &&String| own_signing_key(self.keys, email, self.now) == Some(key);
            let email = self.addresses.iter().find(signed)?;
            Some(self.only_signs(key, email))
        };
        match used.or_else(signs) {
            Some(state) => state,
            None if self.is_foreign(key) => KeyState::OtherAddress,
            None => KeyState::Replaced,
        }
    }

    fn is_foreign(&self, key: &PublicKey) -> bool {
        !self.addresses.iter().any(|email| key.has_email(email))
    }

    /// How it stands with `key`, which mail is encrypted to, and signed with too if it `signs`.
    fn in_use(&self, key: &PublicKey, signs: bool) -> KeyState {
        let soon = |until: &SystemTime| *until <= self.now + EXPIRES_SOON;
        let encrypts_until = key.encrypts_until(self.now).filter(soon);
        let signs_until = key.signs_until(self.now).filter(|until| signs && soon(until));
        match (encrypts_until, signs_until) {
            (Some(at), Some(signing)) if signing < at => KeyState::SigningExpires(signing),
            (Some(at), _) => KeyState::Expires(at),
            (None, Some(signing)) => KeyState::SigningExpires(signing),
            (None, None) => self
                .backups
                .get(&key.fingerprint())
                .map_or(KeyState::NotBackedUp, |at| KeyState::BackedUp(*at)),
        }
    }

    /// How it stands with `key`, which signs mail from `email` but can't encrypt it.
    fn only_signs(&self, key: &PublicKey, email: &str) -> KeyState {
        self.stopped_encrypting(key, email)
            .map_or(KeyState::CannotEncrypt, KeyState::EncryptionExpired)
    }

    /// When `key` stopped encrypting for `email`, if extending it is all that takes to encrypt again.
    fn stopped_encrypting(&self, key: &PublicKey, email: &str) -> Option<SystemTime> {
        match key.check_encrypts_for(email, self.now) {
            Err(Unusable::Expired | Unusable::NoEncryptionSubkey) => {
                key.encrypts_until(self.now).filter(|until| *until <= self.now)
            }
            _ => None,
        }
    }

    /// The key for `email` when none can be used now: the one that expired last, or else any.
    fn lapsed(&self, email: &str) -> Option<(KeyState, &'k PublicKey)> {
        let theirs = self.keys.iter().filter(|key| key.has_email(email));
        let key = theirs.max_by_key(|key| self.stopped_encrypting(key, email))?;
        let state = match (
            self.stopped_encrypting(key, email),
            key.check_encrypts_for(email, self.now),
        ) {
            (Some(at), _) => KeyState::Expired(at),
            (None, Err(Unusable::Revoked)) => KeyState::Revoked,
            _ => KeyState::CannotEncrypt,
        };
        Some((state, key))
    }
}
