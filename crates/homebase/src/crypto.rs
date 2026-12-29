//! The cryptography of talking to Homebase: the sign-in's key exchange (P-384 ECDH, then HKDF-SHA256 to a
//! 16-byte key), the envelope of requests and answers (AES-128-CBC), and the two forms its zero-knowledge
//! keys come in: a value locked with a key, and one sealed to a public key.
//!
//! Ported from Homebase Filesync (AGPL-3.0), `crates/hbsync-homebase/src/crypto.rs`, with its test vectors.

use aes::Aes128;
use aes_gcm::aead::Aead;
use aes_gcm::{Aes128Gcm, KeyInit};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use cbc::cipher::block_padding::Pkcs7;
use cbc::cipher::{BlockModeDecrypt, BlockModeEncrypt, KeyIvInit};
use p384::elliptic_curve::sec1::ToSec1Point;
use p384::pkcs8::DecodePrivateKey;
use p384::{PublicKey, SecretKey};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::{Error, Result, protocol};

/// A 16-byte AES key, wiped from memory when dropped.
pub(crate) type Key = Zeroizing<[u8; 16]>;

pub(crate) fn random<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(|_| protocol("this device gives no random numbers"))?;
    Ok(bytes)
}

/// `bytes` as a key.
pub(crate) fn key_of(bytes: &[u8]) -> Result<Key> {
    let key = bytes.try_into().map(Zeroizing::new);
    key.map_err(|_| protocol("a key that isn't 16 bytes"))
}

pub(crate) fn decode(base64: &str) -> Result<Vec<u8>> {
    STANDARD
        .decode(base64)
        .map_err(|_| protocol("a value that isn't base64"))
}

/// This device's side of the sign-in's key exchange.
pub(crate) struct Exchange(SecretKey);

/// A P-384 coordinate's length.
const COORDINATE: usize = 48;

#[derive(Serialize, Deserialize)]
struct Jwk {
    kty: String,
    crv: String,
    x: String,
    y: String,
}

impl Jwk {
    /// The key, with a coordinate sent without its leading zero bytes padded.
    fn point(&self) -> Option<PublicKey> {
        if self.kty != "EC" || self.crv != "P-384" {
            return None;
        }
        // Uncompressed SEC1: 0x04 | x | y.
        let mut sec1 = [0; 1 + 2 * COORDINATE];
        sec1[0] = 0x04;
        for (at, coordinate) in [(1, &self.x), (1 + COORDINATE, &self.y)] {
            let bytes = URL_SAFE_NO_PAD.decode(coordinate.trim_end_matches('=')).ok()?;
            let pad = COORDINATE.checked_sub(bytes.len())?;
            sec1[at + pad..at + COORDINATE].copy_from_slice(&bytes);
        }
        PublicKey::from_sec1_bytes(&sec1).ok()
    }
}

impl Exchange {
    pub(crate) fn new() -> Result<Exchange> {
        loop {
            let scalar = Zeroizing::new(random::<COORDINATE>()?);
            // Almost every value is a valid scalar.
            if let Ok(secret) = SecretKey::from_slice(&*scalar) {
                return Ok(Exchange(secret));
            }
        }
    }

