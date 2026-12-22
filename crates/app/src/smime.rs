//! S/MIME between the store and the screens (#161): reading signed and encrypted mail with the
//! user's certificates, collecting correspondents' certificates from their signed mail,
//! protecting outgoing mail, and the certificates Settings shows. Private keys never leave the
//! encrypted store (ADR-0003).

use std::time::{SystemTime, UNIX_EPOCH};

use engine::{Address, LocalDraft};
use mail_mime::Draft;
use mail_smime::{Certificate, Distrust, Error, Identity, Opened, Protection, SignatureStatus};
use mail_store::Store;

use crate::components::{Signature, Trust};
use crate::openpgp::{KeyStatus, Readable};

/// The user's own certificates with their private keys, leaving out, and logging, any that
/// can't be read, so the others still work.
pub fn identities(store: &Store) -> Result<Vec<Identity>, String> {
    Ok(store
        .smime_identities()
        .map_err(|error| error.to_string())?
        .into_iter()
        .filter_map(|(key, chain)| {
            Identity::from_parts(key, &chain)
                .inspect_err(|error| log::warn!("an S/MIME certificate of yours can't be read: {error}"))
                .ok()
        })
        .collect())
}

/// The user's own certificates, or none when they can't be read, which is logged.
fn own(store: &Store) -> Vec<Identity> {
    identities(store)
        .inspect_err(|error| log::warn!("the S/MIME certificates can't be read: {error}"))
        .unwrap_or_default()
}

/// The user's newest certificate for `email` that is valid now and whose key may be used as
/// `usable` says: [`Certificate::signs`] to sign, [`Certificate::encrypts`] to encrypt to.
/// Expired ones still decrypt the mail sent to them.
fn identity_for<'a>(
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
                trust: trust(&opened, from),
                raw: opened.entity.unwrap_or(raw),
                message: opened.message,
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
        log::warn!("the certificate of {} wasn't kept: {error}", from.email);
    }
}

