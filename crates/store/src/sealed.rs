//! A server's secrets: the root key that systemd decrypts with the TPM2, and the store key and account
//! secrets sealed under it (ADR-0009, section 2).

use std::fmt;
use std::fs::File;
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce};
use engine::Secret;
use rusqlite::OptionalExtension;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::key::KEY_LEN;
use crate::{Error, Key, KeySource, PasswordError, Result, Store};

pub(crate) const ROOT_KEY: &str = "merle-root-key";
/// The same credential as systemd was given it, still encrypted.
pub(crate) const SEALED_ROOT_KEY: &str = "merle-root-key-sealed";
pub(crate) const SEAL_COMMAND: &str = "systemd-creds encrypt --with-key=host+tpm2 --name=merle-root-key";

/// What a credential sealed to the host key and the TPM2 for the whole system starts with
/// (`src/shared/creds-util.h` in systemd 262): `CRED_AES256_GCM_BY_HOST_AND_TPM2_HMAC`, `_WITH_PK`,
/// `_PINNED_SRK` and `_WITH_PK_PINNED_SRK`.
const HOST_AND_TPM2: [u128; 4] = [
    0x93a8_9409_4874_4490_90ca_f2fc_93ca_b553,
    0xaf49_50a8_4913_4eb1_a738_4630_4ff3_0c05,
    0x1414_2588_18a2_40cd_900b_ce86_2db5_c7b9,
    0xafbf_eaac_eb6a_4a37_9541_9d13_5c47_f37b,
];

#[cfg(any(test, feature = "testing"))]
const PINNED_SRK: u128 = HOST_AND_TPM2[2];

/// Writes the credentials systemd gives a server whose root key is `root` into `credentials`, for tests.
#[cfg(any(test, feature = "testing"))]
pub fn give_root_key(credentials: &Path, root: [u8; KEY_LEN]) {
    write_credentials(credentials, &root, PINNED_SRK);
}

/// As [`give_root_key`], with the encrypted copy sealed to the key `header` names.
#[cfg(any(test, feature = "testing"))]
fn write_credentials(credentials: &Path, root: &[u8], header: u128) {
    let encrypted = BASE64_STANDARD.encode([header.to_be_bytes().as_slice(), &[0x5a; 64]].concat());
    let (first, second) = encrypted.split_at(69);
    for (name, content) in [
        (ROOT_KEY, root),
        (SEALED_ROOT_KEY, format!("{first}\n{second}\n").as_bytes()),
    ] {
        std::fs::write(credentials.join(name), content).expect("the test's credentials can be written");
    }
}

const KEY_FILE: &str = "mail.keys";
/// The key file is this, its version, the sealed store key, and the SHA-256 of all before it, which
/// tells a damaged file from a wrong root key.
const KEY_FILE_MAGIC: &[u8] = b"merle-keys";
const KEY_FILE_VERSION: u8 = 1;
const CHECKSUM_LEN: usize = 32;
const NONCE_LEN: usize = 24;
/// The associated data of the store key.
const STORE_KEY: &str = "store-key";

/// The associated data of an account's password or refresh token.
fn account(login: &str) -> String {
    format!("account:{login}")
}

/// The key that seals every other secret of a server.
#[derive(Debug)]
pub(crate) struct RootKey(Key);

impl RootKey {
    /// The root key in `credentials`, the directory systemd decrypts a unit's credentials into. It is
    /// refused unless the encrypted copy beside it was sealed to this host and its TPM2.
    pub(crate) fn from_credentials(credentials: Option<&Path>) -> Result<RootKey> {
        let directory =
            credentials.ok_or_else(|| Error::Unavailable("systemd passed no credentials".into()))?;
        let unread = |error| Error::Unavailable(format!("{ROOT_KEY}: {error}"));
        let mut file = File::open(directory.join(ROOT_KEY)).map_err(unread)?;
        if !sealed_to_host_and_tpm2(&directory.join(SEALED_ROOT_KEY)) {
            return Err(Error::NotTpmBound);
        }
        let mut key = Key::from_bytes([0; KEY_LEN]);
        let whole = match file.read_exact(&mut key.0) {
            Ok(()) => file.read(&mut [0]).map_err(unread)? == 0,
            Err(error) if error.kind() == ErrorKind::UnexpectedEof => false,
            Err(error) => return Err(unread(error)),
        };
        if whole {
            Ok(RootKey(key))
        } else {
            Err(Error::Unavailable(format!("{ROOT_KEY} is not {KEY_LEN} bytes")))
        }
    }

