//! A server's secrets: the root key that systemd decrypts with the TPM2 or the owner's passphrase unwraps, and
//! the store key, account secrets and private keys sealed under it (ADR-0009, section 2).

use std::borrow::Cow;
use std::fmt;
use std::fs::File;
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::SystemTime;

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce};
use engine::Secret;
use rusqlite::{Connection, OptionalExtension, Row, params};
use sha2::{Digest, Sha256};
use tempfile::{NamedTempFile, PersistError};
use zeroize::Zeroizing;

use crate::grants::revoke_all;
use crate::key::KEY_LEN;
use crate::passphrase::{WRAPPED_LEN, Wrapped};
use crate::{
    AskPassphrase, Error, Key, KeySource, Passphrase, PasswordError, Result, Store, holds_mail, opening,
};

pub(crate) const ROOT_KEY: &str = "merle-root-key";
/// The same credential as systemd was given it, still encrypted.
pub(crate) const SEALED_ROOT_KEY: &str = "merle-root-key-sealed";
/// What seals a root key, read from the file named next, into the one named after it. Only root can.
pub const SEAL_COMMAND: &str = "systemd-creds encrypt --with-key=host+tpm2 --name=merle-root-key";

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
const KEY_FILE_MAGIC: &[u8] = b"merle-keys";
/// A key file with the store key alone.
const KEY_FILE_VERSION: u8 = 1;
/// A key file with more after the store key: each a letter that names it and then the thing itself.
const KEY_FILE_VERSION_WITH_MORE: u8 = 2;
const SUCCESSOR_FOLLOWS: u8 = b's';
const WRAPPED_FOLLOWS: u8 = b'p';
const CHECKSUM_LEN: usize = 32;
const NONCE_LEN: usize = 24;
const TAG_LEN: usize = 16;
pub(crate) const SEALED_KEY_LEN: usize = NONCE_LEN + KEY_LEN + TAG_LEN;
/// A key under another key.
pub(crate) type SealedKey = [u8; SEALED_KEY_LEN];
/// The associated data of the store key.
const STORE_KEY: &str = "store-key";
/// The associated data of a root key sealed under the one it replaced.
const SUCCESSOR: &str = "root-key-successor";

/// A table whose rows hold a secret each under the root key.
pub(crate) struct Table {
    name: &'static str,
    /// The column that tells the rows apart.
    id: &'static str,
    /// The column with the secret.
    secret: &'static str,
    /// What the associated data of a row starts with, before its id.
    purpose: &'static str,
}

/// Account passwords and refresh tokens.
const CREDENTIALS: Table = Table {
    name: "credentials",
    id: "login",
    secret: "sealed",
    purpose: "account",
};
pub(crate) const SECRET_KEYS: Table = Table {
    name: "secret_keys",
    id: "fingerprint",
    secret: "key",
    purpose: "openpgp",
};
pub(crate) const SMIME_KEYS: Table = Table {
    name: "smime_identities",
    id: "fingerprint",
    secret: "key",
    purpose: "smime",
};

impl Table {
    /// The associated data of the row `id`.
    fn row(&self, id: &str) -> String {
        format!("{}:{id}", self.purpose)
    }

    /// The id and the secret column of the rows that `condition` picks.
    fn rows(&self, conn: &Connection, condition: &str) -> Result<Vec<(String, Zeroizing<Vec<u8>>)>> {
        let Table { name, id, secret, .. } = self;
        let mut select = conn.prepare(&format!("SELECT {id}, {secret} FROM {name} {condition}"))?;
        let rows = select.query_map([], |row| Ok((row.get(0)?, Zeroizing::new(row.get(1)?))))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The private `key` as the row `fingerprint` is to hold it, and whether that is sealed: it is on a server,
    /// whose root key is in `root`. Call it inside the write transaction.
    pub(crate) fn kept<'k>(
        &self,
        root: Option<&KeyFile>,
        fingerprint: &str,
        key: &'k [u8],
    ) -> Result<(Cow<'k, [u8]>, bool)> {
        let Some(keys) = root else {
            return Ok((key.into(), false));
        };
        keys.check_not_replaced()?;
        let sealed = keys.root.0.seal(&self.row(fingerprint), key);
        Ok((sealed.map_err(Error::Key)?.into(), true))
    }

