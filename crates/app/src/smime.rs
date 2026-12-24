//! S/MIME between the store and the screens (#161): reading signed and encrypted mail with the
//! user's certificates, collecting correspondents' certificates from their signed mail, and the
//! certificates Settings shows. `mail_service` protects outgoing mail. Private keys never leave
//! the encrypted store (ADR-0003).

use std::time::{SystemTime, UNIX_EPOCH};

use engine::Address;
pub use mail_service::smime::{identities, outgoing, own};
use mail_service::smime::{identity_for, recipient_certificate};
use mail_smime::{Certificate, Distrust, Error, Identity, Opened, SignatureStatus};
use mail_store::Store;

use crate::components::{Signature, Trust};
use crate::openpgp::{KeyStatus, Readable};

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
        own: identities(store)
            .map_err(|error| error.to_string())?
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
    use engine::LocalDraft;
    use mail_mime::Draft;
    use mail_smime::SignatureCheck;
    use mail_smime::testing::{Ca, opaque_signed, pkcs12, self_signed};
    use mail_store::Key;
    use tempfile::TempDir;

    use super::*;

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
