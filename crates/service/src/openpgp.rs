//! Outgoing OpenPGP: the keys kept in the store, and mail signed and encrypted with them. Secret
//! keys never leave the encrypted store (ADR-0003).

use std::time::SystemTime;

use engine::{Acceptance, KeyOrigin, LocalDraft};
use mail_mime::{Draft, build_message};
use mail_pgp::{
    Error, Fingerprint, Protection, PublicKey, SecretKeyStore, own_encryption_key, own_signing_key,
};
use mail_store::Store;
use zeroize::Zeroizing;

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
pub fn own_keys(store: &mut Store) -> mail_pgp::Result<Vec<PublicKey>> {
    mail_pgp::public_keys(&Keys(store))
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