    fn cipher(&self) -> XChaCha20Poly1305 {
        XChaCha20Poly1305::new((&self.0.0).into())
    }

    /// `secret` encrypted for `purpose` under a fresh nonce, which comes first.
    fn seal(&self, purpose: &str, secret: &[u8]) -> std::result::Result<Vec<u8>, String> {
        let mut nonce = [0; NONCE_LEN];
        getrandom::fill(&mut nonce).map_err(|error| error.to_string())?;
        let payload = Payload {
            msg: secret,
            aad: purpose.as_bytes(),
        };
        let encrypted = self
            .cipher()
            .encrypt(&XNonce::from(nonce), payload)
            .map_err(|error| error.to_string())?;
        Ok([nonce.as_slice(), &encrypted].concat())
    }

    /// What [`seal`](RootKey::seal) was given, or `None` if this isn't its key and `purpose`.
    fn unseal(&self, purpose: &str, sealed: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
        let (nonce, encrypted) = sealed.split_first_chunk::<NONCE_LEN>()?;
        let payload = Payload {
            msg: encrypted,
            aad: purpose.as_bytes(),
        };
        self.cipher()
            .decrypt(&XNonce::from(*nonce), payload)
            .ok()
            .map(Zeroizing::new)
    }
}

/// Whether the base64 credential at `path` names a system-scoped host and TPM2 key. It doesn't prove
/// that the root key came from this file, which only root could change.
fn sealed_to_host_and_tpm2(path: &Path) -> bool {
    let Ok(mut encoded) = std::fs::read(path) else {
        return false;
    };
    encoded.retain(|byte| !byte.is_ascii_whitespace());
    BASE64_STANDARD.decode(encoded).is_ok_and(|credential| {
        credential
            .first_chunk()
            .is_some_and(|id| HOST_AND_TPM2.contains(&u128::from_be_bytes(*id)))
    })
}

/// The store key in `mail.keys`, sealed under the root key.
pub(crate) struct KeyFile {
    path: PathBuf,
    root: RootKey,
}

impl KeyFile {
    pub(crate) fn beside(database: &Path, root: RootKey) -> KeyFile {
        KeyFile {
            path: database.with_file_name(KEY_FILE),
            root,
        }
    }

    pub(crate) fn into_root(self) -> RootKey {
        self.root
    }

    fn unwritten(&self, error: impl fmt::Display) -> Error {
        Error::Key(format!("{}: {error}", self.path.display()))
    }

    /// Writes the whole file or none of it, readable by its owner only, and never over another.
    fn write(&self, file: &[u8]) -> std::io::Result<()> {
        let directory = self.path.parent().unwrap_or(Path::new("."));
        let mut unfinished = tempfile::NamedTempFile::new_in(directory)?;
        unfinished.write_all(file)?;
        unfinished.as_file().sync_all()?;
        unfinished.persist_noclobber(&self.path)?;
        #[cfg(unix)]
        File::open(directory)?.sync_all()?;
        Ok(())
    }
}

impl KeySource for KeyFile {
    fn key(&self) -> Result<Key> {
        let file = std::fs::read(&self.path).map_err(|error| match error.kind() {
            ErrorKind::NotFound => Error::NoKeyFile(self.path.display().to_string()),
            _ => self.unwritten(error),
        })?;
        let key = self
            .root
            .unseal(STORE_KEY, sealed_store_key(&file)?)
            .ok_or(Error::WrongRootKey)?;
        key.as_slice()
            .try_into()
            .map(Key::from_bytes)
            .map_err(|_| Error::CorruptKeyFile("the store key in it has another length".into()))
    }

