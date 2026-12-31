//! Which of the user's keys mail goes out with, once some have expired or been revoked.

mod common;

use std::slice;
use std::time::{Duration, SystemTime};

use common::{MemoryStore, address, draft};
use mail_pgp::testing::{Subkey, TestKey, day};
use mail_pgp::{
    Error, Fingerprint, Protection, PublicKey, SignatureStatus, Unusable, import_secret_key, open,
    own_encryption_key, own_signing_key, protect, public_keys, set_expiry,
};
use pgp::composed::{Deserializable, SignedSecretKey};
use pgp::ser::Serialize;
use pgp::types::Password;

const ANN: &str = "ann@example.org";
const WORK: &str = "ann@work.example";
const BOB: &str = "bob@example.org";

/// Whether `key` signs and encrypts for Ann on the day `on`.
fn uses(key: &TestKey, on: u32) -> (bool, bool) {
    let key = key.public_key();
    (key.signs_for(ANN, day(on)), key.encrypts_for(ANN, day(on)))
}

fn ann() -> TestKey {
    TestKey::new(&[ANN])
}

/// Ann's key that expired on its tenth day, and one she revoked.
fn unusable() -> [TestKey; 2] {
    [ann().certify(1, Some(10)), ann().revoke(1)]
}

/// Ann's message to Bob protected with the keys in `store`, and Bob's store.
fn ann_to_bob(protection: Protection, store: &MemoryStore) -> (mail_pgp::Result<Vec<u8>>, MemoryStore) {
    let mut bob_store = MemoryStore::default();
    let bob = TestKey::new(&[BOB]).save(&mut bob_store);
    let message = draft(address("Ann", ANN), address("Bob", BOB));
    (
        protect(&message, protection, &[(BOB.to_owned(), bob)], store),
        bob_store,
    )
}

#[test]
fn an_expired_key_neither_signs_nor_encrypts() {
    let key = ann().certify(1, Some(10));
    assert_eq!((uses(&key, 9), uses(&key, 10)), ((true, true), (false, false)));
}

#[test]
fn a_revoked_key_neither_signs_nor_encrypts() {
    assert_eq!(uses(&ann().revoke(1), 2), (false, false));
}

#[test]
fn the_newest_signature_says_when_a_key_is_expired() {
    let extended = ann().certify(1, Some(10)).certify(5, Some(100));
    let shortened = ann().certify(5, Some(10)).certify(1, Some(100));
    assert_eq!(
        (uses(&extended, 20), uses(&shortened, 20)),
        ((true, true), (false, false))
    );
}

#[test]
fn a_key_expired_by_its_direct_signature_is_expired_whatever_its_user_ids_say() {
    let key = ann().sign_directly(1, Some(10)).certify(2, None);
    assert_eq!(uses(&key, 20), (false, false));
}

#[test]
fn a_self_signature_that_expired_no_longer_keeps_an_expired_key_in_use() {
    let key = ann().certify(1, Some(10)).certify_briefly(2, 15);
    assert_eq!((uses(&key, 12), uses(&key, 18)), ((true, true), (false, false)));
}

#[test]
fn a_key_whose_encryption_subkey_expired_or_was_revoked_still_signs() {
    let expired = ann().bind(Subkey::Encryption, 1, Some(10));
    let revoked = ann().revoke_subkey(Subkey::Encryption, 1);
    assert_eq!(
        (uses(&expired, 20), uses(&revoked, 20)),
        ((true, false), (true, false))
    );
}

#[test]
fn a_certifying_key_whose_signing_subkey_expired_or_was_revoked_still_encrypts() {
    let key = TestKey::with_signing_subkey(&[ANN]);
    let expired = key.clone().bind(Subkey::Signing, 1, Some(10));
    let revoked = key.clone().revoke_subkey(Subkey::Signing, 1);
    assert_eq!(
        [uses(&key, 20), uses(&expired, 20), uses(&revoked, 20)],
        [(true, true), (false, true), (false, true)]
    );
}

#[test]
fn a_revoked_user_id_stops_the_key_for_its_address_alone() {
    let key = TestKey::new(&[ANN, WORK]).revoke_user(1, 1).public_key();
    assert_eq!(
        [ANN, WORK].map(|email| (key.signs_for(email, day(2)), key.encrypts_for(email, day(2)))),
        [(true, true), (false, false)]
    );
}

