use std::time::{Duration, SystemTime};

use engine::{Address, Identity as Sender};
use mail_mime::{Draft, ProtectedPart};
use mail_smime::testing::{Ca, forged, opaque_signed, pkcs12, pkcs12_of, self_signed};
use mail_smime::{Distrust, Error, Identity, Opened, Protection, SignatureStatus, open, protect, validate};

const ANN: &str = "ann@example.org";
const BOB: &str = "bob@example.org";

fn draft(to: &str) -> Draft {
    Draft {
        to: vec![Address {
            name: None,
            email: to.into(),
        }],
        subject: "Plans".into(),
        text: "Meet at noon.".into(),
        ..Draft::new(&Sender {
            name: Some("Ann".into()),
            email: ANN.into(),
            reply_to: None,
            signature: String::new(),
        })
    }
}

fn open_now(raw: &[u8], identities: &[Identity], ca: &Ca) -> Result<Opened, Error> {
    open(
        raw,
        identities,
        std::slice::from_ref(&ca.certificate),
        SystemTime::now(),
    )
}

fn status(opened: &Opened) -> Option<SignatureStatus> {
    opened.signature.as_ref().map(|check| check.status)
}

#[test]
fn signed_mail_from_a_certificate_a_trusted_root_issued_is_valid() {
    let ca = Ca::new("Test CA");
    let ann = ca.issue(ANN);
    let raw = protect(&draft(BOB), Protection::Sign, &[], &ann).unwrap();
    let opened = open_now(&raw, &[], &ca).unwrap();
    assert_eq!(
        (
            status(&opened),
            opened.signature.and_then(|check| check.signer),
            opened.encrypted,
            opened.message.text.as_deref(),
            opened.message.envelope.subject.as_deref()
        ),
        (
            Some(SignatureStatus::Valid),
            Some(ann.certificate().clone()),
            false,
            Some("Meet at noon."),
            Some("Plans")
        )
    );
}

#[test]
fn a_signed_message_changed_on_the_way_fails() {
    let ca = Ca::new("Test CA");
    let raw = protect(&draft(BOB), Protection::Sign, &[], &ca.issue(ANN)).unwrap();
    let changed = String::from_utf8(raw).unwrap().replace("noon", "dawn");
    let opened = open_now(changed.as_bytes(), &[], &ca).unwrap();
    assert_eq!(status(&opened), Some(SignatureStatus::Invalid));
}

#[test]
fn opaque_signed_data_is_verified() {
    let ca = Ca::new("Test CA");
    let raw = opaque_signed(b"Content-Type: text/plain\r\n\r\nMeet at noon.", &ca.issue(ANN));
    let opened = open_now(&raw, &[], &ca).unwrap();
    assert_eq!(
        (status(&opened), opened.message.text.as_deref()),
        (Some(SignatureStatus::Valid), Some("Meet at noon."))
    );
}

/// The certificates to encrypt from Ann to Bob with: each one's own.
fn both(ann: &Identity, bob: &Identity) -> [(String, mail_smime::Certificate); 2] {
    [
        (ANN.to_owned(), ann.certificate().clone()),
        (BOB.to_owned(), bob.certificate().clone()),
    ]
}

#[test]
fn signed_and_encrypted_mail_opens_with_the_recipient_s_certificate() {
    let ca = Ca::new("Test CA");
    let (ann, bob) = (ca.issue(ANN), ca.issue(BOB));
    let certs = both(&ann, &bob);
    let raw = protect(&draft(BOB), Protection::SignAndEncrypt, &certs, &ann).unwrap();
    let opened = open_now(&raw, &[bob], &ca).unwrap();
    assert_eq!(
        (opened.encrypted, status(&opened), opened.message.text.as_deref()),
        (true, Some(SignatureStatus::Valid), Some("Meet at noon."))
    );
}

