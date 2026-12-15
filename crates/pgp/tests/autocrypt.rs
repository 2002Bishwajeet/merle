//! Keys offered in Autocrypt headers, keys kept as bytes and exported, and the entity an opened
//! message's parts are numbered in.

mod common;

use std::slice;

use common::{MemoryStore, address, draft};
use engine::Address;
use mail_mime::{NewAttachment, part_content};
use mail_pgp::{
    Protection, PublicKey, autocrypt_header, autocrypt_key, export_secret_key, generate_key,
    import_secret_key, open, protect,
};

fn ann() -> (Address, PublicKey, MemoryStore) {
    let address = address("Ann", "ann@example.org");
    let mut store = MemoryStore::default();
    let key = generate_key(&address, &mut store).unwrap();
    (address, key, store)
}

fn with_header(value: &str) -> Vec<u8> {
    format!("From: Ann <ann@example.org>\r\nAutocrypt: {value}\r\nSubject: Hi\r\n\r\nHello.\r\n").into_bytes()
}

#[test]
fn a_key_kept_as_bytes_reads_back() {
    let (_, key, _) = ann();
    assert_eq!(PublicKey::from_bytes(&key.to_bytes().unwrap()).unwrap(), key);
}

#[test]
fn an_autocrypt_header_offers_the_key_for_its_address() {
    let (address, key, _) = ann();
    let raw = with_header(&autocrypt_header(&address.email, &key).unwrap());
    assert_eq!(autocrypt_key(&raw, "Ann@Example.org"), Some(key));
}

#[test]
fn an_autocrypt_header_is_folded_into_short_lines() {
    let (address, key, _) = ann();
    let header = autocrypt_header(&address.email, &key).unwrap();
    assert!(header.lines().all(|line| line.len() <= 78), "{header}");
}

#[test]
fn an_autocrypt_header_for_another_address_is_ignored() {
    let (address, key, _) = ann();
    let raw = with_header(&autocrypt_header(&address.email, &key).unwrap());
    assert_eq!(autocrypt_key(&raw, "mallory@example.org"), None);
}

#[test]
fn an_autocrypt_header_with_an_unknown_critical_attribute_is_ignored() {
    let (address, key, _) = ann();
    let header = autocrypt_header(&address.email, &key).unwrap();
    let raw = with_header(&format!("future=1; {header}"));
    assert_eq!(autocrypt_key(&raw, &address.email), None);
}

#[test]
fn an_autocrypt_header_keeps_its_key_beside_non_critical_attributes() {
    let (address, key, _) = ann();
    let header = autocrypt_header(&address.email, &key).unwrap();
    let raw = with_header(&format!("_note=hi; prefer-encrypt=mutual; {header}"));
    assert_eq!(autocrypt_key(&raw, &address.email), Some(key));
}

#[test]
fn two_autocrypt_headers_for_the_sender_offer_nothing() {
    let (address, key, _) = ann();
    let header = autocrypt_header(&address.email, &key).unwrap();
    let raw = format!(
        "From: ann@example.org\r\nAutocrypt: {header}\r\nAutocrypt: {header}\r\n\r\nHello.\r\n"
    );
    assert_eq!(autocrypt_key(raw.as_bytes(), &address.email), None);
}

#[test]
fn an_autocrypt_header_with_broken_key_data_is_ignored() {
    let raw = with_header("addr=ann@example.org; keydata=bm90IGEga2V5");
    assert_eq!(autocrypt_key(&raw, "ann@example.org"), None);
}

#[test]
fn a_message_without_an_autocrypt_header_offers_nothing() {
    let raw = b"From: ann@example.org\r\n\r\nHello.\r\n";
    assert_eq!(autocrypt_key(raw, "ann@example.org"), None);
}

#[test]
fn an_exported_secret_key_imports_again_with_its_passphrase() {
    let (address, key, store) = ann();
    let armored = export_secret_key(&key.fingerprint(), "correct horse", &store).unwrap();
    let mut other = MemoryStore::default();
    let imported = import_secret_key(&armored, "correct horse", &mut other).unwrap();
    assert_eq!((imported, address.email.as_str()), (key, "ann@example.org"));
}

#[test]
fn an_exported_secret_key_needs_its_passphrase() {
    let (_, key, store) = ann();
    let armored = export_secret_key(&key.fingerprint(), "correct horse", &store).unwrap();
    assert!(import_secret_key(&armored, "", &mut MemoryStore::default()).is_err());
}

#[test]
fn exporting_a_secret_key_that_is_not_stored_fails() {
    let (_, key, _) = ann();
    assert!(export_secret_key(&key.fingerprint(), "pw", &MemoryStore::default()).is_err());
}

#[test]
fn the_parts_of_a_decrypted_message_are_numbered_in_its_entity() {
    let (ann, ann_key, ann_store) = ann();
    let bob = address("Bob", "bob@example.org");
    let mut bob_store = MemoryStore::default();
    let bob_key = generate_key(&bob, &mut bob_store).unwrap();
    let mut message = draft(ann, bob);
    message.attachments = vec![NewAttachment {
        name: "plan.txt".into(),
        content_type: "text/plain".into(),
        data: b"step one".to_vec(),
    }];
    let raw = protect(
        &message,
        Protection::SignAndEncrypt,
        slice::from_ref(&bob_key),
        &ann_store,
    )
    .unwrap();
    let opened = open(&raw, &[ann_key], &bob_store).unwrap();
    let part = &opened.message.attachments[0].part;
    let entity = opened.entity.expect("decrypted entity");
    assert_eq!(part_content(&entity, part).as_deref(), Some(&b"step one"[..]));
}

#[test]
fn an_unprotected_message_has_no_entity_of_its_own() {
    let raw = b"From: ann@example.org\r\n\r\nHello.\r\n";
    assert_eq!(open(raw, &[], &MemoryStore::default()).unwrap().entity, None);
}
