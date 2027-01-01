//! OpenPGP with the keys kept in the store: reading protected mail, and signing and encrypting what
//! goes out. Secret keys never leave the encrypted store (ADR-0003).

use std::fmt;
use std::time::SystemTime;

use engine::{Acceptance, Address, KeyOrigin, LocalDraft, MessageId};
use mail_mime::{Draft, ParsedMessage, build_message};
use mail_pgp::{
    Error, Fingerprint, KeyClient, Opened, Protection, PublicKey, ReadOnlyKeys, SecretKeyStore,
    SignatureCheck, SignatureStatus, Unusable, own_encryption_key, own_signing_key,
};
use mail_store::Store;
use zeroize::Zeroizing;

use crate::trust::{Doubt, Sender, Signature, Trust, Undecryptable};
use crate::{Unprotected, smime};

/// The store as rPGP's key store: secret keys stay inside the encrypted database.
pub struct Keys<'a>(pub &'a mut Store);

impl SecretKeyStore for Keys<'_> {
    fn save_secret_key(&mut self, fingerprint: &Fingerprint, key: Vec<u8>) -> mail_pgp::Result<()> {
        self.0
            .save_secret_key(&fingerprint.0, &Zeroizing::new(key))
            .map_err(|error| Error::Store(error.to_string()))
    }

    fn secret_keys(&self) -> mail_pgp::Result<Vec<Vec<u8>>> {
        self.0
            .secret_keys()
            .map_err(|error| Error::Store(error.to_string()))
    }
}

/// The public keys of the user's own secret keys.
pub fn own_keys(store: &Store) -> mail_pgp::Result<Vec<PublicKey>> {
    let secret = store
        .secret_keys()
        .map_err(|error| Error::Store(error.to_string()))?;
    mail_pgp::public_keys(&ReadOnlyKeys(secret))
}

/// A contact's key, where it came from and what the user decided about it.
pub struct Contact {
    pub key: PublicKey,
    pub origin: KeyOrigin,
    pub acceptance: Acceptance,
}

impl Contact {
    /// Whether mail is encrypted to it, as [`Acceptance::encrypts`] decides.
    pub fn encrypts(&self) -> bool {
        self.acceptance.encrypts(self.origin)
    }
}

/// The key kept for a contact's `email`.
pub fn contact_key(store: &Store, email: &str) -> Option<Contact> {
    let kept = store.public_key(email).ok().flatten()?;
    let key = PublicKey::from_bytes(&kept.key)
        .inspect_err(|error| log::warn!("a contact's key can't be read: {error}"))
        .ok()?;
    Some(Contact {
        key,
        origin: kept.origin,
        acceptance: kept.acceptance,
    })
}

/// The key mail to `email` is encrypted to: the user's own when it is one of their
/// addresses and they have a usable one, otherwise the one kept for it, if the user lets it be used.
pub fn recipient_key(store: &Store, own: &[PublicKey], email: &str) -> Option<PublicKey> {
    own_encryption_key(own, email, SystemTime::now())
        .cloned()
        .or_else(|| {
            contact_key(store, email)
                .filter(Contact::encrypts)
                .map(|contact| contact.key)
        })
}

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
            let mut trust = trust_of(&opened, from, &own, contact.as_ref());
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
                undecryptable: Some(undecryptable(&error)),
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

/// Who `message` is from, `from` as it says, once `store` has which key `signer` found signed it.
pub fn sender(
    store: &mut Store,
    message: MessageId,
    from: &Address,
    signer: Option<&Signer>,
) -> mail_store::Result<Sender> {
    if let Some(signer) = signer {
        let verified = signer.verified.as_ref();
        store.pin_key(&from.email, verified.map(|key| key.0.as_str()))?;
        if let Some(check) = &signer.signed {
            let by = check.signer.as_ref();
            // Another key than the one the user verified stays another, whatever became of it.
            let is_another = verified.is_some_and(|verified| Some(verified) != by);
            match (check.status, by) {
                (SignatureStatus::Invalid, _) => {}
                (SignatureStatus::UnknownKey, _) => store.signed_by(message, None)?,
                (status, Some(key)) if status == SignatureStatus::Valid || is_another => {
                    store.signed_by(message, Some(&key.0))?;
                }
                _ => store.signed_by(message, Some(mail_store::FORMER_KEY))?,
            }
        }
    }
    let trust = store.trust(message)?;
    Ok(Sender {
        address: from.email.clone(),
        own: store.is_own(&from.email)?,
        tier: trust.tier,
        found: trust.authentication,
    })
}

