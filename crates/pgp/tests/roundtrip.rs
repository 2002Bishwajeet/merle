//! Keys we generate, and messages we protect and then open.

mod common;

use std::io::{self, Read};
use std::slice;

use common::{MemoryStore, address, draft};
use engine::Address;
use mail_mime::{
    Draft, NewAttachment, Pgp, PgpPayload, ProtectedPart, build_encrypted, build_message, build_signed,
    parse, pgp_payload,
};
use mail_pgp::testing::{TestKey, encrypted_text};
use mail_pgp::{
    EncryptedTo, Error, MAX_PLAINTEXT, Protection, PublicKey, SignatureCheck, SignatureStatus, encrypted_to,
    generate_key, open, protect, public_keys, timing_safe_keys,
};
use pgp::composed::{
    ArmorOptions, Deserializable, DetachedSignature, Esk, Message, MessageBuilder, SignedPublicSubKey,
    SignedSecretKey,
};
use pgp::crypto::hash::HashAlgorithm;
use pgp::crypto::public_key::PublicKeyAlgorithm;
use pgp::packet::{KeyFlags, PublicSubkey};
use pgp::ser::Serialize as _;
use pgp::types::{CompressionAlgorithm, KeyDetails as _, KeyVersion, Password, PublicParams};

struct Person {
    address: Address,
    key: PublicKey,
    store: MemoryStore,
}

impl Person {
    /// The key as a sender keeps it for this person's address.
    fn kept(&self) -> (String, PublicKey) {
        (self.address.email.clone(), self.key.clone())
    }
}

fn person(name: &str) -> Person {
    let address = address(name, &format!("{}@example.org", name.to_lowercase()));
    let mut store = MemoryStore::default();
    let key = generate_key(&address, &mut store).unwrap();
    Person { address, key, store }
}

fn to(from: &Person, to: &Person) -> Draft {
    draft(from.address.clone(), to.address.clone())
}

/// Ann's message to Bob, protected with `protection`.
fn ann_to_bob(protection: Protection) -> (Person, Person, Vec<u8>) {
    let (ann, bob) = (person("Ann"), person("Bob"));
    let raw = protect(&to(&ann, &bob), protection, &[bob.kept()], &ann.store).unwrap();
    (ann, bob, raw)
}

fn signed_by(person: &Person) -> SignatureCheck {
    SignatureCheck {
        status: SignatureStatus::Valid,
        signer: Some(person.key.fingerprint()),
    }
}

#[test]
fn a_generated_key_is_its_owners_and_reads_back_from_the_store_and_from_text() {
    let Person { key, store, .. } = person("Ann");
    let armored = key.to_armored().unwrap();
    assert!(armored.starts_with("-----BEGIN PGP PUBLIC KEY BLOCK-----"));
    assert_eq!(key.emails(), ["ann@example.org"]);
    assert_eq!((store.0.len(), &store.0[0].0), (1, &key.fingerprint()));
    assert_eq!(public_keys(&store).unwrap(), slice::from_ref(&key));
    assert_eq!(PublicKey::from_armored(&armored).unwrap(), key);
    assert_eq!(PublicKey::from_bytes(&key.to_bytes().unwrap()).unwrap(), key);
}

#[test]
fn signed_message_verifies() {
    let (ann, bob, raw) = ann_to_bob(Protection::Sign);
    let opened = open(&raw, slice::from_ref(&ann.key), &bob.store).unwrap();
    assert_eq!(
        (opened.encrypted, opened.signature, opened.message.text.as_deref()),
        (false, Some(signed_by(&ann)), Some("Meet at noon.\r\n"))
    );
    assert!(!opened.subject_signed, "no protected headers name the subject");
}