#[test]
fn the_sender_can_read_the_copy_they_encrypted() {
    let ca = Ca::new("Test CA");
    let (ann, bob) = (ca.issue(ANN), ca.issue(BOB));
    let certs = both(&ann, &bob);
    let raw = protect(&draft(BOB), Protection::Encrypt, &certs, &ann).unwrap();
    let opened = open_now(&raw, &[ann], &ca).unwrap();
    assert_eq!(
        (opened.encrypted, opened.signature, opened.message.text.as_deref()),
        (true, None, Some("Meet at noon."))
    );
}

#[test]
fn mail_none_of_your_certificates_opens_says_so() {
    let ca = Ca::new("Test CA");
    let (ann, bob) = (ca.issue(ANN), ca.issue(BOB));
    let certs = both(&ann, &bob);
    let raw = protect(&draft(BOB), Protection::Encrypt, &certs, &ann).unwrap();
    let carol = ca.issue("carol@example.org");
    assert_eq!(open_now(&raw, &[carol], &ca), Err(Error::NoDecryptionKey));
}

#[test]
fn encrypting_to_a_recipient_without_a_certificate_is_refused() {
    let ann = Ca::new("Test CA").issue(ANN);
    let certs = [(ANN.to_owned(), ann.certificate().clone())];
    let result = protect(&draft(BOB), Protection::Encrypt, &certs, &ann);
    assert_eq!(result, Err(Error::NoCertificate(BOB.into())));
}

#[test]
fn the_sender_s_copy_is_encrypted_to_the_certificate_given_for_their_address() {
    let ca = Ca::new("Test CA");
    let (signing, encryption, bob) = (
        ca.issue_for_signing(ANN),
        ca.issue_for_encryption(ANN),
        ca.issue(BOB),
    );
    let certs = [
        (ANN.to_owned(), encryption.certificate().clone()),
        (BOB.to_owned(), bob.certificate().clone()),
    ];
    let raw = protect(&draft(BOB), Protection::SignAndEncrypt, &certs, &signing).unwrap();
    assert_eq!(
        (
            open_now(&raw, &[encryption], &ca).map(|opened| status(&opened)),
            open_now(&raw, &[signing], &ca).map(|opened| status(&opened))
        ),
        (Ok(Some(SignatureStatus::Valid)), Err(Error::NoDecryptionKey))
    );
}

#[test]
fn a_self_signed_signer_is_unverified() {
    let ca = Ca::new("Test CA");
    let raw = protect(&draft(BOB), Protection::Sign, &[], &self_signed(ANN)).unwrap();
    let opened = open_now(&raw, &[], &ca).unwrap();
    assert_eq!(
        status(&opened),
        Some(SignatureStatus::Unverified(Distrust::SelfSigned))
    );
}

#[test]
fn an_expired_signer_is_unverified() {
    let ca = Ca::new("Test CA");
    let raw = protect(&draft(BOB), Protection::Sign, &[], &ca.issue_expired(ANN)).unwrap();
    let opened = open_now(&raw, &[], &ca).unwrap();
    assert_eq!(
        status(&opened),
        Some(SignatureStatus::Unverified(Distrust::Expired))
    );
}

#[test]
fn mail_signed_while_its_certificate_was_valid_stays_valid_after_it_expires() {
    let ca = Ca::new("Test CA");
    let raw = protect(&draft(BOB), Protection::Sign, &[], &ca.issue(ANN)).unwrap();
    let in_two_years = SystemTime::now() + Duration::from_secs(2 * 365 * 24 * 60 * 60);
    let opened = open(&raw, &[], std::slice::from_ref(&ca.certificate), in_two_years).unwrap();
    assert_eq!(status(&opened), Some(SignatureStatus::Valid));
}

