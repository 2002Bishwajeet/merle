//! S/MIME with the certificates kept in the store: reading signed and encrypted mail, collecting
//! correspondents' certificates from it, and protecting what goes out. Private keys never leave the encrypted store (ADR-0003).

use std::time::{SystemTime, UNIX_EPOCH};

use engine::{Address, LocalDraft};
use mail_mime::Draft;
use mail_smime::{Certificate, Distrust, Error, Identity, Opened, Protection, SignatureStatus};
use mail_store::Store;

use crate::Unprotected;
use crate::openpgp::{KeyStatus, Readable};
use crate::trust::{Doubt, Signature, Trust, Undecryptable};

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

/// Why a file's certificates weren't imported.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NotImported {
    #[error("Couldn't open the file. Check its password.")]
    WrongPassword,
    #[error("Couldn't import the certificate: {0}.")]
    Unusable(Error),
    #[error(transparent)]
    Certificate(#[from] Error),
    #[error(transparent)]
    Store(#[from] mail_store::Error),
}

/// How many certificates a file brought, and for which addresses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedCertificates {
    pub count: usize,
    pub addresses: Vec<String>,
}

/// Imports each certificate in a PKCS#12 file that has its private key, kept in the store
/// without the file's password, and says whose they are.
pub fn import_pkcs12(
    store: &mut Store,
    pkcs12: &[u8],
    password: &str,
) -> Result<ImportedCertificates, NotImported> {
    let identities = Identity::from_pkcs12(pkcs12, password).map_err(|error| match error {
        Error::Pkcs12(_) => NotImported::WrongPassword,
        other => NotImported::Unusable(other),
    })?;
    for identity in &identities {
        let cert = identity.certificate();
        store.save_smime_identity(&cert.fingerprint(), identity.key_der(), &identity.chain_der()?)?;
    }
    let mut addresses: Vec<String> = identities
        .iter()
        .flat_map(|identity| identity.certificate().emails())
        .collect();
    addresses.sort();
    addresses.dedup();
    Ok(ImportedCertificates {
        count: identities.len(),
        addresses,
    })
}

/// The user's certificates. Reads each one: call it off the UI thread.
pub fn own_certificates(store: &Store) -> mail_store::Result<Vec<Certificate>> {
    Ok(identities(store)?
        .iter()
        .map(|identity| identity.certificate().clone())
        .collect())
}

/// Every correspondent's certificate, with the address it is kept for.
pub fn certificates(store: &Store) -> mail_store::Result<Vec<(String, Certificate)>> {
    Ok(store
        .smime_certificates()?
        .into_iter()
        .filter_map(|(email, der)| Some((email, Certificate::from_der(&der).ok()?)))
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
                undecryptable: Some(undecryptable(&error)),
                ..Trust::default()
            },
            signer: None,
        },
    }
}

fn undecryptable(error: &Error) -> Undecryptable {
    match error {
        Error::NoDecryptionKey => Undecryptable::NoCertificate,
        Error::Unsupported(_) => Undecryptable::Unsupported,
        _ => Undecryptable::Damaged,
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
                Signature::Unverified(sender.into(), Doubt::Uncheckable)
            }
            (SignatureStatus::Valid, Some(_)) => Signature::Verified(sender.into()),
            (SignatureStatus::Unverified(distrust), Some(_)) => {
                Signature::Unverified(sender.into(), doubt(distrust))
            }
        },
    };
    Trust {
        encrypted: opened.encrypted,
        quantum_safe: opened.encrypted.then_some(false),
        signature,
        subject_signed: opened.subject_signed,
        protected_part: opened.message.protected_part,
        ..Trust::default()
    }
}

fn doubt(distrust: Distrust) -> Doubt {
    match distrust {
        Distrust::Expired => Doubt::Expired,
        Distrust::SelfSigned => Doubt::SelfSigned,
        Distrust::Untrusted => Doubt::Untrusted,
        Distrust::Revoked => Doubt::Revoked,
    }
}

#[cfg(test)]
mod tests {
    use mail_smime::SignatureCheck;
    use mail_smime::testing::{Ca, opaque_signed, pkcs12, pkcs12_of, self_signed};
    use mail_store::Key;
    use tempfile::TempDir;

    use super::*;

    const ANN: &str = "ann@example.org";
    const BOB: &str = "bob@example.org";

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

    /// A store holding `identity`, imported as a PKCS#12 file.
    fn with_identity(identity: &Identity) -> (TempDir, Store) {
        let (dir, mut store) = store();
        import_pkcs12(&mut store, &pkcs12(identity, "pw"), "pw").unwrap();
        (dir, store)
    }

