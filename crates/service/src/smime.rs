//! S/MIME with the certificates kept in the store: reading signed and encrypted mail, collecting
//! correspondents' certificates from it, and protecting what goes out. Private keys never leave the encrypted store (ADR-0003).

use std::time::{SystemTime, UNIX_EPOCH};

use engine::{Address, LocalDraft};
use mail_mime::Draft;
use mail_smime::{Certificate, Distrust, Error, Identity, Opened, Protection, SignatureStatus};
use mail_store::Store;

use crate::Unprotected;
use crate::openpgp::{KeyStatus, Readable};
use crate::trust::{Signature, Trust};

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
        .inspect_err(|error| log::warn!("a contact's certificate can't be read: {error}"))
        .ok()
}

/// The certificate to encrypt to `email` with: the user's own, or the one kept for a
/// correspondent, while it is valid.
pub fn recipient_certificate(store: &Store, own: &[Identity], email: &str) -> Option<Certificate> {
    identity_for(own, email, Certificate::encrypts)
        .map(|identity| identity.certificate().clone())
        .or_else(|| certificate(store, email).filter(|cert| cert.valid_at(SystemTime::now())))
}

/// What compose can do for a draft from `from` to `recipients` with S/MIME: `None` when the
/// sender has no certificate of their own to sign with that is valid now.
pub fn key_status(store: &Store, from: &str, recipients: &[Address]) -> Option<KeyStatus> {
    let own = own(store);
    identity_for(&own, from, Certificate::signs)?;
    let missing = recipients
        .iter()
        .filter(|address| recipient_certificate(store, &own, &address.email).is_none())
        .map(|address| address.email.clone())
        .collect();
    Some(KeyStatus {
        own: true,
        encrypts: identity_for(&own, from, Certificate::encrypts).is_some(),
        missing,
        smime: true,
        ..KeyStatus::default()
    })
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

/// Reads the S/MIME message `raw` from `from`: decrypts it with the user's certificates and
/// checks its signature against `roots`. A good signature by the sender keeps the certificate
/// the message offers to encrypt to them with, while it is valid. Mail that can't be decrypted
/// is shown as it came, saying why. Call it off the UI thread.
pub fn read(raw: Vec<u8>, from: Option<&Address>, store: &mut Store, roots: &[Certificate]) -> Readable {
    let own = own(store);
    match mail_smime::open(&raw, &own, roots, SystemTime::now()) {
        Ok(opened) => {
            if let Some(from) = from {
                collect(&opened, from, &own, store);
            }
            Readable {
                trust: trust_of(&opened, from),
                raw: opened.entity.unwrap_or(raw),
                message: opened.message,
                signer: None,
            }
        }
        Err(error) => Readable {
            message: mail_mime::parse(&raw),
            raw,
            trust: Trust {
                encrypted: true,
                undecryptable: Some(undecryptable(&error).into()),
                ..Trust::default()
            },
            signer: None,
        },
    }
}

fn undecryptable(error: &Error) -> &'static str {
    match error {
        Error::NoDecryptionKey => "none of your certificates opens it",
        Error::Unsupported(_) => "it uses encryption Merle can't read",
        _ => "it is damaged",
    }
}

fn collect(opened: &Opened, from: &Address, own: &[Identity], store: &mut Store) {
    let Some(check) = &opened.signature else {
        return;
    };
    let by_sender = check.status == SignatureStatus::Valid
        && check
            .signer
            .as_ref()
            .is_some_and(|signer| signer.has_email(&from.email));
    let Some(cert) = check.encrypt_to.as_ref().filter(|cert| {
        by_sender
            && cert.valid_at(SystemTime::now())
            && cert.has_email(&from.email)
            && cert.encrypts()
            && !own.iter().any(|identity| identity.certificate() == *cert)
    }) else {
        return;
    };
    if let Err(error) = keep(store, &from.email, cert) {
        log::warn!("a sender's certificate wasn't kept: {error}");
    }
}

