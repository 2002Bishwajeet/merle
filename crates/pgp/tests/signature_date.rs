//! Whether a signature still counts, by when it was made and what became of its key since.

use std::slice;

use mail_pgp::testing::{HashAlgorithm, RevocationCode, Subkey, TestKey};
use mail_pgp::{ReadOnlyKeys, SignatureStatus, open};

use SignatureStatus::{Expired, Revoked, Uncheckable, Valid};

const BOB: &str = "bob@example.org";

/// How the message `raw` checks out with what `key` is now.
fn checked(raw: &[u8], key: &TestKey) -> SignatureStatus {
    let opened = open(raw, slice::from_ref(&key.public_key()), &ReadOnlyKeys(Vec::new())).unwrap();
    opened.signature.unwrap().status
}

/// How mail that `key` signed on each of `days` checks out.
fn signed_on<const N: usize>(key: &TestKey, days: [u32; N]) -> [SignatureStatus; N] {
    days.map(|on| checked(&key.sign_mail(BOB, on), key))
}

#[test]
fn a_signature_counts_when_it_was_made_before_its_key_or_subkey_expired() {
    let (one, two) = (TestKey::new(&[BOB]), TestKey::with_signing_subkey(&[BOB]));
    let both = [&one, &two].map(|key| key.clone().certify(1, Some(10)));
    let subkey = two.bind(Subkey::Signing, 1, Some(10));
    for key in both.iter().chain([&subkey]) {
        assert_eq!(signed_on(key, [5, 9, 10, 20]), [Valid, Valid, Expired, Expired]);
    }
    let extended = [
        both[0].clone().certify(20, Some(100)),
        subkey.bind(Subkey::Signing, 20, Some(100)),
    ];
    for key in &extended {
        assert_eq!(signed_on(key, [5, 15, 100]), [Valid, Valid, Expired]);
    }
}

#[test]
fn a_signature_by_a_revoked_key_counts_only_before_it_was_replaced_or_retired() {
    let (one, two) = (TestKey::new(&[BOB]), TestKey::with_signing_subkey(&[BOB]));
    let revoked = |reason| {
        [
            one.clone().revoke_for(reason, 10),
            two.clone().revoke_for(reason, 10),
            two.clone().revoke_subkey_for(reason, Subkey::Signing, 10),
        ]
    };
    let unexplained = [
        one.clone().revoke(10),
        two.clone().revoke_subkey(Subkey::Signing, 10),
    ];
    for reason in [
        RevocationCode::NoReason,
        RevocationCode::KeyCompromised,
        RevocationCode::Other(42),
    ] {
        for key in revoked(reason).iter().chain(&unexplained) {
            assert_eq!(signed_on(key, [5, 20]), [Revoked, Revoked], "{reason:?}");
        }
    }
    for reason in [RevocationCode::KeySuperseded, RevocationCode::KeyRetired] {
        for key in &revoked(reason) {
            assert_eq!(
                signed_on(key, [5, 10, 20]),
                [Valid, Revoked, Revoked],
                "{reason:?}"
            );
        }
    }
    let expired_first = two.clone().bind(Subkey::Signing, 1, Some(10)).revoke_subkey_for(
        RevocationCode::KeyRetired,
        Subkey::Signing,
        30,
    );
    assert_eq!(signed_on(&expired_first, [5, 20]), [Valid, Expired]);
    let other_subkey = two.revoke_subkey(Subkey::Encryption, 1);
    assert_eq!(signed_on(&other_subkey, [5]), [Valid]);
}

#[test]
fn a_signature_with_a_broken_hash_function_cannot_be_checked() {
    let key = TestKey::rsa(&[BOB]);
    let with = |hash| checked(&key.sign_mail_with(hash, BOB, 5), &key);
    assert_eq!(
        [
            HashAlgorithm::Md5,
            HashAlgorithm::Sha1,
            HashAlgorithm::Ripemd160,
            HashAlgorithm::Sha256
        ]
        .map(with),
        [Uncheckable, Uncheckable, Uncheckable, Valid]
    );
}