#[test]
fn a_revoked_user_id_counts_again_once_certified_anew() {
    let revoked = ann().revoke_user(0, 1);
    let renewed = revoked.clone().certify(2, None);
    assert_eq!(
        (uses(&revoked, 3), uses(&renewed, 3)),
        ((false, false), (true, true))
    );
}

#[test]
fn a_key_with_an_expired_lifetime_is_expired_though_a_user_id_added_later_names_none() {
    let key = TestKey::new(&[ANN, WORK])
        .certify_user(0, 1, Some(10))
        .certify_user(1, 5, None);
    let renewed = key.clone().certify_user(0, 6, None);
    assert_eq!(
        (uses(&key, 20), uses(&renewed, 20)),
        ((false, false), (true, true))
    );
}

#[test]
fn a_user_id_revoked_with_an_old_expiry_does_not_expire_the_key_once_its_expiry_is_removed() {
    let expiring = TestKey::new(&[ANN, WORK]).certify(1, Some(10)).revoke_user(1, 2);
    let unlimited = expiring.clone().certify_user(0, 3, None);
    assert_eq!(
        (uses(&expiring, 20), uses(&unlimited, 20)),
        ((false, false), (true, true))
    );
}

#[test]
fn a_primary_key_whose_self_signatures_name_no_uses_signs() {
    let certifies = TestKey::with_signing_subkey(&[ANN]).revoke_subkey(Subkey::Signing, 1);
    let unsaid = certifies.clone().certify_plainly(2);
    assert_eq!(
        (uses(&certifies, 3), uses(&unsaid, 3)),
        ((false, true), (true, true))
    );
}

/// Ann's key that signs, its encryption subkey expired, and one that encrypts and no longer signs.
fn split() -> [TestKey; 2] {
    [
        ann().bind(Subkey::Encryption, 1, Some(10)),
        TestKey::with_signing_subkey(&[ANN]).revoke_subkey(Subkey::Signing, 1),
    ]
}

#[test]
fn a_key_that_signs_and_encrypts_is_picked_over_older_ones_that_do_one_of_them() {
    let [signs, encrypts] = split().map(|key| key.public_key());
    let both = ann().public_key();
    let picked = |own: &[PublicKey]| {
        [own_signing_key, own_encryption_key].map(|pick| pick(own, ANN, day(20)).map(PublicKey::fingerprint))
    };
    assert_eq!(
        (
            picked(&[signs.clone(), encrypts.clone()]),
            picked(&[signs.clone(), encrypts.clone(), both.clone()])
        ),
        (
            [Some(signs.fingerprint()), Some(encrypts.fingerprint())],
            [Some(both.fingerprint()), Some(both.fingerprint())]
        )
    );
}

#[test]
fn mail_is_signed_with_one_key_and_encrypted_to_another_when_none_does_both() {
    let mut store = MemoryStore::default();
    let [signs, _] = split().map(|key| key.save(&mut store));
    let raw = ann_to_bob(Protection::SignAndEncrypt, &store).0.unwrap();
    let encrypts = MemoryStore(vec![store.0[1].clone()]);
    let signature = open(&raw, slice::from_ref(&signs), &encrypts)
        .unwrap()
        .signature
        .unwrap();
    assert_eq!(
        (signature.status, signature.signer),
        (SignatureStatus::Valid, Some(signs.fingerprint()))
    );
}

#[test]
fn mail_is_signed_and_encrypted_with_the_usable_key_not_an_older_expired_or_revoked_one() {
    for old in unusable() {
        let mut store = MemoryStore::default();
        old.save(&mut store);
        let key = ann().save(&mut store);
        let [only_old, only_new] = [0, 1].map(|index| MemoryStore(vec![store.0[index].clone()]));

        let raw = ann_to_bob(Protection::SignAndEncrypt, &store).0.unwrap();
        let read = open(&raw, &public_keys(&store).unwrap(), &only_new).unwrap();
        let signature = read.signature.unwrap();
        assert_eq!(
            (
                signature.status,
                signature.signer,
                open(&raw, &[], &only_old).err()
            ),
            (
                SignatureStatus::Valid,
                Some(key.fingerprint()),
                Some(Error::NoDecryptionKey)
            )
        );
    }
}

