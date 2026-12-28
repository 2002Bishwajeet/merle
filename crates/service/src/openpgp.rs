//! Outgoing OpenPGP: the keys kept in the store, and mail signed and encrypted with them. Secret
//! keys never leave the encrypted store (ADR-0003).

use std::time::SystemTime;

use engine::{Acceptance, Address, KeyOrigin, LocalDraft};
use mail_mime::{Draft, build_message};
use mail_pgp::{
    Error, Fingerprint, Protection, PublicKey, ReadOnlyKeys, SecretKeyStore, own_encryption_key,
    own_signing_key,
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

/// The keys a message can use now, as the composer, the approval card and the MCP server all
/// resolve them.
pub struct Usable {
    /// The sender's own key that signs.
    pub signing: Option<PublicKey>,
    /// The sender's own key that encrypts, for the copy they keep.
    pub encryption: Option<PublicKey>,
    /// Each recipient's address, with the key it can be encrypted to.
    pub recipients: Vec<(String, Option<PublicKey>)>,
}

/// The keys for a message from `from` to `recipients`, where `own` are [`own_keys`].
pub fn usable_keys<'a>(
    store: &Store,
    own: &[PublicKey],
    from: &str,
    recipients: impl IntoIterator<Item = &'a Address>,
) -> Usable {
    let now = SystemTime::now();
    Usable {
        signing: own_signing_key(own, from, now).cloned(),
        encryption: own_encryption_key(own, from, now).cloned(),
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
            store
                .keep_found_key(email, &key.to_bytes().unwrap(), KeyOrigin::Wkd)
                .unwrap();
            store.set_acceptance(email, acceptance).unwrap();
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
        let found = |key: Option<PublicKey>| key.map(|key| key.fingerprint());
        assert_eq!(
            (
                found(usable.signing),
                found(usable.encryption),
                usable
                    .recipients
                    .into_iter()
                    .map(|(_, key)| found(key))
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
