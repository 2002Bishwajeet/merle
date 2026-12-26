//! What a browser hands over of a passkey (docs/SECURITY-SERVER.md, AUTH-10): WebAuthn with ES256 keys, which every
//! passkey provider has. No attestation is asked for, as the owner's code says who adds a passkey.

use base64::Engine as _;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use ring::digest::{SHA256, digest};
use ring::signature::{ECDSA_P256_SHA256_ASN1, UnparsedPublicKey};
use serde::Deserialize;

const PRESENT: u8 = 1 << 0;
const VERIFIED: u8 = 1 << 2;
const HAS_KEY: u8 = 1 << 6;
/// The longest credential id WebAuthn allows.
const ID_MAX: usize = 1023;
/// A P-256 key for ES256 in COSE, which has one canonical form (CTAP 2, 6.5.6), around its x and its y.
const KEY_X: [u8; 10] = [0xa5, 0x01, 0x02, 0x03, 0x26, 0x20, 0x01, 0x21, 0x58, 0x20];
const KEY_Y: [u8; 3] = [0x22, 0x58, 0x20];

/// What a page got from the browser, each part in base64url.
#[derive(Deserialize)]
pub(super) struct Shown<'a> {
    /// The id of the passkey.
    id: &'a str,
    client: &'a str,
    authenticator: &'a str,
    /// Of a sign-in alone.
    #[serde(default)]
    signature: &'a str,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Ceremony {
    Add,
    SignIn,
}

/// What the browser says it asked the authenticator.
#[derive(Deserialize)]
struct ClientData {
    r#type: String,
    challenge: String,
    origin: String,
    #[serde(default, rename = "crossOrigin")]
    cross_origin: bool,
}

/// A passkey's answer that is for this server, and whose challenge and key are still to be checked.
pub(super) struct Answer {
    pub id: Vec<u8>,
    pub challenge: String,
    pub sign_count: u32,
    /// The key of a new passkey, an uncompressed point.
    pub new_key: Option<[u8; 65]>,
    signed: Vec<u8>,
    signature: Vec<u8>,
}

impl Answer {
    /// Whether the passkey with `public_key` gave this answer.
    pub(super) fn is_signed_by(&self, public_key: &[u8]) -> bool {
        UnparsedPublicKey::new(&ECDSA_P256_SHA256_ASN1, public_key)
            .verify(&self.signed, &self.signature)
            .is_ok()
    }
}

/// The server as passkeys know it.
pub(super) struct Party {
    /// Its name, without a port.
    pub id: String,
    origin: String,
    id_hash: Vec<u8>,
}

impl Party {
    pub(super) fn new(host: &str, origin: &str) -> Party {
        let id = host.split_once(':').map_or(host, |(name, _)| name).to_owned();
        Party {
            id_hash: digest(&SHA256, id.as_bytes()).as_ref().to_vec(),
            origin: origin.to_owned(),
            id,
        }
    }

    /// What `shown` answers, if a browser made it on this server's own page, with the owner verified.
    pub(super) fn read(&self, shown: &Shown, ceremony: Ceremony) -> Option<Answer> {
        let [id, client, mut signed, signature] =
            [shown.id, shown.client, shown.authenticator, shown.signature]
                .map(|part| BASE64_URL_SAFE_NO_PAD.decode(part).ok());
        let (id, client) = (id?, client?);
        let data: ClientData = serde_json::from_slice(&client).ok()?;
        let asked = match ceremony {
            Ceremony::Add => "webauthn.create",
            Ceremony::SignIn => "webauthn.get",
        };
        if data.r#type != asked || data.origin != self.origin || data.cross_origin {
            return None;
        }
        let (party, rest) = signed.as_deref()?.split_at_checked(32)?;
        let (&[flags, a, b, c, d], rest) = rest.split_first_chunk()?;
        if party != self.id_hash || flags & PRESENT == 0 || flags & VERIFIED == 0 {
            return None;
        }
        let new_key = match ceremony {
            Ceremony::Add if flags & HAS_KEY != 0 => Some(new_key(rest, &id)?),
            Ceremony::Add => return None,
            Ceremony::SignIn => None,
        };
        signed
            .as_mut()?
            .extend_from_slice(digest(&SHA256, &client).as_ref());
        Some(Answer {
            id,
            challenge: data.challenge,
            sign_count: u32::from_be_bytes([a, b, c, d]),
            new_key,
            signed: signed?,
            signature: signature?,
        })
    }
}

/// The key in `attested`, which follows the counter in what an authenticator says of the new passkey `id`.
fn new_key(attested: &[u8], id: &[u8]) -> Option<[u8; 65]> {
    let (_model, rest) = attested.split_at_checked(16)?;
    let (length, rest) = rest.split_first_chunk()?;
    let length = usize::from(u16::from_be_bytes(*length));
    let (named, key) = rest.split_at_checked(length)?;
    let (x, key) = key.strip_prefix(&KEY_X)?.split_first_chunk::<32>()?;
    let (y, _extensions) = key.strip_prefix(&KEY_Y)?.split_first_chunk::<32>()?;
    if named != id || !(1..=ID_MAX).contains(&length) {
        return None;
    }
    let mut point = [4; 65];
    point[1..33].copy_from_slice(x);
    point[33..].copy_from_slice(y);
    Some(point)
}