/// Keeps `cert` for a correspondent's `email`, unless the one kept for them is as new.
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
fn trust(opened: &Opened, from: Option<&Address>) -> Trust {
    let sender = from.map_or_default(|from| from.email.as_str());
    let signature = match &opened.signature {
        None => Signature::None,
        Some(check) => match (check.status, &check.signer) {
            (SignatureStatus::Invalid, _) => Signature::Bad,
            (_, None) => Signature::UnknownKey(sender.into()),
            (_, Some(cert)) if !cert.has_email(sender) => Signature::OtherSigner(
                cert.emails()
                    .first()
                    .cloned()
                    .unwrap_or_else(|| cert.name())
                    .into(),
            ),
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

/// The certificate kept for a correspondent's `email`.
fn certificate(store: &Store, email: &str) -> Option<Certificate> {
    let der = store.smime_certificate(email).ok().flatten()?;
    Certificate::from_der(&der)
        .inspect_err(|error| log::warn!("the certificate of {email} can't be read: {error}"))
        .ok()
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

/// The certificate to encrypt to `email` with: the user's own, or the one kept for a
/// correspondent, while it is valid.
fn recipient_certificate(store: &Store, own: &[Identity], email: &str) -> Option<Certificate> {
    identity_for(own, email, Certificate::encrypts)
        .map(|identity| identity.certificate().clone())
        .or_else(|| certificate(store, email).filter(|cert| cert.valid_at(SystemTime::now())))
}

/// `built` signed and encrypted with S/MIME as `draft` asks, when the sender has a certificate
/// of their own to sign with that is valid now; `None` when they have none.
pub fn outgoing(store: &Store, built: &Draft, draft: &LocalDraft) -> Option<Result<Vec<u8>, String>> {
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
    Some(
        mail_smime::protect(built, protection, &certificates, identity).map_err(|error| match error {
            Error::NoCertificate(email) => format!("there's no certificate to encrypt to {email}"),
            other => other.to_string(),
        }),
    )
}

/// Imports each certificate in a PKCS#12 file that has its private key, kept in the store
/// without the file's password, and says whose they are.
pub fn import_pkcs12(store: &mut Store, pkcs12: &[u8], password: &str) -> Result<String, String> {
    let identities = Identity::from_pkcs12(pkcs12, password).map_err(|error| match error {
        Error::Pkcs12(_) => "Couldn't open the file. Check its password.".to_owned(),
        other => format!("Couldn't import the certificate: {other}."),
    })?;
    for identity in &identities {
        let cert = identity.certificate();
        let chain = identity.chain_der().map_err(|error| error.to_string())?;
        store
            .save_smime_identity(&cert.fingerprint(), identity.key_der(), &chain)
            .map_err(|error| error.to_string())?;
    }
    let mut emails: Vec<String> = identities
        .iter()
        .flat_map(|identity| identity.certificate().emails())
        .collect();
    emails.sort();
    emails.dedup();
    let what = if identities.len() == 1 {
        "the certificate"
    } else {
        "the certificates"
    };
    Ok(format!("Imported {what} for {}.", emails.join(", ")))
}

/// The certificates Settings lists.
pub struct Certificates {
    pub own: Vec<Certificate>,
    /// Correspondents', with the addresses they are kept for.
    pub contacts: Vec<(String, Certificate)>,
}

/// The user's certificates and their correspondents'. Reads each one, and one is kept for every
/// sender whose signed mail checks out: call it off the UI thread.
pub fn listed(store: &Store) -> Result<Certificates, String> {
    Ok(Certificates {
        own: identities(store)?
            .iter()
            .map(|identity| identity.certificate().clone())
            .collect(),
        contacts: certificates(store)?,
    })
}

/// Every correspondent's certificate, with the address it is kept for.
fn certificates(store: &Store) -> Result<Vec<(String, Certificate)>, String> {
    let kept = store.smime_certificates().map_err(|error| error.to_string())?;
    Ok(kept
        .into_iter()
        .filter_map(|(email, der)| Some((email, Certificate::from_der(&der).ok()?)))
        .collect())
}

#[cfg(test)]
mod tests {
    use mail_smime::SignatureCheck;
    use mail_smime::testing::{Ca, forged, opaque_signed, pkcs12, pkcs12_of, self_signed};
    use mail_store::Key;
    use tempfile::TempDir;

    use super::*;

    #[test]
    fn unreadable_encryption_names_merle() {
        let reason = undecryptable(&Error::Unsupported("x".into()));
        assert!(
            reason.contains("Merle") && !reason.contains(concat!("rust", "-mail")),
            "{reason}"
        );
    }

    const ANN: &str = "ann@example.org";
    const BOB: &str = "bob@example.org";

    fn store() -> (TempDir, Store) {
        let dir = TempDir::new().unwrap();
        let store = Store::open(&dir.path().join("mail.db"), &Key::generate().unwrap()).unwrap();
        (dir, store)
    }

    fn address(email: &str) -> Address {
        Address {
            name: Some(email.split('@').next().unwrap_or_default().into()),
            email: email.into(),
        }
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
        outgoing(store, &built, &local).unwrap()
    }

    #[test]
    fn signed_mail_from_a_trusted_certificate_reads_as_verified_and_keeps_it() {
        let ca = Ca::new("Test CA");
        let (_ann_dir, ann_store) = with_identity(&ca.issue(ANN));
        let raw = send(&ann_store, ANN, BOB, false, true).unwrap();
        let (_dir, mut bob_store) = store();
        let read = read(
            raw,
            Some(&address(ANN)),
            &mut bob_store,
            std::slice::from_ref(&ca.certificate),
        );
        assert_eq!(
            (
                read.trust.signature,
                read.message.text,
                certificates(&bob_store).unwrap().len()
            ),
            (Signature::Verified(ANN.into()), Some("Meet at noon.".into()), 1)
        );
    }

    #[test]
    fn trust_line_omits_display_name_smime() {
        let ca = Ca::new("Test CA");
        let (_ann_dir, ann_store) = with_identity(&ca.issue(ANN));
        let raw = send(&ann_store, ANN, BOB, false, true).unwrap();
        let (_dir, mut bob_store) = store();
        let named = Address {
            name: Some("Trusted Name".into()),
            email: ANN.into(),
        };
        let read = read(
            raw,
            Some(&named),
            &mut bob_store,
            std::slice::from_ref(&ca.certificate),
        );
        let line = read.trust.summary().to_string();
        assert!(line.contains(ANN) && !line.contains("Trusted Name"), "{line}");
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
        assert_eq!(certificate(&bob_store, ANN).as_ref(), Some(new.certificate()));
    }

    #[test]
    fn a_certificate_that_may_only_sign_is_not_kept_to_encrypt_to() {
        let ca = Ca::new("Test CA");
        let (_ann_dir, ann_store) = with_identity(&ca.issue_for_signing(ANN));
        let raw = send(&ann_store, ANN, BOB, false, true).unwrap();
        let (_dir, mut bob_store) = store();
        let read = read(
            raw,
            Some(&address(ANN)),
            &mut bob_store,
            std::slice::from_ref(&ca.certificate),
        );
        assert_eq!(
            (read.trust.signature, certificates(&bob_store).unwrap()),
            (Signature::Verified(ANN.into()), Vec::new())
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
        let certificates = identities(&store).map(|own| {
            own.iter()
                .map(|identity| identity.certificate().clone())
                .collect::<Vec<_>>()
        });
        assert_eq!(certificates, Ok(vec![ann.certificate().clone()]));
    }

    #[test]
    fn a_self_signed_certificate_is_unverified_and_not_kept() {
        let (_ann_dir, ann_store) = with_identity(&self_signed(ANN));
        let raw = send(&ann_store, ANN, BOB, false, true).unwrap();
        let (_dir, mut bob_store) = store();
        let read = read(raw, Some(&address(ANN)), &mut bob_store, &[]);
        assert_eq!(
            (read.trust.signature, certificates(&bob_store).unwrap()),
            (
                Signature::Unverified(ANN.into(), "the certificate is self-signed".into()),
                Vec::new()
            )
        );
    }

    #[test]
    fn a_certificate_issued_by_one_that_is_no_authority_is_unverified_and_not_kept() {
        let ca = Ca::new("Test CA");
        let forger = forged(&ca.issue("eve@example.org"), ANN);
        let (_eve_dir, eve_store) = with_identity(&forger);
        let raw = send(&eve_store, ANN, BOB, false, true).unwrap();
        let (_dir, mut bob_store) = store();
        let read = read(
            raw,
            Some(&address(ANN)),
            &mut bob_store,
            std::slice::from_ref(&ca.certificate),
        );
        assert_eq!(
            (read.trust.signature, certificates(&bob_store).unwrap()),
            (
                Signature::Unverified(ANN.into(), "no trusted authority issued the certificate".into()),
                Vec::new()
            )
        );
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
        assert_eq!(certificates(&store).unwrap(), Vec::new());
    }

    #[test]
    fn an_uncheckable_signature_by_a_certificate_for_another_address_names_its_signer() {
        let eve = self_signed("eve@example.org");
        let opened = signed(SignatureStatus::Uncheckable, Some(eve.certificate().clone()));
        assert_eq!(
            trust(&opened, Some(&address(ANN))).signature,
            Signature::OtherSigner("eve@example.org".into())
        );
    }

    #[test]
    fn a_signature_without_its_certificate_does_not_name_the_sender_as_signer() {
        let opened = signed(SignatureStatus::Uncheckable, None);
        assert_eq!(
            trust(&opened, Some(&address(ANN))).signature,
            Signature::UnknownKey(ANN.into())
        );
    }

    #[test]
    fn mail_is_signed_with_the_sender_s_certificate_valid_now() {
        let ca = Ca::new("Test CA");
        let valid = ca.issue(ANN);
        let (_ann_dir, mut ann_store) = with_identity(&ca.issue_expired(ANN));
        import_pkcs12(&mut ann_store, &pkcs12(&valid, "pw"), "pw").unwrap();
        let raw = send(&ann_store, ANN, BOB, false, true).unwrap();
        let (_dir, mut bob_store) = store();
        let read = read(
            raw,
            Some(&address(ANN)),
            &mut bob_store,
            std::slice::from_ref(&ca.certificate),
        );
        assert_eq!(
            (read.trust.signature, certificate(&bob_store, ANN)),
            (Signature::Verified(ANN.into()), Some(valid.certificate().clone()))
        );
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
    fn a_correspondent_with_a_signing_and_an_encryption_certificate_gets_encrypted_mail() {
        let ca = Ca::new("Test CA");
        let (signing, encryption, bob) = (
            ca.issue_for_signing(ANN),
            ca.issue_for_encryption(ANN),
            ca.issue(BOB),
        );
        let (_ann_dir, mut ann_store) = store();
        let file = pkcs12_of(&[&signing, &encryption], "pw");
        import_pkcs12(&mut ann_store, &file, "pw").unwrap();
        let signed = send(&ann_store, ANN, BOB, false, true).unwrap();
        let (_bob_dir, mut bob_store) = with_identity(&bob);
        let roots = std::slice::from_ref(&ca.certificate);
        let read_by_bob = read(signed, Some(&address(ANN)), &mut bob_store, roots);
        let encrypted = send(&bob_store, BOB, ANN, true, true).unwrap();
        let read_by_ann = read(encrypted, Some(&address(BOB)), &mut ann_store, roots);
        assert_eq!(
            (
                key_status(&ann_store, ANN, &[]).map(|status| status.encrypts),
                read_by_bob.trust.signature,
                certificate(&bob_store, ANN),
                read_by_ann.trust.encrypted,
                read_by_ann.message.text
            ),
            (
                Some(true),
                Signature::Verified(ANN.into()),
                Some(encryption.certificate().clone()),
                true,
                Some("Meet at noon.".into())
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
    fn encrypted_mail_opens_with_the_recipient_s_imported_certificate() {
        let ca = Ca::new("Test CA");
        let (ann, bob) = (ca.issue(ANN), ca.issue(BOB));
        let (_ann_dir, mut ann_store) = with_identity(&ann);
        keep(&mut ann_store, BOB, bob.certificate()).unwrap();
        let raw = send(&ann_store, ANN, BOB, true, true).unwrap();
        let (_bob_dir, mut bob_store) = with_identity(&bob);
        let read = read(
            raw,
            Some(&address(ANN)),
            &mut bob_store,
            std::slice::from_ref(&ca.certificate),
        );
        assert_eq!(
            (read.trust.encrypted, read.trust.signature, read.message.text),
            (
                true,
                Signature::Verified(ANN.into()),
                Some("Meet at noon.".into())
            )
        );
    }

    #[test]
    fn mail_none_of_your_certificates_opens_says_so() {
        let ca = Ca::new("Test CA");
        let (_ann_dir, ann_store) = with_identity(&ca.issue(ANN));
        let raw = send(&ann_store, ANN, ANN, true, false).unwrap();
        let (_dir, mut bob_store) = with_identity(&ca.issue(BOB));
        let read = read(raw, Some(&address(ANN)), &mut bob_store, &[]);
        assert_eq!(
            read.trust.undecryptable.as_deref(),
            Some("none of your certificates opens it")
        );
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
            (
                Err("Couldn't open the file. Check its password.".into()),
                Vec::new()
            )
        );
    }
}