fn undecryptable(error: &Error) -> Undecryptable {
    match error {
        Error::NoDecryptionKey => Undecryptable::NoKey,
        Error::TooLarge => Undecryptable::TooLarge,
        _ => Undecryptable::Damaged,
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
    if let Err(error) = keep_offered(store, &from.email, key, sent) {
        log::warn!("a sender's Autocrypt key wasn't kept: {error}");
    }
}

/// Keeps `offered`, the key that mail from `email` sent at `sent` offers. When it is a copy of the key
/// already kept, that one gets what it adds, and so it does from a copy that waits for the user: only
/// another key needs them to compare it.
fn keep_offered(
    store: &mut Store,
    email: &str,
    mut offered: PublicKey,
    sent: SystemTime,
) -> mail_pgp::Result<()> {
    let failed = |error: mail_store::Error| Error::Store(error.to_string());
    if let Some(kept) = store.public_key(email).map_err(failed)?
        && let Ok(mut key) = PublicKey::from_bytes(&kept.key)
    {
        let fingerprint = key.fingerprint();
        let is_copy = |key: &PublicKey| key.fingerprint() == fingerprint;
        let mut waiting = None;
        if let Some(pending) = kept.pending
            && let Ok(copy) = PublicKey::from_bytes(&pending)
            && is_copy(&copy)
        {
            key = key.merged(copy)?;
            waiting = Some(pending);
        }
        if is_copy(&offered) {
            key = key.merged(offered)?;
            offered = key.clone();
        }
        let renewed = key.to_bytes()?;
        if renewed != kept.key
            && !store
                .update_public_key(email, &kept.key, &renewed)
                .map_err(failed)?
        {
            return Ok(());
        }
        if let Some(waiting) = waiting {
            store.dismiss_pending_key(email, &waiting).map_err(failed)?;
        }
    }
    store
        .collect_autocrypt_key(email, &offered.to_bytes()?, sent)
        .map_err(failed)
}

/// The trust line of `opened` from `from`, checked with the user's `own` keys and the sender's
/// `contact` key, trusted as far as the user accepted it.
fn trust_of(opened: &Opened, from: Option<&Address>, own: &[PublicKey], contact: Option<&Contact>) -> Trust {
    let sender = from.map_or_default(|from| from.email.clone());
    let signature = match &opened.signature {
        None => Signature::None,
        Some(check) => match check.status {
            SignatureStatus::Invalid => Signature::Bad,
            SignatureStatus::UnknownKey => Signature::UnknownKey(sender),
            status => {
                let doubt = match status {
                    SignatureStatus::Revoked => Some(Doubt::Revoked),
                    SignatureStatus::Expired => Some(Doubt::Expired),
                    SignatureStatus::Uncheckable => Some(Doubt::Uncheckable),
                    _ => None,
                };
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
                let name = || sender.clone();
                match signer {
                    Some((key, acceptance, origin)) if key.has_email(&sender) => match (acceptance, doubt) {
                        (Acceptance::Rejected, _) => Signature::Rejected(name()),
                        (_, Some(doubt)) => Signature::Unverified(name(), doubt),
                        (Acceptance::Verified, None) => Signature::Verified(name()),
                        (Acceptance::Accepted, None) => Signature::Accepted(name()),
                        (Acceptance::Undecided, None) => Signature::Undecided(name(), origin),
                    },
                    Some((key, _, _)) => {
                        Signature::OtherSigner(key.emails().first().cloned().unwrap_or_default())
                    }
                    None => Signature::UnknownKey(sender),
                }
            }
        },
    };
    Trust {
        encrypted: opened.encrypted,
        quantum_safe: opened.encrypted.then_some(opened.quantum_safe),
        signature,
        subject_signed: opened.subject_signed,
        protected_part: opened.message.protected_part,
        ..Trust::default()
    }
}

/// Records what the user decided about the key kept for `email`, whose fingerprint is `shown`. Says
/// whether it did: not when mail read since it was shown offered another key, or none is kept.
pub fn decide(
    store: &mut Store,
    email: &str,
    shown: &Fingerprint,
    acceptance: Acceptance,
) -> mail_store::Result<bool> {
    let kept = store.public_key(email)?.map(|kept| kept.key);
    let shown = kept.filter(|key| PublicKey::from_bytes(key).is_ok_and(|key| key.fingerprint() == *shown));
    shown.map_or(Ok(false), |key| store.set_acceptance(email, &key, acceptance))
}

/// Where a key came from, as the trust line says it.
pub fn origin_name(origin: KeyOrigin) -> &'static str {
    match origin {
        KeyOrigin::Imported => "imported",
        KeyOrigin::Autocrypt => "Autocrypt",
        KeyOrigin::Wkd => "Web Key Directory",
        KeyOrigin::Keyserver => "keys.openpgp.org",
    }
}