/// P-384 takes no digest shorter than the curve, as SHA-256 is.
#[test]
fn a_message_is_signed_with_the_hash_its_key_takes_and_names_it() {
    let bob = person("Bob");
    let kinds = [
        (TestKey::new as fn(&[&str]) -> TestKey, "micalg=\"pgp-sha256\""),
        (TestKey::p384, "micalg=\"pgp-sha384\""),
    ];
    for (kind, named) in kinds {
        let mut store = MemoryStore::default();
        let key = kind(&["ann@example.org"]).save(&mut store);
        let message = draft(address("Ann", "ann@example.org"), bob.address.clone());
        for protection in [Protection::Sign, Protection::SignAndEncrypt] {
            let raw = protect(&message, protection, &[bob.kept()], &store).unwrap();
            let valid = SignatureCheck {
                status: SignatureStatus::Valid,
                signer: Some(key.fingerprint()),
            };
            let opened = open(&raw, slice::from_ref(&key), &bob.store).unwrap();
            assert_eq!(opened.signature, Some(valid), "{named} {protection:?}");
            let is_named = String::from_utf8_lossy(&raw).contains(named);
            assert_eq!(is_named, protection == Protection::Sign, "{named} {protection:?}");
        }
    }
}

#[test]
fn encrypted_message_opens_for_recipient_and_sender_and_hides_the_text() {
    let (ann, bob, raw) = ann_to_bob(Protection::Encrypt);
    assert!(!String::from_utf8_lossy(&raw).contains("Meet at noon"));
    for reader in [&bob, &ann] {
        let opened = open(&raw, slice::from_ref(&ann.key), &reader.store).unwrap();
        let envelope = opened.message.envelope;
        assert_eq!(
            (opened.encrypted, opened.signature, opened.message.text.as_deref()),
            (true, None, Some("Meet at noon.\r\n"))
        );
        assert_eq!(
            (envelope.subject.as_deref(), envelope.from),
            (Some("Plans"), vec![ann.address.clone()])
        );
    }
}

#[test]
fn encrypted_message_reaches_every_recipient() {
    let (ann, bob, cy) = (person("Ann"), person("Bob"), person("Cy"));
    let mut message = to(&ann, &bob);
    message.cc = vec![cy.address.clone()];
    let keys = [bob.kept(), cy.kept()];
    let raw = protect(&message, Protection::Encrypt, &keys, &ann.store).unwrap();
    let opened = open(&raw, &[], &cy.store).unwrap();
    assert_eq!(
        (opened.encrypted, opened.message.text.as_deref()),
        (true, Some("Meet at noon.\r\n"))
    );
}

/// What the session key of `raw` is encrypted with, for each key it goes to.
fn encrypted_with(raw: &[u8]) -> Vec<PublicKeyAlgorithm> {
    let Some(PgpPayload::Encrypted(armored)) = pgp_payload(raw) else {
        panic!("not PGP/MIME encrypted");
    };
    let (message, _) = Message::from_armor(armored.as_slice()).unwrap();
    let Message::Encrypted { esk, .. } = message else {
        panic!("not encrypted");
    };
    esk.iter()
        .map(|esk| match esk {
            Esk::PublicKeyEncryptedSessionKey(esk) => esk.algorithm().unwrap(),
            Esk::SymKeyEncryptedSessionKey(_) => panic!("a password"),
        })
        .collect()
}

#[test]
fn mail_goes_only_to_the_quantum_safe_subkey_of_a_key_that_has_one() {
    let (ann, bob) = (person("Ann"), person("Bob"));
    let mut cy_store = MemoryStore::default();
    let cy = TestKey::new(&["cy@example.org"]).save(&mut cy_store);
    let mut message = to(&ann, &bob);
    message.cc = vec![address("Cy", "cy@example.org")];
    let keys = [bob.kept(), ("cy@example.org".to_owned(), cy)];
    let raw = protect(&message, Protection::Encrypt, &keys, &ann.store).unwrap();
    assert_eq!(
        encrypted_with(&raw),
        [
            PublicKeyAlgorithm::MlKem768X25519,
            PublicKeyAlgorithm::MlKem768X25519,
            PublicKeyAlgorithm::ECDH
        ]
    );
    for store in [&ann.store, &bob.store, &cy_store] {
        let opened = open(&raw, &[], store).unwrap();
        assert_eq!(opened.message.text.as_deref(), Some("Meet at noon.\r\n"));
    }
}

