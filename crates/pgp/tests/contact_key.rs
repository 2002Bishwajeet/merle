//! Which of a contact's keys mail is encrypted to, once some have expired or been revoked.

mod common;

use std::slice;

use common::{MemoryStore, address, draft};
use mail_pgp::testing::{Subkey, TestKey};
use mail_pgp::{
    Error, Protection, PublicKey, SignatureStatus, Unusable, generate_key, open, protect, public_keys,
};

const ANN: &str = "ann@example.org";
const BOB: &str = "bob@example.org";

fn bob() -> TestKey {
    TestKey::new(&[BOB])
}

/// Ann's message to Bob, encrypted with the keys she keeps for his address.
fn ann_to_bob(protection: Protection, kept: &[PublicKey]) -> mail_pgp::Result<Vec<u8>> {
    let mut store = MemoryStore::default();
    let ann = address("Ann", ANN);
    generate_key(&ann, &mut store)?;
    let keys: Vec<_> = kept.iter().map(|key| (BOB.to_owned(), key.clone())).collect();
    protect(&draft(ann, address("Bob", BOB)), protection, &keys, &store)
}

fn holding(key: &TestKey) -> MemoryStore {
    let mut store = MemoryStore::default();
    key.save(&mut store);
    store
}

/// What comes of Ann's mail to Bob when `key` is the only one she keeps for him.
fn refusals(key: &TestKey) -> [Option<Error>; 2] {
    [Protection::Encrypt, Protection::SignAndEncrypt]
        .map(|protection| ann_to_bob(protection, &[key.public_key()]).err())
}

fn unusable(why: Unusable) -> [Option<Error>; 2] {
    [(); 2].map(|()| Some(Error::UnusableKey(BOB.into(), why)))
}

#[test]
fn an_expired_key_is_never_encrypted_to() {
    assert_eq!(refusals(&bob().certify(1, Some(10))), unusable(Unusable::Expired));
}

#[test]
fn a_revoked_key_is_never_encrypted_to() {
    assert_eq!(refusals(&bob().revoke(1)), unusable(Unusable::Revoked));
}

#[test]
fn a_key_whose_user_id_was_revoked_is_never_encrypted_to_for_that_address() {
    let key = TestKey::new(&[BOB, "bob@work.example"]).revoke_user(0, 1);
    assert_eq!(refusals(&key), unusable(Unusable::NotForAddress));
}

#[test]
fn a_key_whose_encryption_subkey_expired_or_was_revoked_is_never_encrypted_to() {
    for key in [
        bob().bind(Subkey::Encryption, 1, Some(10)),
        bob().revoke_subkey(Subkey::Encryption, 1),
    ] {
        assert_eq!(refusals(&key), unusable(Unusable::NoEncryptionSubkey));
    }
}

#[test]
fn a_key_without_an_encryption_subkey_is_never_encrypted_to() {
    let key = PublicKey::from_armored(include_str!("fixtures/bob-signing-only.pub.asc")).unwrap();
    assert_eq!(
        ann_to_bob(Protection::Encrypt, &[key]),
        Err(Error::UnusableKey(BOB.into(), Unusable::NoEncryptionSubkey))
    );
}

#[test]
fn a_usable_key_beside_expired_and_revoked_ones_is_the_one_encrypted_to() {
    let [expired, revoked, usable] = [bob().certify(1, Some(10)), bob().revoke(1), bob()];
    let kept = [&expired, &revoked, &usable].map(TestKey::public_key);
    let raw = ann_to_bob(Protection::Encrypt, &kept).unwrap();
    assert_eq!(
        [&expired, &revoked, &usable].map(|key| open(&raw, &[], &holding(key)).err()),
        [Some(Error::NoDecryptionKey), Some(Error::NoDecryptionKey), None]
    );
}

#[test]
fn a_usable_subkey_beside_an_expired_or_revoked_one_is_the_only_one_encrypted_to() {
    for old in [
        bob().bind(Subkey::Encryption, 1, Some(10)),
        bob().revoke_subkey(Subkey::Encryption, 1),
    ] {
        let renewed = old.clone().renew_encryption_subkey(2);
        let raw = ann_to_bob(Protection::Encrypt, &[renewed.public_key()]).unwrap();
        assert_eq!(
            [&old, &renewed].map(|key| open(&raw, &[], &holding(key)).err()),
            [Some(Error::NoDecryptionKey), None]
        );
    }
}

#[test]
fn mail_from_a_contact_still_opens_and_verifies_once_their_key_is_expired_or_revoked() {
    let bob = bob();
    let mut ann = MemoryStore::default();
    generate_key(&address("Ann", ANN), &mut ann).unwrap();
    let keys = [(ANN.to_owned(), public_keys(&ann).unwrap().remove(0))];
    let message = draft(address("Bob", BOB), address("Ann", ANN));
    let raw = protect(&message, Protection::SignAndEncrypt, &keys, &holding(&bob)).unwrap();
    for ended in [bob.clone().certify(1, Some(10)), bob.revoke(1)] {
        let read = open(&raw, slice::from_ref(&ended.public_key()), &ann).unwrap();
        assert_eq!(
            (
                read.message.text.as_deref(),
                read.signature.map(|check| check.status)
            ),
            (Some("Meet at noon.\r\n"), Some(SignatureStatus::Valid))
        );
    }
}