#[test]
fn an_expired_encryption_subkey_is_left_out_of_mail_to_yourself() {
    let mut store = MemoryStore::default();
    ann().bind(Subkey::Encryption, 1, Some(10)).save(&mut store);
    assert!(matches!(
        ann_to_bob(Protection::Encrypt, &store).0,
        Err(Error::NoEncryptionSubkey(_))
    ));
    assert!(ann_to_bob(Protection::Sign, &store).0.is_ok());
}

#[test]
fn mail_from_an_address_with_only_expired_or_revoked_keys_is_refused() {
    let mut store = MemoryStore::default();
    for key in unusable() {
        key.save(&mut store);
    }
    for protection in [Protection::Sign, Protection::Encrypt, Protection::SignAndEncrypt] {
        assert_eq!(
            ann_to_bob(protection, &store).0,
            Err(Error::NoSecretKey(ANN.into()))
        );
    }
}

#[test]
fn mail_still_opens_when_it_was_signed_after_its_key_ended() {
    let ann = ann();
    for (ended, status) in [
        (ann.clone().certify(1, Some(10)), SignatureStatus::Expired),
        (ann.clone().revoke(1), SignatureStatus::Revoked),
    ] {
        let mut store = MemoryStore::default();
        let fingerprint: Fingerprint = ann.save(&mut store).fingerprint();
        let raw = ann_to_bob(Protection::SignAndEncrypt, &store).0.unwrap();
        ended.save(&mut store);

        let read = open(&raw, &public_keys(&store).unwrap(), &store).unwrap();
        let signature = read.signature.unwrap();
        assert_eq!(
            (
                read.message.text.as_deref(),
                signature.status,
                signature.signer,
                ann_to_bob(Protection::Sign, &store).0
            ),
            (
                Some("Meet at noon.\r\n"),
                status,
                Some(fingerprint),
                Err(Error::NoSecretKey(ANN.into()))
            )
        );
    }
}

#[test]
fn mail_to_an_address_whose_user_id_you_revoked_needs_that_address_s_own_key() {
    let mut store = MemoryStore::default();
    TestKey::new(&[ANN, WORK]).revoke_user(1, 1).save(&mut store);
    let message = draft(address("Ann", ANN), address("Ann", WORK));
    assert_eq!(
        protect(&message, Protection::Encrypt, &[], &store),
        Err(Error::NoPublicKey(WORK.into()))
    );
}

/// Two years from now, in whole seconds as OpenPGP keeps dates.
fn in_two_years() -> SystemTime {
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    SystemTime::UNIX_EPOCH + Duration::from_secs(now + 2 * 365 * 24 * 60 * 60)
}

/// `key` extended to `until`: the store it is in, and its public key as [`set_expiry`] returned it.
fn extended(key: &TestKey, until: Option<SystemTime>) -> (MemoryStore, PublicKey) {
    let mut store = MemoryStore::default();
    let fingerprint = key.save(&mut store).fingerprint();
    let public = set_expiry(&fingerprint, until, &mut store).unwrap();
    (store, public)
}

fn uses_now(key: &PublicKey) -> (bool, bool) {
    let now = SystemTime::now();
    (key.signs_for(ANN, now), key.encrypts_for(ANN, now))
}

#[test]
fn an_extended_key_opens_old_mail_and_signs_and_encrypts_new_mail() {
    let mut store = MemoryStore::default();
    let ann = ann().save(&mut store);
    let old = ann_to_bob(Protection::SignAndEncrypt, &store).0.unwrap();

    let extended = set_expiry(&ann.fingerprint(), Some(in_two_years()), &mut store).unwrap();
    let new = ann_to_bob(Protection::SignAndEncrypt, &store).0.unwrap();

    assert_eq!(extended.fingerprint(), ann.fingerprint());
    assert_eq!(public_keys(&store).unwrap(), slice::from_ref(&extended));
    for raw in [old, new] {
        let read = open(&raw, slice::from_ref(&extended), &store).unwrap();
        let signature = read.signature.unwrap();
        assert_eq!(
            (read.message.text.as_deref(), signature.status, signature.signer),
            (
                Some("Meet at noon.\r\n"),
                SignatureStatus::Valid,
                Some(ann.fingerprint())
            )
        );
    }
}

