//! OpenPGP between the store and the screens (SPEC §3.6): reading protected mail with the keys
//! kept in the store, the keys compose and Settings show, and the keys Autocrypt headers offer.
//! `mail_service` protects outgoing mail. Secret keys never leave the encrypted store (ADR-0003).

use std::collections::HashMap;
use std::io::Write as _;
use std::path::Path;
use std::time::{Duration, SystemTime};

use engine::trust::AuthStatus;
use engine::{Acceptance, Address, KeyOrigin, LocalDraft, MessageId};
use gpui_kit::SharedString;
use mail_mime::ParsedMessage;
use mail_pgp::{
    Error, Fingerprint, KeyClient, Opened, PublicKey, ReadOnlyKeys, SignatureCheck, SignatureStatus,
    Unusable, own_encryption_key, own_signing_key,
};
use mail_service::openpgp::{Contact, contact_key, usable_keys};
pub use mail_service::openpgp::{Keys, outgoing, own_keys};
use mail_service::{put_in_place, staged};
use mail_store::Store;

use crate::components::{Sender, Signature, Trust};
use crate::reasons::said;
use crate::smime;

/// A downloaded message as the reader shows it: decrypted and checked when it is protected.
#[derive(Debug)]
pub struct Readable {
    /// What the parts of `message` are numbered in: the decrypted or signed entity, or the raw
    /// message.
    pub raw: Vec<u8>,
    pub message: ParsedMessage,
    pub trust: Trust,
    /// Unless S/MIME protects it.
    pub signer: Option<Signer>,
}

/// Which key signed a message, and which the user verified for its sender.
#[derive(Debug, Default)]
pub struct Signer {
    signed: Option<SignatureCheck>,
    verified: Option<Fingerprint>,
}

/// Reads the raw message `raw` from `from`, sent at `date`: first keeps the key its Autocrypt
/// header offers, so the message's own signature can be checked with it, then decrypts it and
/// checks its signature with the keys in `store`. Only the user's own keys and the ones they
/// imported verify a sender: an Autocrypt key, which anyone can offer, leaves the signature
/// unverified. Attachments beside an inline PGP block are listed, and the trust line says they
/// aren't protected. Mail that can't be decrypted is shown as it came, saying why. Decrypts and
/// parses: call it off the UI thread.
pub fn read(raw: Vec<u8>, from: Option<&Address>, date: Option<SystemTime>, store: &mut Store) -> Readable {
    let own = own_keys(store)
        .inspect_err(|error| log::warn!("the secret keys can't be read: {error}"))
        .unwrap_or_default();
    if let Some(from) = from {
        collect_autocrypt(&raw, from, date, &own, store);
    }
    if mail_mime::smime_payload(&raw).is_some() {
        return smime::read(raw, from, store, &mail_smime::system_roots());
    }
    let contact = from.and_then(|from| contact_key(store, &from.email));
    let verified = contact
        .as_ref()
        .filter(|contact| contact.acceptance == Acceptance::Verified)
        .zip(from)
        .filter(|(contact, from)| contact.key.has_email(&from.email))
        .map(|(contact, _)| contact.key.fingerprint());
    let mut keyring = own.clone();
    keyring.extend(contact.iter().map(|contact| contact.key.clone()));
    match mail_pgp::open(&raw, &keyring, &Keys(store)) {
        Ok(mut opened) => {
            let mut trust = trust(&opened, from, &own, contact.as_ref());
            trust.unprotected_attachments = !opened.unprotected_attachments.is_empty();
            opened
                .message
                .attachments
                .append(&mut opened.unprotected_attachments);
            Readable {
                raw: opened.entity.unwrap_or(raw),
                message: opened.message,
                signer: Some(Signer {
                    // Anyone could have put an attachment beside what the key signed.
                    signed: opened.signature.filter(|_| !trust.unprotected_attachments),
                    verified,
                }),
                trust,
            }
        }
        Err(error) => Readable {
            message: mail_mime::parse(&raw),
            raw,
            trust: Trust {
                encrypted: true,
                undecryptable: Some(undecryptable(&error).into()),
                missing_key: matches!(error, Error::NoDecryptionKey),
                ..Trust::default()
            },
            signer: Some(Signer {
                signed: None,
                verified,
            }),
        },
    }
}

/// Who `message` is from, `from` as it says, once `store` has which key `signer` found signed it. `None` for
/// mail that says it is the user's own, unless it is forged: what they sent themselves has no signature.
pub fn sender(
    store: &mut Store,
    message: MessageId,
    from: &Address,
    signer: Option<&Signer>,
) -> mail_store::Result<Option<Sender>> {
    if let Some(signer) = signer {
        let verified = signer.verified.as_ref();
        store.pin_key(&from.email, verified.map(|key| key.0.as_str()))?;
        match &signer.signed {
            Some(SignatureCheck {
                status: SignatureStatus::Valid,
                signer: Some(key),
            }) => store.signed_by(message, Some(&key.0))?,
            Some(check) if check.status == SignatureStatus::UnknownKey => store.signed_by(message, None)?,
            _ => {}
        }
    }
    let trust = store.trust(message)?;
    let forged = trust.authentication.status == AuthStatus::Forged;
    Ok((forged || !store.is_own(&from.email)?).then(|| Sender {
        address: from.email.clone().into(),
        tier: trust.tier,
        found: trust.authentication,
    }))
}

fn undecryptable(error: &Error) -> &'static str {
    match error {
        Error::NoDecryptionKey => "none of your keys opens it",
        Error::TooLarge => "it is too large",
        _ => "it is damaged",
    }
}

fn collect_autocrypt(
    raw: &[u8],
    from: &Address,
    date: Option<SystemTime>,
    own: &[PublicKey],
    store: &mut Store,
) {
    let ours = own.iter().any(|key| key.has_email(&from.email));
    let Some(key) = mail_pgp::autocrypt_key(raw, &from.email).filter(|_| !ours) else {
        return;
    };
    let sent = date.map_or_else(SystemTime::now, |date| date.min(SystemTime::now()));
    let kept = key
        .to_bytes()
        .map_err(|error| error.to_string())
        .and_then(|bytes| {
            store
                .collect_autocrypt_key(&from.email, &bytes, sent)
                .map_err(|error| error.to_string())
        });
    if let Err(error) = kept {
        log::warn!("a sender's Autocrypt key wasn't kept: {error}");
    }
}

/// The trust line of `opened` from `from`, checked with the user's `own` keys and the sender's
/// `contact` key, trusted as far as the user accepted it.
fn trust(opened: &Opened, from: Option<&Address>, own: &[PublicKey], contact: Option<&Contact>) -> Trust {
    let sender = from.map_or_default(|from| from.email.clone());
    let signature = match &opened.signature {
        None => Signature::None,
        Some(check) => match check.status {
            SignatureStatus::Invalid => Signature::Bad,
            SignatureStatus::UnknownKey => Signature::UnknownKey(sender.into()),
            SignatureStatus::Valid => {
                let signed = |key: &PublicKey| Some(key.fingerprint()) == check.signer;
                let signer = own
                    .iter()
                    .find(|key| signed(key))
                    .map(|key| (key, Acceptance::Verified, KeyOrigin::Imported))
                    .or_else(|| {
                        contact
                            .filter(|contact| signed(&contact.key))
                            .map(|contact| (&contact.key, contact.acceptance, contact.origin))
                    });
                let name = || SharedString::from(sender.clone());
                match signer {
                    Some((key, acceptance, origin)) if key.has_email(&sender) => match acceptance {
                        Acceptance::Verified => Signature::Verified(name()),
                        Acceptance::Accepted => Signature::Accepted(name()),
                        Acceptance::Rejected => Signature::Rejected(name()),
                        Acceptance::Undecided => Signature::Undecided(name(), origin_label(origin)),
                    },
                    Some((key, _, _)) => {
                        Signature::OtherSigner(key.emails().first().cloned().unwrap_or_default().into())
                    }
                    None => Signature::UnknownKey(sender.into()),
                }
            }
        },
    };
    Trust {
        encrypted: opened.encrypted,
        signature,
        subject_signed: opened.subject_signed,
        protected_part: opened.message.protected_part,
        ..Trust::default()
    }
}

/// Whether `armored` is a secret key by its armor header.
pub fn holds_secret_key(armored: &str) -> bool {
    armored.contains("PRIVATE KEY BLOCK")
}

/// Whether `key` can do now what `does` asks, [`PublicKey::signs_for`] or
/// [`PublicKey::encrypts_for`], for any of its addresses.
pub(crate) fn usable(key: &PublicKey, does: fn(&PublicKey, &str, SystemTime) -> bool) -> bool {
    let now = SystemTime::now();
    key.emails().iter().any(|email| does(key, email, now))
}