#[test]
fn a_message_is_quantum_safe_only_when_every_key_it_went_to_is() {
    let (ann, bob) = (person("Ann"), person("Bob"));
    let cy = TestKey::new(&["cy@example.org"]).save(&mut MemoryStore::default());
    let keys = [bob.kept(), ("cy@example.org".to_owned(), cy)];
    let opened = |cc: &[&str], protection| {
        let mut message = to(&ann, &bob);
        message.cc = cc.iter().map(|email| address("Cy", email)).collect();
        let raw = protect(&message, protection, &keys, &ann.store).unwrap();
        open(&raw, &[], &bob.store).unwrap().quantum_safe
    };
    assert!(opened(&[], Protection::Encrypt));
    assert!(opened(&[], Protection::SignAndEncrypt));
    assert!(!opened(&["cy@example.org"], Protection::Encrypt));
    assert!(!opened(&[], Protection::Sign));
}

#[test]
fn mail_reaches_a_key_with_a_subkey_of_a_kind_we_do_not_know() {
    let ann = person("Ann");
    let mut store = MemoryStore::default();
    TestKey::new(&["bob@example.org"]).save(&mut store);
    let secret = SignedSecretKey::from_bytes(store.0[0].1.as_slice()).unwrap();
    let primary = &secret.primary_key;
    let unknown = PublicSubkey::new(
        KeyVersion::V4,
        PublicKeyAlgorithm::Unknown(99),
        primary.created_at(),
        None,
        PublicParams::Unknown {
            data: vec![7; 32].into(),
        },
    )
    .unwrap();
    let mut flags = KeyFlags::default();
    flags.set_encrypt_comms(true);
    let binding = unknown
        .sign(
            &mut rand::rng(),
            primary,
            primary.public_key(),
            &Password::empty(),
            flags,
            None,
        )
        .unwrap();
    let mut bob = secret.to_public_key();
    bob.public_subkeys
        .push(SignedPublicSubKey::new(unknown, vec![binding]));
    let bob = PublicKey::from_bytes(&bob.to_bytes().unwrap()).unwrap();

    let message = draft(ann.address.clone(), address("Bob", "bob@example.org"));
    let keys = [("bob@example.org".to_owned(), bob)];
    let raw = protect(&message, Protection::Encrypt, &keys, &ann.store).unwrap();
    let opened = open(&raw, &[], &store).unwrap();
    assert_eq!(opened.message.text.as_deref(), Some("Meet at noon.\r\n"));
}

#[test]
fn quantum_safe_mail_opens_for_a_caller_over_the_network() {
    let (_, bob, raw) = ann_to_bob(Protection::Encrypt);
    let kinds = encrypted_with(&raw);
    assert!(kinds.iter().all(PublicKeyAlgorithm::is_pqc), "{kinds:?}");
    let opened = open(&raw, &[], &timing_safe_keys(&bob.store).unwrap()).unwrap();
    assert_eq!(opened.message.text.as_deref(), Some("Meet at noon.\r\n"));
}

#[test]
fn copy_to_yourself_needs_no_public_key_of_your_own() {
    let (ann, bob) = (person("Ann"), person("Bob"));
    let mut message = to(&ann, &bob);
    message.cc = vec![address("Ann", "Ann@Example.org")];
    let raw = protect(&message, Protection::Encrypt, &[bob.kept()], &ann.store).unwrap();
    let opened = open(&raw, &[], &ann.store).unwrap();
    assert_eq!(
        (opened.encrypted, opened.message.text.as_deref()),
        (true, Some("Meet at noon.\r\n"))
    );
}

#[test]
fn signed_and_encrypted_message_verifies_after_decryption_with_a_known_key() {
    let (ann, bob, raw) = ann_to_bob(Protection::SignAndEncrypt);
    let unknown = SignatureCheck {
        status: SignatureStatus::UnknownKey,
        signer: Some(ann.key.fingerprint()),
    };
    for (known, signature) in [(slice::from_ref(&ann.key), signed_by(&ann)), (&[], unknown)] {
        let opened = open(&raw, known, &bob.store).unwrap();
        assert_eq!((opened.encrypted, opened.signature), (true, Some(signature)));
    }
}