/// What looking up a key online came to. `Display` says it in English, whole.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lookup {
    /// The address looked up, in lowercase.
    pub email: String,
    pub found: Found,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Found {
    Nothing,
    /// A key from there, kept undecided until the user accepts it.
    Kept(KeyOrigin),
    /// One `from` there, but the undecided key that came from `had` stays.
    BesideUndecided {
        from: KeyOrigin,
        had: KeyOrigin,
    },
    /// One from there, but the key the user decided on stays.
    BesideDecided(KeyOrigin),
}

impl fmt::Display for Lookup {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let email = &self.email;
        let from = match self.found {
            Found::Nothing => return write!(f, "No key found for {email}."),
            Found::Kept(from) | Found::BesideUndecided { from, .. } | Found::BesideDecided(from) => {
                origin_name(from)
            }
        };
        write!(f, "Found a key for {email} ({from})")?;
        match self.found {
            Found::Nothing | Found::Kept(_) => f.write_str(". Compare it, or use it without checking."),
            Found::BesideUndecided {
                had: KeyOrigin::Imported,
                ..
            } => f.write_str(", but kept the imported key you already have."),
            Found::BesideUndecided { had, .. } => {
                write!(f, ", but kept the {} key you already have.", origin_name(had))
            }
            Found::BesideDecided(_) => f.write_str(", but kept the one you already decided on."),
        }
    }
}

