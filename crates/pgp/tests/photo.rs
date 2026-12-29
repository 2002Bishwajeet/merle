//! What a photo inside a key does to the key, as rPGP reads and writes it (#697). The gpg side is
//! in `gnupg.rs`.

mod common;
#[path = "common/photo.rs"]
mod photo;

use std::time::{Duration, SystemTime};

use fixture::HttpServer;
use mail_mime::build_message;
use mail_pgp::{
    Error, HttpsKeys, PublicKey, autocrypt_header, autocrypt_key, export_secret_key, find_key,
    import_secret_key,
};
use pgp::composed::{Deserializable, SignedPublicKey, SignedSecretKey};
use pgp::packet::{PacketTrait as _, SignatureConfig, SignatureType, Subpacket, SubpacketData};
use pgp::ser::Serialize;
use pgp::types::{KeyDetails as _, Password, Timestamp};

use common::{MemoryStore, address, draft};
use photo::{JPEG_96, add_photo, merle_key, photos, public_bytes, public_with_photo};

const JPEG_128: &[u8] = include_bytes!("fixtures/photo-128.jpg");

/// `jpeg` grown to `len` bytes with comment segments, so it is still the same picture.
fn padded(jpeg: &[u8], len: usize) -> Vec<u8> {
    let (start, rest) = jpeg.split_at(2);
    let mut out = start.to_vec();
    let mut missing = len - jpeg.len();
    while missing > 0 {
        // A segment is its marker, its length and up to 65533 bytes of comment.
        let mut segment = missing.min(65_537);
        if (1..4).contains(&(missing - segment)) {
            segment -= 4;
        }
        out.extend([0xff, 0xfe]);
        out.extend(u16::try_from(segment - 2).unwrap().to_be_bytes());
        out.resize(out.len() + segment - 4, b' ');
        missing -= segment;
    }
    out.extend(rest);
    out
}

fn usable(key: &PublicKey) -> bool {
    let now = SystemTime::now();
    key.signs_for("carol@example.org", now) && key.encrypts_for("carol@example.org", now)
}

#[test]
fn rpgp_reads_merles_exported_key_with_its_photo_back() {
    let (mut store, mut key) = merle_key();
    add_photo(&mut key, JPEG_96);
    let fingerprint = PublicKey::from_bytes(&public_bytes(&key)).unwrap().fingerprint();
    store.0 = vec![(fingerprint.clone(), key.to_bytes().unwrap())];
    let armored = export_secret_key(&fingerprint, "correct horse", &store).unwrap();

    let read = import_secret_key(&armored, "correct horse", &mut MemoryStore::default()).unwrap();

    assert_eq!((usable(&read), photos(&read)), (true, vec![JPEG_96.to_vec()]));
}

#[test]
fn a_photo_no_one_can_show_leaves_the_key_usable_and_is_kept() {
    // rPGP hands the bytes on unchecked, so whatever shows a photo has to decode it first.
    for (what, image) in [
        ("cut off", JPEG_96[..JPEG_96.len() / 3].to_vec()),
        ("not a JPEG", b"\x89PNG\r\n\x1a\nnot a jpeg".to_vec()),
        ("5 MB", padded(JPEG_128, 5 * 1024 * 1024)),
    ] {
        let read = PublicKey::from_bytes(&public_with_photo(&image)).unwrap();
        assert!(usable(&read) && photos(&read) == [image], "{what}");
    }
}

#[test]
fn an_unsigned_photo_is_dropped_and_the_key_stays_usable() {
    let (_, mut key) = merle_key();
    add_photo(&mut key, JPEG_96);
    key.details.user_attributes[0].signatures.clear();

    let read = PublicKey::from_bytes(&public_bytes(&key)).unwrap();

    assert_eq!((usable(&read), photos(&read)), (true, Vec::<Vec<u8>>::new()));
}

#[test]
fn a_photo_with_a_bad_signature_gets_the_whole_key_refused() {
    let (_, mut key) = merle_key();
    add_photo(&mut key, JPEG_96);
    add_photo(&mut key, JPEG_128);
    key.details.user_attributes[0].signatures = key.details.user_attributes[1].signatures.clone();
    let bytes = public_bytes(&key);

    // Not what "the photo is ignored" asks for: the finding, recorded in docs/PRIOR-ART.md.
    let refused = matches!(PublicKey::from_bytes(&bytes), Err(Error::Pgp(_)));
    let parsed = SignedPublicKey::from_bytes(bytes.as_slice()).unwrap();
    assert_eq!((refused, parsed.details.user_attributes.len()), (true, 2));
}

