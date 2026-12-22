//! Keys we generate, and messages we protect and then open.

mod common;

use std::io::{self, Read};
use std::slice;

use common::{MemoryStore, address, draft};
use engine::Address;
use mail_mime::{
    Draft, NewAttachment, Pgp, ProtectedPart, build_encrypted, build_message, build_signed, parse,
};
use mail_pgp::{
    Error, MAX_PLAINTEXT, Protection, PublicKey, SignatureCheck, SignatureStatus, generate_key, open,
    protect, public_keys,
};
use pgp::composed::{ArmorOptions, Deserializable, DetachedSignature, MessageBuilder, SignedSecretKey};
use pgp::crypto::hash::HashAlgorithm;
use pgp::types::{CompressionAlgorithm, Password};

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
fn generated_key_is_saved_only_to_the_store() {
    let ann = person("Ann");
    assert_eq!(
        (ann.store.0.len(), &ann.store.0[0].0),
        (1, &ann.key.fingerprint())
    );
}

#[test]
fn generated_key_carries_the_owner_address() {
    assert_eq!(person("Ann").key.emails(), vec!["ann@example.org".to_owned()]);
}

#[test]
fn exported_public_key_imports_again() {
    let key = person("Ann").key;
    let again = PublicKey::from_armored(&key.to_armored().unwrap()).unwrap();
    assert_eq!(again, key);
}

#[test]
fn the_public_key_of_a_stored_secret_key_is_the_one_generated() {
    let ann = person("Ann");
    assert_eq!(public_keys(&ann.store).unwrap(), vec![ann.key]);
}

#[test]
fn exported_public_key_has_no_secret() {
    let armored = person("Ann").key.to_armored().unwrap();
    assert!(armored.starts_with("-----BEGIN PGP PUBLIC KEY BLOCK-----"));
}

#[test]
fn signed_message_verifies() {
    let (ann, bob, raw) = ann_to_bob(Protection::Sign);
    let opened = open(&raw, slice::from_ref(&ann.key), &bob.store).unwrap();
    assert_eq!(
        (opened.encrypted, opened.signature, opened.message.text.as_deref()),
        (false, Some(signed_by(&ann)), Some("Meet at noon.\r\n"))
    );
}

#[test]
fn encrypted_message_opens_for_recipient() {
    let (ann, bob, raw) = ann_to_bob(Protection::Encrypt);
    let opened = open(&raw, slice::from_ref(&ann.key), &bob.store).unwrap();
    assert_eq!(
        (opened.encrypted, opened.signature, opened.message.text.as_deref()),
        (true, None, Some("Meet at noon.\r\n"))
    );
}

#[test]
fn encrypted_message_hides_the_text() {
    let (_, _, raw) = ann_to_bob(Protection::Encrypt);
    assert!(!String::from_utf8_lossy(&raw).contains("Meet at noon"));
}

#[test]
fn encrypted_message_opens_for_sender() {
    let (ann, _, raw) = ann_to_bob(Protection::Encrypt);
    assert!(open(&raw, &[], &ann.store).is_ok());
}

#[test]
fn encrypted_message_reaches_every_recipient() {
    let (ann, bob, cy) = (person("Ann"), person("Bob"), person("Cy"));
    let mut message = to(&ann, &bob);
    message.cc = vec![cy.address.clone()];
    let keys = [bob.kept(), cy.kept()];
    let raw = protect(&message, Protection::Encrypt, &keys, &ann.store).unwrap();
    assert!(open(&raw, &[], &cy.store).is_ok());
}

#[test]
fn copy_to_yourself_needs_no_public_key_of_your_own() {
    let (ann, bob) = (person("Ann"), person("Bob"));
    let mut message = to(&ann, &bob);
    message.cc = vec![address("Ann", "Ann@Example.org")];
    let raw = protect(&message, Protection::Encrypt, &[bob.kept()], &ann.store).unwrap();
    assert!(open(&raw, &[], &ann.store).is_ok());
}