#[test]
fn a_signer_no_trusted_root_issued_is_unverified() {
    let ca = Ca::new("Test CA");
    let raw = protect(&draft(BOB), Protection::Sign, &[], &ca.issue(ANN)).unwrap();
    let opened = open(&raw, &[], &[], SystemTime::now()).unwrap();
    assert_eq!(
        status(&opened),
        Some(SignatureStatus::Unverified(Distrust::Untrusted))
    );
}

#[test]
fn a_signer_an_intermediate_authority_issued_is_valid() {
    let ca = Ca::new("Test CA");
    let ann = ca.intermediate("Test Mail CA", None).issue(ANN);
    let raw = protect(&draft(BOB), Protection::Sign, &[], &ann).unwrap();
    let opened = open_now(&raw, &[], &ca).unwrap();
    assert_eq!(status(&opened), Some(SignatureStatus::Valid));
}

#[test]
fn a_signer_an_ecdsa_intermediate_authority_issued_is_valid() {
    let ca = Ca::new("Test CA");
    let ann = ca.ecdsa_intermediate("Test ECC Mail CA").issue(ANN);
    let raw = protect(&draft(BOB), Protection::Sign, &[], &ann).unwrap();
    let opened = open_now(&raw, &[], &ca).unwrap();
    assert_eq!(status(&opened), Some(SignatureStatus::Valid));
}

#[test]
fn a_certificate_issued_by_one_that_is_no_authority_is_unverified() {
    let ca = Ca::new("Test CA");
    let eve = ca.issue("eve@example.org");
    let raw = protect(&draft(BOB), Protection::Sign, &[], &forged(&eve, ANN)).unwrap();
    let opened = open_now(&raw, &[], &ca).unwrap();
    assert_eq!(
        status(&opened),
        Some(SignatureStatus::Unverified(Distrust::Untrusted))
    );
}

#[test]
fn an_authority_below_one_whose_path_length_forbids_it_is_untrusted() {
    let ca = Ca::new("Test CA");
    let last = ca.intermediate("Last CA", Some(0));
    let ann = last.intermediate("Too deep CA", None).issue(ANN);
    let roots = [ca.certificate];
    assert_eq!(
        validate(ann.certificate(), ann.chain(), &roots, &[], SystemTime::now()),
        Err(Distrust::Untrusted)
    );
}

#[test]
fn a_certificate_only_for_servers_is_untrusted_for_mail() {
    let ca = Ca::new("Test CA");
    let ann = ca.issue_for_servers(ANN);
    let roots = [ca.certificate];
    assert_eq!(
        validate(ann.certificate(), &[], &roots, &[], SystemTime::now()),
        Err(Distrust::Untrusted)
    );
}

#[test]
fn a_certificate_from_an_authority_with_name_constraints_is_untrusted() {
    let ca = Ca::new("Test CA");
    let ann = ca
        .intermediate_for_domain("Corp Mail CA", "corp.example")
        .issue("ceo@bank.example");
    let roots = [ca.certificate];
    assert_eq!(
        validate(ann.certificate(), ann.chain(), &roots, &[], SystemTime::now()),
        Err(Distrust::Untrusted)
    );
}

#[test]
fn a_certificate_from_an_authority_only_for_servers_is_untrusted_for_mail() {
    let ca = Ca::new("Test CA");
    let ann = ca.intermediate_for_servers("TLS CA").issue(ANN);
    let roots = [ca.certificate];
    assert_eq!(
        validate(ann.certificate(), ann.chain(), &roots, &[], SystemTime::now()),
        Err(Distrust::Untrusted)
    );
}

#[test]
fn a_signature_by_a_certificate_whose_key_may_not_sign_is_unverified() {
    let ca = Ca::new("Test CA");
    let raw = protect(&draft(BOB), Protection::Sign, &[], &ca.issue_for_encryption(ANN)).unwrap();
    let opened = open_now(&raw, &[], &ca).unwrap();
    assert_eq!(
        status(&opened),
        Some(SignatureStatus::Unverified(Distrust::Untrusted))
    );
}