#[test]
fn an_expired_key_works_again_once_extended() {
    let expiring = [
        ann().certify(1, Some(10)).bind(Subkey::Encryption, 1, Some(10)),
        ann().sign_directly(1, Some(10)).certify(2, None),
        TestKey::with_signing_subkey(&[ANN])
            .certify(1, Some(10))
            .bind(Subkey::Encryption, 1, Some(10))
            .bind(Subkey::Signing, 1, Some(10)),
        ann().certify(1, Some(10)).certify_briefly(2, 15),
    ];
    for key in expiring {
        let until = in_two_years();
        let (_, extended) = extended(&key, Some(until));
        let just_before = until - Duration::from_secs(1);
        assert_eq!(
            (
                uses_now(&key.public_key()),
                uses_now(&extended),
                extended.expires(SystemTime::now()),
                extended.created(),
                extended.signs_for(ANN, just_before) && extended.encrypts_for(ANN, just_before),
                extended.signs_for(ANN, until) || extended.encrypts_for(ANN, until),
            ),
            ((false, false), (true, true), Some(until), day(0), true, false)
        );
    }
}

#[test]
fn an_expiry_of_never_removes_the_date() {
    let key = ann()
        .certify(1, Some(10))
        .sign_directly(1, Some(10))
        .bind(Subkey::Encryption, 1, Some(10));
    let (_, extended) = extended(&key, None);
    assert_eq!(
        (
            key.public_key().expires(day(20)),
            extended.expires(SystemTime::now()),
            uses_now(&extended)
        ),
        (Some(day(10)), None, (true, true))
    );
}

#[test]
fn a_key_encrypts_until_it_or_its_last_encryption_subkey_expires() {
    let subkey = |days| ann().bind(Subkey::Encryption, 1, days);
    let ends = [
        ann(),
        subkey(Some(10)),
        subkey(Some(10)).certify(1, Some(5)),
        subkey(Some(10)).certify(1, Some(30)),
        subkey(Some(10)).renew_encryption_subkey(2),
        subkey(Some(10)).revoke_subkey(Subkey::Encryption, 2),
        TestKey::with_signing_subkey(&[ANN]).bind(Subkey::Signing, 1, Some(10)),
    ]
    .map(|key| key.public_key().encrypts_until(day(20)));
    let until = in_two_years();
    let (_, extended) = extended(&subkey(Some(10)), Some(until));
    assert_eq!(
        (
            ends,
            extended.encrypts_until(SystemTime::now()),
            uses_now(&extended)
        ),
        (
            [None, Some(day(10)), Some(day(5)), Some(day(10)), None, None, None],
            Some(until),
            (true, true)
        )
    );
}

#[test]
fn a_key_signs_until_it_or_its_last_signing_subkey_expires() {
    let subkey = |days| TestKey::with_signing_subkey(&[ANN]).bind(Subkey::Signing, 1, days);
    let ends = [
        ann(),
        ann().certify(1, Some(5)),
        ann().bind(Subkey::Encryption, 1, Some(10)),
        subkey(None),
        subkey(Some(10)),
        subkey(Some(10)).certify(1, Some(5)),
        subkey(Some(10)).revoke_subkey(Subkey::Signing, 2),
    ]
    .map(|key| key.public_key().signs_until(day(20)));
    let until = in_two_years();
    let (_, extended) = extended(&subkey(Some(10)), Some(until));
    assert_eq!(
        (ends, extended.signs_until(SystemTime::now()), uses_now(&extended)),
        (
            [None, Some(day(5)), None, None, Some(day(10)), Some(day(5)), None],
            Some(until),
            (true, true)
        )
    );
}

#[test]
fn an_expiry_set_twice_in_a_second_is_the_later_one() {
    let (mut store, key) = extended(&ann(), Some(in_two_years()));
    let key = set_expiry(&key.fingerprint(), None, &mut store).unwrap();
    assert_eq!(key.expires(SystemTime::now()), None);
}