#[test]
fn signed_and_encrypted_message_verifies_after_decryption() {
    let (ann, bob, raw) = ann_to_bob(Protection::SignAndEncrypt);
    let opened = open(&raw, slice::from_ref(&ann.key), &bob.store).unwrap();
    assert_eq!(
        (opened.encrypted, opened.signature),
        (true, Some(signed_by(&ann)))
    );
}

#[test]
fn signature_by_a_key_not_in_the_keyring_is_unknown() {
    let (ann, bob, raw) = ann_to_bob(Protection::SignAndEncrypt);
    let opened = open(&raw, &[], &bob.store).unwrap();
    assert_eq!(
        opened.signature,
        Some(SignatureCheck {
            status: SignatureStatus::UnknownKey,
            signer: Some(ann.key.fingerprint()),
        })
    );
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

#[test]
fn protected_message_keeps_its_headers() {
    let (ann, bob, raw) = ann_to_bob(Protection::Encrypt);
    let envelope = open(&raw, &[], &bob.store).unwrap().message.envelope;
    assert_eq!(
        (envelope.subject.as_deref(), envelope.from),
        (Some("Plans"), vec![ann.address])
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
fn a_signature_without_protected_headers_leaves_the_subject_unsigned() {
    let (ann, bob, raw) = ann_to_bob(Protection::Sign);
    let opened = open(&raw, slice::from_ref(&ann.key), &bob.store).unwrap();
    assert_eq!(
        (opened.signature, opened.subject_signed),
        (Some(signed_by(&ann)), false)
    );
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
        rand::thread_rng(),
        &key.primary_key,
        &Password::empty(),
        HashAlgorithm::Sha256,
        entity.as_bytes(),
    )
    .unwrap();
    let mut message = draft(ann.address.clone(), address("Bob", "bob@example.org"));
    message.subject = subject.into();
    let armored = signature.to_armored_string(ArmorOptions::default()).unwrap();
    build_signed(&message, entity.as_bytes(), &armored)
}

#[test]
fn a_signature_over_protected_headers_naming_the_subject_signs_the_subject() {
    let ann = person("Ann");
    let raw = signed_with_protected_headers(&ann, "Plans", "Plans");
    let opened = open(&raw, slice::from_ref(&ann.key), &MemoryStore::default()).unwrap();
    assert_eq!(
        (opened.signature, opened.subject_signed),
        (Some(signed_by(&ann)), true)
    );
}

#[test]
fn protected_headers_naming_another_subject_leave_the_subject_unsigned() {
    let ann = person("Ann");
    let raw = signed_with_protected_headers(&ann, "Wire the money", "Plans");
    let opened = open(&raw, slice::from_ref(&ann.key), &MemoryStore::default()).unwrap();
    assert_eq!(
        (opened.signature, opened.subject_signed),
        (Some(signed_by(&ann)), false)
    );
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
        .to_armored_string(rand::thread_rng(), ArmorOptions::default())
        .unwrap()
}

fn compression_bomb() -> String {
    let zeros = io::repeat(0).take(MAX_PLAINTEXT as u64 + 1);
    armored(zeros, Some(CompressionAlgorithm::ZLIB))
}

#[test]
fn inline_message_expanding_past_the_limit_is_refused() {
    let mut message = ann_to_bob_draft();
    message.text = compression_bomb();
    let raw = build_message(&message);
    assert_eq!(open(&raw, &[], &MemoryStore::default()), Err(Error::TooLarge));
}

#[test]
fn mime_encrypted_expanding_past_the_limit_is_refused() {
    let raw = build_encrypted(&ann_to_bob_draft(), &compression_bomb());
    assert_eq!(open(&raw, &[], &MemoryStore::default()), Err(Error::TooLarge));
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

#[test]
fn a_generated_key_can_encrypt() {
    assert!(person("Ann").key.can_encrypt());
}

#[test]
fn a_key_without_an_encryption_subkey_cannot_encrypt() {
    let key = PublicKey::from_armored(include_str!("fixtures/bob-signing-only.pub.asc")).unwrap();
    assert!(!key.can_encrypt());
}
