//! Photos in OpenPGP keys (RFC 9580 §5.12), made with rPGP as Merle would make them.

use pgp::composed::{Deserializable, SignedPublicKey, SignedSecretKey};
use pgp::packet::{UserAttribute, UserAttributeType};
use pgp::ser::Serialize;
use pgp::types::Password;

use mail_pgp::{PublicKey, SecretKeyStore, generate_key};

use super::common::{MemoryStore, address};

/// A real 96 px JPEG, made with `magick -seed 697 -size 96x96 plasma:fractal -strip -quality 60`
/// (`photo-128.jpg` likewise at 128 px).
pub const JPEG_96: &[u8] = include_bytes!("../fixtures/photo-96.jpg");

/// A key as Merle generates it for Carol, with its secret half.
pub fn merle_key() -> (MemoryStore, SignedSecretKey) {
    let mut store = MemoryStore::default();
    generate_key(&address("Carol", "carol@example.org"), &mut store).unwrap();
    let key = SignedSecretKey::from_bytes(store.secret_keys().unwrap()[0].as_slice()).unwrap();
    (store, key)
}

/// `key` with `image` as its photo, signed by its primary key.
pub fn add_photo(key: &mut SignedSecretKey, image: &[u8]) {
    let photo = UserAttribute::new_image(image.to_vec().into())
        .unwrap()
        .sign(
            rand::thread_rng(),
            &key.primary_key,
            key.primary_key.public_key(),
            &Password::empty(),
        )
        .unwrap();
    key.details.user_attributes.push(photo);
}

/// The binary public key of a new Merle key whose photo is `image`.
pub fn public_with_photo(image: &[u8]) -> Vec<u8> {
    let (_, mut key) = merle_key();
    add_photo(&mut key, image);
    public_bytes(&key)
}

/// The binary public half of `key`.
pub fn public_bytes(key: &SignedSecretKey) -> Vec<u8> {
    key.to_public_key().to_bytes().unwrap()
}

/// The image bytes of each photo a parsed public key lists, whatever they hold.
pub fn photos(key: &PublicKey) -> Vec<Vec<u8>> {
    let key = SignedPublicKey::from_bytes(key.to_bytes().unwrap().as_slice()).unwrap();
    key.details
        .user_attributes
        .iter()
        .filter_map(|signed| match &signed.attr {
            UserAttribute::Image { data, .. } => Some(data.to_vec()),
            UserAttribute::Unknown { typ, .. } => {
                assert_ne!(*typ, UserAttributeType::Image);
                None
            }
        })
        .collect()
}