#[test]
fn extending_a_key_leaves_its_revoked_subkey_revoked() {
    const REVOKED: usize = 2;
    let key = TestKey::with_signing_subkey(&[ANN])
        .revoke_subkey(Subkey::Encryption, 1)
        .renew_encryption_subkey(2)
        .bind(Subkey::Signing, 3, Some(10));
    let subkeys = |store: &MemoryStore| {
        SignedSecretKey::from_bytes(store.0[0].1.as_slice())
            .unwrap()
            .secret_subkeys
    };
    let mut store = MemoryStore::default();
    let before = key.save(&mut store);
    let revoked = subkeys(&store)[REVOKED].clone();

    let extended = set_expiry(&before.fingerprint(), Some(in_two_years()), &mut store).unwrap();

    let raw = ann_to_bob(Protection::SignAndEncrypt, &store).0.unwrap();
    assert_eq!(
        (
            uses_now(&before),
            uses_now(&extended),
            subkeys(&store)[REVOKED] == revoked,
            open(&raw, &[], &only_subkey(&store, REVOKED)).err()
        ),
        ((false, true), (true, true), true, Some(Error::NoDecryptionKey))
    );
}

/// The key in `store` with its `index`th subkey alone.
fn only_subkey(store: &MemoryStore, index: usize) -> MemoryStore {
    let (fingerprint, key) = &store.0[0];
    let mut key = SignedSecretKey::from_bytes(key.as_slice()).unwrap();
    key.secret_subkeys = vec![key.secret_subkeys.swap_remove(index)];
    MemoryStore(vec![(fingerprint.clone(), key.to_bytes().unwrap())])
}

#[test]
fn extending_a_key_leaves_its_revoked_user_id_revoked() {
    let key = TestKey::new(&[ANN, WORK]).certify(1, Some(10)).revoke_user(1, 2);
    let (_, extended) = extended(&key, None);
    assert_eq!(
        [ANN, WORK].map(|email| extended.encrypts_for(email, SystemTime::now())),
        [true, false]
    );
}

#[test]
fn a_key_that_cannot_sign_for_itself_is_refused_and_stays_as_it_was() {
    let mut store = MemoryStore::default();
    let fingerprint = ann().certify(1, Some(10)).save(&mut store).fingerprint();
    let mut locked = SignedSecretKey::from_bytes(store.0[0].1.as_slice()).unwrap();
    locked
        .primary_key
        .set_password(&mut rand::rng(), &Password::from("kept elsewhere"))
        .unwrap();
    store.0[0].1 = locked.to_bytes().unwrap();
    let before = store.0.clone();

    let refused = set_expiry(&fingerprint, Some(in_two_years()), &mut store).unwrap_err();

    assert!(
        matches!(&refused, Error::CannotSignItself(key, _) if *key == fingerprint.0),
        "{refused}"
    );
    assert_eq!(store.0, before);
}

#[test]
fn an_expiry_that_would_not_extend_the_key_is_refused() {
    let mut store = MemoryStore::default();
    let key = ann().save(&mut store).fingerprint();
    let revoked = ann().revoke(1).save(&mut store).fingerprint();
    let before = store.0.clone();
    let century = Duration::from_secs(100 * 365 * 24 * 60 * 60);
    let mut set = |key: &Fingerprint, until| set_expiry(key, until, &mut store).unwrap_err();
    assert_eq!(
        [
            set(&key, Some(SystemTime::now())),
            set(&key, Some(day(0) + century + century)),
            set(&revoked, None),
            set(&Fingerprint("AB12".into()), None),
        ],
        [
            Error::BadExpiry,
            Error::BadExpiry,
            Error::UnusableKey(revoked.0.clone(), Unusable::Revoked),
            Error::NoSecretKey("AB12".into()),
        ]
    );
    assert_eq!(store.0, before);
}

#[test]
fn an_older_copy_of_a_key_does_not_replace_one_with_more_subkeys() {
    let mut store = MemoryStore::default();
    let older = ann();
    let newer = older.clone().renew_encryption_subkey(1);
    older.save(&mut store);
    newer.save(&mut store);
    let kept = store.0.clone();

    let refused = import_secret_key(&older.to_armored(), "", &mut store);
    assert_eq!(refused.unwrap_err(), Error::OlderCopy);
    assert_eq!(store.0, kept);

    newer.save(&mut store);
    ann().save(&mut store);
    assert_eq!(store.0.len(), 2, "the same copy and another key are taken");
}
