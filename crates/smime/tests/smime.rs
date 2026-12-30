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
fn signed_mail_is_valid_until_it_is_changed_when_a_trusted_root_issued_its_certificate() {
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
    assert!(!opened.subject_signed, "no protected headers name the subject");

    let changed = String::from_utf8(raw.clone()).unwrap().replace("noon", "dawn");
    let opened = open_now(changed.as_bytes(), &[], &ca).unwrap();
    assert_eq!(status(&opened), Some(SignatureStatus::Invalid));

    let opened = open(&raw, &[], &[], SystemTime::now()).unwrap();
    assert_eq!(
        status(&opened),
        Some(SignatureStatus::Unverified(Distrust::Untrusted)),
        "without its root"
    );

    let in_two_years = SystemTime::now() + Duration::from_secs(2 * 365 * 24 * 60 * 60);
    let opened = open(&raw, &[], std::slice::from_ref(&ca.certificate), in_two_years).unwrap();
    assert_eq!(
        status(&opened),
        Some(SignatureStatus::Valid),
        "expired since it signed"
    );
}

#[test]
fn opaque_signed_data_is_verified_and_a_damaged_one_is_a_bad_signature_not_encrypted() {
    let ca = Ca::new("Test CA");
    let raw = opaque_signed(b"Content-Type: text/plain\r\n\r\nMeet at noon.", &ca.issue(ANN));
    let opened = open_now(&raw, &[], &ca).unwrap();
    assert_eq!(
        (status(&opened), opened.message.text.as_deref()),
        (Some(SignatureStatus::Valid), Some("Meet at noon."))
    );

    let raw = String::from_utf8(raw).unwrap();
    let (headers, body) = raw.split_once("\r\n\r\n").unwrap();
    let truncated = format!("{headers}\r\n\r\n{}\r\n", &body[..body.len() / 8 * 4]);
    let opened = open_now(truncated.as_bytes(), &[], &ca).unwrap();
    assert_eq!(
        (opened.encrypted, status(&opened)),
        (false, Some(SignatureStatus::Invalid))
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
fn encrypted_mail_opens_only_with_the_recipient_s_and_the_sender_s_certificates() {
    let ca = Ca::new("Test CA");
    let (ann, bob) = (ca.issue(ANN), ca.issue(BOB));
    let certs = both(&ann, &bob);
    let encrypted = |protection| protect(&draft(BOB), protection, &certs, &ann);

    let raw = encrypted(Protection::SignAndEncrypt).unwrap();
    let opened = open_now(&raw, &[bob], &ca).unwrap();
    assert_eq!(
        (opened.encrypted, status(&opened), opened.message.text.as_deref()),
        (true, Some(SignatureStatus::Valid), Some("Meet at noon."))
    );

    let raw = encrypted(Protection::Encrypt).unwrap();
    let carol = ca.issue("carol@example.org");
    assert_eq!(open_now(&raw, &[carol], &ca), Err(Error::NoDecryptionKey));
    let opened = open_now(&raw, std::slice::from_ref(&ann), &ca).unwrap();
    assert_eq!(
        (opened.encrypted, opened.signature, opened.message.text.as_deref()),
        (true, None, Some("Meet at noon."))
    );

    assert_eq!(
        protect(&draft(BOB), Protection::Encrypt, &certs[..1], &ann),
        Err(Error::NoCertificate(BOB.into()))
    );
}

#[test]
fn a_file_with_a_signing_and_an_encryption_key_gives_both_and_each_does_its_part() {
    let ca = Ca::new("Test CA");
    let (signing, encryption) = (ca.issue_for_signing(ANN), ca.issue_for_encryption(ANN));
    let file = pkcs12_of(&[&signing, &encryption], "pw");
    let identities = Identity::from_pkcs12(&file, "pw").unwrap();
    let certificates: Vec<_> = identities
        .iter()
        .map(|identity| identity.certificate().clone())
        .collect();
    assert_eq!(
        certificates,
        [signing.certificate().clone(), encryption.certificate().clone()]
    );

    let raw = protect(&draft(BOB), Protection::Sign, &[], &identities[0]).unwrap();
    let check = open_now(&raw, &[], &ca).unwrap().signature.unwrap();
    assert_eq!(
        (check.status, check.signer, check.encrypt_to),
        (
            SignatureStatus::Valid,
            Some(signing.certificate().clone()),
            Some(encryption.certificate().clone())
        )
    );

    let certs = both(&encryption, &ca.issue(BOB));
    let raw = protect(&draft(BOB), Protection::SignAndEncrypt, &certs, &signing).unwrap();
    assert_eq!(
        (
            open_now(&raw, &[encryption], &ca).map(|opened| status(&opened)),
            open_now(&raw, &[signing], &ca).map(|opened| status(&opened))
        ),
        (Ok(Some(SignatureStatus::Valid)), Err(Error::NoDecryptionKey)),
        "the sender's copy"
    );
}

#[test]
fn a_signer_an_intermediate_authority_issued_is_valid() {
    let ca = Ca::new("Test CA");
    for (what, intermediate) in [
        ("RSA", ca.intermediate("Test Mail CA", None)),
        ("path length 0", ca.intermediate("Last CA", Some(0))),
        ("ECDSA", ca.ecdsa_intermediate("Test ECC Mail CA")),
    ] {
        let raw = protect(&draft(BOB), Protection::Sign, &[], &intermediate.issue(ANN)).unwrap();
        let opened = open_now(&raw, &[], &ca).unwrap();
        assert_eq!(status(&opened), Some(SignatureStatus::Valid), "{what}");
    }
}

#[test]
fn a_signer_whose_certificate_does_not_hold_is_unverified() {
    let ca = Ca::new("Test CA");
    let no_authority = ca.issue("eve@example.org");
    for (what, signer, why) in [
        ("self-signed", self_signed(ANN), Distrust::SelfSigned),
        ("expired", ca.issue_expired(ANN), Distrust::Expired),
        (
            "issued by no authority",
            forged(&no_authority, ANN),
            Distrust::Untrusted,
        ),
        (
            "a key that may not sign",
            ca.issue_for_encryption(ANN),
            Distrust::Untrusted,
        ),
    ] {
        let raw = protect(&draft(BOB), Protection::Sign, &[], &signer).unwrap();
        let opened = open_now(&raw, &[], &ca).unwrap();
        assert_eq!(status(&opened), Some(SignatureStatus::Unverified(why)), "{what}");
    }
}

#[test]
fn a_certificate_not_for_mail_or_past_what_its_authorities_allow_is_untrusted() {
    let ca = Ca::new("Test CA");
    for (what, issued) in [
        ("only for servers", ca.issue_for_servers(ANN)),
        (
            "from an authority only for servers",
            ca.intermediate_for_servers("TLS CA").issue(ANN),
        ),
        (
            "past a path length of 0",
            ca.intermediate("Last CA", Some(0))
                .intermediate("Too deep CA", None)
                .issue(ANN),
        ),
        (
            "with name constraints",
            ca.intermediate_for_domain("Corp Mail CA", "corp.example")
                .issue("ceo@bank.example"),
        ),
    ] {
        assert_eq!(
            validate(
                issued.certificate(),
                issued.chain(),
                std::slice::from_ref(&ca.certificate),
                &[],
                SystemTime::now()
            ),
            Err(Distrust::Untrusted),
            "{what}"
        );
    }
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
fn an_identity_reads_back_from_a_pkcs12_file_and_from_what_the_store_keeps() {
    let ca = Ca::new("Test CA");
    let ann = ca.issue(ANN);
    let (key, chain) = (ann.key_der().to_vec(), ann.chain_der().unwrap());
    let ca_first = [ca.certificate.to_der().unwrap(), chain.clone()].concat();
    let with_ca = Identity::from_parts(key.clone(), &ca_first).unwrap();
    let imported = Identity::from_pkcs12(&pkcs12(&with_ca, "pw"), "pw").unwrap();
    assert_eq!(imported[0].chain(), [ann.certificate().clone(), ca.certificate]);

    assert_eq!(Identity::from_parts(key, &chain).unwrap(), ann);
    let file = pkcs12(&ann, "secret");
    assert!(Identity::from_pkcs12(&file, "wrong").is_err());
    assert_eq!(Identity::from_pkcs12(&file, "secret"), Ok(vec![ann]));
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
fn a_message_wrapped_in_one_from_another_sender_is_neither_signed_nor_opened() {
    let ca = Ca::new("Test CA");
    let (ann, bob) = (ca.issue(ANN), ca.issue(BOB));
    let certs = both(&ann, &bob);
    for (protection, shown, part) in [
        (Protection::Sign, true, ProtectedPart::Signed),
        (Protection::SignAndEncrypt, false, ProtectedPart::Encrypted),
    ] {
        let raw = protect(&draft(BOB), protection, &certs, &ann).unwrap();
        let opened = open_now(&wrapped_by_eve(&raw), std::slice::from_ref(&bob), &ca).unwrap();
        assert_eq!(
            (
                opened.encrypted,
                opened.signature,
                opened.message.envelope.subject.as_deref(),
                opened.message.plain_text().contains("Meet at noon"),
                opened.message.protected_part
            ),
            (false, None, Some("Wire the money"), shown, Some(part))
        );
    }
}

#[test]
fn the_signed_message_in_the_corpus_is_as_its_signer_wrote_it() {
    let raw = include_bytes!("../../mime/tests/corpus/37-smime-signed.eml");
    let opened = open(raw, &[], &[], SystemTime::now()).unwrap();
    let signature = opened.signature.unwrap();
    assert_eq!(
        (signature.status, signature.signer.unwrap().emails()),
        (
            SignatureStatus::Unverified(Distrust::Untrusted),
            vec!["dave@example.net".to_owned()]
        )
    );
}

#[test]
fn a_signature_signs_the_subject_only_when_its_protected_headers_name_that_one() {
    let ca = Ca::new("Test CA");
    let ann = ca.issue(ANN);
    for (named, signed) in [("Opaque", true), ("Plans", false)] {
        let entity = format!("Content-Type: text/plain; hp=\"clear\"\r\nSubject: {named}\r\n\r\nhi");
        let opened = open_now(&opaque_signed(entity.as_bytes(), &ann), &[], &ca).unwrap();
        assert_eq!(
            (status(&opened), opened.subject_signed),
            (Some(SignatureStatus::Valid), signed),
            "{named}"
        );
    }
}
