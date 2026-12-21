//! S/MIME for mail (RFC 8551) with the RustCrypto CMS and X.509 crates: verifying and decrypting
//! received mail, signing and encrypting outgoing mail, PKCS#12 import, and checking signers'
//! certificates against the system's trusted roots.

mod ber;
mod cert;
mod open;
mod protect;
#[cfg(feature = "testing")]
pub mod testing;

pub use cert::{Certificate, Distrust, Identity, system_roots, validate};
pub use open::{Opened, SignatureCheck, SignatureStatus, open};
pub use protect::{Protection, protect};

/// S/MIME errors. Messages are owned strings so the enum crosses FFI unchanged (ADR-0005).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("S/MIME: {0}")]
    Malformed(String),
    #[error("S/MIME: unsupported {0}")]
    Unsupported(String),
    #[error("none of your certificates opens this message")]
    NoDecryptionKey,
    #[error("no certificate for {0}")]
    NoCertificate(String),
    #[error("PKCS#12: {0}")]
    Pkcs12(String),
    #[error("the file holds no private key")]
    NoPrivateKey,
    #[error("the file holds no certificate for its private key")]
    NoCertificateForKey,
}

pub type Result<T> = std::result::Result<T, Error>;

impl From<der::Error> for Error {
    fn from(error: der::Error) -> Self {
        Error::Malformed(error.to_string())
    }
}

impl From<cms::builder::Error> for Error {
    fn from(error: cms::builder::Error) -> Self {
        Error::Malformed(error.to_string())
    }
}
