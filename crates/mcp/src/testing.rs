//! What tests sign in with, in place of a browser and an OAuth client: a passkey in software, and a PKCE challenge.

use base64::Engine as _;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use ring::digest::{SHA256, digest};
use ring::rand::SystemRandom;
use ring::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, KeyPair as _};
use serde_json::{Value, json};

const PRESENT: u8 = 1 << 0;
const VERIFIED: u8 = 1 << 2;
const HAS_KEY: u8 = 1 << 6;

/// The PKCE challenge of a client's `verifier`.
pub fn challenge(verifier: &str) -> String {
    BASE64_URL_SAFE_NO_PAD.encode(digest(&SHA256, verifier.as_bytes()))
}

pub struct Passkey {
    key: EcdsaKeyPair,
    pub id: Vec<u8>,
    /// How often it signed.
    pub count: u32,
}

/// What a browser asks a passkey, and what it says about that.
#[derive(Clone)]
pub struct Asked<'a> {
    pub kind: &'a str,
    pub challenge: &'a str,
    pub origin: &'a str,
    pub party: &'a str,
    pub is_verified: bool,
}

impl<'a> Asked<'a> {
    pub fn to_add(origin: &'a str, party: &'a str, challenge: &'a str) -> Asked<'a> {
        Asked {
            kind: "webauthn.create",
            challenge,
            origin,
            party,
            is_verified: true,
        }
    }

    pub fn to_sign_in(origin: &'a str, party: &'a str, challenge: &'a str) -> Asked<'a> {
        Asked {
            kind: "webauthn.get",
            ..Asked::to_add(origin, party, challenge)
        }
    }

    fn client_data(&self) -> String {
        json!({ "type": self.kind, "challenge": self.challenge, "origin": self.origin }).to_string()
    }

    fn authenticator_data(&self, flags: u8, count: u32) -> Vec<u8> {
        let verified = if self.is_verified { VERIFIED } else { 0 };
        let mut data = digest(&SHA256, self.party.as_bytes()).as_ref().to_vec();
        data.push(PRESENT | verified | flags);
        data.extend(count.to_be_bytes());
        data
    }
}

impl Passkey {
    #[expect(clippy::new_without_default, reason = "each one is another")]
    pub fn new() -> Passkey {
        let (random, algorithm) = (SystemRandom::new(), &ECDSA_P256_SHA256_ASN1_SIGNING);
        let made = EcdsaKeyPair::generate_pkcs8(algorithm, &random).expect("ring makes P-256 keys");
        let key = EcdsaKeyPair::from_pkcs8(algorithm, made.as_ref(), &random).expect("ring made it");
        Passkey {
            id: digest(&SHA256, key.public_key().as_ref()).as_ref()[..16].to_vec(),
            key,
            count: 0,
        }
    }

    /// What a page hands over of this passkey when it is new.
    pub fn add(&self, asked: &Asked) -> Value {
        let mut data = asked.authenticator_data(HAS_KEY, self.count);
        data.extend([0; 16]);
        data.extend([0, 16]);
        data.extend(&self.id);
        let (x, y) = self.key.public_key().as_ref()[1..].split_at(32);
        data.extend([0xa5, 0x01, 0x02, 0x03, 0x26, 0x20, 0x01, 0x21, 0x58, 0x20]);
        data.extend(x);
        data.extend([0x22, 0x58, 0x20]);
        data.extend(y);
        self.shown(asked, &data, None)
    }

    /// What a page hands over of a sign-in with this passkey.
    pub fn sign_in(&mut self, asked: &Asked) -> Value {
        self.count += 1;
        let data = asked.authenticator_data(0, self.count);
        let mut signed = data.clone();
        signed.extend(digest(&SHA256, asked.client_data().as_bytes()).as_ref());
        let signature = self.key.sign(&SystemRandom::new(), &signed).expect("ring signs");
        self.shown(asked, &data, Some(signature.as_ref()))
    }

    fn shown(&self, asked: &Asked, data: &[u8], signature: Option<&[u8]>) -> Value {
        json!({
            "id": BASE64_URL_SAFE_NO_PAD.encode(&self.id),
            "client": BASE64_URL_SAFE_NO_PAD.encode(asked.client_data()),
            "authenticator": BASE64_URL_SAFE_NO_PAD.encode(data),
            "signature": BASE64_URL_SAFE_NO_PAD.encode(signature.unwrap_or_default()),
        })
    }
}
