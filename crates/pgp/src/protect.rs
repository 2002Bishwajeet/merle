use std::time::SystemTime;

use mail_mime::{Draft, build_body, build_encrypted, build_signed};
use pgp::composed::{ArmorOptions, DetachedSignature, MessageBuilder};
use pgp::crypto::sym::SymmetricKeyAlgorithm;
use pgp::types::{KeyDetails, Password};

use crate::keys::{live_encryption_subkeys, own_encryption_key, own_signing_key, secret_keys, signing_key};
use crate::{Error, PublicKey, Result, SecretKeyStore};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protection {
    Sign,
    Encrypt,
    SignAndEncrypt,
}

/// Serialises `draft` as RFC 3156 PGP/MIME. Signing uses the secret key in `store` that
/// [`own_signing_key`] picks for the sender's address now. Encryption is to the sender's
/// [`own_encryption_key`] and to every To and Cc recipient, with the first key `keys` holds for
/// that recipient's address that [`PublicKey::encrypts_for`] it now, unless the sender's does too.
/// Combined signing and encryption signs inside the OpenPGP message (§6.2).
pub fn protect(
    draft: &Draft,
    protection: Protection,
    keys: &[(String, PublicKey)],
    store: &dyn SecretKeyStore,
) -> Result<Vec<u8>> {
    let now = SystemTime::now();
    let secrets = secret_keys(store)?;
    let own: Vec<PublicKey> = secrets.iter().map(|key| PublicKey(key.to_public_key())).collect();
    let from = &draft.from.email;
    let no_key = || Error::NoSecretKey(from.clone());
    let signing = own_signing_key(&own, from, now);
    let signer = || {
        secrets
            .iter()
            .find(|key| signing.is_some_and(|signing| signing.0.fingerprint() == key.fingerprint()))
            .and_then(|key| signing_key(key, now))
            .ok_or_else(no_key)
    };
    let entity = build_body(draft);
    let mut rng = rand::rng();
    if protection == Protection::Sign {
        let signer = signer()?;
        let hash = signer.hash_alg();
        let signature = DetachedSignature::sign_binary_data(
            &mut rng,
            &Box::new(signer),
            &Password::empty(),
            hash,
            entity.as_slice(),
        )?;
        let armored = signature.to_armored_string(ArmorOptions::default())?;
        return Ok(build_signed(draft, &entity, &armored, &hash.to_string()));
    }

    let sender = own_encryption_key(&own, from, now)
        .ok_or_else(|| signing.map_or_else(no_key, |key| Error::NoEncryptionSubkey(key.fingerprint().0)))?;
    let mut recipients = vec![(&sender.0, live_encryption_subkeys(&sender.0, now))];
    for address in draft.to.iter().chain(&draft.cc) {
        if sender.encrypts_for(&address.email, now) {
            continue;
        }
        let PublicKey(key) = recipient_key(keys, &address.email, now)?;
        if !recipients
            .iter()
            .any(|(known, _)| known.fingerprint() == key.fingerprint())
        {
            recipients.push((key, live_encryption_subkeys(key, now)));
        }
    }
    let mut builder =
        MessageBuilder::from_bytes("", entity).seipd_v1(&mut rng, SymmetricKeyAlgorithm::AES256);
    for subkey in recipients.into_iter().flat_map(|(_, subkeys)| subkeys) {
        builder.encrypt_to_key(&mut rng, subkey)?;
    }
    if protection == Protection::SignAndEncrypt {
        let signer = signer()?;
        builder.sign(signer, Password::empty(), signer.hash_alg());
    }
    let armored = builder.to_armored_string(&mut rng, ArmorOptions::default())?;
    Ok(build_encrypted(draft, &armored))
}

/// The first of `keys` for `email` that can be encrypted to at `at`, or why the first can't be.
fn recipient_key<'k>(keys: &'k [(String, PublicKey)], email: &str, at: SystemTime) -> Result<&'k PublicKey> {
    let mut refused = None;
    for (_, key) in keys.iter().filter(|(kept, _)| kept.eq_ignore_ascii_case(email)) {
        match key.check_encrypts_for(email, at) {
            Ok(()) => return Ok(key),
            Err(why) => refused = refused.or(Some(why)),
        }
    }
    Err(match refused {
        Some(why) => Error::UnusableKey(email.to_owned(), why),
        None => Error::NoPublicKey(email.to_owned()),
    })
}