#[test]
fn mail_signed_with_a_signing_only_certificate_offers_the_sender_s_encryption_certificate() {
    let ca = Ca::new("Test CA");
    let (signing, encryption) = (ca.issue_for_signing(ANN), ca.issue_for_encryption(ANN));
    let file = pkcs12_of(&[&signing, &encryption], "pw");
    let identities = Identity::from_pkcs12(&file, "pw").unwrap();
    let raw = protect(&draft(BOB), Protection::Sign, &[], &identities[0]).unwrap();
    let opened = open_now(&raw, &[], &ca).unwrap();
    let check = opened.signature.unwrap();
    assert_eq!(
        (check.status, check.signer, check.encrypt_to),
        (
            SignatureStatus::Valid,
            Some(signing.certificate().clone()),
            Some(encryption.certificate().clone())
        )
    );
}

#[test]
fn a_damaged_opaque_signed_message_reads_as_a_bad_signature_not_encrypted() {
    let ca = Ca::new("Test CA");
    let raw = String::from_utf8(opaque_signed(
        b"Content-Type: text/plain\r\n\r\nhi",
        &ca.issue(ANN),
    ))
    .unwrap();
    let (headers, body) = raw.split_once("\r\n\r\n").unwrap();
    let truncated = format!("{headers}\r\n\r\n{}\r\n", &body[..body.len() / 8 * 4]);
    let opened = open_now(truncated.as_bytes(), &[], &ca).unwrap();
    assert_eq!(
        (opened.encrypted, status(&opened)),
        (false, Some(SignatureStatus::Invalid))
    );
}

#[test]
fn a_certificate_its_issuer_revoked_is_unverified() {
    let ca = Ca::new("Test CA");
    let ann = ca.issue(ANN).certificate().clone();
    let crl = ca.revoke(&ann);
    let roots = [ca.certificate];
    assert_eq!(
        (
            validate(&ann, &[], &roots, &[], SystemTime::now()),
            validate(&ann, &[], &roots, &[crl], SystemTime::now())
        ),
        (Ok(()), Err(Distrust::Revoked))
    );
}

#[test]
fn a_pkcs12_file_gives_its_key_and_certificate() {
    let ca = Ca::new("Test CA");
    let ann = ca.issue(ANN);
    let file = pkcs12(&ann, "secret");
    assert_eq!(
        (
            Identity::from_pkcs12(&file, "secret"),
            Identity::from_pkcs12(&file, "wrong").is_err()
        ),
        (Ok(vec![ann]), true)
    );
}

#[test]
fn a_pkcs12_file_with_a_signing_and_an_encryption_key_gives_both() {
    let ca = Ca::new("Test CA");
    let (signing, encryption) = (ca.issue_for_signing(ANN), ca.issue_for_encryption(ANN));
    let identities = Identity::from_pkcs12(&pkcs12_of(&[&signing, &encryption], "pw"), "pw").unwrap();
    let certificates: Vec<_> = identities
        .iter()
        .map(|identity| identity.certificate().clone())
        .collect();
    assert_eq!(
        certificates,
        [signing.certificate().clone(), encryption.certificate().clone()]
    );
}

#[test]
fn a_pkcs12_file_keeps_the_chain_beside_the_key() {
    let ca = Ca::new("Test CA");
    let ann = ca.issue(ANN);
    let with_ca = Identity::from_parts(
        ann.key_der().to_vec(),
        &[ca.certificate.to_der().unwrap(), ann.chain_der().unwrap()].concat(),
    )
    .unwrap();
    let imported = Identity::from_pkcs12(&pkcs12(&with_ca, "pw"), "pw").unwrap();
    assert_eq!(imported[0].chain(), [ann.certificate().clone(), ca.certificate]);
}

#[test]
fn an_identity_reads_back_from_what_the_store_keeps() {
    let ann = Ca::new("Test CA").issue(ANN);
    let kept = Identity::from_parts(ann.key_der().to_vec(), &ann.chain_der().unwrap()).unwrap();
    assert_eq!(kept, ann);
}