    /// The public key as a sign-in sends it: a JWK, base64url as a whole.
    pub(crate) fn public_jwk_base64url(&self) -> String {
        let point = self.0.public_key().to_sec1_point(false);
        // 0x04 | x | y.
        let (x, y) = point.as_bytes()[1..].split_at(COORDINATE);
        let (x, y) = (URL_SAFE_NO_PAD.encode(x), URL_SAFE_NO_PAD.encode(y));
        URL_SAFE_NO_PAD.encode(format!(r#"{{"kty":"EC","crv":"P-384","x":"{x}","y":"{y}"}}"#))
    }

    /// The key both sides derive, with the public key the identity answered with.
    pub(crate) fn derive(&self, peer_jwk_base64url: &str, salt: &[u8]) -> Result<Key> {
        let peer = || {
            let json = URL_SAFE_NO_PAD
                .decode(peer_jwk_base64url.trim_end_matches('='))
                .ok()?;
            serde_json::from_slice::<Jwk>(&json).ok()?.point()
        };
        let peer = peer().ok_or_else(|| protocol("a public key that isn't on P-384"))?;
        agree(&self.0, &peer, Some(salt), b"")
    }

    /// A value sealed to this side's public key ([`unseal`]).
    pub(crate) fn unseal(&self, sealed: &str) -> Result<Zeroizing<Vec<u8>>> {
        unseal(&self.0, &decode(sealed)?)
    }
}

/// A private drive's write-only key: what is sealed to the drive opens with it.
pub(crate) struct WriteOnlyKey(SecretKey);

impl WriteOnlyKey {
    pub(crate) fn from_pkcs8(der: &[u8]) -> Result<WriteOnlyKey> {
        SecretKey::from_pkcs8_der(der)
            .map(WriteOnlyKey)
            .map_err(|_| protocol("a write-only key that isn't on P-384"))
    }

    pub(crate) fn unseal(&self, sealed: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
        unseal(&self.0, sealed)
    }
}

/// The HKDF info of a seal's key.
const SEAL_INFO: &[u8] = b"homebase-zk-seal";

/// Opens a value sealed to `secret`'s public key (odin-core's `ZkSeal`, version 1): the version, the key's id
/// (4), a throwaway public key (97, uncompressed), a 12-byte IV, then AES-GCM's ciphertext and tag.
fn unseal(secret: &SecretKey, sealed: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    if sealed.first() != Some(&1) || sealed.len() < 1 + 4 + 97 + 12 + 16 {
        return Err(protocol("a sealed value that isn't one"));
    }
    let throwaway =
        PublicKey::from_sec1_bytes(&sealed[5..102]).map_err(|_| protocol("a sealed value that isn't one"))?;
    let key = agree(secret, &throwaway, None, SEAL_INFO)?;
    gcm_open(&key, &sealed[102..])
}

/// ECDH, the x coordinate at its full 48 bytes, then HKDF-SHA256 to a key.
fn agree(secret: &SecretKey, peer: &PublicKey, salt: Option<&[u8]>, info: &[u8]) -> Result<Key> {
    let shared = p384::ecdh::diffie_hellman(secret.to_nonzero_scalar(), peer.as_affine());
    let mut key = Key::default();
    hkdf::Hkdf::<sha2::Sha256>::new(salt, shared.raw_secret_bytes())
        .expand(info, &mut *key)
        .map_err(|_| protocol("no key could be derived"))?;
    Ok(key)
}

/// Opens a value locked with `key` (`zkLock`). [`Error::SignInAgain`] when another key locked it, as after a
/// newer sign-in replaced the app's.
pub(crate) fn zk_unlock(key: &Key, locked: &str) -> Result<Zeroizing<Vec<u8>>> {
    let locked = decode(locked)?;
    if locked.len() < 12 + 16 {
        return Err(protocol("a locked value that is too short"));
    }
    gcm_open(key, &locked).map_err(|_| Error::SignInAgain)
}

/// Opens a 12-byte IV, then AES-GCM's ciphertext and tag.
fn gcm_open(key: &Key, sealed: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    let (iv, ciphertext) = sealed.split_at(12);
    let iv = iv.try_into().map_err(|_| protocol("an IV that isn't 12 bytes"))?;
    Aes128Gcm::new((&**key).into())
        .decrypt(iv, ciphertext)
        .map(Zeroizing::new)
        .map_err(|_| protocol("a value that doesn't open with its key"))
}

pub(crate) fn aes_cbc_encrypt(key: &Key, iv: &[u8; 16], data: &[u8]) -> Vec<u8> {
    cbc::Encryptor::<Aes128>::new((&**key).into(), iv.into()).encrypt_padded_vec::<Pkcs7>(data)
}

pub(crate) fn aes_cbc_decrypt(key: &Key, iv: &[u8], data: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    let iv: &[u8; 16] = iv.try_into().map_err(|_| protocol("an IV that isn't 16 bytes"))?;
    cbc::Decryptor::<Aes128>::new((&**key).into(), iv.into())
        .decrypt_padded_vec::<Pkcs7>(data)
        .map(Zeroizing::new)
        .map_err(|_| protocol("a value that doesn't open with its key"))
}

/// What a request's body and an answer's travel in, under the login's shared secret.
#[derive(Serialize, Deserialize)]
pub(crate) struct Envelope {
    iv: String,
    data: String,
}

impl Envelope {
    pub(crate) fn seal(key: &Key, plain: &[u8]) -> Result<Envelope> {
        let iv = random()?;
        Ok(Envelope {
            iv: STANDARD.encode(iv),
            data: STANDARD.encode(aes_cbc_encrypt(key, &iv, plain)),
        })
    }

    pub(crate) fn open(&self, key: &Key) -> Result<Zeroizing<Vec<u8>>> {
        aes_cbc_decrypt(key, &decode(&self.iv)?, &decode(&self.data)?)
    }
}

/// The other side of [`unseal`] and [`zk_unlock`], which the owner's browser and the identity do.
#[cfg(test)]
pub(crate) mod sealing {
    use super::*;

    /// `data` sealed to the owner of `key`.
    pub(crate) fn seal(key: &PublicKey, data: &[u8]) -> Vec<u8> {
        let throwaway = Exchange::new().unwrap().0;
        let shared = agree(&throwaway, key, None, SEAL_INFO).unwrap();
        let mut sealed = vec![1, 0, 0, 0, 0];
        sealed.extend(throwaway.public_key().to_sec1_point(false).as_bytes());
        sealed.extend(gcm_seal(&shared, data));
        sealed
    }

    pub(crate) fn zk_lock(key: &Key, data: &[u8]) -> String {
        STANDARD.encode(gcm_seal(key, data))
    }

    fn gcm_seal(key: &Key, data: &[u8]) -> Vec<u8> {
        let iv = random::<12>().unwrap();
        let sealed = Aes128Gcm::new((&**key).into())
            .encrypt((&iv).into(), data)
            .unwrap();
        [iv.as_slice(), &sealed].concat()
    }

    /// The key a JWK holds, base64url as a sign-in sends it.
    pub(crate) fn public_key(jwk_base64url: &str) -> PublicKey {
        let json = URL_SAFE_NO_PAD.decode(jwk_base64url).unwrap();
        serde_json::from_slice::<Jwk>(&json).unwrap().point().unwrap()
    }

    impl WriteOnlyKey {
        pub(crate) fn public(&self) -> PublicKey {
            self.0.public_key()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_sides_derive_the_same_key() {
        let (ours, theirs) = (Exchange::new().unwrap(), Exchange::new().unwrap());
        let key = ours.derive(&theirs.public_jwk_base64url(), b"salt").unwrap();
        assert_eq!(key, theirs.derive(&ours.public_jwk_base64url(), b"salt").unwrap());
        assert_ne!(
            key,
            theirs.derive(&ours.public_jwk_base64url(), b"other").unwrap()
        );
    }

    /// odin-core's vector, sealed by the browser (`RecoveryPhraseTests.TheSharedSealVectorOpens`, js-lib
    /// `ZeroKnowledgeKeys.test.ts`).
    #[test]
    fn the_shared_seal_vector_opens() {
        let pkcs8 = decode(
            "MIG2AgEAMBAGByqGSM49AgEGBSuBBAAiBIGeMIGbAgEBBDAdIBNZdX4cc2HkbmyjAsYLgBCJOD4PKl+19MNegdIFHBNvBHXjKKPd1U43jVFC4W2hZANiAAQh7s8LrEkJbWspBmjbFT45ZclVZc9go3WGP86OB1nf16QB+2o3yNTYCg0YJ4Atpknyf0xxJGe5a/LTuILGNwlUaPDmFSyzZ4ALW18WutsGr8ItoW2/V6/fK5tpF8iT70k=",
        )
        .unwrap();
        let sealed = "AYGsbtYEJzx9/APLDFRU02ky+GZwV8b3H7z+kwGsq61keI1Spr1TwEe4xemX1gXqt4ebsODaFTM9CTX1ZzYz8AEOKmwRfyCxFiAYyUY9XK31wB7oShI/GiQX6RjUGj2KekD+/f9GXM+hXaDl9UqGteiAsqESPMoIVY4iVeGO3GC/P2Dy4Igq2MsVPmZeNSxogKR0ZeC+rPTMjyeOkbM=";
        let exchange = Exchange(SecretKey::from_pkcs8_der(&pkcs8).unwrap());
        assert_eq!(
            exchange.unseal(sealed).unwrap().as_slice(),
            b"correct horse battery staple"
        );
        assert!(Exchange::new().unwrap().unseal(sealed).is_err());
    }

    /// odin-core's vector of a locked value (`ZeroKnowledgeKeysTests.TheSharedVectorOpens`).
    #[test]
    fn the_shared_lock_vector_opens() {
        let key = key_of(&decode("+pL3zwkIcDcDpYKkLbVc4A==").unwrap()).unwrap();
        let locked = "ICEiIyQlJicoKSorjWGICGzIuJPS3SPnEBWvlaM3EZ0jd9msGp8vJrhDYXA=";
        assert_eq!(
            STANDARD.encode(zk_unlock(&key, locked).unwrap()),
            "EBESExQVFhcYGRobHB0eHw=="
        );
        assert_eq!(zk_unlock(&Key::default(), locked), Err(Error::SignInAgain));
    }

    #[test]
    fn an_envelope_opens_with_its_key_alone() {
        let key = Zeroizing::new(random().unwrap());
        let sealed = Envelope::seal(&key, br#"{"a":1}"#).unwrap();
        assert_eq!(sealed.open(&key).unwrap().as_slice(), br#"{"a":1}"#);
        // One wrong key in about 256 leaves valid padding, so it gives bytes, but others.
        let wrong = sealed.open(&Key::default());
        assert!(wrong.map_or(true, |bytes| bytes.as_slice() != br#"{"a":1}"#));
    }

    /// NIST SP 800-38A F.2.1 (CBC-AES128), first block.
    #[test]
    fn aes_cbc_matches_a_known_vector() {
        let bytes = |hex: &str| u128::from_str_radix(hex, 16).unwrap().to_be_bytes();
        let key = Zeroizing::new(bytes("2b7e151628aed2a6abf7158809cf4f3c"));
        let iv = bytes("000102030405060708090a0b0c0d0e0f");
        let plain = bytes("6bc1bee22e409f96e93d7e117393172a");
        let sealed = aes_cbc_encrypt(&key, &iv, &plain);
        assert_eq!(sealed[..16], bytes("7649abac8119b246cee98e9b12e9197d"));
        assert_eq!(aes_cbc_decrypt(&key, &iv, &sealed).unwrap().as_slice(), plain);
    }
}
