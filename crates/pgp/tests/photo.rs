//! What a photo inside a key does to the key, as rPGP reads and writes it (#697). The gpg side is
//! in `gnupg.rs`, the delivery through a mail server in `fixture_photo.rs`.

mod common;
#[path = "common/photo.rs"]
mod photo;

use std::time::SystemTime;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use fixture::HttpServer;
use mail_mime::build_message;
use mail_pgp::{
    Error, HttpsKeys, PublicKey, autocrypt_header, export_secret_key, find_key, import_secret_key,
};
use pgp::composed::{Deserializable, SignedPublicKey};
use pgp::ser::Serialize;

use common::{MemoryStore, address, draft};
use photo::{JPEG_96, add_photo, merle_key, padded, photos, public_bytes, public_with_photo};

const JPEG_128: &[u8] = include_bytes!("fixtures/photo-128.jpg");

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
fn removing_the_photo_leaves_a_valid_key() {
    let (_, mut key) = merle_key();
    add_photo(&mut key, JPEG_96);
    key.details.user_attributes.clear();

    let read = PublicKey::from_bytes(&public_bytes(&key)).unwrap();

    assert_eq!((usable(&read), photos(&read)), (true, Vec::<Vec<u8>>::new()));
}

#[test]
fn a_broken_jpeg_leaves_the_key_usable_and_is_kept() {
    let broken = &JPEG_96[..JPEG_96.len() / 3];

    let read = PublicKey::from_bytes(&public_with_photo(broken)).unwrap();

    // rPGP hands the bytes on unchecked, so whatever shows a photo has to decode it first.
    assert_eq!((usable(&read), photos(&read)), (true, vec![broken.to_vec()]));
}

#[test]
fn a_non_jpeg_photo_leaves_the_key_usable_and_is_kept() {
    let png = b"\x89PNG\r\n\x1a\nnot a jpeg";

    let read = PublicKey::from_bytes(&public_with_photo(png)).unwrap();

    // Labelled as JPEG in the packet header all the same: a reader checks the bytes.
    assert_eq!((usable(&read), photos(&read)), (true, vec![png.to_vec()]));
}

#[test]
fn a_five_megabyte_photo_leaves_the_key_usable() {
    let huge = padded(JPEG_128, 5 * 1024 * 1024);

    let read = PublicKey::from_bytes(&public_with_photo(&huge)).unwrap();

    assert_eq!((usable(&read), photos(&read) == vec![huge]), (true, true));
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
    // The key's own signature, over the other photo.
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
fn the_autocrypt_header_grows_by_the_base64_of_the_photo() {
    let (_, key) = merle_key();
    let bare = public_bytes(&key);
    let header = |bytes: &[u8]| {
        let key = PublicKey::from_bytes(bytes).unwrap();
        "Autocrypt: \r\n".len() + autocrypt_header("carol@example.org", &key).unwrap().len()
    };
    let message = build_message(&draft(
        address("Carol", "carol@example.org"),
        address("Bob", "bob@example.org"),
    ));
    println!(
        "no photo: {} key bytes, {} header bytes on a {} byte message",
        bare.len(),
        header(&bare),
        message.len()
    );
    for (px, jpeg) in [(96, JPEG_96), (128, JPEG_128)] {
        for kib in [4, 8, 12] {
            let image = padded(jpeg, kib * 1024);
            let mut with = key.clone();
            add_photo(&mut with, &image);
            let bytes = public_bytes(&with);
            println!(
                "{px} px {kib} KiB: {} key bytes, {} header bytes",
                bytes.len(),
                header(&bytes)
            );
            // 4/3 for base64, plus a CRLF and a space every 72 characters.
            let base64 = STANDARD.encode(&image).len();
            let grown = header(&bytes) - header(&bare);
            assert!(
                grown >= base64 && grown < base64 * 75 / 72 + 300,
                "{grown} for {base64}"
            );
        }
    }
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
