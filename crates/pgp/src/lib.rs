//! OpenPGP for mail with rPGP: keys, reading PGP/MIME (RFC 3156) and inline PGP, writing
//! PGP/MIME, Autocrypt headers, and finding keys online (Web Key Directory, keys.openpgp.org).

mod autocrypt;
mod keys;
mod leading_zeros;
mod open;
mod protect;
#[cfg(feature = "testing")]
pub mod testing;
mod wkd;

pub use autocrypt::{autocrypt_header, autocrypt_key};
pub use keys::{
    Fingerprint, PublicKey, ReadOnlyKeys, SecretKeyStore, Unusable, export_secret_key, generate_key,
    has_passphrase, import_secret_key, own_encryption_key, own_signing_key, public_keys, set_expiry,
    timing_safe_keys,
};
pub use open::{EncryptedTo, MAX_PLAINTEXT, Opened, SignatureCheck, SignatureStatus, encrypted_to, open};
pub use protect::{Protection, protect};
pub use wkd::{HttpsKeys, KeyClient, find_key};

/// OpenPGP errors. Messages are owned strings so the enum crosses FFI unchanged (ADR-0005).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("OpenPGP: {0}")]
    Pgp(String),
    #[error("the message expands past {} bytes", open::MAX_PLAINTEXT)]
    TooLarge,
    #[error("none of our secret keys can decrypt this message")]
    NoDecryptionKey,
    #[error("no secret key for {0}")]
    NoSecretKey(String),
    #[error("no public key for {0}")]
    NoPublicKey(String),
    #[error("the key for {0} {1}")]
    UnusableKey(String, Unusable),
    #[error("the key {0} can't sign for itself: {1}")]
    CannotSignItself(String, String),
    #[error("a key has to expire in the future and within 136 years of when it was made")]
    BadExpiry,
    #[error("{0} is not a copy of the key {1}")]
    OtherKey(String, String),
    #[error("two copies of the key {0} are too large to merge")]
    KeyTooLarge(String),
    /// The key is kept with a secret subkey this copy lacks, and which would be gone with the mail only it opens.
    #[error("You already have a newer copy of this key.")]
    OlderCopy,
    #[error("key {0} cannot encrypt")]
    NoEncryptionSubkey(String),
    #[error("key store: {0}")]
    Store(String),
    #[error("key lookup: {0}")]
    Lookup(String),
}

pub type Result<T> = std::result::Result<T, Error>;

impl From<pgp::errors::Error> for Error {
    fn from(error: pgp::errors::Error) -> Self {
        Error::Pgp(error.to_string())
    }
}

impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        Error::Pgp(error.to_string())
    }
}