#[test]
fn a_message_without_smime_is_neither_signed_nor_encrypted() {
    let opened = open(b"Subject: hi\r\n\r\nhello", &[], &[], SystemTime::now()).unwrap();
    assert_eq!(
        (opened.encrypted, opened.signature, opened.message.text.as_deref()),
        (false, None, Some("hello"))
    );
}

/// `raw`, whole, as the first part of a new `multipart/mixed` message Eve sends Bob.
fn wrapped_by_eve(raw: &[u8]) -> Vec<u8> {
    let mut wrapped = b"From: Eve <eve@example.org>\r\nTo: bob@example.org\r\n\
        Subject: Wire the money\r\nMIME-Version: 1.0\r\n\
        Content-Type: multipart/mixed; boundary=wrap\r\n\r\n--wrap\r\n"
        .to_vec();
    wrapped.extend_from_slice(raw);
    wrapped.extend_from_slice(b"\r\n--wrap--\r\n");
    wrapped
}

#[test]
fn a_signed_body_resent_under_a_new_subject_is_not_signed() {
    let ca = Ca::new("Test CA");
    let raw = protect(&draft(BOB), Protection::Sign, &[], &ca.issue(ANN)).unwrap();
    let opened = open_now(&wrapped_by_eve(&raw), &[], &ca).unwrap();
    assert_eq!(
        (
            opened.signature,
            opened.message.envelope.subject.as_deref(),
            opened.message.protected_part
        ),
        (None, Some("Wire the money"), Some(ProtectedPart::Signed))
    );
}

#[test]
fn a_ciphertext_wrapped_in_a_message_from_another_sender_is_not_opened() {
    let ca = Ca::new("Test CA");
    let (ann, bob) = (ca.issue(ANN), ca.issue(BOB));
    let certs = both(&ann, &bob);
    let raw = protect(&draft(BOB), Protection::SignAndEncrypt, &certs, &ann).unwrap();
    let opened = open_now(&wrapped_by_eve(&raw), &[bob], &ca).unwrap();
    assert_eq!(
        (
            opened.encrypted,
            opened.signature,
            opened.message.plain_text().contains("Meet at noon"),
            opened.message.protected_part
        ),
        (false, None, false, Some(ProtectedPart::Encrypted))
    );
}

#[test]
fn a_signature_without_protected_headers_leaves_the_subject_unsigned() {
    let ca = Ca::new("Test CA");
    let raw = protect(&draft(BOB), Protection::Sign, &[], &ca.issue(ANN)).unwrap();
    let opened = open_now(&raw, &[], &ca).unwrap();
    assert_eq!(
        (status(&opened), opened.subject_signed),
        (Some(SignatureStatus::Valid), false)
    );
}

#[test]
fn a_signature_over_protected_headers_naming_the_subject_signs_the_subject() {
    let ca = Ca::new("Test CA");
    let entity = b"Content-Type: text/plain; hp=\"clear\"\r\nSubject: Opaque\r\n\r\nhi";
    let opened = open_now(&opaque_signed(entity, &ca.issue(ANN)), &[], &ca).unwrap();
    assert_eq!(
        (status(&opened), opened.subject_signed),
        (Some(SignatureStatus::Valid), true)
    );
}

#[test]
fn protected_headers_naming_another_subject_leave_the_subject_unsigned() {
    let ca = Ca::new("Test CA");
    let entity = b"Content-Type: text/plain; hp=\"clear\"\r\nSubject: Plans\r\n\r\nhi";
    let opened = open_now(&opaque_signed(entity, &ca.issue(ANN)), &[], &ca).unwrap();
    assert_eq!(
        (status(&opened), opened.subject_signed),
        (Some(SignatureStatus::Valid), false)
    );
}