    fn new_key(&self) -> Result<Key> {
        match self.key() {
            Err(Error::NoKeyFile(_)) => {}
            kept => return kept,
        }
        let key = Key::generate()?;
        let sealed = self
            .root
            .seal(STORE_KEY, &key.0)
            .map_err(|error| self.unwritten(error))?;
        let mut file = [KEY_FILE_MAGIC, &[KEY_FILE_VERSION], &sealed].concat();
        file.extend(Sha256::digest(&file));
        self.write(&file).map_err(|error| self.unwritten(error))?;
        Ok(key)
    }
}

fn sealed_store_key(file: &[u8]) -> Result<&[u8]> {
    let corrupt = |why: &str| Error::CorruptKeyFile(why.to_owned());
    let (body, checksum) = file
        .split_last_chunk::<CHECKSUM_LEN>()
        .ok_or_else(|| corrupt("it is cut short"))?;
    if Sha256::digest(body).as_slice() != checksum {
        return Err(corrupt("its checksum is wrong"));
    }
    match body.strip_prefix(KEY_FILE_MAGIC) {
        Some([KEY_FILE_VERSION, sealed @ ..]) => Ok(sealed),
        Some([version, ..]) => Err(corrupt(&format!("this version can't read version {version}"))),
        _ => Err(corrupt("it is not a key file")),
    }
}

/// Account passwords and refresh tokens in the store's `credentials` table, each sealed again under
/// the root key.
pub(crate) struct Sealed {
    root: RootKey,
    store: Mutex<Store>,
}

impl Sealed {
    /// `store` is a connection of its own. Its writes reach the disk before they return, because the
    /// provider may refuse the refresh token that a lost one replaced.
    pub(crate) fn new(root: RootKey, store: Store) -> Result<Sealed> {
        store.conn.execute_batch("PRAGMA synchronous = FULL")?;
        Ok(Sealed {
            root,
            store: Mutex::new(store),
        })
    }

    pub(crate) fn get(&self, login: &str) -> std::result::Result<Option<Secret>, PasswordError> {
        let sealed: Option<Vec<u8>> = self
            .store()
            .conn
            .prepare_cached("SELECT sealed FROM credentials WHERE login = ?1")
            .and_then(|mut select| select.query_row([login], |row| row.get(0)).optional())
            .map_err(|error| PasswordError::Read(error.to_string()))?;
        let Some(sealed) = sealed else {
            return Ok(None);
        };
        let secret = self
            .root
            .unseal(&account(login), &sealed)
            .ok_or(PasswordError::Sealed)?;
        let secret = std::str::from_utf8(&secret).map_err(|_| PasswordError::Sealed)?;
        Ok(Some(secret.into()))
    }

    pub(crate) fn set(&self, login: &str, secret: &str) -> std::result::Result<(), PasswordError> {
        let sealed = self
            .root
            .seal(&account(login), secret.as_bytes())
            .map_err(PasswordError::Save)?;
        self.store()
            .conn
            .execute(
                "INSERT INTO credentials (login, sealed) VALUES (?1, ?2)
                 ON CONFLICT (login) DO UPDATE SET sealed = excluded.sealed",
                rusqlite::params![login, sealed],
            )
            .map(drop)
            .map_err(|error| PasswordError::Save(error.to_string()))
    }

    pub(crate) fn delete(&self, login: &str) -> std::result::Result<(), PasswordError> {
        self.store()
            .conn
            .execute("DELETE FROM credentials WHERE login = ?1", [login])
            .map(drop)
            .map_err(|error| PasswordError::Remove(error.to_string()))
    }

    fn store(&self) -> MutexGuard<'_, Store> {
        self.store.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
pub(crate) mod tests;