/// Keeps `cert` for a correspondent's `email`, unless the one kept for them is as new. A failure is told
/// in English, for the log.
pub fn keep(store: &mut Store, email: &str, cert: &Certificate) -> Result<(), String> {
    let der = cert.to_der().map_err(|error| error.to_string())?;
    let not_before = cert
        .not_before()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| i64::try_from(since.as_secs()).unwrap_or(i64::MAX));
    store
        .save_smime_certificate(email, &der, not_before)
        .map_err(|error| error.to_string())
}

/// The trust line of `opened` from `from`.
fn trust_of(opened: &Opened, from: Option<&Address>) -> Trust {
    let sender = from.map_or_default(|from| from.email.as_str());
    let signature = match &opened.signature {
        None => Signature::None,
        Some(check) => match (check.status, &check.signer) {
            (SignatureStatus::Invalid, _) => Signature::Bad,
            (_, None) => Signature::UnknownKey(sender.into()),
            (_, Some(cert)) if !cert.has_email(sender) => {
                Signature::OtherSigner(cert.emails().first().cloned().unwrap_or_else(|| cert.name()))
            }
            (SignatureStatus::Uncheckable, Some(_)) => {
                Signature::Unverified(sender.into(), "the signature can't be checked".into())
            }
            (SignatureStatus::Valid, Some(_)) => Signature::Verified(sender.into()),
            (SignatureStatus::Unverified(distrust), Some(_)) => {
                Signature::Unverified(sender.into(), distrusted(distrust).into())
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

fn distrusted(distrust: Distrust) -> &'static str {
    match distrust {
        Distrust::Expired => "the certificate has expired",
        Distrust::SelfSigned => "the certificate is self-signed",
        Distrust::Untrusted => "no trusted authority issued the certificate",
        Distrust::Revoked => "the certificate was revoked",
    }
}

#[cfg(test)]
mod tests {
    use mail_smime::SignatureCheck;
    use mail_smime::testing::{Ca, self_signed};
    use mail_store::Key;
    use tempfile::TempDir;

    use super::*;

    const ANN: &str = "ann@example.org";

    fn address(email: &str) -> Address {
        Address {
            name: None,
            email: email.into(),
        }
    }

    fn store() -> (TempDir, Store) {
        let dir = TempDir::new().unwrap();
        let store = Store::open(&dir.path().join("mail.db"), &Key::generate().unwrap()).unwrap();
        (dir, store)
    }

    fn signed(status: SignatureStatus, signer: Option<Certificate>) -> Opened {
        Opened {
            message: mail_mime::parse(b"Subject: Plans\r\n\r\nMeet at noon.\r\n"),
            encrypted: false,
            signature: Some(SignatureCheck {
                status,
                encrypt_to: signer.clone(),
                signer,
            }),
            subject_signed: false,
            entity: None,
        }
    }

    #[test]
    fn a_certificate_that_has_expired_since_it_signed_is_not_kept() {
        let ca = Ca::new("Test CA");
        let (_dir, mut store) = store();
        let expired = ca.issue_expired(ANN).certificate().clone();
        collect(
            &signed(SignatureStatus::Valid, Some(expired)),
            &address(ANN),
            &[],
            &mut store,
        );
        assert_eq!(store.smime_certificates().unwrap(), Vec::new());
    }

    #[test]
    fn an_uncheckable_signature_by_a_certificate_for_another_address_names_its_signer() {
        let eve = self_signed("eve@example.org");
        let opened = signed(SignatureStatus::Uncheckable, Some(eve.certificate().clone()));
        assert_eq!(
            trust_of(&opened, Some(&address(ANN))).signature,
            Signature::OtherSigner("eve@example.org".into())
        );
    }

    #[test]
    fn a_signature_without_its_certificate_does_not_name_the_sender_as_signer() {
        let opened = signed(SignatureStatus::Uncheckable, None);
        assert_eq!(
            trust_of(&opened, Some(&address(ANN))).signature,
            Signature::UnknownKey(ANN.into())
        );
    }
}
