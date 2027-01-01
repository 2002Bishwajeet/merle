use std::io::Read;

use mail_mime::{Attachment, ParsedMessage, Pgp, PgpPayload, html_to_text, parse, pgp_payload};
use pgp::composed::{CleartextSignedMessage, Deserializable, DetachedSignature, Esk, Message};
use pgp::crypto::hash::HashAlgorithm;
use pgp::packet::{PublicKeyEncryptedSessionKey, Signature};
use pgp::types::{KeyDetails, Password};

use crate::keys::{ended, names_issuer, secret_keys};
use crate::{Error, Fingerprint, PublicKey, Result, SecretKeyStore};

/// A received message with its OpenPGP protection removed and checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Opened {
    /// The decrypted content under the original envelope and List-Unsubscribe.
    pub message: ParsedMessage,
    pub encrypted: bool,
    /// Everyone it was encrypted to gets its key in a way a quantum computer isn't known to break, so none
    /// of the copies opens it.
    pub quantum_safe: bool,
    /// `None` when the message is not signed.
    pub signature: Option<SignatureCheck>,
    /// The signature covers the Subject shown: the signed content carries protected headers
    /// (RFC 9788) whose Subject is the message's.
    pub subject_signed: bool,
    /// The PGP/MIME entity `message` was read from: the decrypted one, or the signed part of a
    /// `multipart/signed` message. The part numbers of its attachments count within it. `None`
    /// when `message` is the raw message itself, or inline PGP.
    pub entity: Option<Vec<u8>>,
    /// The attachments beside an inline PGP block, which it neither signs nor encrypts, numbered
    /// in the raw message. They are kept out of `message` so none shows under its protection.
    pub unprotected_attachments: Vec<Attachment>,
}