/// Why a key wasn't looked up, or what was found not kept.
#[derive(Debug, thiserror::Error)]
pub enum LookupFailed {
    #[error("Couldn't look up {email}: {error}")]
    Unanswered { email: String, error: Error },
    #[error(transparent)]
    Key(#[from] Error),
    #[error(transparent)]
    Store(#[from] mail_store::Error),
}

/// Looks up `email`'s key online (WKD, then keys.openpgp.org) and keeps what it finds, undecided
/// until the user accepts it. Blocks on the network: call it off the UI thread.
pub fn find_key(store: &mut Store, client: &dyn KeyClient, email: &str) -> Result<Lookup, LookupFailed> {
    let typed = email.trim();
    let email = typed.to_lowercase();
    let found = match mail_pgp::find_key(typed, client) {
        Ok(found) => found,
        Err(error) => return Err(LookupFailed::Unanswered { email, error }),
    };
    let Some((key, from)) = found else {
        return Ok(Lookup {
            email,
            found: Found::Nothing,
        });
    };
    let found = if store.keep_found_key(&email, &key.to_bytes()?, from)? {
        Found::Kept(from)
    } else {
        match store.public_key(&email)? {
            Some(had) if had.acceptance == Acceptance::Undecided => Found::BesideUndecided {
                from,
                had: had.origin,
            },
            _ => Found::BesideDecided(from),
        }
    };
    Ok(Lookup { email, found })
}

/// Those of `emails` to look up `now`, recorded as looked up: each address at most once a day.
pub fn claim_lookups(store: &mut Store, emails: Vec<String>, now: SystemTime) -> Vec<String> {
    let mut claim = |email: &String| {
        store
            .claim_key_lookup(email, now)
            .inspect_err(|error| log::warn!("a key lookup can't be recorded: {error}"))
            .unwrap_or(false)
    };
    emails.into_iter().filter(&mut claim).collect()
}

/// Looks up the keys of the `claimed` addresses. One whose lookup failed can be looked up again.
/// Blocks on the network, as [`find_key`].
pub fn find_claimed(store: &mut Store, client: &dyn KeyClient, claimed: &[String]) {
    for email in claimed {
        if find_key(store, client, email).is_err() {
            log::warn!("a recipient's key couldn't be looked up");
            if let Err(error) = store.release_key_lookup(email) {
                log::warn!("a failed key lookup can't be forgotten: {error}");
            }
        }
    }
}

/// The keys a message can use now, as the composer, the approval card and the MCP server all
/// resolve them.
pub struct Usable<'k> {
    /// The sender's own key that signs.
    pub signing: Option<&'k PublicKey>,
    /// The sender's own key that encrypts, for the copy they keep.
    pub encryption: Option<&'k PublicKey>,
    /// Each recipient's address, with the key it can be encrypted to.
    pub recipients: Vec<(String, Option<PublicKey>)>,
}

/// The keys for a message from `from` to `recipients`, where `own` are [`own_keys`].
pub fn usable_keys<'k, 'a>(
    store: &Store,
    own: &'k [PublicKey],
    from: &str,
    recipients: impl IntoIterator<Item = &'a Address>,
) -> Usable<'k> {
    let now = SystemTime::now();
    Usable {
        signing: own_signing_key(own, from, now),
        encryption: own_encryption_key(own, from, now),
        recipients: recipients
            .into_iter()
            .map(|address| {
                let key = recipient_key(store, own, &address.email)
                    .filter(|key| key.encrypts_for(&address.email, now));
                (address.email.clone(), key)
            })
            .collect(),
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
    /// The recipients whose mail offered a different key than the one kept.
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

/// `built`, the message `draft` goes out as, encrypted and signed as it asks and with an
/// Autocrypt header offering the sender's key when they have one that can encrypt. A sender
/// with an S/MIME certificate and no usable OpenPGP key protects it with S/MIME.
pub fn outgoing(store: &mut Store, built: &Draft, draft: &LocalDraft) -> Result<Vec<u8>, Unprotected> {
    let protection = match (draft.encrypt, draft.sign) {
        (true, true) => Some(Protection::SignAndEncrypt),
        (true, false) => Some(Protection::Encrypt),
        (false, true) => Some(Protection::Sign),
        (false, false) => None,
    };
    let own = match protection {
        Some(_) => own_keys(store)?,
        None => own_keys(store)
            .inspect_err(|error| log::warn!("the secret keys can't be read: {error}"))
            .unwrap_or_default(),
    };
    let now = SystemTime::now();
    let offered = own_encryption_key(&own, &built.from.email, now);
    if offered.is_none()
        && own_signing_key(&own, &built.from.email, now).is_none()
        && let Some(message) = smime::outgoing(store, built, draft)
    {
        return message;
    }
    let message = match protection {
        Some(protection) => {
            let keys: Vec<(String, PublicKey)> = built
                .to
                .iter()
                .chain(&built.cc)
                .filter_map(|address| {
                    Some((address.email.clone(), recipient_key(store, &own, &address.email)?))
                })
                .collect();
            mail_pgp::protect(built, protection, &keys, &Keys(store))?
        }
        None => build_message(built),
    };
    let Some(key) = offered else {
        return Ok(message);
    };
    let header = mail_pgp::autocrypt_header(&built.from.email, key)?;
    Ok([format!("Autocrypt: {header}\r\n").into_bytes(), message].concat())
}

#[cfg(test)]
mod tests {
    use mail_pgp::generate_key;
    use mail_pgp::testing::{self, TestKey};
    use mail_store::Key;

    use super::*;

    fn address(email: &str) -> Address {
        Address {
            name: None,
            email: email.into(),
        }
    }

    #[test]
    fn usable_keys_resolve_own_and_recipient_keys() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("mail.db"), &Key::generate().unwrap()).unwrap();
        let ann = generate_key(&address("ann@example.org"), &mut Keys(&mut store)).unwrap();
        let keep = |store: &mut Store, email: &str, acceptance| {
            let key = TestKey::new(&[email]).public_key();
            let bytes = key.to_bytes().unwrap();
            store.keep_found_key(email, &bytes, KeyOrigin::Wkd).unwrap();
            store.set_acceptance(email, &bytes, acceptance).unwrap();
            key
        };
        let bob = keep(&mut store, "bob@example.org", Acceptance::Accepted);
        keep(&mut store, "eve@example.org", Acceptance::Rejected);
        let recipients = [
            "ann@example.org",
            "bob@example.org",
            "eve@example.org",
            "no@example.org",
        ]
        .map(address);
        let own = own_keys(&store).unwrap();
        let usable = usable_keys(&store, &own, "ann@example.org", &recipients);
        assert_eq!(
            (
                usable.signing.map(PublicKey::fingerprint),
                usable.encryption.map(PublicKey::fingerprint),
                usable
                    .recipients
                    .into_iter()
                    .map(|(_, key)| key.map(|key| key.fingerprint()))
                    .collect::<Vec<_>>()
            ),
            (
                Some(ann.fingerprint()),
                Some(ann.fingerprint()),
                vec![Some(ann.fingerprint()), Some(bob.fingerprint()), None, None]
            )
        );
    }