#[test]
fn a_photo_only_another_key_signed_is_dropped() {
    let (_, mut key) = merle_key();
    add_photo(&mut key, JPEG_96);
    let (_, mut other) = merle_key();
    add_photo(&mut other, JPEG_96);
    key.details.user_attributes[0].signatures = other.details.user_attributes[0].signatures.clone();

    let read = PublicKey::from_bytes(&public_bytes(&key)).unwrap();

    assert_eq!((usable(&read), photos(&read)), (true, Vec::<Vec<u8>>::new()));
}

#[test]
fn a_key_with_a_photo_reads_back_from_the_autocrypt_header() {
    let image = padded(JPEG_96, 12 * 1024);
    let key = PublicKey::from_bytes(&public_with_photo(&image)).unwrap();
    let header = autocrypt_header("carol@example.org", &key).unwrap();
    let letter = build_message(&draft(
        address("Carol", "carol@example.org"),
        address("Bob", "bob@example.org"),
    ));
    let raw = [format!("Autocrypt: {header}\r\n").into_bytes(), letter].concat();

    let read = autocrypt_key(&raw, "carol@example.org").unwrap();

    assert_eq!(photos(&read), [image]);
}

#[test]
fn wkd_refuses_a_key_over_one_mib() {
    // The hash is from `gpg-wks-client --print-wkd-hash carol@example.org`.
    const CAROL: &str = "/openpgpkey.example.org/.well-known/openpgpkey/example.org/hu/\
                         fnh1sizqc1h17q515b19nhzxyddotzhd?l=carol";
    let found = |image: &[u8]| {
        let server = HttpServer::start(vec![(CAROL.to_owned(), 200, public_with_photo(image))]);
        find_key("carol@example.org", &HttpsKeys::via(&server.base()))
            .unwrap()
            .is_some()
    };

    assert_eq!(
        (found(JPEG_96), found(&padded(JPEG_128, 1024 * 1024))),
        (true, false)
    );
}

/// Revokes the photo of `key` alone.
fn revoke_photo(key: &mut SignedSecretKey) {
    let primary = &key.primary_key;
    let photo = &mut key.details.user_attributes[0];
    let mut config =
        SignatureConfig::from_key(rand::thread_rng(), primary, SignatureType::CertRevocation).unwrap();
    config.hashed_subpackets = [
        SubpacketData::SignatureCreationTime(Timestamp::now()),
        SubpacketData::IssuerFingerprint(primary.fingerprint()),
    ]
    .into_iter()
    .map(|says| Subpacket::regular(says).unwrap())
    .collect();
    let revocation = config
        .sign_certification(
            primary,
            primary.public_key(),
            &Password::empty(),
            photo.attr.tag(),
            &photo.attr,
        )
        .unwrap();
    photo.signatures.push(revocation);
}

#[test]
fn a_key_shows_its_photo_until_the_photo_or_the_key_is_revoked() {
    const CAROL: &str = "Carol@example.org";
    let (_, mut key) = merle_key();
    add_photo(&mut key, JPEG_96);
    let at = SystemTime::now() + Duration::from_secs(60);
    let shown = |key: &SignedSecretKey, email: &str| {
        let key = PublicKey::from_bytes(&public_bytes(key)).unwrap();
        assert_eq!(photos(&key).len(), 1);
        key.photo(email, at).map(<[u8]>::len)
    };
    let mut without_photo = key.clone();
    revoke_photo(&mut without_photo);
    let mut revoked = key.clone();
    let config = SignatureConfig::from_key(
        rand::thread_rng(),
        &revoked.primary_key,
        SignatureType::KeyRevocation,
    );
    let revocation = config.unwrap().sign_key(
        &revoked.primary_key,
        &Password::empty(),
        revoked.primary_key.public_key(),
    );
    revoked.details.revocation_signatures.push(revocation.unwrap());

    assert_eq!(
        [
            shown(&key, CAROL),
            shown(&key, "bob@example.org"),
            shown(&without_photo, CAROL),
            shown(&revoked, CAROL),
        ],
        [Some(JPEG_96.len()), None, None, None]
    );
}