    fn draft(from: &str, to: &str, encrypt: bool, sign: bool) -> (Draft, LocalDraft) {
        let (from, to) = (address(from), address(to));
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
            id: 1,
            account: engine::AccountId(1),
            answers: None,
            from,
            to: vec![to],
            cc: Vec::new(),
            bcc: Vec::new(),
            subject: built.subject.clone(),
            text: built.text.clone(),
            plain: true,
            quoted: String::new(),
            quoted_html: String::new(),
            written_html: String::new(),
            inline: Vec::new(),
            in_reply_to: None,
            references: Vec::new(),
            attachments: Vec::new(),
            sending: false,
            encrypt,
            sign,
        };
        (built, local)
    }

    fn send(store: &Store, from: &str, to: &str, encrypt: bool, sign: bool) -> Result<Vec<u8>, String> {
        let (built, local) = draft(from, to, encrypt, sign);
        outgoing(store, &built, &local)
            .unwrap()
            .map_err(|error| error.to_string())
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

    #[test]
    fn reading_older_signed_mail_keeps_the_sender_s_newer_certificate() {
        let ca = Ca::new("Test CA");
        let (old, new) = (ca.issue_older(ANN), ca.issue(ANN));
        let (_old_dir, old_store) = with_identity(&old);
        let (_new_dir, new_store) = with_identity(&new);
        let older_mail = send(&old_store, ANN, BOB, false, true).unwrap();
        let newer_mail = send(&new_store, ANN, BOB, false, true).unwrap();
        let (_dir, mut bob_store) = store();
        for raw in [newer_mail, older_mail] {
            read(
                raw,
                Some(&address(ANN)),
                &mut bob_store,
                std::slice::from_ref(&ca.certificate),
            );
        }
        assert_eq!(
            recipient_certificate(&bob_store, &[], ANN).as_ref(),
            Some(new.certificate())
        );
    }

    #[test]
    fn a_recipient_whose_certificate_has_expired_has_none_to_encrypt_to() {
        let ca = Ca::new("Test CA");
        let (_dir, mut store) = with_identity(&ca.issue(ANN));
        keep(&mut store, BOB, ca.issue_expired(BOB).certificate()).unwrap();
        assert_eq!(
            key_status(&store, ANN, &[address(BOB)]).map(|status| status.missing),
            Some(vec![BOB.to_owned()])
        );
    }

    #[test]
    fn a_certificate_of_yours_that_cant_be_read_leaves_the_others_working() {
        let ann = Ca::new("Test CA").issue(ANN);
        let (_dir, mut store) = with_identity(&ann);
        store
            .save_smime_identity("00", b"not a key", b"not a chain")
            .unwrap();
        let certificates: Vec<_> = identities(&store)
            .unwrap()
            .iter()
            .map(|identity| identity.certificate().clone())
            .collect();
        assert_eq!(certificates, [ann.certificate().clone()]);
    }

    #[test]
    fn a_signature_by_a_certificate_for_another_address_names_its_signer() {
        let ca = Ca::new("Test CA");
        let (_ann_dir, ann_store) = with_identity(&ca.issue(ANN));
        let raw = send(&ann_store, ANN, BOB, false, true).unwrap();
        let (_dir, mut bob_store) = store();
        let eve = address("eve@example.org");
        let read = read(
            raw,
            Some(&eve),
            &mut bob_store,
            std::slice::from_ref(&ca.certificate),
        );
        assert_eq!(read.trust.signature, Signature::OtherSigner(ANN.into()));
    }

    #[test]
    fn the_certificate_valid_now_signs_whichever_comes_first() {
        let ca = Ca::new("Test CA");
        let (expired, valid) = (ca.issue_expired(ANN), ca.issue(ANN));
        assert_eq!(
            (
                identity_for(&[expired.clone(), valid.clone()], ANN, Certificate::signs),
                identity_for(&[valid.clone(), expired], ANN, Certificate::signs)
            ),
            (Some(&valid), Some(&valid))
        );
    }

    #[test]
    fn a_sender_whose_only_certificate_has_expired_can_t_sign_with_it() {
        let (_dir, store) = with_identity(&Ca::new("Test CA").issue_expired(ANN));
        let (built, local) = draft(ANN, BOB, false, true);
        assert_eq!(
            (
                key_status(&store, ANN, &[address(BOB)]),
                outgoing(&store, &built, &local)
            ),
            (None, None)
        );
    }

    #[test]
    fn mail_is_signed_with_the_certificate_that_may_sign_and_encrypted_to_the_one_that_may_encrypt() {
        let ca = Ca::new("Test CA");
        let (signing, encryption) = (ca.issue_for_signing(ANN), ca.issue_for_encryption(ANN));
        let both = [signing.clone(), encryption.clone()];
        let reversed = [encryption.clone(), signing.clone()];
        assert_eq!(
            (
                identity_for(&both, ANN, Certificate::signs),
                identity_for(&reversed, ANN, Certificate::signs),
                identity_for(&both, ANN, Certificate::encrypts),
                identity_for(&reversed, ANN, Certificate::encrypts)
            ),
            (
                Some(&signing),
                Some(&signing),
                Some(&encryption),
                Some(&encryption)
            )
        );
    }

    #[test]
    fn a_damaged_opaque_signed_message_reads_as_a_bad_signature_not_as_encrypted() {
        let ca = Ca::new("Test CA");
        let raw = opaque_signed(b"Content-Type: text/plain\r\n\r\nhi", &ca.issue(ANN));
        let raw = String::from_utf8(raw).unwrap();
        let (headers, body) = raw.split_once("\r\n\r\n").unwrap();
        let damaged = format!("{headers}\r\n\r\n{}\r\n", &body[..body.len() / 8 * 4]);
        let (_dir, mut store) = store();
        let read = read(
            damaged.into_bytes(),
            Some(&address(ANN)),
            &mut store,
            std::slice::from_ref(&ca.certificate),
        );
        assert_eq!(
            read.trust,
            Trust {
                signature: Signature::Bad,
                ..Trust::default()
            }
        );
    }

    #[test]
    fn mail_none_of_your_certificates_opens_says_so() {
        let ca = Ca::new("Test CA");
        let (_ann_dir, ann_store) = with_identity(&ca.issue(ANN));
        let raw = send(&ann_store, ANN, ANN, true, false).unwrap();
        let (_dir, mut bob_store) = with_identity(&ca.issue(BOB));
        let read = read(raw, Some(&address(ANN)), &mut bob_store, &[]);
        assert_eq!(read.trust.undecryptable, Some(Undecryptable::NoCertificate));
    }

    #[test]
    fn encrypt_is_missing_recipients_without_a_certificate() {
        let ca = Ca::new("Test CA");
        let (_dir, mut store) = with_identity(&ca.issue(ANN));
        keep(&mut store, BOB, ca.issue(BOB).certificate()).unwrap();
        let carol = address("carol@example.org");
        assert_eq!(
            key_status(&store, ANN, &[address(BOB), carol, address(ANN)]),
            Some(KeyStatus {
                own: true,
                encrypts: true,
                missing: vec!["carol@example.org".into()],
                smime: true,
                ..KeyStatus::default()
            })
        );
    }

    #[test]
    fn a_sender_without_a_certificate_has_no_smime_status_or_message() {
        let (_dir, store) = store();
        assert_eq!(
            (
                key_status(&store, ANN, &[address(BOB)]),
                outgoing(
                    &store,
                    &draft(ANN, BOB, true, true).0,
                    &draft(ANN, BOB, true, true).1
                )
            ),
            (None, None)
        );
    }

    #[test]
    fn encrypting_to_a_recipient_without_a_certificate_is_refused() {
        let (_dir, store) = with_identity(&Ca::new("Test CA").issue(ANN));
        assert_eq!(
            send(&store, ANN, BOB, true, false),
            Err("there's no certificate to encrypt to bob@example.org".into())
        );
    }

    #[test]
    fn a_pkcs12_file_with_the_wrong_password_is_refused() {
        let (_dir, mut store) = store();
        let file = pkcs12(&self_signed(ANN), "right");
        assert_eq!(
            (
                import_pkcs12(&mut store, &file, "wrong"),
                identities(&store).unwrap()
            ),
            (Err(NotImported::WrongPassword), Vec::new())
        );
    }

    #[test]
    fn a_pkcs12_file_brings_each_certificate_in_it_and_says_whose_they_are() {
        let ca = Ca::new("Test CA");
        let own = [ca.issue_for_signing(ANN), ca.issue_for_encryption(ANN)];
        let (_dir, mut store) = store();
        let imported = import_pkcs12(&mut store, &pkcs12_of(&own.each_ref(), "pw"), "pw").unwrap();
        assert_eq!(
            (
                imported.count,
                imported.addresses,
                own_certificates(&store).unwrap().len()
            ),
            (2, vec![ANN.to_owned()], 2)
        );
    }
}
