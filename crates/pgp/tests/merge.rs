//! Two copies of one key made into one.

use mail_pgp::testing::{Subkey, TestKey, day};
use mail_pgp::{Error, PublicKey, Unusable};

const BOB: &str = "bob@example.org";
const WORK: &str = "bob@work.example";

fn bob() -> TestKey {
    TestKey::new(&[BOB])
}

/// `one` and `other` merged, each into the other.
fn both_ways(one: &TestKey, other: &TestKey) -> [PublicKey; 2] {
    [(one, other), (other, one)].map(|(key, copy)| key.public_key().merged(copy.public_key()).unwrap())
}

#[test]
fn a_merge_has_the_user_ids_and_subkeys_of_both_copies() {
    let named = |key: TestKey| key.add_unsigned_user(&format!("<{WORK}>")).certify_plainly(1);
    let bob = bob();
    let rebound = bob.clone().renew_encryption_subkey(2);
    let whole = named(rebound.clone()).public_key();

    let [into_rebound, into_named] = both_ways(&rebound, &named(bob));

    assert_eq!(into_rebound, whole);
    assert_eq!(into_named.emails(), whole.emails());
    assert_eq!(
        into_named.to_bytes().unwrap().len(),
        whole.to_bytes().unwrap().len()
    );
}

#[test]
fn a_merge_keeps_what_either_copy_revokes() {
    let bob = bob();
    for (revoked, unusable) in [
        (bob.clone().revoke(5), Unusable::Revoked),
        (
            bob.clone().revoke_subkey(Subkey::Encryption, 5),
            Unusable::NoEncryptionSubkey,
        ),
        (bob.clone().revoke_user(0, 5), Unusable::NotForAddress),
    ] {
        for merged in both_ways(&bob, &revoked) {
            assert_eq!(merged.check_encrypts_for(BOB, day(10)), Err(unusable));
        }
    }
    let photo = bob.with_photo(b"photo");
    for merged in both_ways(&photo, &photo.clone().revoke_photo(5)) {
        assert_eq!(merged.photo(BOB, day(10)), None);
    }
}

#[test]
fn a_user_id_listed_twice_stays_revoked() {
    let bob = bob();
    let revoked = bob.clone().revoke_user(0, 5);
    for merged in both_ways(&bob.split_user(0), &revoked.clone().split_user(0)) {
        assert_eq!(merged, revoked.public_key());
    }
}

#[test]
fn the_newest_signature_of_either_copy_says_when_the_key_expires() {
    let old = bob().certify(1, Some(30));
    let extended = old.clone().certify(20, Some(400));
    for merged in both_ways(&old, &extended) {
        assert_eq!(merged.expires(day(25)), Some(day(400)));
    }
}

#[test]
fn an_end_that_only_the_older_copy_names_does_not_come_back() {
    let bob = bob();
    let with_work = bob.clone().add_unsigned_user(&format!("<{WORK}>"));
    let old = bob.certify(1, Some(30));
    let renewed = |days| old.clone().certify(20, days);
    for (older, newer, end) in [
        (with_work.certify(1, Some(30)), renewed(None), None),
        (old.clone().sign_directly(1, Some(30)), renewed(None), None),
        (
            old.clone().sign_directly(1, Some(30)),
            renewed(Some(400)),
            Some(day(400)),
        ),
        (
            old.clone().sign_directly(1, Some(400)),
            renewed(Some(40)),
            Some(day(40)),
        ),
    ] {
        for merged in both_ways(&older, &newer) {
            assert_eq!(merged.expires(day(25)), end);
            assert_eq!(merged.emails(), older.public_key().emails());
        }
        for merged in both_ways(&older.revoke(5), &newer) {
            assert_eq!(merged.check_encrypts_for(BOB, day(25)), Err(Unusable::Revoked));
        }
    }
}

#[test]
fn an_extension_stays_when_the_other_copy_only_gained_a_user_id() {
    let old = bob().certify(1, Some(30));
    let with_work = old.clone().add_unsigned_user(&format!("<{WORK}>"));
    let gained = with_work.certify_user(1, 20, None);
    assert_eq!(gained.public_key().expires(day(25)), Some(day(30)));

    for extended in [
        old.clone().certify(10, Some(400)),
        old.sign_directly(10, Some(400)),
    ] {
        for merged in both_ways(&extended, &gained) {
            assert_eq!(merged.expires(day(25)), Some(day(400)));
            assert_eq!(merged.emails(), [BOB, WORK]);
        }
    }
}

#[test]
fn a_direct_end_that_both_copies_name_stays() {
    let old = bob().sign_directly(1, Some(30));
    for merged in both_ways(&old, &old.clone().certify(20, None)) {
        assert_eq!(merged.expires(day(25)), Some(day(30)));
    }
}

#[test]
fn a_copy_that_says_nothing_new_changes_nothing() {
    let renewed = bob().with_photo(b"photo").certify(1, Some(30)).revoke_user(0, 2);
    let key = renewed.public_key();
    assert_eq!(key.clone().merged(key.clone()).unwrap(), key);
}

#[test]
fn a_merge_keeps_only_signatures_that_verify() {
    let (bob, dan) = (bob(), TestKey::new(&["dan@example.org"]));
    let merge = |copy: TestKey| bob.public_key().merged(copy.public_key());

    let forged = merge(bob.clone().forged_by(&dan, 1));
    let certified = merge(bob.clone().certified_by(&dan, 1).signed_directly_by(&dan, 1));

    assert!(matches!(forged, Err(Error::Pgp(_))), "{forged:?}");
    assert_eq!(certified, Ok(bob.public_key()));
}

#[test]
fn a_copy_of_another_key_or_one_too_large_is_refused() {
    let bob = bob();
    let merge = |copy: TestKey| bob.public_key().merged(copy.public_key());

    let other = merge(TestKey::new(&[BOB]));
    let large = merge(bob.clone().with_photo(&vec![0; 2 * 1024 * 1024]));

    assert!(matches!(other, Err(Error::OtherKey(..))), "{other:?}");
    assert!(matches!(large, Err(Error::KeyTooLarge(_))), "{large:?}");
}