    /// The private key in `row`, which has the fingerprint, the key and whether it is sealed. An unsealed key on
    /// a server is refused like one that doesn't open.
    pub(crate) fn opened(&self, root: Option<&KeyFile>, row: &Row) -> Result<Zeroizing<Vec<u8>>> {
        let fingerprint: String = row.get(0)?;
        let key: Zeroizing<Vec<u8>> = Zeroizing::new(row.get(1)?);
        match (root, row.get(2)?) {
            (None, false) => Some(key),
            (Some(keys), true) => keys.root.0.unseal(&self.row(&fingerprint), &key),
            _ => None,
        }
        .ok_or(Error::SealedPrivateKey(fingerprint))
    }
}

/// The key that seals every other secret of a server.
#[derive(Debug)]
pub(crate) struct RootKey(pub(crate) Key);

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
}

impl Key {
    fn cipher(&self) -> XChaCha20Poly1305 {
        XChaCha20Poly1305::new((&self.0).into())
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

    /// What [`seal`](Key::seal) was given, or `None` if this isn't its key and `purpose`.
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

    pub(crate) fn seal_key(&self, purpose: &str, key: &Key) -> Result<SealedKey> {
        let sealed = self.seal(purpose, &key.0).map_err(Error::Key)?;
        sealed
            .try_into()
            .map_err(|_| Error::Key("a sealed key has another length".into()))
    }

    pub(crate) fn unseal_key(&self, purpose: &str, sealed: &SealedKey) -> Option<Key> {
        let key = self.unseal(purpose, sealed)?;
        key.as_slice().try_into().ok().map(Key::from_bytes)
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

/// `body` after `magic` and `version`, and then the SHA-256 of it all, which tells a damaged file from a
/// wrong key.
pub(crate) fn framed(magic: &[u8], version: u8, body: &[u8]) -> Vec<u8> {
    let mut file = [magic, &[version], body].concat();
    file.extend(Sha256::digest(&file));
    file
}

/// The version and the body of what [`framed`] made, or why it isn't that.
pub(crate) fn unframed<'a>(
    magic: &[u8],
    file: &'a [u8],
) -> std::result::Result<(u8, &'a [u8]), &'static str> {
    let (body, checksum) = file.split_last_chunk::<CHECKSUM_LEN>().ok_or("it is cut short")?;
    if Sha256::digest(body).as_slice() != checksum {
        return Err("its checksum is wrong");
    }
    match body.strip_prefix(magic) {
        Some([version, body @ ..]) => Ok((*version, body)),
        _ => Err("it is another kind of file"),
    }
}

/// What `mail.keys` holds: ciphertext, and what it takes to try a passphrase on it.
struct Keys {
    /// Under the root key.
    store_key: SealedKey,
    /// The root key under the one it replaced, which may be all the server has after a rotation: until systemd
    /// passes the new one, or while the rotation isn't finished.
    successor: Option<SealedKey>,
    /// The root key under the owner's passphrase.
    wrapped: Option<Wrapped>,
}

impl Keys {
    fn read(path: &Path) -> Result<Keys> {
        let file = std::fs::read(path).map_err(|error| match error.kind() {
            ErrorKind::NotFound => Error::NoKeyFile(path.display().to_string()),
            _ => Error::Key(format!("{}: {error}", path.display())),
        })?;
        let corrupt = |why: &str| Error::CorruptKeyFile(why.to_owned());
        let (version, body) = unframed(KEY_FILE_MAGIC, &file).map_err(corrupt)?;
        if !matches!(version, KEY_FILE_VERSION | KEY_FILE_VERSION_WITH_MORE) {
            return Err(corrupt(&format!("this version can't read version {version}")));
        }
        Keys::parse(body).ok_or_else(|| corrupt("a key in it has another length"))
    }

    fn parse(body: &[u8]) -> Option<Keys> {
        let (store_key, mut rest) = body.split_first_chunk()?;
        let mut keys = Keys {
            store_key: *store_key,
            successor: None,
            wrapped: None,
        };
        while let Some((what, more)) = rest.split_first() {
            rest = match *what {
                SUCCESSOR_FOLLOWS => {
                    let (successor, rest) = more.split_first_chunk()?;
                    keys.successor = Some(*successor);
                    rest
                }
                WRAPPED_FOLLOWS => {
                    let (wrapped, rest) = more.split_first_chunk::<WRAPPED_LEN>()?;
                    keys.wrapped = Some(Wrapped::from_bytes(wrapped)?);
                    rest
                }
                _ => return None,
            };
        }
        Some(keys)
    }

    fn to_file(&self) -> Vec<u8> {
        let mut body = self.store_key.to_vec();
        if let Some(successor) = &self.successor {
            body.push(SUCCESSOR_FOLLOWS);
            body.extend(successor);
        }
        if let Some(wrapped) = &self.wrapped {
            body.push(WRAPPED_FOLLOWS);
            body.extend(wrapped.to_bytes());
        }
        let version = match body.len() {
            SEALED_KEY_LEN => KEY_FILE_VERSION,
            _ => KEY_FILE_VERSION_WITH_MORE,
        };
        framed(KEY_FILE_MAGIC, version, &body)
    }

    /// Writes the whole file or none of it, readable by its owner only, and never over another.
    fn create(&self, path: &Path) -> Result<()> {
        self.write(path, |unfinished| unfinished.persist_noclobber(path))
    }

    /// Writes these in place of the file at `path`, which stays whole until they are safe on the disk.
    fn replace(&self, path: &Path) -> Result<()> {
        self.write(path, |unfinished| unfinished.persist(path))
    }

    fn write(
        &self,
        path: &Path,
        persist: impl FnOnce(NamedTempFile) -> std::result::Result<File, PersistError>,
    ) -> Result<()> {
        let directory = path.parent().unwrap_or(Path::new("."));
        let written = || {
            let mut unfinished = NamedTempFile::new_in(directory)?;
            unfinished.write_all(&self.to_file())?;
            unfinished.as_file().sync_all()?;
            may_crash();
            persist(unfinished)?;
            #[cfg(unix)]
            File::open(directory)?.sync_all()?;
            may_crash();
            Ok(())
        };
        written().map_err(|error: std::io::Error| Error::Key(format!("{}: {error}", path.display())))
    }
}

const UNLOCKED: &str = "the passphrase unlocked the profile";

/// Puts `message`, which names no secret or address, in the journal when stderr doesn't go there, as
/// with a command typed at a terminal (docs/SECURITY-SERVER.md, LOG-5).
#[cfg(target_os = "linux")]
pub fn to_journal(priority: u8, message: &str) {
    use std::os::fd::AsFd as _;
    use std::os::unix::fs::MetadataExt as _;
    use std::os::unix::net::UnixDatagram;

    // What systemd names the journal's stream, as `device:inode`.
    let stderr_is_journal = std::env::var("JOURNAL_STREAM").is_ok_and(|stream| {
        std::io::stderr()
            .as_fd()
            .try_clone_to_owned()
            .and_then(|stderr| File::from(stderr).metadata())
            .is_ok_and(|file| stream == format!("{}:{}", file.dev(), file.ino()))
    });
    #[cfg(any(test, feature = "testing"))]
    let socket = std::env::var_os("MERLE_TEST_JOURNAL").map(PathBuf::from);
    #[cfg(not(any(test, feature = "testing")))]
    let socket = Some(PathBuf::from("/run/systemd/journal/socket"));
    let Some(socket) = socket.filter(|_| !stderr_is_journal) else {
        return;
    };
    let entry = format!("PRIORITY={priority}\nSYSLOG_IDENTIFIER=merle-server\nMESSAGE={message}\n");
    let sent = UnixDatagram::unbound().and_then(|journal| journal.send_to(entry.as_bytes(), socket));
    if let Err(error) = sent {
        log::warn!("the journal didn't get a line: {error}");
    }
}

#[cfg(not(target_os = "linux"))]
pub fn to_journal(_priority: u8, _message: &str) {}

/// The key file beside a store, and the root key a server was started with.
pub(crate) struct KeyFile {
    pub(crate) database: PathBuf,
    root: RootKey,
    /// What the owner typed for `root`, where a passphrase unlocks the profile.
    passphrase: Option<Secret>,
}

impl KeyFile {
    pub(crate) fn beside(database: PathBuf, root: RootKey) -> KeyFile {
        KeyFile {
            database,
            root,
            passphrase: None,
        }
    }

    /// The key file that the owner's passphrase opens, or with `create` the one of a profile that doesn't
    /// exist yet, whose root key and passphrase are made now.
    pub(crate) fn unlock(database: PathBuf, ask: AskPassphrase, create: bool) -> Result<KeyFile> {
        let path = database.with_file_name(KEY_FILE);
        let (root, passphrase) = match Keys::read(&path) {
            Ok(keys) => {
                let wrapped = keys.wrapped.ok_or(Error::NoPassphrase)?;
                let passphrase = ask(Passphrase::Unlock)?;
                let root = wrapped.open(&passphrase).inspect_err(|error| {
                    to_journal(4, &format!("the profile was not unlocked: {error}"));
                })?;
                log::info!("{UNLOCKED}");
                to_journal(6, UNLOCKED);
                (root, passphrase)
            }
            Err(Error::NoKeyFile(_)) if !create && !database.exists() => {
                return Err(Error::NoProfile(database.display().to_string()));
            }
            Err(Error::NoKeyFile(_)) if create && !holds_mail(&database) => {
                (RootKey(Key::generate()?), ask(Passphrase::New)?)
            }
            Err(error) => return Err(error),
        };
        Ok(KeyFile {
            database,
            root,
            passphrase: Some(passphrase),
        })
    }

    fn path(&self) -> PathBuf {
        self.database.with_file_name(KEY_FILE)
    }

    /// The store key in `keys`, and the root key it is under when that has replaced ours.
    fn open(&self, keys: &Keys) -> Result<(Key, Option<RootKey>)> {
        if let Some(store_key) = self.root.0.unseal_key(STORE_KEY, &keys.store_key) {
            return Ok((store_key, None));
        }
        let successor = keys
            .successor
            .as_ref()
            .and_then(|successor| self.root.0.unseal_key(SUCCESSOR, successor))
            .ok_or(Error::WrongRootKey)?;
        let store_key = successor
            .unseal_key(STORE_KEY, &keys.store_key)
            .ok_or_else(|| Error::CorruptKeyFile("its two keys don't belong together".into()))?;
        Ok((store_key, Some(RootKey(successor))))
    }

    /// Whether a rotation replaced the root key the server was started with.
    pub(crate) fn was_replaced(&self) -> Result<bool> {
        Ok(self.open(&Keys::read(&self.path())?)?.1.is_some())
    }

    /// Fails if a row sealed under our root key now would stay under it. A rotation changes the key file before
    /// the rows, so a row that is written in the transaction this is called in is still resealed by it.
    fn check_not_replaced(&self) -> Result<()> {
        match self.was_replaced() {
            Ok(false) => Ok(()),
            Ok(true) | Err(Error::WrongRootKey) => Err(Error::RootKeyReplaced),
            Err(error) => Err(error),
        }
    }

    /// `store_key` with the root key that the rows of its store are under: `successor`, or else ours.
    fn with_root(&self, mut store_key: Key, successor: Option<RootKey>) -> Key {
        let root = successor.unwrap_or_else(|| RootKey(self.root.0.clone()));
        store_key.1 = Some(Arc::new(KeyFile::beside(self.database.clone(), root)));
        store_key
    }

    /// Fails unless the root key is one that opens the profile, or there is no profile yet.
    pub(crate) fn check(&self) -> Result<()> {
        match self.key() {
            Err(Error::NoKeyFile(_)) if !holds_mail(&self.database) => Ok(()),
            checked => checked.map(drop),
        }
    }

    /// Has the passphrase of `wrapped`, which holds our root key, unlock the profile from now on.
    pub(crate) fn unlock_with(&self, wrapped: Wrapped) -> Result<()> {
        let _opening = opening(&self.database)?;
        let keys = Keys::read(&self.path())?;
        if self.open(&keys)?.1.is_some() {
            return Err(Error::WrongRootKey);
        }
        let wrapped = Some(wrapped);
        Keys { wrapped, ..keys }.replace(&self.path())
    }
}

impl KeySource for KeyFile {
    fn key(&self) -> Result<Key> {
        let (store_key, successor) = self.open(&Keys::read(&self.path())?)?;
        Ok(self.with_root(store_key, successor))
    }

    fn new_key(&self) -> Result<Key> {
        match self.key() {
            Err(Error::NoKeyFile(_)) => {}
            kept => return kept,
        }
        let key = Key::generate()?;
        let wrap = |passphrase| Wrapped::wrap(&self.root, passphrase);
        let keys = Keys {
            store_key: self.root.0.seal_key(STORE_KEY, &key)?,
            successor: None,
            wrapped: self.passphrase.as_ref().map(wrap).transpose()?,
        };
        keys.create(&self.path())?;
        Ok(self.with_root(key, None))
    }
}

/// Ends the process where a test asks for it, as a crash or a power cut would: at the point of this many that
/// `MERLE_TEST_CRASH_AT` says.
#[cfg(any(test, feature = "testing"))]
fn may_crash() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    static PASSED: AtomicUsize = AtomicUsize::new(0);
    let Some(at) = std::env::var_os("MERLE_TEST_CRASH_AT") else {
        return;
    };
    let passed = PASSED.fetch_add(1, Ordering::SeqCst) + 1;
    if at.to_str() == Some(&passed.to_string()) {
        std::process::abort();
    }
}

#[cfg(not(any(test, feature = "testing")))]
fn may_crash() {}

/// Account passwords and refresh tokens in the store's `credentials` table, each sealed again under
/// the root key. Making it leaves the private keys in the store sealed too.
pub(crate) struct Sealed {
    keys: KeyFile,
    store: Mutex<Store>,
}

impl Sealed {
    /// `store` is a connection of its own. Its writes reach the disk before they return, because the
    /// provider may refuse the refresh token that a lost one replaced.
    pub(crate) fn new(keys: KeyFile, store: Store) -> Result<Sealed> {
        store.conn.execute_batch("PRAGMA synchronous = FULL")?;
        let mut sealed = Sealed {
            keys,
            store: Mutex::new(store),
        };
        sealed.settle()?;
        Ok(sealed)
    }

    pub(crate) fn root(&self) -> &RootKey {
        &self.keys.root
    }

    /// Puts the store key and every secret under a new root key. The key file changes first, and holds the new
    /// key under the old one, so the old one opens everything until the new one is used.
    pub(crate) fn rotate(&mut self) -> Result<()> {
        let (path, root) = (self.keys.path(), RootKey(Key::generate()?));
        {
            let _opening = opening(&self.keys.database)?;
            let keys = Keys::read(&path)?;
            let (store_key, None) = self.keys.open(&keys)? else {
                return Err(Error::WrongRootKey);
            };
            let rotated = Keys {
                store_key: root.0.seal_key(STORE_KEY, &store_key)?,
                successor: Some(self.keys.root.0.seal_key(SUCCESSOR, &root.0)?),
                wrapped: keys.wrapped.filter(|_| self.keys.passphrase.is_some()),
            };
            rotated.replace(&path)?;
        }
        self.settle()
    }

    /// Finishes a rotation: one that has only changed the key file, or one whose new root key is now in use,
    /// so that the old one opens nothing any more. Then seals the private keys that an older version kept.
    fn settle(&mut self) -> Result<()> {
        let path = self.keys.path();
        let _opening = opening(&self.keys.database)?;
        let keys = Keys::read(&path)?;
        match (self.keys.open(&keys)?.1, &keys.successor) {
            (Some(root), _) => {
                self.reseal(&root)?;
                self.keys.root = root;
                if let Some(passphrase) = &self.keys.passphrase {
                    let wrapped = Some(Wrapped::wrap(&self.keys.root, passphrase)?);
                    let settled = Keys {
                        successor: None,
                        wrapped,
                        ..keys
                    };
                    settled.replace(&path)?;
                }
            }
            (None, Some(_)) => Keys {
                successor: None,
                ..keys
            }
            .replace(&path)?,
            (None, None) => {}
        }
        self.seal_private_keys()
    }

    /// Seals every private key that isn't yet, or none of them, and leaves no copy of one in the files.
    /// SQLCipher overwrites what it deletes, so only the write-ahead log is left to empty.
    fn seal_private_keys(&self) -> Result<()> {
        let mut store = self.store();
        let changes = store.write()?;
        let mut found = false;
        for table in [&SECRET_KEYS, &SMIME_KEYS] {
            for (id, key) in table.rows(&changes, "WHERE NOT sealed")? {
                found = true;
                let sealed = self.root().0.seal(&table.row(&id), &key).map_err(Error::Key)?;
                let update = format!(
                    "UPDATE {} SET {} = ?2, sealed = 1 WHERE {} = ?1",
                    table.name, table.secret, table.id
                );
                changes.execute(&update, params![id, sealed])?;
                may_crash();
            }
        }
        changes.commit()?;
        if found {
            may_crash();
        }
        // At every start, as one that was cut short leaves the log. It gives way to another connection that is
        // busy, and then the next start does it.
        store
            .conn
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
        Ok(())
    }

    /// Seals every row that is under our root key under `root` instead, or none of them. Agents' tokens can't be
    /// hashed again, so they are revoked.
    fn reseal(&self, root: &RootKey) -> Result<()> {
        let mut store = self.store();
        let changes = store.write()?;
        for table in [&CREDENTIALS, &SECRET_KEYS, &SMIME_KEYS] {
            for (id, sealed) in table.rows(&changes, "")? {
                let purpose = table.row(&id);
                if let Some(secret) = self.root().0.unseal(&purpose, &sealed) {
                    let sealed = root.0.seal(&purpose, &secret).map_err(Error::Key)?;
                    let update = format!(
                        "UPDATE {} SET {} = ?2 WHERE {} = ?1",
                        table.name, table.secret, table.id
                    );
                    changes.execute(&update, params![id, sealed])?;
                }
            }
        }
        revoke_all(&changes, SystemTime::now())?;
        may_crash();
        changes.commit()?;
        may_crash();
        Ok(())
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
            .root()
            .0
            .unseal(&CREDENTIALS.row(login), &sealed)
            .ok_or(PasswordError::Sealed)?;
        let secret = std::str::from_utf8(&secret).map_err(|_| PasswordError::Sealed)?;
        Ok(Some(secret.into()))
    }

    pub(crate) fn set(&self, login: &str, secret: &str) -> std::result::Result<(), PasswordError> {
        let sealed = self
            .root()
            .0
            .seal(&CREDENTIALS.row(login), secret.as_bytes())
            .map_err(PasswordError::Save)?;
        let unsaved = |error: &dyn fmt::Display| PasswordError::Save(error.to_string());
        let mut store = self.store();
        let change = store.write().map_err(|error| unsaved(&error))?;
        self.keys.check_not_replaced().map_err(|error| unsaved(&error))?;
        change
            .execute(
                "INSERT INTO credentials (login, sealed) VALUES (?1, ?2)
                 ON CONFLICT (login) DO UPDATE SET sealed = excluded.sealed",
                params![login, sealed],
            )
            .and_then(|_| change.commit())
            .map_err(|error| unsaved(&error))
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