/// Where a key came from, as the trust line and Settings say it.
pub fn origin_label(origin: KeyOrigin) -> SharedString {
    match origin {
        KeyOrigin::Imported => text!("keys.origin.imported"),
        KeyOrigin::Autocrypt => "Autocrypt".into(),
        KeyOrigin::Wkd => "Web Key Directory".into(),
        KeyOrigin::Keyserver => "keys.openpgp.org".into(),
    }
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
pub fn contact_keys(store: &Store) -> Result<Vec<ContactKey>, String> {
    let now = SystemTime::now();
    let keys = store.public_keys().map_err(said)?;
    Ok(keys
        .into_iter()
        .filter_map(|(email, kept)| {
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
        })
        .collect())
}

/// Records what the user decided about the key kept for `email`, whose fingerprint is `shown`.
pub fn set_acceptance(
    store: &mut Store,
    email: &str,
    shown: &Fingerprint,
    acceptance: Acceptance,
) -> Result<(), String> {
    let kept = store.public_key(email).map_err(said)?;
    let key = still_shown(kept.map(|kept| kept.key), shown)?;
    was_decided(store.set_acceptance(email, &key, acceptance))
}

/// Uses the key pending for `email`, whose fingerprint is `shown`, in place of the one kept: the user
/// compared it, so it is verified. Or drops it.
pub fn decide_pending_key(
    store: &mut Store,
    email: &str,
    shown: &Fingerprint,
    use_it: bool,
) -> Result<(), String> {
    let kept = store.public_key(email).map_err(said)?;
    let pending = still_shown(kept.and_then(|kept| kept.pending), shown)?;
    was_decided(match use_it {
        true => store.use_pending_key(email, &pending),
        false => store.dismiss_pending_key(email, &pending),
    })
}

/// Refuses a decision on a key that isn't the one `shown`: mail read since it was may have offered
/// another.
fn still_shown(key: Option<Vec<u8>>, shown: &Fingerprint) -> Result<Vec<u8>, String> {
    key.filter(|key| PublicKey::from_bytes(key).is_ok_and(|key| key.fingerprint() == *shown))
        .ok_or_else(|| text!("contacts.changed_since").into())
}

/// What a decision on a key came to: the store takes none on a key that mail replaced since it was read.
fn was_decided(decided: mail_store::Result<bool>) -> Result<(), String> {
    match decided.map_err(said)? {
        true => Ok(()),
        false => Err(text!("contacts.changed_since").into()),
    }
}

/// The key kept for a contact's `email`, armored.
pub fn armored_contact_key(store: &Store, email: &str) -> Result<String, String> {
    let contact =
        contact_key(store, email).ok_or_else(|| text!("keys.none_kept", email = email).to_string())?;
    contact.key.to_armored().map_err(said)
}

/// Looks up `email`'s key online (WKD, then keys.openpgp.org) and keeps what it finds, undecided
/// until the user accepts it. Says what came of it. Blocks on the network: call it off the UI
/// thread.
pub fn find_key(store: &mut Store, client: &dyn KeyClient, email: &str) -> Result<String, String> {
    let typed = email.trim();
    let email = typed.to_lowercase();
    let found = mail_pgp::find_key(typed, client)
        .map_err(|error| text!("keys.lookup_failed", email = email, error = said(error)).to_string())?;
    let Some((key, origin)) = found else {
        return Ok(text!("keys.none_found", email = email).into());
    };
    let bytes = key.to_bytes().map_err(said)?;
    let kept = store.keep_found_key(&email, &bytes, origin).map_err(said)?;
    let from = origin_label(origin);
    if kept {
        return Ok(text!("keys.found", email = email, from = from).into());
    }
    let undecided = store
        .public_key(&email)
        .map_err(said)?
        .filter(|had| had.acceptance == Acceptance::Undecided);
    Ok(match undecided {
        Some(had) if had.origin == KeyOrigin::Imported => {
            text!("keys.found_kept_imported", email = email, from = from)
        }
        Some(had) => text!(
            "keys.found_kept_online",
            email = email,
            from = from,
            had = origin_label(had.origin)
        ),
        None => text!("keys.found_decided", email = email, from = from),
    }
    .into())
}

/// Keeps an armored public key for the addresses in its user IDs and says which. Anyone can put
/// any address in a user ID, so a key naming several is kept only for those without another key;
/// a key naming one address replaces that address's key.
pub fn import_public_key(store: &mut Store, armored: &str) -> Result<String, String> {
    let key = PublicKey::from_armored(armored).map_err(|_| text!("keys.not_a_public_key").to_string())?;
    let emails = key.emails();
    if emails.is_empty() {
        return Err(text!("keys.names_nobody").into());
    }
    let (imported, kept): (Vec<String>, Vec<String>) = emails.iter().cloned().partition(|email| {
        emails.len() == 1
            || contact_key(store, email).is_none_or(|other| other.key.fingerprint() == key.fingerprint())
    });
    if imported.is_empty() {
        return Err(text!("keys.nothing_imported", addresses = kept.join(", ")).into());
    }
    let bytes = key.to_bytes().map_err(said)?;
    for email in &imported {
        store.import_public_key(email, &bytes).map_err(said)?;
    }
    let imported = imported.join(", ");
    Ok(match kept.is_empty() {
        true => text!("keys.imported", addresses = imported),
        false => text!(
            "keys.imported_some",
            addresses = imported,
            others = kept.join(", ")
        ),
    }
    .into())
}

/// Writes the secret key with `fingerprint` to the file `to`, armored and protected with
/// `passphrase`, readable by the user alone, and then records it as the key's last backup.
/// Protecting it runs the key's S2K: call it off the UI thread.
pub fn back_up(
    store: &mut Store,
    fingerprint: &Fingerprint,
    passphrase: &str,
    to: &Path,
) -> Result<(), String> {
    let keys = ReadOnlyKeys(store.secret_keys().map_err(said)?);
    let armored = mail_pgp::export_secret_key(fingerprint, passphrase, &keys).map_err(said)?;
    let mut file = staged(to).map_err(said)?;
    file.write_all(armored.as_bytes()).map_err(said)?;
    put_in_place(file, to).map_err(said)?;
    if let Err(error) = record_backup(store, fingerprint, &keys) {
        log::warn!("a key's backup was written, but its date wasn't kept: {error}");
    }
    Ok(())
}

/// A failure is told in English, for the log.
fn record_backup(store: &mut Store, fingerprint: &Fingerprint, keys: &ReadOnlyKeys) -> Result<(), String> {
    let held = mail_pgp::public_keys(keys)
        .map_err(|error| error.to_string())?
        .into_iter()
        .find(|key| key.fingerprint() == *fingerprint)
        .ok_or("the key is gone")?;
    let held = held.to_bytes().map_err(|error| error.to_string())?;
    store
        .record_key_backup(&fingerprint.0, &held)
        .map_err(|error| error.to_string())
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

impl<'k> OwnKeys<'k, '_> {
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

/// What compose can do with the keys there are for a draft.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KeyStatus {
    /// The sender has a key of their own to sign with.
    pub own: bool,
    /// The sender has an OpenPGP key for the address, but it has expired or was revoked.
    pub lapsed: bool,
    /// The sender's key can also encrypt, for the copy they keep.
    pub encrypts: bool,
    /// The recipients without a key that can be encrypted to now, by address.
    pub missing: Vec<String>,
    /// The keys are S/MIME certificates: the sender has one and no OpenPGP key.
    pub smime: bool,
    /// Those of `missing` with a key found online that the user hasn't accepted yet.
    pub unaccepted: Vec<String>,
    /// Those of `missing` whose kept key can't be encrypted to now, and why.
    pub unusable: Vec<(String, Unusable)>,
    /// Those of `missing` with no key kept at all, to look up.
    pub unknown: Vec<String>,
    /// The recipients whose mail offered a different key than the one the user decided on.
    pub pending: Vec<String>,
}

/// The keys there are for a draft from `from` to `recipients`: S/MIME certificates when the
/// sender has one and no OpenPGP key that can be used now.
pub fn key_status(store: &mut Store, from: &str, recipients: &[Address]) -> KeyStatus {
    let own = own_keys(store)
        .inspect_err(|error| log::warn!("the secret keys can't be read: {error}"))
        .unwrap_or_default();
    let now = SystemTime::now();
    let usable = usable_keys(store, &own, from, recipients);
    let signs = usable.signing.is_some();
    let encrypts = usable.encryption.is_some();
    if !signs
        && !encrypts
        && let Some(status) = smime::key_status(store, from, recipients)
    {
        return status;
    }
    let mut status = KeyStatus::default();
    for (email, key) in &usable.recipients {
        if store
            .public_key(email)
            .ok()
            .flatten()
            .is_some_and(|kept| kept.pending.is_some())
        {
            status.pending.push(email.clone());
        }
        if key.is_some() {
            continue;
        }
        status.missing.push(email.clone());
        match contact_key(store, email) {
            Some(contact) if contact.acceptance == Acceptance::Rejected => {}
            Some(contact) => match contact.key.check_encrypts_for(email, now) {
                Err(why) => status.unusable.push((email.clone(), why)),
                Ok(()) => status.unaccepted.push(email.clone()),
            },
            None if own.iter().any(|key| key.has_email(email)) => {}
            None => status.unknown.push(email.clone()),
        }
    }
    status.lapsed = !signs && !encrypts && own.iter().any(|key| key.has_email(from));
    status.own = signs;
    status.encrypts = encrypts;
    status
}

/// How `draft`, which an agent asks to send, would be protected, and with which keys, for the
/// approval card: one line for signing and one for encrypting, each naming fingerprints.
pub fn protection_lines(store: &Store, draft: &LocalDraft) -> Vec<(&'static str, String)> {
    if !draft.sign && !draft.encrypt {
        return vec![("Protection", "Not signed, not encrypted".to_owned())];
    }
    let own = own_keys(store)
        .inspect_err(|error| log::warn!("the secret keys can't be read: {error}"))
        .unwrap_or_default();
    let recipients = [&draft.to, &draft.cc].into_iter().flatten();
    let usable = usable_keys(store, &own, &draft.from.email, recipients);
    let mut lines = Vec::new();
    if draft.sign {
        let key = usable.signing.map(|key| key.fingerprint().0);
        lines.push(("Signed with", key.unwrap_or_else(|| "no key".to_owned())));
    }
    if draft.encrypt {
        let to = usable
            .encryption
            .map(|key| (draft.from.email.clone(), key.fingerprint()))
            .into_iter()
            .chain(
                usable
                    .recipients
                    .into_iter()
                    .filter_map(|(email, key)| Some((email, key?.fingerprint()))),
            );
        let mut seen = Vec::new();
        for (email, key) in to {
            if !seen.contains(&email) {
                let shown = mail_mime::shown_address(&Address {
                    name: None,
                    email: email.clone(),
                });
                lines.push(("Encrypted to", format!("{shown}: {}", key.0)));
                seen.push(email);
            }
        }
    }
    lines
}

#[cfg(test)]
pub(crate) mod tests {
    use engine::trust::{KnownBy, Tier};
    use engine::{Envelope, Flags, MailboxRole, MessageSummary, Query, Uid};
    use mail_mime::Draft;
    use mail_service::openpgp::recipient_key;
    use mail_smime::testing::{Ca, pkcs12};
    use mail_store::{Key, Order};
    use tempfile::TempDir;

    use super::*;
    use crate::texts::tests::in_the_test_language;

    fn store() -> (TempDir, Store) {
        let dir = TempDir::new().unwrap();
        let store = Store::open(&dir.path().join("mail.db"), &Key::generate().unwrap()).unwrap();
        (dir, store)
    }

    fn address(name: &str, email: &str) -> Address {
        Address {
            name: Some(name.into()),
            email: email.into(),
        }
    }

    fn ann() -> Address {
        address("Ann", "ann@example.org")
    }

    fn bob() -> Address {
        address("Bob", "bob@example.org")
    }

    /// A store holding `owner`'s secret key, and the public key.
    fn with_key(owner: &Address) -> (TempDir, Store, PublicKey) {
        let (dir, mut store) = store();
        let key = mail_pgp::generate_key(owner, &mut Keys(&mut store)).unwrap();
        (dir, store, key)
    }

    fn contact(email: &str, key: &PublicKey) -> ContactKey {
        ContactKey {
            email: email.into(),
            fingerprint: key.fingerprint(),
            origin: KeyOrigin::Imported,
            acceptance: Acceptance::Verified,
            checked_at: None,
            pending: None,
            encrypts: true,
        }
    }

    /// Bob's store with `key` kept for `email` as found on WKD, decided as `acceptance`.
    fn found(store: &mut Store, email: &str, key: &PublicKey, acceptance: Acceptance) {
        let key = key.to_bytes().unwrap();
        store.keep_found_key(email, &key, KeyOrigin::Wkd).unwrap();
        store.set_acceptance(email, &key, acceptance).unwrap();
    }

    fn draft(from: Address, to: Address, encrypt: bool, sign: bool) -> (Draft, LocalDraft) {
        let built = Draft {
            to: vec![to.clone()],
            subject: "Plans".into(),
            text: "Meet at noon.".into(),
            ..Draft::new(&engine::Identity {
                name: from.name.clone(),
                email: from.email.clone(),
                reply_to: None,
                signature: String::new(),
            })
        };
        let local = LocalDraft {
            to: vec![to],
            subject: built.subject.clone(),
            text: built.text.clone(),
            plain: true,
            encrypt,
            sign,
            ..LocalDraft::new(1, engine::AccountId(1), from)
        };
        (built, local)
    }

    /// Ann's message to Bob, protected as asked, Bob's store, without Ann's key unless the
    /// Autocrypt header brings it, and Ann's public key.
    fn ann_to_bob(encrypt: bool, sign: bool) -> (Vec<u8>, Store, PublicKey, [TempDir; 2]) {
        let (ann_dir, mut ann_store, ann_key) = with_key(&ann());
        let (bob_dir, bob_store, bob_key) = with_key(&bob());
        ann_store
            .import_public_key("bob@example.org", &bob_key.to_bytes().unwrap())
            .unwrap();
        let (built, local) = draft(ann(), bob(), encrypt, sign);
        let raw = outgoing(&mut ann_store, &built, &local).unwrap();
        (raw, bob_store, ann_key, [ann_dir, bob_dir])
    }

    /// A store with a key of Ann's that expired long ago and one she revoked.
    fn with_unusable_keys() -> (TempDir, Store) {
        let (dir, mut store) = store();
        let key = || mail_pgp::testing::TestKey::new(&["ann@example.org"]);
        for key in [key().certify(1, Some(10)), key().revoke(1)] {
            key.save(&mut Keys(&mut store));
        }
        (dir, store)
    }

    #[test]
    fn a_verified_key_vouches_for_a_known_sender_and_any_other_key_is_a_mismatch() {
        let (by_ann, mut store, ann_key, _dirs) = ann_to_bob(false, true);
        let (by_another, ..) = ann_to_bob(false, true);
        let account = crate::demo::seed(&mut store, 0).unwrap();
        let mailboxes = store.mailboxes(account).unwrap();
        let inbox = mailboxes
            .iter()
            .find(|(_, mailbox)| mailbox.role == Some(MailboxRole::Inbox));
        let inbox = inbox.unwrap().0;
        let from_ann = [100, 101].map(|uid| MessageSummary {
            uid: Uid::new(uid).unwrap(),
            flags: Flags::default(),
            envelope: Envelope {
                from: vec![ann()],
                ..Envelope::default()
            },
            modseq: None,
        });
        let ids = store.add_messages(inbox, &from_ann).unwrap();
        let now = SystemTime::now();
        assert!(store.know_sender("ann@example.org", KnownBy::Added, now).unwrap());
        let tier = |store: &mut Store, id, raw: &[u8]| {
            let read = read(raw.to_vec(), Some(&ann()), None, store);
            let sender = sender(store, id, &ann(), read.signer.as_ref()).unwrap();
            sender.expect("Ann isn't the user").tier
        };
        let offered = tier(&mut store, ids[0], &by_ann);
        import_public_key(&mut store, &ann_key.to_armored().unwrap()).unwrap();
        assert_eq!(
            [
                offered,
                tier(&mut store, ids[0], &by_ann),
                tier(&mut store, ids[1], &by_another)
            ],
            [Tier::NewUnauthenticated, Tier::VerifiedKey, Tier::KnownMismatch]
        );
    }

    #[test]
    fn the_approval_card_shows_protection_and_fingerprints() {
        let (_ann_dir, mut ann_store, ann_key) = with_key(&ann());
        let (_bob_dir, _, bob_key) = with_key(&bob());
        ann_store
            .import_public_key("bob@example.org", &bob_key.to_bytes().unwrap())
            .unwrap();
        let (_, protected) = draft(ann(), bob(), true, true);
        let (_, plain) = draft(ann(), bob(), false, false);
        assert_eq!(
            (
                protection_lines(&ann_store, &protected),
                protection_lines(&ann_store, &plain)
            ),
            (
                vec![
                    ("Signed with", ann_key.fingerprint().0),
                    (
                        "Encrypted to",
                        format!("ann@example.org: {}", ann_key.fingerprint().0)
                    ),
                    (
                        "Encrypted to",
                        format!("bob@example.org: {}", bob_key.fingerprint().0)
                    ),
                ],
                vec![("Protection", "Not signed, not encrypted".to_owned())]
            )
        );
    }

    #[test]
    fn the_approval_card_shows_an_idn_recipient_of_an_encrypted_send_as_punycode() {
        let (_ann_dir, mut ann_store, _) = with_key(&ann());
        let lookalike = address("Bob", "bob@ex\u{430}mple.org");
        let (_bob_dir, _, key) = with_key(&lookalike);
        ann_store
            .import_public_key(&lookalike.email, &key.to_bytes().unwrap())
            .unwrap();
        let (_, local) = draft(ann(), lookalike, true, false);
        assert_eq!(
            protection_lines(&ann_store, &local).last(),
            Some(&(
                "Encrypted to",
                format!("bob @ xn--exmple-4nf.org: {}", key.fingerprint().0)
            ))
        );
    }

    /// Keeps in `store` a certificate `ca` issued for `owner`, with its key, and returns it.
    fn with_certificate(store: &mut Store, ca: &Ca, owner: &Address) -> mail_smime::Identity {
        let identity = ca.issue(&owner.email);
        smime::import_pkcs12(store, &pkcs12(&identity, "pw"), "pw").unwrap();
        identity
    }

    /// Ann's messages to Bob, whose secret key and certificate are kept in `store`, each encrypted
    /// and signed and showing the picture at `url`: one with OpenPGP, one with S/MIME.
    pub(crate) fn encrypted_with_picture(store: &mut Store, url: &str) -> [Vec<u8>; 2] {
        let (_openpgp_dir, mut openpgp, _) = with_key(&ann());
        let (_smime_dir, mut smime) = self::store();
        let bob_key = mail_pgp::generate_key(&bob(), &mut Keys(store)).unwrap();
        openpgp
            .import_public_key("bob@example.org", &bob_key.to_bytes().unwrap())
            .unwrap();
        let ca = Ca::new("Test CA");
        with_certificate(&mut smime, &ca, &ann());
        let identity = with_certificate(store, &ca, &bob());
        smime::keep(&mut smime, "bob@example.org", identity.certificate()).unwrap();
        let (mut built, local) = draft(ann(), bob(), true, true);
        built.rich = true;
        built.written_html = format!(r#"<p>Meet at noon.</p><img src="{url}" width="40" height="40">"#);
        [openpgp, smime].map(|mut sender| outgoing(&mut sender, &built, &local).unwrap())
    }

    #[test]
    fn a_sender_with_a_certificate_and_no_key_signs_and_encrypts_with_smime() {
        let ca = Ca::new("Test CA");
        let ((_ann_dir, mut ann_store), (_bob_dir, mut bob_store)) = (store(), store());
        with_certificate(&mut ann_store, &ca, &ann());
        let bob_identity = with_certificate(&mut bob_store, &ca, &bob());
        smime::keep(&mut ann_store, "bob@example.org", bob_identity.certificate()).unwrap();
        let (built, local) = draft(ann(), bob(), true, true);
        let raw = outgoing(&mut ann_store, &built, &local).unwrap();
        let smime = matches!(
            mail_mime::smime_payload(&raw),
            Some(mail_mime::SmimePayload::Opaque(_))
        );
        let read = read(raw, Some(&ann()), None, &mut bob_store);
        assert_eq!(
            (
                key_status(&mut ann_store, "ann@example.org", &[bob()]),
                smime,
                read.trust.encrypted,
                read.message.text
            ),
            (
                KeyStatus {
                    own: true,
                    encrypts: true,
                    smime: true,
                    ..KeyStatus::default()
                },
                true,
                true,
                Some("Meet at noon.".into())
            )
        );
    }

    #[test]
    fn a_sender_with_a_key_and_a_certificate_uses_openpgp() {
        let (_dir, mut store, _) = with_key(&ann());
        let (_bob_dir, _, bob_key) = with_key(&bob());
        store
            .import_public_key("bob@example.org", &bob_key.to_bytes().unwrap())
            .unwrap();
        with_certificate(&mut store, &Ca::new("Test CA"), &ann());
        let (built, local) = draft(ann(), bob(), true, true);
        let raw = outgoing(&mut store, &built, &local).unwrap();
        assert_eq!(
            (
                key_status(&mut store, "ann@example.org", &[bob()]).smime,
                mail_mime::pgp_payload(&raw).is_some(),
                mail_mime::smime_payload(&raw)
            ),
            (false, true, None)
        );
    }

    #[test]
    fn reading_mail_keeps_the_key_its_autocrypt_header_offers() {
        let (raw, mut bob_store, _, _dirs) = ann_to_bob(false, false);
        read(raw, Some(&ann()), None, &mut bob_store);
        assert!(contact_key(&bob_store, "ann@example.org").is_some());
    }

    #[test]
    fn reading_smime_mail_keeps_the_key_its_autocrypt_header_offers() {
        let (_ann_dir, mut ann_store) = store();
        with_certificate(&mut ann_store, &Ca::new("Test CA"), &ann());
        let (built, local) = draft(ann(), bob(), false, true);
        let signed = outgoing(&mut ann_store, &built, &local).unwrap();
        let (_key_dir, _, ann_key) = with_key(&ann());
        let header = mail_pgp::autocrypt_header("ann@example.org", &ann_key).unwrap();
        let raw = [format!("Autocrypt: {header}\r\n").into_bytes(), signed].concat();
        let (_bob_dir, mut bob_store) = store();
        read(raw, Some(&ann()), None, &mut bob_store);
        assert!(contact_key(&bob_store, "ann@example.org").is_some());
    }

    #[test]
    fn the_autocrypt_header_of_mail_from_yourself_is_not_kept_as_a_contact_key() {
        let (_dir, mut store, _) = with_key(&ann());
        let (built, local) = draft(ann(), ann(), false, false);
        let raw = outgoing(&mut store, &built, &local).unwrap();
        read(raw, Some(&ann()), None, &mut store);
        assert_eq!(store.public_keys().unwrap(), Vec::new());
    }

    #[test]
    fn mail_from_a_sender_without_a_key_of_their_own_has_no_autocrypt_header() {
        let (_dir, mut store) = store();
        let (built, local) = draft(ann(), bob(), false, false);
        let raw = outgoing(&mut store, &built, &local).unwrap();
        assert!(!String::from_utf8_lossy(&raw).contains("Autocrypt:"));
    }

    #[test]
    fn the_next_message_offers_the_extended_key_in_its_autocrypt_header() {
        let (_dir, mut store) = store();
        let key = mail_pgp::testing::TestKey::new(&["ann@example.org"])
            .certify(1, Some(10))
            .save(&mut Keys(&mut store));
        let until = SystemTime::now() + std::time::Duration::from_secs(24 * 60 * 60);
        let extended = mail_pgp::set_expiry(&key.fingerprint(), Some(until), &mut Keys(&mut store)).unwrap();
        let (built, local) = draft(ann(), bob(), false, false);
        let raw = outgoing(&mut store, &built, &local).unwrap();
        assert_eq!(mail_pgp::autocrypt_key(&raw, "ann@example.org"), Some(extended));
    }

    #[test]
    fn a_backup_is_dated_once_its_file_is_written() {
        let (dir, mut store, key) = with_key(&ann());
        let to = dir.path().join("backup.asc");

        back_up(&mut store, &key.fingerprint(), "correct horse", &to).unwrap();
        let until = SystemTime::now() + std::time::Duration::from_secs(24 * 60 * 60);
        mail_pgp::set_expiry(&key.fingerprint(), Some(until), &mut Keys(&mut store)).unwrap();

        let armored = std::fs::read_to_string(&to).unwrap();
        let (_other_dir, mut other) = self::store();
        let restored = mail_pgp::import_secret_key(&armored, "correct horse", &mut Keys(&mut other)).unwrap();
        let backup = store.key_backup(&key.fingerprint().0).unwrap().unwrap();
        assert_eq!(
            (restored, PublicKey::from_bytes(&backup.held).unwrap()),
            (key.clone(), key)
        );
    }

    #[test]
    fn each_state_of_a_key_has_its_next_step() {
        use mail_pgp::testing::{Subkey, TestKey, day};
        let ann = || TestKey::new(&["ann@example.org"]);
        let older = || ann().certify(1, Some(20));
        let signing_until =
            |days| TestKey::with_signing_subkey(&["ann@example.org"]).bind(Subkey::Signing, 1, Some(days));
        let now = day(100);
        let of = |keys: &[TestKey], backed_up: bool, certificate: Option<Certified>| {
            let keys: Vec<_> = keys.iter().map(TestKey::public_key).collect();
            let backups = keys
                .iter()
                .filter(|_| backed_up)
                .map(|key| (key.fingerprint(), day(50)))
                .collect();
            let addresses = ["ann@example.org".to_owned(), "bob@example.org".to_owned()];
            let own = OwnKeys {
                keys: &keys,
                backups: &backups,
                addresses: &addresses,
                now,
            };
            let (state, key) = own.of("ann@example.org", certificate);
            let which = key.map(|key| keys.iter().position(|other| other == key).unwrap());
            (state, state.next(), which)
        };
        let table = [
            (of(&[], false, None), KeyState::NoKey, Some(KeyStep::Create), None),
            (
                of(&[ann()], false, None),
                KeyState::NotBackedUp,
                Some(KeyStep::BackUp),
                Some(0),
            ),
            (
                of(&[ann()], true, None),
                KeyState::BackedUp(day(50)),
                None,
                Some(0),
            ),
            (
                of(&[ann().certify(1, Some(131))], true, None),
                KeyState::BackedUp(day(50)),
                None,
                Some(0),
            ),
            (
                of(&[ann().certify(1, Some(130))], true, None),
                KeyState::Expires(day(130)),
                Some(KeyStep::Extend),
                Some(0),
            ),
            (
                of(&[older(), ann().certify(1, Some(60))], true, None),
                KeyState::Expired(day(60)),
                Some(KeyStep::Extend),
                Some(1),
            ),
            (
                of(&[ann().bind(Subkey::Encryption, 1, Some(130))], true, None),
                KeyState::Expires(day(130)),
                Some(KeyStep::Extend),
                Some(0),
            ),
            (
                of(&[ann().bind(Subkey::Encryption, 1, Some(10))], true, None),
                KeyState::EncryptionExpired(day(10)),
                Some(KeyStep::Extend),
                Some(0),
            ),
            (
                of(
                    &[TestKey::with_signing_subkey(&["ann@example.org"])
                        .bind(Subkey::Encryption, 1, Some(10))
                        .bind(Subkey::Signing, 1, Some(10))],
                    true,
                    None,
                ),
                KeyState::Expired(day(10)),
                Some(KeyStep::Extend),
                Some(0),
            ),
            (
                of(&[ann().revoke_subkey(Subkey::Encryption, 1)], false, None),
                KeyState::CannotEncrypt,
                Some(KeyStep::Create),
                Some(0),
            ),
            (
                of(&[signing_until(10)], false, None),
                KeyState::SigningExpired(day(10)),
                Some(KeyStep::Extend),
                Some(0),
            ),
            (
                of(
                    &[TestKey::with_signing_subkey(&["ann@example.org"]).revoke_subkey(Subkey::Signing, 1)],
                    false,
                    None,
                ),
                KeyState::CannotSign,
                Some(KeyStep::Create),
                Some(0),
            ),
            (
                of(&[signing_until(130)], true, None),
                KeyState::SigningExpires(day(130)),
                Some(KeyStep::Extend),
                Some(0),
            ),
            (
                of(&[signing_until(131)], true, None),
                KeyState::BackedUp(day(50)),
                None,
                Some(0),
            ),
            (
                of(
                    &[signing_until(120).bind(Subkey::Encryption, 1, Some(110))],
                    true,
                    None,
                ),
                KeyState::Expires(day(110)),
                Some(KeyStep::Extend),
                Some(0),
            ),
            (
                of(
                    &[signing_until(110).bind(Subkey::Encryption, 1, Some(120))],
                    true,
                    None,
                ),
                KeyState::SigningExpires(day(110)),
                Some(KeyStep::Extend),
                Some(0),
            ),
            (
                of(
                    &[ann().revoke_subkey(Subkey::Encryption, 1), signing_until(10)],
                    true,
                    None,
                ),
                KeyState::BackedUp(day(50)),
                None,
                Some(1),
            ),
            (
                of(&[ann().revoke(1)], true, None),
                KeyState::Revoked,
                Some(KeyStep::Create),
                Some(0),
            ),
            (
                of(&[TestKey::new(&["ann@example.net"])], true, None),
                KeyState::OtherAddress,
                Some(KeyStep::Create),
                None,
            ),
            (
                of(&[TestKey::new(&["bob@example.org"])], true, None),
                KeyState::NoKey,
                Some(KeyStep::Create),
                None,
            ),
            (
                of(&[], false, Some(Certified::SignsAndEncrypts)),
                KeyState::Certificate(Certified::SignsAndEncrypts),
                None,
                None,
            ),
            (
                of(&[], false, Some(Certified::Signs)),
                KeyState::Certificate(Certified::Signs),
                Some(KeyStep::Create),
                None,
            ),
            (
                of(&[older(), ann()], false, Some(Certified::SignsAndEncrypts)),
                KeyState::NotBackedUp,
                Some(KeyStep::BackUp),
                Some(1),
            ),
        ];
        for (row, (given, state, next, which)) in table.into_iter().enumerate() {
            assert_eq!(given, (state, next, which), "row {row}");
        }
    }

    #[test]
    fn a_key_no_account_uses_is_in_use_elsewhere_replaced_or_for_another_address() {
        use mail_pgp::testing::{Subkey, TestKey, day};
        let keys = [
            TestKey::new(&["ann@example.org"]).certify(1, Some(20)),
            TestKey::new(&["ann@example.org"]),
            TestKey::new(&["alias@example.org"]),
            TestKey::new(&["ann@example.net"]),
        ]
        .map(|key| key.public_key());
        let own = OwnKeys {
            keys: &keys,
            backups: &HashMap::new(),
            addresses: &["ann@example.org".to_owned(), "alias@example.org".to_owned()],
            now: day(100),
        };
        assert_eq!(
            [0, 2, 3].map(|key| own.spare(&keys[key])),
            [KeyState::Replaced, KeyState::NotBackedUp, KeyState::OtherAddress]
        );

        let encrypts = TestKey::with_signing_subkey(&["ann@example.org"]).bind(Subkey::Signing, 1, Some(10));
        let signer = || TestKey::new(&["ann@example.org"]);
        for (signs, state) in [
            (
                signer().revoke_subkey(Subkey::Encryption, 1),
                KeyState::CannotEncrypt,
            ),
            (
                signer().bind(Subkey::Encryption, 1, Some(10)),
                KeyState::EncryptionExpired(day(10)),
            ),
        ] {
            let keys = [signs.public_key(), encrypts.public_key()];
            let own = OwnKeys { keys: &keys, ..own };
            assert_eq!(own.of("ann@example.org", None).1, Some(&keys[1]));
            assert_eq!(own.spare(&keys[0]), state);
        }
    }

    #[test]
    fn why_a_backup_is_not_dated_is_logged_in_english() {
        let (_dir, mut store, key) = with_key(&ann());
        in_the_test_language();
        let none = ReadOnlyKeys(Vec::new());
        let failed = record_backup(&mut store, &key.fingerprint(), &none);
        assert_eq!(failed, Err("the key is gone".to_owned()));
    }

    #[cfg(unix)]
    #[test]
    fn a_backup_can_be_read_by_its_user_only() {
        use std::os::unix::fs::PermissionsExt as _;
        let (dir, mut store, key) = with_key(&ann());
        let to = dir.path().join("backup.asc");
        std::fs::write(&to, "an older backup").unwrap();
        std::fs::set_permissions(&to, std::fs::Permissions::from_mode(0o644)).unwrap();
        back_up(&mut store, &key.fingerprint(), "correct horse", &to).unwrap();
        let mode = std::fs::metadata(&to).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn a_failed_backup_stores_no_date() {
        let (dir, mut store, key) = with_key(&ann());
        let folder = dir.path().join("a folder");
        std::fs::create_dir(&folder).unwrap();
        for to in [folder, dir.path().join("nowhere").join("backup.asc")] {
            back_up(&mut store, &key.fingerprint(), "correct horse", &to).unwrap_err();
        }
        assert_eq!(store.key_backup(&key.fingerprint().0).unwrap(), None);
    }

    #[test]
    fn a_signature_without_a_key_for_the_sender_is_unverified() {
        let (raw, mut bob_store, _, _dirs) = ann_to_bob(false, true);
        let eve = address("Eve", "eve@example.org");
        let read = read(raw, Some(&eve), None, &mut bob_store);
        assert_eq!(
            read.trust.signature,
            Signature::UnknownKey("eve@example.org".into())
        );
    }

    #[test]
    fn a_signature_by_a_key_not_for_the_sender_names_its_signer() {
        let (_dir, mut store, _) = with_key(&ann());
        let (built, local) = draft(ann(), ann(), false, true);
        let raw = outgoing(&mut store, &built, &local).unwrap();
        let eve = address("Eve", "eve@example.org");
        let read = read(raw, Some(&eve), None, &mut store);
        assert_eq!(
            read.trust.signature,
            Signature::OtherSigner("ann@example.org".into())
        );
    }

    #[test]
    fn an_encrypted_draft_read_back_from_drafts_is_not_edited() {
        let (raw, mut bob_store, _, _dirs) = ann_to_bob(true, false);
        let read = read(raw, Some(&ann()), None, &mut bob_store);
        let identities = engine::Identities::new(engine::Identity {
            name: ann().name,
            email: ann().email,
            reply_to: None,
            signature: String::new(),
        });
        assert_eq!(
            crate::inbox::editable(&read, &identities).err().as_deref(),
            Some("An encrypted draft can't be edited here.")
        );
    }

    #[test]
    fn mail_none_of_your_keys_opens_says_so() {
        let (raw, _, _, _dirs) = ann_to_bob(true, false);
        let (_dir, mut carol_store, _) = with_key(&address("Carol", "carol@example.org"));
        let read = read(raw, Some(&ann()), None, &mut carol_store);
        assert_eq!(
            read.trust.undecryptable.as_deref(),
            Some("none of your keys opens it")
        );
    }

    #[test]
    fn encrypting_to_a_recipient_without_a_key_is_refused() {
        let (_dir, mut store, _) = with_key(&ann());
        let (built, local) = draft(ann(), bob(), true, false);
        assert_eq!(
            outgoing(&mut store, &built, &local).map_err(|error| error.to_string()),
            Err("there's no key to encrypt to bob@example.org".into())
        );
    }

    #[test]
    fn a_recipient_with_a_contact_key_is_not_missing_and_a_usable_key_is_not_lapsed() {
        let (_dir, mut store, _) = with_key(&ann());
        let (_bob_dir, _, bob_key) = with_key(&bob());
        store
            .import_public_key("bob@example.org", &bob_key.to_bytes().unwrap())
            .unwrap();
        let carol = address("Carol", "carol@example.org");
        assert_eq!(
            key_status(&mut store, "ann@example.org", &[bob(), carol, ann()]),
            KeyStatus {
                lapsed: false,
                own: true,
                encrypts: true,
                missing: vec!["carol@example.org".into()],
                smime: false,
                unaccepted: Vec::new(),
                unusable: Vec::new(),
                unknown: vec!["carol@example.org".into()],
                pending: Vec::new(),
            }
        );
    }

    /// GnuPG's key for `Bob <bob@example.org>` that can sign but has no encryption subkey.
    const BOB_SIGNING_ONLY: &str = include_str!("../../pgp/tests/fixtures/bob-signing-only.pub.asc");

    #[test]
    fn a_recipient_whose_key_cannot_encrypt_is_missing() {
        let (_dir, mut store, _) = with_key(&ann());
        import_public_key(&mut store, BOB_SIGNING_ONLY).unwrap();
        assert_eq!(
            key_status(&mut store, "ann@example.org", &[bob()]).missing,
            vec!["bob@example.org".to_owned()]
        );
    }

    /// GnuPG's unprotected secret key for `Ann <ann@example.org>` that can sign but has no
    /// encryption subkey.
    const ANN_SIGNING_ONLY: &str = include_str!("../tests/fixtures/ann-signing-only.sec.asc");

    #[test]
    fn a_sender_whose_key_cannot_encrypt_can_only_sign() {
        let (_dir, mut store) = store();
        mail_pgp::import_secret_key(ANN_SIGNING_ONLY, "", &mut Keys(&mut store)).unwrap();
        assert_eq!(
            key_status(&mut store, "ann@example.org", &[ann()]),
            KeyStatus {
                own: true,
                encrypts: false,
                missing: vec!["ann@example.org".into()],
                ..KeyStatus::default()
            }
        );
    }

    #[test]
    fn plain_mail_goes_out_when_a_secret_key_cannot_be_read() {
        let (_dir, mut store) = store();
        store.save_secret_key("BROKEN", b"not a key").unwrap();
        let (built, local) = draft(ann(), bob(), false, false);
        let raw = outgoing(&mut store, &built, &local).unwrap();
        assert!(!String::from_utf8_lossy(&raw).contains("Autocrypt:"));
    }

    #[test]
    fn a_recipient_whose_kept_key_no_longer_reads_is_missing() {
        let (_dir, mut store, _) = with_key(&ann());
        store.import_public_key("bob@example.org", b"not a key").unwrap();
        assert_eq!(
            key_status(&mut store, "ann@example.org", &[bob()]).missing,
            vec!["bob@example.org".to_owned()]
        );
    }

    #[test]
    fn an_imported_public_key_is_kept_for_its_address() {
        let (_dir, mut store) = store();
        let (_bob_dir, _, bob_key) = with_key(&bob());
        let note = import_public_key(&mut store, &bob_key.to_armored().unwrap()).unwrap();
        assert_eq!(
            (note.as_str(), contact_keys(&store).unwrap()),
            (
                "Imported the key for bob@example.org.",
                vec![contact("bob@example.org", &bob_key)]
            )
        );
    }

    #[test]
    fn a_contact_s_key_is_copied_armored_from_the_store() {
        let (_dir, mut store) = store();
        let (_bob_dir, _, bob_key) = with_key(&bob());
        import_public_key(&mut store, &bob_key.to_armored().unwrap()).unwrap();
        let armored = armored_contact_key(&store, "bob@example.org").unwrap();
        assert_eq!(
            (
                PublicKey::from_armored(&armored).unwrap(),
                armored_contact_key(&store, "carol@example.org")
            ),
            (bob_key, Err("No key is kept for carol@example.org.".into()))
        );
    }

    /// GnuPG's key with the user IDs `Bob <bob@example.org>` and `Boss <boss@example.org>`.
    const BOB_AND_BOSS: &str = include_str!("../tests/fixtures/bob-and-boss.pub.asc");

    #[test]
    fn importing_a_key_with_another_address_keeps_that_address_s_own_key() {
        let (_dir, mut store) = store();
        let (_boss_dir, _, boss_key) = with_key(&address("Boss", "boss@example.org"));
        import_public_key(&mut store, &boss_key.to_armored().unwrap()).unwrap();
        let note = import_public_key(&mut store, BOB_AND_BOSS).unwrap();
        let bob_key = PublicKey::from_armored(BOB_AND_BOSS).unwrap();
        assert_eq!(
            (note.as_str(), contact_keys(&store).unwrap()),
            (
                "Imported the key for bob@example.org. Kept the other keys of boss@example.org.",
                vec![
                    contact("bob@example.org", &bob_key),
                    contact("boss@example.org", &boss_key)
                ]
            )
        );
    }

    #[test]
    fn mail_is_encrypted_to_the_key_kept_for_each_address() {
        let (_dir, mut store, _) = with_key(&ann());
        let boss = address("Boss", "boss@example.org");
        let (_boss_dir, mut boss_store, boss_key) = with_key(&boss);
        import_public_key(&mut store, &boss_key.to_armored().unwrap()).unwrap();
        import_public_key(&mut store, BOB_AND_BOSS).unwrap();
        let (mut built, mut local) = draft(ann(), bob(), true, true);
        built.cc = vec![boss.clone()];
        local.cc = vec![boss];
        let raw = outgoing(&mut store, &built, &local).unwrap();
        let read = read(raw, Some(&ann()), None, &mut boss_store);
        assert_eq!(read.message.text, Some("Meet at noon.".into()));
    }

    #[test]
    fn a_key_with_several_addresses_is_kept_for_each_without_another_key() {
        let (_dir, mut store) = store();
        let note = import_public_key(&mut store, BOB_AND_BOSS).unwrap();
        assert_eq!(
            (
                note.contains("bob@example.org"),
                note.contains("boss@example.org"),
                store.public_keys().unwrap().len()
            ),
            (true, true, 2)
        );
    }

    #[test]
    fn encrypting_to_another_identity_of_your_own_uses_its_key() {
        let (_dir, mut store, _) = with_key(&ann());
        let ann_work = address("Ann", "ann@work.example");
        mail_pgp::generate_key(&ann_work, &mut Keys(&mut store)).unwrap();
        assert_eq!(
            key_status(&mut store, "ann@example.org", std::slice::from_ref(&ann_work)).missing,
            Vec::<String>::new()
        );
        let (built, local) = draft(ann(), ann_work, true, true);
        let raw = outgoing(&mut store, &built, &local).unwrap();
        let read = read(raw, Some(&ann()), None, &mut store);
        assert_eq!(read.message.text, Some("Meet at noon.".into()));
    }

    #[test]
    fn signed_mail_from_a_list_keeps_its_unsubscribe() {
        let (raw, mut bob_store, _, _dirs) = ann_to_bob(false, true);
        let raw = [
            b"List-Unsubscribe: <https://lists.example.org/leave>\r\n".to_vec(),
            raw,
        ]
        .concat();
        let read = read(raw, Some(&ann()), None, &mut bob_store);
        assert_eq!(
            read.message.unsubscribe,
            Some(mail_mime::Unsubscribe::Browser(
                "https://lists.example.org/leave".into()
            ))
        );
    }

    /// GnuPG's P-384 key for Ann, an ECDSA primary key and an ECDH subkey without a passphrase, and plain mail
    /// from Bob that her mail server encrypted to it as it arrived, as Homebase's does.
    const ANN_P384: &str = include_str!("../../pgp/tests/fixtures/p384.sec.asc");
    const ENCRYPTED_AT_REST: &str = include_str!("../../pgp/tests/fixtures/encrypted-at-rest.eml");

    #[test]
    fn mail_the_server_encrypted_to_a_p384_key_is_found_and_read_with_its_attachment() {
        let (_dir, mut store) = store();
        crate::demo::seed(&mut store, 0).unwrap();
        mail_pgp::import_secret_key(ANN_P384, "", &mut Keys(&mut store)).unwrap();
        let id = crate::demo::deliver(&mut store, ENCRYPTED_AT_REST.as_bytes())
            .unwrap()
            .unwrap();
        let query = Query::parse("from:bob quarterly budget");
        let found = store.search(&query, Order::Relevance, 10).unwrap();
        let raw = store.body(id).unwrap().unwrap();
        let read = read(raw, Some(&bob()), None, &mut store);
        let [attachment] = &read.message.attachments[..] else {
            panic!("{:?}", read.message.attachments);
        };
        assert_eq!(
            (
                found.any_word,
                found.messages.iter().map(|found| found.id).collect::<Vec<_>>(),
                read.trust,
                read.message.text.as_deref().map(str::trim_end),
                attachment.name.as_deref(),
                mail_mime::part_content(&read.raw, &attachment.part)
            ),
            (
                false,
                vec![id],
                Trust {
                    encrypted: true,
                    ..Trust::default()
                },
                Some("Hello Ann,\r\n\r\nthe budget is attached.\r\n\r\nBob"),
                Some("budget.csv"),
                Some(b"item,cost\r\ntea,3\r\n".to_vec())
            )
        );
    }

    /// GnuPG's clearsigned message from Bob, with nothing around the signed block.
    const INLINE_SIGNED: &str = include_str!("../../pgp/tests/fixtures/inline-signed.eml");

    #[test]
    fn an_attachment_beside_an_inline_signed_block_is_listed_as_unprotected() {
        let mut raw = INLINE_SIGNED.replace(
            "Content-Type: text/plain; charset=utf-8\r\n\r\n",
            "Content-Type: multipart/mixed; boundary=\"mix\"\r\n\r\n\
             --mix\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n",
        );
        raw.push_str(
            "--mix\r\nContent-Type: application/pdf\r\n\
             Content-Disposition: attachment; filename=\"invoice.pdf\"\r\n\r\n%PDF\r\n--mix--\r\n",
        );
        let (_dir, mut store) = store();
        let read = read(raw.clone().into_bytes(), Some(&bob()), None, &mut store);
        let attachments: Vec<_> = read
            .message
            .attachments
            .iter()
            .map(|attachment| (attachment.name.as_deref(), attachment.part.clone()))
            .collect();
        assert_eq!(
            (attachments, read.trust.unprotected_attachments, read.raw),
            (vec![(Some("invoice.pdf"), vec![2])], true, raw.into_bytes())
        );
    }

    #[test]
    fn importing_something_else_as_a_public_key_says_so() {
        let (_dir, mut store) = store();
        assert_eq!(
            import_public_key(&mut store, "hello").map(|_| ()),
            Err("That isn't an armored public key.".into())
        );
    }

    #[test]
    fn a_key_found_online_is_not_encrypted_to_until_accepted() {
        let (_dir, mut store, _) = with_key(&ann());
        let (_bob_dir, _, bob_key) = with_key(&bob());
        found(&mut store, "bob@example.org", &bob_key, Acceptance::Undecided);
        let before = key_status(&mut store, "ann@example.org", &[bob()]);
        set_acceptance(
            &mut store,
            "bob@example.org",
            &bob_key.fingerprint(),
            Acceptance::Accepted,
        )
        .unwrap();
        let after = key_status(&mut store, "ann@example.org", &[bob()]);
        assert_eq!(
            (before.unaccepted, before.unknown, after.missing),
            (vec!["bob@example.org".to_owned()], Vec::new(), Vec::new())
        );
    }

    #[test]
    fn a_pending_key_change_warns_and_keeps_encrypting_to_the_accepted_key() {
        let (_dir, mut store, _) = with_key(&ann());
        let (_bob_dir, _, bob_key) = with_key(&bob());
        let (_forger_dir, _, forged) = with_key(&bob());
        let offer = |store: &mut Store, key: &PublicKey, secs: u64| {
            let sent = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(secs);
            store
                .collect_autocrypt_key("bob@example.org", &key.to_bytes().unwrap(), sent)
                .unwrap();
        };
        offer(&mut store, &bob_key, 100);
        set_acceptance(
            &mut store,
            "bob@example.org",
            &bob_key.fingerprint(),
            Acceptance::Accepted,
        )
        .unwrap();
        offer(&mut store, &forged, 200);
        let status = key_status(&mut store, "ann@example.org", &[bob()]);
        let own = own_keys(&store).unwrap();
        assert_eq!(
            (
                status.pending,
                status.missing,
                recipient_key(&store, &own, "bob@example.org").map(|key| key.fingerprint()),
                contact_keys(&store).unwrap()
            ),
            (
                vec!["bob@example.org".to_owned()],
                Vec::new(),
                Some(bob_key.fingerprint()),
                vec![ContactKey {
                    origin: KeyOrigin::Autocrypt,
                    acceptance: Acceptance::Accepted,
                    pending: Some(forged.fingerprint()),
                    ..contact("bob@example.org", &bob_key)
                }]
            )
        );
    }

    #[test]
    fn a_new_key_is_taken_only_as_the_one_the_user_compared_and_is_then_verified() {
        let (_dir, mut store) = store();
        let keys = [1, 2, 3].map(|_| with_key(&bob()).2);
        let offer = |store: &mut Store, key: &PublicKey, secs: u64| {
            let sent = SystemTime::UNIX_EPOCH + Duration::from_secs(secs);
            store
                .collect_autocrypt_key("bob@example.org", &key.to_bytes().unwrap(), sent)
                .unwrap();
        };
        offer(&mut store, &keys[0], 100);
        let first = keys[0].fingerprint();
        set_acceptance(&mut store, "bob@example.org", &first, Acceptance::Accepted).unwrap();
        offer(&mut store, &keys[1], 200);
        offer(&mut store, &keys[2], 300);
        let kept = |store: &Store| {
            let key = contact_keys(store).unwrap().remove(0);
            (key.fingerprint, key.acceptance, key.pending)
        };
        let [_, second, third] = keys.each_ref().map(PublicKey::fingerprint);
        let stale = decide_pending_key(&mut store, "bob@example.org", &second, true);
        assert!(stale.is_err());
        assert_eq!(kept(&store), (first, Acceptance::Accepted, Some(third.clone())));
        decide_pending_key(&mut store, "bob@example.org", &third, true).unwrap();
        assert_eq!(kept(&store), (third, Acceptance::Verified, None));
        let gone = set_acceptance(&mut store, "bob@example.org", &second, Acceptance::Verified);
        assert!(gone.is_err());
    }

    #[test]
    fn a_rejected_key_is_not_encrypted_to_nor_looked_up_again() {
        let (_dir, mut store, _) = with_key(&ann());
        let (_bob_dir, _, bob_key) = with_key(&bob());
        import_public_key(&mut store, &bob_key.to_armored().unwrap()).unwrap();
        set_acceptance(
            &mut store,
            "bob@example.org",
            &bob_key.fingerprint(),
            Acceptance::Rejected,
        )
        .unwrap();
        let status = key_status(&mut store, "ann@example.org", &[bob()]);
        assert_eq!(
            (status.missing, status.unaccepted, status.unknown),
            (vec!["bob@example.org".to_owned()], Vec::new(), Vec::new())
        );
    }

    const BOB_WKD: &str = "/openpgpkey.example.org/.well-known/openpgpkey/example.org/hu/\
                           jycbiujnsxs47xrkethgtj69xuunurok?l=bob";

    #[test]
    fn a_key_found_on_wkd_is_kept_undecided() {
        let (_dir, mut store) = store();
        let (_bob_dir, _, bob_key) = with_key(&bob());
        let bob_as_typed = BOB_WKD.replace("?l=bob", "?l=Bob");
        let server = fixture::HttpServer::start(vec![(bob_as_typed, 200, bob_key.to_bytes().unwrap())]);
        let client = mail_pgp::HttpsKeys::via(&server.base());
        let note = find_key(&mut store, &client, "Bob@example.org").unwrap();
        let kept = contact_keys(&store).unwrap();
        assert_eq!(
            (note.as_str(), kept),
            (
                "Found a key for bob@example.org (Web Key Directory). Compare it, or use it without checking.",
                vec![ContactKey {
                    origin: KeyOrigin::Wkd,
                    acceptance: Acceptance::Undecided,
                    encrypts: false,
                    ..contact("bob@example.org", &bob_key)
                }]
            )
        );
    }

    /// What `Look for a key` says of bob's key on WKD when `kept` already holds another key for him.
    fn found_beside(kept: impl FnOnce(&mut Store)) -> String {
        let (_dir, mut store) = store();
        kept(&mut store);
        let (_bob_dir, _, bob_key) = with_key(&bob());
        let server = fixture::HttpServer::start(vec![(BOB_WKD.to_owned(), 200, bob_key.to_bytes().unwrap())]);
        find_key(
            &mut store,
            &mail_pgp::HttpsKeys::via(&server.base()),
            "bob@example.org",
        )
        .unwrap()
    }

    #[test]
    fn a_key_found_beside_an_undecided_autocrypt_key_says_that_one_is_kept() {
        let (_dir, _, other) = with_key(&bob());
        let note = found_beside(|store| {
            store
                .collect_autocrypt_key(
                    "bob@example.org",
                    &other.to_bytes().unwrap(),
                    SystemTime::UNIX_EPOCH,
                )
                .unwrap();
        });
        assert_eq!(
            note,
            "Found a key for bob@example.org (Web Key Directory), but kept the Autocrypt key you already have."
        );
    }

    #[test]
    fn a_key_found_beside_an_accepted_one_says_that_one_is_kept() {
        let (_dir, _, other) = with_key(&bob());
        let note = found_beside(|store| found(store, "bob@example.org", &other, Acceptance::Accepted));
        assert_eq!(
            note,
            "Found a key for bob@example.org (Web Key Directory), but kept the one you already decided on."
        );
    }

    #[test]
    fn an_address_with_no_key_online_keeps_none() {
        let (_dir, mut store) = store();
        let server = fixture::HttpServer::start(Vec::new());
        let client = mail_pgp::HttpsKeys::via(&server.base());
        assert_eq!(
            (
                find_key(&mut store, &client, "bob@example.org"),
                store.public_keys().unwrap()
            ),
            (Ok("No key found for bob@example.org.".to_owned()), Vec::new())
        );
    }

    #[test]
    fn a_sender_with_only_expired_and_revoked_keys_is_reported_lapsed_and_sends_no_key() {
        let (_dir, mut store) = with_unusable_keys();
        let (_bob_dir, _, bob_key) = with_key(&bob());
        import_public_key(&mut store, &bob_key.to_armored().unwrap()).unwrap();
        let refused = [(true, true), (true, false), (false, true)].map(|(encrypt, sign)| {
            let (built, local) = draft(ann(), bob(), encrypt, sign);
            outgoing(&mut store, &built, &local).map_err(|error| error.to_string())
        });
        let (built, local) = draft(ann(), bob(), false, false);
        let plain = outgoing(&mut store, &built, &local).unwrap();
        let no_key = "there's no key of yours for ann@example.org that can be used now";
        assert_eq!(refused, [(); 3].map(|()| Err(no_key.to_owned())));
        assert_eq!(
            (
                key_status(&mut store, "ann@example.org", &[bob()]),
                String::from_utf8_lossy(&plain).contains("Autocrypt:")
            ),
            (
                KeyStatus {
                    lapsed: true,
                    ..KeyStatus::default()
                },
                false
            )
        );
    }

    #[test]
    fn a_contact_whose_key_expired_or_was_revoked_counts_as_without_one() {
        use mail_pgp::testing::{Subkey, TestKey};
        let (_dir, mut store, own) = with_key(&ann());
        let key = || TestKey::new(&["bob@example.org"]);
        for (key, why, says) in [
            (key().certify(1, Some(10)), Unusable::Expired, "has expired"),
            (key().revoke(1), Unusable::Revoked, "has been revoked"),
            (
                key().bind(Subkey::Encryption, 1, Some(10)),
                Unusable::NoEncryptionSubkey,
                "can't encrypt",
            ),
        ] {
            import_public_key(&mut store, &key.public_key().to_armored().unwrap()).unwrap();
            let (built, local) = draft(ann(), bob(), true, true);
            assert_eq!(
                (
                    key_status(&mut store, "ann@example.org", &[bob()]),
                    outgoing(&mut store, &built, &local).map_err(|error| error.to_string()),
                    protection_lines(&store, &local)
                ),
                (
                    KeyStatus {
                        own: true,
                        encrypts: true,
                        missing: vec!["bob@example.org".into()],
                        unusable: vec![("bob@example.org".into(), why)],
                        ..KeyStatus::default()
                    },
                    Err(format!("the key for bob@example.org {says}")),
                    vec![
                        ("Signed with", own.fingerprint().0),
                        (
                            "Encrypted to",
                            format!("ann@example.org: {}", own.fingerprint().0)
                        ),
                    ]
                )
            );
        }
    }

    #[test]
    fn a_new_key_is_used_over_expired_and_revoked_ones() {
        let (_dir, mut store) = with_unusable_keys();
        let new = mail_pgp::generate_key(&ann(), &mut Keys(&mut store)).unwrap();
        let (built, local) = draft(ann(), ann(), true, true);
        let raw = outgoing(&mut store, &built, &local).unwrap();
        let status = key_status(&mut store, "ann@example.org", &[ann()]);
        assert_eq!(
            (
                (status.own, status.encrypts, status.missing),
                mail_pgp::autocrypt_key(&raw, "ann@example.org").map(|key| key.fingerprint()),
                protection_lines(&store, &local)
            ),
            (
                (true, true, Vec::new()),
                Some(new.fingerprint()),
                vec![
                    ("Signed with", new.fingerprint().0),
                    (
                        "Encrypted to",
                        format!("ann@example.org: {}", new.fingerprint().0)
                    ),
                ]
            )
        );
    }

    #[test]
    fn a_sender_with_a_certificate_and_only_expired_and_revoked_keys_uses_smime() {
        let (_dir, mut store) = with_unusable_keys();
        with_certificate(&mut store, &Ca::new("Test CA"), &ann());
        let (built, local) = draft(ann(), ann(), true, true);
        let raw = outgoing(&mut store, &built, &local).unwrap();
        assert_eq!(
            (
                key_status(&mut store, "ann@example.org", &[ann()]).smime,
                mail_mime::smime_payload(&raw).is_some()
            ),
            (true, true)
        );
    }

    #[test]
    fn autocrypt_offers_the_key_that_encrypts_not_the_one_that_only_signs() {
        use mail_pgp::testing::{Subkey, TestKey};
        let (_dir, mut store) = store();
        let (built, local) = draft(ann(), ann(), true, true);
        let (_, signed) = draft(ann(), ann(), false, true);
        let signs = TestKey::new(&["ann@example.org"])
            .bind(Subkey::Encryption, 1, Some(10))
            .save(&mut Keys(&mut store));
        let offered =
            |raw: &[u8]| mail_pgp::autocrypt_key(raw, "ann@example.org").map(|key| key.fingerprint());
        let alone = offered(&outgoing(&mut store, &built, &signed).unwrap());
        let encrypts = TestKey::with_signing_subkey(&["ann@example.org"])
            .revoke_subkey(Subkey::Signing, 1)
            .save(&mut Keys(&mut store));
        let status = key_status(&mut store, "ann@example.org", &[ann()]);
        let beside = offered(&outgoing(&mut store, &built, &local).unwrap());
        assert_eq!(
            (alone, beside, status.own, status.encrypts, status.missing),
            (None, Some(encrypts.fingerprint()), true, true, Vec::new())
        );
        assert_eq!(
            protection_lines(&store, &local),
            vec![
                ("Signed with", signs.fingerprint().0),
                (
                    "Encrypted to",
                    format!("ann@example.org: {}", encrypts.fingerprint().0)
                ),
            ]
        );
    }
}