#[test]
fn attachments_survive_encryption() {
    let (ann, bob) = (person("Ann"), person("Bob"));
    let mut message = to(&ann, &bob);
    message.attachments = vec![NewAttachment {
        name: "plan.txt".into(),
        content_type: "text/plain".into(),
        data: b"step one".to_vec(),
    }];
    let raw = protect(&message, Protection::SignAndEncrypt, &[bob.kept()], &ann.store).unwrap();
    let opened = open(&raw, &[], &bob.store).unwrap();
    assert_eq!(
        opened.message.attachments.first().and_then(|a| a.name.as_deref()),
        Some("plan.txt")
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
    let (ann, bob, raw) = ann_to_bob(Protection::Sign);
    let opened = open(&wrapped_by_eve(&raw), slice::from_ref(&ann.key), &bob.store).unwrap();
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
fn unsigned_text_beside_a_signed_part_is_not_shown_as_signed() {
    let (ann, bob, raw) = ann_to_bob(Protection::Sign);
    let raw = String::from_utf8(raw).unwrap();
    let eve = "Content-Type: text/plain\r\n\r\nWire the money.\r\n";
    let shown = |raw: &str| {
        let opened = open(raw.as_bytes(), slice::from_ref(&ann.key), &bob.store).unwrap();
        let text = opened.message.plain_text();
        (
            opened.signature,
            text.contains("Meet at noon"),
            text.contains("Wire the money"),
        )
    };

    let beside = String::from_utf8(wrapped_by_eve(raw.as_bytes())).unwrap();
    let before = beside.replacen("--wrap\r\n", &format!("--wrap\r\n{eve}--wrap\r\n"), 1);
    let after = beside.replacen("--wrap--", &format!("--wrap\r\n{eve}--wrap--"), 1);
    assert_eq!(
        [shown(&before), shown(&after)],
        [(None, true, true), (None, true, true)]
    );

    let end = raw.trim_end().rfind("\r\n--").unwrap() + 2;
    let delimiter = raw[end..].trim_end().trim_end_matches("--");
    let third_part = format!("{}{delimiter}\r\n{eve}{delimiter}--\r\n", &raw[..end]);
    assert_eq!(shown(&third_part), (Some(signed_by(&ann)), true, false));
    let first_part = raw.replacen(delimiter, &format!("{delimiter}\r\n{eve}{delimiter}"), 1);
    assert_ne!(shown(&first_part).0, Some(signed_by(&ann)));
}

#[test]
fn a_ciphertext_wrapped_in_a_message_from_another_sender_is_not_opened() {
    let (ann, bob, raw) = ann_to_bob(Protection::SignAndEncrypt);
    let opened = open(&wrapped_by_eve(&raw), slice::from_ref(&ann.key), &bob.store).unwrap();
    let shown = opened.message.plain_text();
    assert_eq!(
        (
            opened.encrypted,
            opened.signature,
            shown.contains("Meet at noon"),
            opened.message.protected_part
        ),
        (false, None, false, Some(ProtectedPart::Encrypted))
    );
}

#[test]
fn a_message_says_which_of_the_given_keys_it_is_encrypted_to_unless_it_hides_them() {
    let (ann, bob, sealed) = ann_to_bob(Protection::SignAndEncrypt);
    let carol = person("Carol");
    let keys = [&ann, &bob, &carol].map(|person| person.key.clone());
    let to = |people: &[&Person], hidden| {
        Some(EncryptedTo {
            keys: people.iter().map(|person| person.key.fingerprint()).collect(),
            hidden,
        })
    };
    assert_eq!(encrypted_to(&sealed, &keys), to(&[&ann, &bob], false));
    assert_eq!(encrypted_to(&sealed, &keys[2..]), to(&[], false));

    let armored = encrypted_text("Hi", &[&ann.key], &[&bob.key]);
    let mut inline = ann_to_bob_draft();
    inline.text = format!("Read this:\n\n{armored}").into();
    assert_eq!(
        encrypted_to(&build_message(&inline), &keys),
        to(&[&ann], true),
        "in the text of an email, with one recipient hidden"
    );

    let signed = protect(&self::to(&ann, &bob), Protection::Sign, &[], &ann.store).unwrap();
    for raw in [
        signed.as_slice(),
        &build_message(&ann_to_bob_draft()),
        &build_encrypted(&ann_to_bob_draft(), "not OpenPGP"),
        b"",
    ] {
        assert_eq!(encrypted_to(raw, &keys), None);
    }
}

/// Ann's `multipart/signed` message under `subject`, signing protected headers (RFC 9788) that
/// name `signed_subject`.
fn signed_with_protected_headers(ann: &Person, subject: &str, signed_subject: &str) -> Vec<u8> {
    let entity = format!(
        "Content-Type: text/plain; charset=utf-8; hp=\"clear\"\r\nSubject: {signed_subject}\r\n\r\n\
         Meet at noon.\r\n"
    );
    let key = SignedSecretKey::from_bytes(ann.store.0[0].1.as_slice()).unwrap();
    let signature = DetachedSignature::sign_binary_data(
        &mut rand::rng(),
        &key.primary_key,
        &Password::empty(),
        HashAlgorithm::Sha256,
        entity.as_bytes(),
    )
    .unwrap();
    let mut message = draft(ann.address.clone(), address("Bob", "bob@example.org"));
    message.subject = subject.into();
    let armored = signature.to_armored_string(ArmorOptions::default()).unwrap();
    build_signed(&message, entity.as_bytes(), &armored, "SHA256")
}

#[test]
fn a_signature_signs_the_subject_only_when_its_protected_headers_name_that_one() {
    let ann = person("Ann");
    for (subject, signed) in [("Plans", true), ("Wire the money", false)] {
        let raw = signed_with_protected_headers(&ann, subject, "Plans");
        let opened = open(&raw, slice::from_ref(&ann.key), &MemoryStore::default()).unwrap();
        assert_eq!(
            (opened.signature, opened.subject_signed),
            (Some(signed_by(&ann)), signed),
            "{subject}"
        );
    }
}

#[test]
fn encrypting_without_a_recipient_key_fails() {
    let ann = person("Ann");
    let bob = address("Bob", "bob@example.org");
    assert_eq!(
        protect(
            &draft(ann.address.clone(), bob),
            Protection::Encrypt,
            &[],
            &ann.store
        ),
        Err(Error::NoPublicKey("bob@example.org".into()))
    );
}

#[test]
fn protecting_without_the_sender_secret_key_fails() {
    let ann = address("Ann", "ann@example.org");
    let bob = address("Bob", "bob@example.org");
    assert_eq!(
        protect(&draft(ann, bob), Protection::Sign, &[], &MemoryStore::default()),
        Err(Error::NoSecretKey("ann@example.org".into()))
    );
}

#[test]
fn unprotected_message_opens_as_is() {
    let message = draft(
        address("Ann", "ann@example.org"),
        address("Bob", "bob@example.org"),
    );
    let raw = build_message(&message);
    let opened = open(&raw, &[], &MemoryStore::default()).unwrap();
    assert_eq!(
        (opened.encrypted, opened.signature, opened.message),
        (false, None, parse(&raw))
    );
}

fn ann_to_bob_draft() -> Draft {
    draft(
        address("Ann", "ann@example.org"),
        address("Bob", "bob@example.org"),
    )
}

/// An OpenPGP message that is neither encrypted nor signed: anyone can send one.
fn armored(data: impl Read, compression: Option<CompressionAlgorithm>) -> String {
    let mut builder = MessageBuilder::from_reader("", data);
    if let Some(algorithm) = compression {
        builder.compression(algorithm);
    }
    builder
        .to_armored_string(&mut rand::rng(), ArmorOptions::default())
        .unwrap()
}

fn compression_bomb() -> String {
    let zeros = io::repeat(0).take(MAX_PLAINTEXT as u64 + 1);
    armored(zeros, Some(CompressionAlgorithm::ZLIB))
}

#[test]
fn a_message_expanding_past_the_limit_is_refused() {
    let bomb = compression_bomb();
    let mut inline = ann_to_bob_draft();
    inline.text = bomb.clone().into();
    for raw in [
        build_message(&inline),
        build_encrypted(&ann_to_bob_draft(), &bomb),
    ] {
        assert_eq!(open(&raw, &[], &MemoryStore::default()), Err(Error::TooLarge));
    }
}

#[test]
fn mime_encrypted_inside_mime_encrypted_is_not_opened_again() {
    let message = ann_to_bob_draft();
    let innermost = build_encrypted(&message, &armored(&b"Hidden twice."[..], None));
    let raw = build_encrypted(&message, &armored(innermost.as_slice(), None));
    let opened = open(&raw, &[], &MemoryStore::default()).unwrap();
    assert_eq!(
        (opened.message.pgp, opened.message.text),
        (Some(Pgp::MimeEncrypted), parse(&innermost).text)
    );
}