    fn store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("mail.db"), &Key::generate().unwrap()).unwrap();
        (dir, store)
    }

    #[test]
    fn mail_is_quantum_safe_once_every_key_it_goes_to_is() {
        let (_dir, mut store) = store();
        generate_key(&address(BOB), &mut Keys(&mut store)).unwrap();
        let draft = |to: &str| mail_mime::Draft {
            to: vec![address(to)],
            text: "Meet at noon.".into(),
            ..mail_mime::Draft::new(&engine::Identity {
                name: None,
                email: BOB.into(),
                reply_to: None,
                signature: String::new(),
            })
        };
        let old = "old@example.org";
        let keys = [(old.to_owned(), TestKey::new(&[old]).public_key())];
        for (to, quantum_safe) in [(BOB, true), (old, false)] {
            let encrypt = mail_pgp::Protection::Encrypt;
            let raw = mail_pgp::protect(&draft(to), encrypt, &keys, &Keys(&mut store)).unwrap();
            let trust = read(raw, Some(&address(BOB)), None, &mut store).trust;
            assert_eq!(
                (trust.encrypted, trust.quantum_safe),
                (true, Some(quantum_safe)),
                "{to}"
            );
        }
    }

    const BOB: &str = "bob@example.org";

    fn bob() -> TestKey {
        TestKey::new(&[BOB])
    }

    fn at(secs: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(secs)
    }

    /// Reads mail from Bob, sent at `secs`, that offers `key`.
    fn offer(store: &mut Store, key: &TestKey, secs: u64) {
        let header = mail_pgp::autocrypt_header(BOB, &key.public_key()).unwrap();
        let raw = format!("From: {BOB}\r\nAutocrypt: {header}\r\n\r\nHi\r\n");
        read(raw.into_bytes(), Some(&address(BOB)), Some(at(secs)), store);
    }

    fn collect(store: &mut Store, key: &TestKey, secs: u64) {
        let bytes = key.public_key().to_bytes().unwrap();
        store.collect_autocrypt_key(BOB, &bytes, at(secs)).unwrap();
    }

    fn accept(store: &mut Store, key: &TestKey, acceptance: Acceptance) {
        assert!(decide(store, BOB, &key.public_key().fingerprint(), acceptance).unwrap());
    }

    fn kept(store: &Store) -> mail_store::KeptKey {
        store.public_key(BOB).unwrap().unwrap()
    }

    fn expires(store: &Store, on: u32) -> Option<SystemTime> {
        let key = PublicKey::from_bytes(&kept(store).key).unwrap();
        key.expires(testing::day(on))
    }

    #[test]
    fn a_renewed_key_from_mail_updates_the_kept_copy() {
        let old = bob().certify(1, Some(30));
        let renewed = old.clone().certify(20, Some(400));
        for acceptance in [
            Acceptance::Undecided,
            Acceptance::Accepted,
            Acceptance::Verified,
            Acceptance::Rejected,
        ] {
            let (_dir, mut store) = store();
            offer(&mut store, &old, 100);
            accept(&mut store, &old, acceptance);
            let before = kept(&store);
            offer(&mut store, &renewed, 200);
            assert_eq!(expires(&store, 25), Some(testing::day(400)), "{acceptance:?}");
            let after = kept(&store);
            assert_eq!(
                mail_store::KeptKey {
                    key: before.key.clone(),
                    ..after
                },
                before
            );
        }
    }

    #[test]
    fn a_waiting_copy_of_the_kept_key_is_merged_into_it() {
        let old = bob().certify(1, Some(30));
        let renewed = old.clone().certify(20, Some(400));
        for offered in [&old, &renewed] {
            let (_dir, mut store) = store();
            collect(&mut store, &old, 100);
            accept(&mut store, &old, Acceptance::Verified);
            collect(&mut store, &renewed, 200);
            let before = kept(&store);
            assert!(before.pending.is_some());
            offer(&mut store, offered, 100);
            assert_eq!(expires(&store, 25), Some(testing::day(400)));
            let after = kept(&store);
            assert_eq!(
                (after.pending, after.acceptance, after.checked_at),
                (None, Acceptance::Verified, before.checked_at)
            );
        }
    }

    #[test]
    fn an_older_copy_sent_again_undoes_nothing() {
        let bob = bob();
        let with_work = bob.clone().add_unsigned_user("<bob@work.example>");
        let old = bob.certify(1, Some(30));
        let extended = old.clone().certify(20, Some(400));
        let unlimited = old.clone().certify(20, None);
        for (older, newest) in [
            (&old, &extended),
            (&old, &extended.clone().revoke(21)),
            (&with_work.certify(1, Some(30)), &unlimited),
            (&old.clone().sign_directly(1, Some(30)), &extended),
        ] {
            for acceptance in [Acceptance::Undecided, Acceptance::Accepted] {
                let (_dir, mut store) = store();
                offer(&mut store, newest, 100);
                accept(&mut store, newest, acceptance);
                let before = kept(&store);
                for sent in [50, 200] {
                    offer(&mut store, older, sent);
                    assert_eq!(expires(&store, 25), newest.public_key().expires(testing::day(25)));
                    let after = kept(&store);
                    assert_eq!(
                        (after.acceptance, after.pending),
                        (before.acceptance, before.pending.clone())
                    );
                }
            }
        }
    }

    #[test]
    fn a_key_with_another_fingerprint_waits_for_the_user() {
        let (old, other) = (bob().certify(1, Some(30)), bob());
        for acceptance in [
            Acceptance::Undecided,
            Acceptance::Accepted,
            Acceptance::Verified,
            Acceptance::Rejected,
        ] {
            let (_dir, mut store) = store();
            offer(&mut store, &old, 100);
            accept(&mut store, &old, acceptance);
            let before = kept(&store);
            offer(&mut store, &other, 200);
            let waiting = mail_store::KeptKey {
                pending: Some(other.public_key().to_bytes().unwrap()),
                ..before
            };
            assert_eq!(kept(&store), waiting);

            offer(&mut store, &old.clone().certify(20, Some(400)), 300);
            assert_eq!(expires(&store, 25), Some(testing::day(400)));
            assert_eq!(kept(&store).pending, waiting.pending);
        }
    }

    #[test]
    fn a_signature_by_a_key_that_ended_before_it_is_neither_verified_nor_accepted() {
        let good = bob();
        let ends = good.clone().certify(1, Some(10));
        let revoked = good.clone().revoke(30);
        let by_bob = |key: &TestKey, on, acceptance| {
            let (_dir, mut store) = store();
            store
                .import_public_key(BOB, &key.public_key().to_bytes().unwrap())
                .unwrap();
            accept(&mut store, key, acceptance);
            read(good.sign_mail(BOB, on), Some(&address(BOB)), None, &mut store)
                .trust
                .signature
        };
        let unverified = |doubt| Signature::Unverified(BOB.into(), doubt);
        for (acceptance, counts) in [
            (Acceptance::Verified, Signature::Verified(BOB.into())),
            (Acceptance::Accepted, Signature::Accepted(BOB.into())),
            (
                Acceptance::Undecided,
                Signature::Undecided(BOB.into(), KeyOrigin::Imported),
            ),
        ] {
            assert_eq!(
                [(&ends, 5), (&ends, 20), (&revoked, 5), (&revoked, 40)]
                    .map(|(key, on)| by_bob(key, on, acceptance)),
                [
                    counts,
                    unverified(Doubt::Expired),
                    unverified(Doubt::Revoked),
                    unverified(Doubt::Revoked)
                ]
            );
        }
        let rejected = Signature::Rejected(BOB.into());
        assert_eq!(by_bob(&revoked, 5, Acceptance::Rejected), rejected);
    }

    #[test]
    fn a_signature_with_a_broken_hash_function_is_not_verified() {
        let key = TestKey::rsa(&[BOB]);
        let (_dir, mut store) = store();
        store
            .import_public_key(BOB, &key.public_key().to_bytes().unwrap())
            .unwrap();
        let raw = key.sign_mail_with(testing::HashAlgorithm::Sha1, BOB, 5);
        assert_eq!(
            read(raw, Some(&address(BOB)), None, &mut store).trust.signature,
            Signature::Unverified(BOB.into(), Doubt::Uncheckable)
        );
    }

    const BOB_WKD: &str = "/openpgpkey.example.org/.well-known/openpgpkey/example.org/hu/\
                           jycbiujnsxs47xrkethgtj69xuunurok?l=bob";

    fn bobs() -> Vec<u8> {
        TestKey::new(&["bob@example.org"])
            .public_key()
            .to_bytes()
            .unwrap()
    }

    /// What looking bob up says when `keep` was done to the store, and the key kept after.
    fn looked_up(keep: impl FnOnce(&mut Store)) -> (String, Vec<u8>, Vec<u8>) {
        let (_dir, mut store) = store();
        keep(&mut store);
        let online = bobs();
        let server = fixture::HttpServer::start(vec![(BOB_WKD.to_owned(), 200, online.clone())]);
        let client = mail_pgp::HttpsKeys::via(&server.base());
        let said = find_key(&mut store, &client, "bob@example.org")
            .unwrap()
            .to_string();
        let kept = store.public_key("bob@example.org").unwrap().unwrap().key;
        (said, kept, online)
    }

    #[test]
    fn a_key_found_on_wkd_is_kept_undecided() {
        let (_dir, mut store) = store();
        let online = bobs();
        let as_typed = BOB_WKD.replace("?l=bob", "?l=Bob");
        let server = fixture::HttpServer::start(vec![(as_typed, 200, online.clone())]);
        let client = mail_pgp::HttpsKeys::via(&server.base());
        let lookup = find_key(&mut store, &client, " Bob@example.org").unwrap();
        assert_eq!(
            lookup.to_string(),
            "Found a key for bob@example.org (Web Key Directory). Compare it, or use it without checking."
        );
        let kept = store.public_key("bob@example.org").unwrap().unwrap();
        assert_eq!(
            (kept.key, kept.origin, kept.acceptance),
            (online, KeyOrigin::Wkd, Acceptance::Undecided)
        );
    }

    #[test]
    fn a_key_found_beside_another_says_which_one_is_kept() {
        let other = bobs();
        let undecided = |origin| {
            let other = other.clone();
            move |store: &mut Store| match origin {
                KeyOrigin::Autocrypt => {
                    let at = SystemTime::UNIX_EPOCH;
                    store
                        .collect_autocrypt_key("bob@example.org", &other, at)
                        .unwrap();
                }
                KeyOrigin::Imported => {
                    store.import_public_key("bob@example.org", &other).unwrap();
                    let undecided = Acceptance::Undecided;
                    store
                        .set_acceptance("bob@example.org", &other, undecided)
                        .unwrap();
                }
                _ => unreachable!(),
            }
        };
        let accepted = |store: &mut Store| {
            store
                .keep_found_key("bob@example.org", &other, KeyOrigin::Wkd)
                .unwrap();
            let accepted = Acceptance::Accepted;
            store.set_acceptance("bob@example.org", &other, accepted).unwrap();
        };
        for ((said, kept, _), stays) in [
            (
                looked_up(undecided(KeyOrigin::Autocrypt)),
                "Autocrypt key you already have",
            ),
            (
                looked_up(undecided(KeyOrigin::Imported)),
                "imported key you already have",
            ),
            (looked_up(accepted), "one you already decided on"),
        ] {
            assert_eq!(
                said,
                format!("Found a key for bob@example.org (Web Key Directory), but kept the {stays}.")
            );
            assert_eq!(kept, other);
        }
        // One found online before that nobody decided on gives way.
        let (said, kept, online) = looked_up(|store| {
            store
                .keep_found_key("bob@example.org", &other, KeyOrigin::Keyserver)
                .unwrap();
        });
        assert!(
            said.ends_with("Compare it, or use it without checking."),
            "{said}"
        );
        assert_eq!(kept, online);
    }

    #[test]
    fn an_address_without_a_key_is_looked_up_once_a_day_and_one_that_failed_again() {
        let day = std::time::Duration::from_secs(24 * 60 * 60);
        let now = SystemTime::UNIX_EPOCH + 20_000 * day;
        let bob = || vec!["bob@example.org".to_owned()];
        for (status, again, says) in [
            (404, Vec::new(), "No key found for bob@example.org."),
            (500, bob(), "Couldn't look up bob@example.org: "),
        ] {
            let (_dir, mut store) = store();
            let direct = "/example.org/.well-known/openpgpkey/hu/jycbiujnsxs47xrkethgtj69xuunurok?l=bob";
            let keyserver = "/keys.openpgp.org/vks/v1/by-email/bob%40example.org";
            let routes = [BOB_WKD, direct, keyserver].map(|path| (path.to_owned(), status, Vec::new()));
            let server = fixture::HttpServer::start(routes.into());
            let client = mail_pgp::HttpsKeys::via(&server.base());
            let claimed = claim_lookups(&mut store, bob(), now);
            assert_eq!(claimed, bob());
            find_claimed(&mut store, &client, &claimed);
            assert_eq!(claim_lookups(&mut store, bob(), now + day / 2), again, "{status}");
            let lookup = find_key(&mut store, &client, "bob@example.org");
            let said = lookup.map_or_else(|error| error.to_string(), |lookup| lookup.to_string());
            assert!(said.starts_with(says), "{said}");
            assert!(store.public_keys().unwrap().is_empty());
        }
    }
}