impl Opened {
    fn unsigned(message: ParsedMessage, entity: Option<Vec<u8>>) -> Opened {
        Opened {
            message,
            encrypted: false,
            quantum_safe: false,
            signature: None,
            subject_signed: false,
            entity,
            unprotected_attachments: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignatureCheck {
    pub status: SignatureStatus,
    /// The signer's primary key when known; for an unknown key, the issuer fingerprint the
    /// signature names (which may be a subkey's), if any.
    pub signer: Option<Fingerprint>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignatureStatus {
    Valid,
    Invalid,
    /// None of the given public keys made the signature.
    UnknownKey,
    /// It matches, but its key or signing subkey is revoked: for good, or from a day before it was made.
    Revoked,
    /// It matches, but was made once its key or signing subkey had expired.
    Expired,
    /// It matches, but doesn't say when it was made, or its hash function no longer shows who made it.
    Uncheckable,
}

/// A signature block that does not parse, which anyone can send, so it never fails the message.
const UNREADABLE_SIGNATURE: SignatureCheck = SignatureCheck {
    status: SignatureStatus::Invalid,
    signer: None,
};

/// The largest decrypted or decompressed message [`open`] reads; a few KB of compressed data can
/// expand far past it.
pub const MAX_PLAINTEXT: usize = 32 * 1024 * 1024;

const MESSAGE_BEGIN: &str = "-----BEGIN PGP MESSAGE-----";
const MESSAGE_END: &str = "-----END PGP MESSAGE-----";
const SIGNED_BEGIN: &str = "-----BEGIN PGP SIGNED MESSAGE-----";
const SIGNED_END: &str = "-----END PGP SIGNATURE-----";

/// Decrypts and verifies a raw message protected with PGP/MIME or inline PGP, using the secret
/// keys in `store` and the senders' public keys in `keyring`. Unprotected messages come back
/// parsed, neither encrypted nor signed.
pub fn open(raw: &[u8], keyring: &[PublicKey], store: &dyn SecretKeyStore) -> Result<Opened> {
    let outer = parse(raw);
    let text = outer.text.as_deref().unwrap_or_default();
    let mut opened = match outer.pgp {
        Some(Pgp::MimeEncrypted | Pgp::MimeSigned) => open_mime(raw, keyring, store)?,
        Some(Pgp::InlineEncrypted) => {
            let block = armored_block(text, MESSAGE_BEGIN, MESSAGE_END)?;
            let read = read_message(block.as_bytes(), keyring, store)?;
            inline(
                &outer,
                String::from_utf8_lossy(&read.plain).into_owned(),
                (read.encrypted, read.quantum_safe),
                read.signature,
            )
        }
        Some(Pgp::InlineSigned) => {
            let (shown, check) = match clearsigned(text) {
                Ok(cleartext) => {
                    let signed = cleartext.signed_text();
                    let check = cleartext
                        .signatures()
                        .first()
                        .map_or(UNREADABLE_SIGNATURE, |sig| {
                            verify(sig, signed.as_bytes(), keyring)
                        });
                    (signed, check)
                }
                Err(_) => (text.to_owned(), UNREADABLE_SIGNATURE),
            };
            inline(&outer, shown, (false, false), Some(check))
        }
        None => Opened::unsigned(outer.clone(), None),
    };
    opened.subject_signed = opened.signature.is_some()
        && opened.message.protected_headers
        && opened.message.envelope.subject == outer.envelope.subject;
    opened.message.envelope = outer.envelope;
    opened.message.reply_to = outer.reply_to;
    opened.message.unsubscribe = outer.unsubscribe;
    Ok(opened)
}

/// Which keys a message is encrypted to, as far as it says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncryptedTo {
    /// Those of the given keys it names.
    pub keys: Vec<Fingerprint>,
    /// It hides one or more of its recipients, so any key may open it.
    pub hidden: bool,
}

/// Which of `keys` the raw message is encrypted to, read without opening it. `None` when it isn't encrypted with
/// OpenPGP, or says nothing that can be read. An armored block in its HTML counts too, which [`open`] leaves as it is
/// but another app can open.
pub fn encrypted_to(raw: &[u8], keys: &[PublicKey]) -> Option<EncryptedTo> {
    let outer = parse(raw);
    let data = if let Some(PgpPayload::Encrypted(data)) = pgp_payload(raw) {
        data
    } else {
        let texts = [outer.text, outer.html.as_deref().map(html_to_text)];
        let block = |text: &String| Some(armored_block(text, MESSAGE_BEGIN, MESSAGE_END).ok()?.to_owned());
        texts.iter().flatten().find_map(block)?.into_bytes()
    };
    let (message, _) = Message::from_reader(data.as_slice()).ok()?;
    let Message::Encrypted { esk, .. } = message else {
        return None;
    };
    let named = esk.iter().filter_map(|esk| match esk {
        Esk::PublicKeyEncryptedSessionKey(to) => Some(to),
        Esk::SymKeyEncryptedSessionKey(_) => None,
    });
    let (hidden, named): (Vec<_>, Vec<_>) = named.partition(|to| match to {
        PublicKeyEncryptedSessionKey::V3 { id, .. } => id.is_wildcard(),
        PublicKeyEncryptedSessionKey::V6 { fingerprint, .. } => fingerprint.is_none(),
        PublicKeyEncryptedSessionKey::Other { .. } => true,
    });
    let is_named = |PublicKey(key): &&PublicKey| {
        named.iter().any(|to| {
            to.match_identity(&key.primary_key)
                || key
                    .public_subkeys
                    .iter()
                    .any(|subkey| to.match_identity(&subkey.key))
        })
    };
    Some(EncryptedTo {
        keys: keys.iter().filter(is_named).map(PublicKey::fingerprint).collect(),
        hidden: !hidden.is_empty(),
    })
}

/// RFC 3156: a `multipart/encrypted` entity decrypts to another entity, which may itself be
/// `multipart/signed` (§6.1) or carry its signature inside the OpenPGP message (§6.2). A
/// decrypted entity that is `multipart/encrypted` again is shown as it is, not opened.
fn open_mime(raw: &[u8], keyring: &[PublicKey], store: &dyn SecretKeyStore) -> Result<Opened> {
    match pgp_payload(raw) {
        Some(PgpPayload::Encrypted(data)) => {
            let read = read_message(&data, keyring, store)?;
            let mut inner = verify_mime(pgp_payload(&read.plain), read.plain, keyring);
            inner.encrypted |= read.encrypted;
            inner.quantum_safe = read.quantum_safe;
            inner.signature = inner.signature.or(read.signature);
            Ok(inner)
        }
        Some(PgpPayload::Signed { content, signature }) => Ok(verify_signed(content, &signature, keyring)),
        _ => Ok(Opened::unsigned(parse(raw), None)),
    }
}

/// The decrypted `entity`, with its `multipart/signed` signature checked if it has one.
fn verify_mime(payload: Option<PgpPayload>, entity: Vec<u8>, keyring: &[PublicKey]) -> Opened {
    match payload {
        Some(PgpPayload::Signed { content, signature }) => verify_signed(content, &signature, keyring),
        _ => Opened::unsigned(parse(&entity), Some(entity)),
    }
}

fn verify_signed(content: Vec<u8>, signature: &[u8], keyring: &[PublicKey]) -> Opened {
    let check = match DetachedSignature::from_reader_single(signature) {
        Ok((detached, _)) => verify(&detached.signature, &content, keyring),
        Err(_) => UNREADABLE_SIGNATURE,
    };
    Opened {
        message: parse(&content),
        encrypted: false,
        quantum_safe: false,
        signature: Some(check),
        subject_signed: false,
        entity: Some(content),
        unprotected_attachments: Vec::new(),
    }
}

/// The message showing only `text` from the armored block: what surrounds the block, other
/// body parts and attachments included, is neither signed nor encrypted, so it must not appear
/// under the block's indicators. The attachments are listed apart, as unprotected.
fn inline(
    outer: &ParsedMessage,
    text: String,
    (encrypted, quantum_safe): (bool, bool),
    signature: Option<SignatureCheck>,
) -> Opened {
    Opened {
        message: ParsedMessage {
            text: Some(text),
            pgp: outer.pgp,
            ..ParsedMessage::default()
        },
        encrypted,
        quantum_safe,
        signature,
        subject_signed: false,
        entity: None,
        unprotected_attachments: outer.attachments.clone(),
    }
}

fn clearsigned(text: &str) -> Result<CleartextSignedMessage> {
    let block = armored_block(text, SIGNED_BEGIN, SIGNED_END)?;
    Ok(CleartextSignedMessage::from_string(block)?.0)
}

fn armored_block<'t>(text: &'t str, begin: &str, end: &str) -> Result<&'t str> {
    let start = text.find(begin);
    let block = start.and_then(|start| Some(&text[start..start + text[start..].find(end)? + end.len()]));
    block.ok_or_else(|| Error::Pgp(format!("no complete {begin} block")))
}

struct ReadMessage {
    plain: Vec<u8>,
    encrypted: bool,
    quantum_safe: bool,
    signature: Option<SignatureCheck>,
}

/// The plaintext of an OpenPGP message, armored or binary and encrypted or only signed, and the
/// check of the signature inside it, if any.
fn read_message(data: &[u8], keyring: &[PublicKey], store: &dyn SecretKeyStore) -> Result<ReadMessage> {
    let (mut message, _) = Message::from_reader(data)?;
    let encrypted = message.is_encrypted();
    let quantum_safe = quantum_safe(&message);
    let keys;
    let no_password = Password::empty();
    if encrypted {
        keys = secret_keys(store)?;
        message = message
            .decrypt_with_keys(vec![&no_password; keys.len()], keys.iter().collect())
            .map_err(|error| match error {
                pgp::errors::Error::MissingKey => Error::NoDecryptionKey,
                other => other.into(),
            })?;
    }
    if message.is_compressed() {
        message = message.decompress()?;
    }
    let mut plain = Vec::new();
    message
        .by_ref()
        .take(MAX_PLAINTEXT as u64 + 1)
        .read_to_end(&mut plain)?;
    if plain.len() > MAX_PLAINTEXT {
        return Err(Error::TooLarge);
    }
    let signature = match &message {
        Message::Signed { reader, .. } => reader.signature(0)?.map(|sig| verify(sig, &plain, keyring)),
        _ => None,
    };
    Ok(ReadMessage {
        plain,
        encrypted,
        quantum_safe,
        signature,
    })
}

fn quantum_safe(message: &Message<'_>) -> bool {
    let Message::Encrypted { esk, .. } = message else {
        return false;
    };
    !esk.is_empty()
        && esk.iter().all(|esk| match esk {
            Esk::PublicKeyEncryptedSessionKey(esk) => esk.algorithm().is_ok_and(|kind| kind.is_pqc()),
            Esk::SymKeyEncryptedSessionKey(_) => false,
        })
}

/// Checks `signature` over `data` against the key in `keyring` that its issuer names.
fn verify(signature: &Signature, data: &[u8], keyring: &[PublicKey]) -> SignatureCheck {
    for PublicKey(key) in keyring {
        let (subkey, matches) = if names_issuer(signature, &key.primary_key) {
            (None, signature.verify(&key.primary_key, data).is_ok())
        } else {
            let mut subkeys = key.public_subkeys.iter();
            let Some(subkey) = subkeys.find(|subkey| names_issuer(signature, &subkey.key)) else {
                continue;
            };
            (Some(subkey), signature.verify(&subkey.key, data).is_ok())
        };
        let status = match signature.created() {
            _ if !matches => SignatureStatus::Invalid,
            Some(made) if !is_weak(signature) => ended(key, subkey, made).unwrap_or(SignatureStatus::Valid),
            _ => SignatureStatus::Uncheckable,
        };
        return SignatureCheck {
            status,
            signer: Some(key.fingerprint().into()),
        };
    }
    SignatureCheck {
        status: SignatureStatus::UnknownKey,
        signer: signature
            .issuer_fingerprint()
            .first()
            .map(|fingerprint| (*fingerprint).clone().into()),
    }
}

/// Whether `signature` uses a hash function that RFC 9580 §9.5 no longer lets vouch for anything.
fn is_weak(signature: &Signature) -> bool {
    matches!(
        signature.hash_alg(),
        Some(HashAlgorithm::Md5 | HashAlgorithm::Sha1 | HashAlgorithm::Ripemd160)
    )
}
