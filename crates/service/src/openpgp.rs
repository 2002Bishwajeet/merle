//! OpenPGP with the keys kept in the store: reading protected mail, and signing and encrypting what
//! goes out. Secret keys never leave the encrypted store (ADR-0003).

use std::time::SystemTime;

use engine::{Acceptance, Address, KeyOrigin, LocalDraft, MessageId};
use mail_mime::{Draft, ParsedMessage, build_message};
use mail_pgp::{
    Error, Fingerprint, Opened, Protection, PublicKey, ReadOnlyKeys, SecretKeyStore, SignatureCheck,
    SignatureStatus, Unusable, own_encryption_key, own_signing_key,
};
use mail_store::Store;
use zeroize::Zeroizing;

use crate::trust::{Sender, Signature, Trust};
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
    Ok(Sender {
        address: from.email.clone(),
        own: store.is_own(&from.email)?,
        tier: trust.tier,
        found: trust.authentication,
    })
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
fn trust_of(opened: &Opened, from: Option<&Address>, own: &[PublicKey], contact: Option<&Contact>) -> Trust {
    let sender = from.map_or_default(|from| from.email.clone());
    let signature = match &opened.signature {
        None => Signature::None,
        Some(check) => match check.status {
            SignatureStatus::Invalid => Signature::Bad,
            SignatureStatus::UnknownKey => Signature::UnknownKey(sender),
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
                let name = || sender.clone();
                match signer {
                    Some((key, acceptance, origin)) if key.has_email(&sender) => match acceptance {
                        Acceptance::Verified => Signature::Verified(name()),
                        Acceptance::Accepted => Signature::Accepted(name()),
                        Acceptance::Rejected => Signature::Rejected(name()),
                        Acceptance::Undecided => Signature::Undecided(name(), origin_name(origin).to_owned()),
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
    use mail_pgp::testing::TestKey;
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
}
