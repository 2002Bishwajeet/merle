//! Keys offered in Autocrypt headers, keys kept as bytes and exported, and the entity an opened
//! message's parts are numbered in.

mod common;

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
fn an_autocrypt_header_offers_the_key_for_its_address_in_short_lines() {
    let (address, key, _) = ann();
    let header = autocrypt_header(&address.email, &key).unwrap();
    assert!(header.lines().all(|line| line.len() <= 78), "{header}");
    for value in [
        header.clone(),
        format!("_note=hi; prefer-encrypt=mutual; {header}"),
    ] {
        let offered = autocrypt_key(&with_header(&value), "Ann@Example.org");
        assert_eq!(offered.as_ref(), Some(&key), "{value}");
    }
}

#[test]
fn an_autocrypt_header_that_breaks_the_rules_offers_nothing() {
    let (address, key, _) = ann();
    let header = autocrypt_header(&address.email, &key).unwrap();
    for (what, raw, sender) in [
        ("for another address", with_header(&header), "mallory@example.org"),
        (
            "an unknown critical attribute",
            with_header(&format!("future=1; {header}")),
            "ann@example.org",
        ),
        (
            "two headers",
            with_header(&format!("{header}\r\nAutocrypt: {header}")),
            "ann@example.org",
        ),
        (
            "broken key data",
            with_header("addr=ann@example.org; keydata=bm90IGEga2V5"),
            "ann@example.org",
        ),
    ] {
        assert_eq!(autocrypt_key(&raw, sender), None, "{what}");
    }
}

#[test]
fn an_exported_secret_key_imports_again_only_with_its_passphrase() {
    let (_, key, store) = ann();
    let armored = export_secret_key(&key.fingerprint(), "correct horse", &store).unwrap();
    let import = |passphrase| import_secret_key(&armored, passphrase, &mut MemoryStore::default());
    assert_eq!(import("correct horse").unwrap(), key);
    assert!(import("").is_err());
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
    let mut message = draft(ann, bob.clone());
    message.attachments = vec![NewAttachment {
        name: "plan.txt".into(),
        content_type: "text/plain".into(),
        data: b"step one".to_vec(),
    }];
    let raw = protect(
        &message,
        Protection::SignAndEncrypt,
        &[(bob.email.clone(), bob_key)],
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
