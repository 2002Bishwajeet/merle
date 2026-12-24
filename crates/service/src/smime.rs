//! Outgoing S/MIME: the certificates kept in the store, and mail signed and encrypted with them.
//! Private keys never leave the encrypted store (ADR-0003).

use std::time::SystemTime;

use engine::LocalDraft;
use mail_mime::Draft;
use mail_smime::{Certificate, Identity, Protection};
use mail_store::Store;

use crate::Unprotected;

/// The user's own certificates with their private keys, leaving out, and logging, any that
/// can't be read, so the others still work.
pub fn identities(store: &Store) -> mail_store::Result<Vec<Identity>> {
    Ok(store
        .smime_identities()?
        .into_iter()
        .filter_map(|(key, chain)| {
            Identity::from_parts(key, &chain)
                .inspect_err(|error| log::warn!("an S/MIME certificate of yours can't be read: {error}"))
                .ok()
        })
        .collect())
}

/// The user's own certificates, or none when they can't be read, which is logged.
pub fn own(store: &Store) -> Vec<Identity> {
    identities(store)
        .inspect_err(|error| log::warn!("the S/MIME certificates can't be read: {error}"))
        .unwrap_or_default()
}

/// The user's newest certificate for `email` that is valid now and whose key may be used as
/// `usable` says: [`Certificate::signs`] to sign, [`Certificate::encrypts`] to encrypt to.
/// Expired ones still decrypt the mail sent to them.
pub fn identity_for<'a>(
    own: &'a [Identity],
    email: &str,
    usable: fn(&Certificate) -> bool,
) -> Option<&'a Identity> {
    let now = SystemTime::now();
    own.iter()
        .filter(|identity| {
            let cert = identity.certificate();
            cert.has_email(email) && cert.valid_at(now) && usable(cert)
        })
        .max_by_key(|identity| identity.certificate().not_before())
}

/// The certificate kept for a correspondent's `email`.
fn certificate(store: &Store, email: &str) -> Option<Certificate> {
    let der = store.smime_certificate(email).ok().flatten()?;
    Certificate::from_der(&der)
        .inspect_err(|error| log::warn!("the certificate of {email} can't be read: {error}"))
        .ok()
}

/// The certificate to encrypt to `email` with: the user's own, or the one kept for a
/// correspondent, while it is valid.
pub fn recipient_certificate(store: &Store, own: &[Identity], email: &str) -> Option<Certificate> {
    identity_for(own, email, Certificate::encrypts)
        .map(|identity| identity.certificate().clone())
        .or_else(|| certificate(store, email).filter(|cert| cert.valid_at(SystemTime::now())))
}

/// `built` signed and encrypted with S/MIME as `draft` asks, when the sender has a certificate
/// of their own to sign with that is valid now; `None` when they have none.
pub fn outgoing(store: &Store, built: &Draft, draft: &LocalDraft) -> Option<Result<Vec<u8>, Unprotected>> {
    let protection = match (draft.encrypt, draft.sign) {
        (true, true) => Protection::SignAndEncrypt,
        (true, false) => Protection::Encrypt,
        (false, true) => Protection::Sign,
        (false, false) => return None,
    };
    let own = own(store);
    let identity = identity_for(&own, &built.from.email, Certificate::signs)?;
    let certificates: Vec<(String, Certificate)> = std::iter::once(&built.from)
        .chain(&built.to)
        .chain(&built.cc)
        .filter_map(|address| {
            Some((
                address.email.clone(),
                recipient_certificate(store, &own, &address.email)?,
            ))
        })
        .collect();
    Some(mail_smime::protect(built, protection, &certificates, identity).map_err(Unprotected::from))
}
