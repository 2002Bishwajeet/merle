use std::fmt::{self, Write as _};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::Arc;

use engine::oauth::{Client, Grant, RefreshKeeper};
use engine::{Credential, Provider, Secret};
use keyring_core::CredentialStore;
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use crate::passphrase::{AskPassphrase, Passphrase, RootKeyExport, Wrapped};
use crate::sealed::{KeyFile, RootKey, Sealed};
use crate::{Error, Holder, Result, Store, SyncLock};

pub(crate) const KEY_LEN: usize = 32;
/// The keyring service of the database key and the account passwords.
pub const KEYRING_SERVICE: &str = "rust-mail";
/// The keyring entry of the default profile's database key.
pub const PROFILE: &str = "default";
/// The database file in the profile's directory.
pub const DATABASE: &str = "mail.db";
/// Overrides the directory the profile lives in.
pub const HOME_VARIABLE: &str = "RUST_MAIL_HOME";
/// Where systemd puts a unit's credentials: a path, and never a secret itself.
const CREDENTIALS_VARIABLE: &str = "CREDENTIALS_DIRECTORY";
/// The file in a server's profile that says how its root key is unlocked.
const CONFIG: &str = "merle.conf";

/// The directory the user's profile lives in: `$RUST_MAIL_HOME`, else `rust-mail` in the
/// platform's data directory.
pub fn profile_directory() -> Option<PathBuf> {
    match std::env::var_os(HOME_VARIABLE) {
        Some(directory) => Some(PathBuf::from(directory)),
        None => default_profile_directory(),
    }
}

/// `rust-mail` in `~/Library/Application Support` on macOS, in `%APPDATA%` on Windows, in
/// `$XDG_DATA_HOME` (by default `~/.local/share`) on Linux.
fn default_profile_directory() -> Option<PathBuf> {
    dirs::data_dir().map(|data| data.join("rust-mail"))
}

/// The name of an account's password in the keyring: its login. Every profile shares the OS
/// keyring, and account ids are only unique within one profile.
pub fn password_login(host: &str, username: &str) -> String {
    format!("{username}@{}", host.to_lowercase())
}

/// A 256-bit key, wiped when dropped. `Debug` never prints the bytes. That of a server's database brings what
/// the private keys in it are sealed under, so whoever opens the database with it reads and seals them.
#[derive(Clone)]
pub struct Key(pub(crate) [u8; KEY_LEN], pub(crate) Option<Arc<KeyFile>>);

impl Key {
    pub fn generate() -> Result<Key> {
        let mut key = Key::from_bytes([0; KEY_LEN]);
        getrandom::fill(&mut key.0).map_err(|e| Error::Key(e.to_string()))?;
        Ok(key)
    }

    pub const fn from_bytes(bytes: [u8; KEY_LEN]) -> Key {
        Key(bytes, None)
    }

    /// The bytes themselves, for handing a new root key to what seals it.
    pub fn expose(&self) -> &[u8; KEY_LEN] {
        &self.0
    }

    /// The statement that opens a SQLCipher database with this key, built without a copy left behind.
    pub(crate) fn pragma(&self) -> Zeroizing<String> {
        let mut sql = Zeroizing::new(String::with_capacity(2 * KEY_LEN + 32));
        sql.push_str("PRAGMA key = \"x'");
        for byte in &self.0 {
            write!(sql, "{byte:02x}").expect("writing to a String never fails");
        }
        sql.push_str("'\";");
        sql
    }

    #[cfg(test)]
    pub(crate) fn hex(&self) -> String {
        self.0.iter().map(|b| format!("{b:02x}")).collect()
    }
}

impl PartialEq for Key {
    fn eq(&self, other: &Key) -> bool {
        self.0 == other.0
    }
}

impl Eq for Key {}

impl Drop for Key {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

impl ZeroizeOnDrop for Key {}

impl fmt::Debug for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Key(redacted)")
    }
}

/// Where a profile's secrets are kept. The caller chooses one at startup, and when it fails no other
/// is tried (ADR-0009, fail closed).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    /// The OS keyring, for the desktop.
    Keyring,
    /// A root key that systemd decrypts with the machine's TPM2, for a server. The store key and the
    /// account secrets are sealed under it.
    Tpm2,
    /// As [`Backend::Tpm2`], but the root key is in the key file, wrapped under a passphrase the owner types
    /// at each start. No key is on the disk.
    DeviceUnlock,
    /// [`TestKey`] and a keyring in memory.
    #[cfg(any(test, feature = "testing"))]
    Test,
}

impl FromStr for Backend {
    type Err = Error;

    fn from_str(name: &str) -> Result<Backend> {
        match name {
            "keyring" => Ok(Backend::Keyring),
            "tpm2" => Ok(Backend::Tpm2),
            "device-unlock" => Ok(Backend::DeviceUnlock),
            _ => Err(Error::UnknownBackend(name.to_owned())),
        }
    }
}

impl Backend {
    /// How the server profile in `directory` is unlocked: as the one line of its `merle.conf` says, such as
    /// `unlock = device-unlock`, and with the TPM2 when it says nothing.
    pub fn of_server(directory: &Path) -> Result<Backend> {
        let path = directory.join(CONFIG);
        let refused = |why: &str| Error::Config(format!("{}: {why}", path.display()));
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Backend::Tpm2),
            Err(error) => return Err(refused(&error.to_string())),
        };
        let mut lines = text
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('#'));
        let Some(line) = lines.next() else {
            return Ok(Backend::Tpm2);
        };
        let unlock = line
            .split_once('=')
            .filter(|(name, _)| name.trim() == "unlock" && lines.next().is_none())
            .and_then(|(_, how)| how.trim().parse().ok());
        match unlock {
            Some(how @ (Backend::Tpm2 | Backend::DeviceUnlock)) => Ok(how),
            _ => Err(refused(
                "it takes one line, unlock = tpm2 or unlock = device-unlock",
            )),
        }
    }

    /// Always refuses, and says how it is done: only root can seal a root key to the TPM2.
    pub fn set_root_key(self, _key: &Key) -> Result<()> {
        Err(Error::RootKeySetOutside)
    }
}

/// Where the database key comes from.
pub trait KeySource {
    /// The key of a database that exists. One that is gone is an error, never a new key, which
    /// could not open the database (ADR-0009, fail closed).
    fn key(&self) -> Result<Key>;

    /// The key for a database about to be created, made now if there is none yet.
    fn new_key(&self) -> Result<Key> {
        self.key()
    }
}

/// The key of one profile's database in the OS keyring, created with the database. Open the store
/// with [`Store::open_with`](crate::Store::open_with) so first use is serialised.
#[derive(Debug, Clone)]
pub struct KeyringKey {
    profile: String,
}

impl KeyringKey {
    pub fn new(profile: impl Into<String>) -> KeyringKey {
        KeyringKey {
            profile: profile.into(),
        }
    }

    fn entry(&self) -> Result<keyring::Entry> {
        keyring::Entry::new(KEYRING_SERVICE, &self.profile).map_err(keyring_error)
    }
}

impl KeySource for KeyringKey {
    fn key(&self) -> Result<Key> {
        key_in(&self.entry()?)
    }

    fn new_key(&self) -> Result<Key> {
        new_key_in(&self.entry()?)
    }
}

/// The user's profile, opened by [`open_profile`].
pub struct OpenedProfile {
    pub database: PathBuf,
    pub key: Key,
    pub store: Store,
}

/// A profile and the passwords of its accounts. The stored mail can be read without them, so a keyring
/// that fails here doesn't keep the profile closed.
pub type WithPasswords = (OpenedProfile, std::result::Result<Passwords, PasswordError>);

/// Opens the database in `directory`, usually [`profile_directory`], with its key from `backend`, and
/// the account passwords kept there. With `create`, a profile that doesn't exist yet is created; without,
/// that is [`Error::NoProfile`].
pub fn open_profile(directory: Option<PathBuf>, backend: Backend, create: bool) -> Result<WithPasswords> {
    open_profile_asking(directory, backend, &nobody_to_ask, create)
}

/// As [`open_profile`], where `ask` gets the passphrase that [`Backend::DeviceUnlock`] needs. It isn't called
/// for another backend.
pub fn open_profile_asking(
    directory: Option<PathBuf>,
    backend: Backend,
    ask: AskPassphrase,
    create: bool,
) -> Result<WithPasswords> {
    open_backend_in(directory, backend, credentials().as_deref(), ask, create)
}

fn nobody_to_ask(_: Passphrase) -> Result<Secret> {
    Err(Error::Untyped("nobody can be asked for it".into()))
}

fn credentials() -> Option<PathBuf> {
    std::env::var_os(CREDENTIALS_VARIABLE)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

/// Opens the profile of a server in `directory`, created if it doesn't exist yet, as the server does when
/// systemd hands it `credentials`.
#[cfg(any(test, feature = "testing"))]
pub fn open_server_profile(directory: &Path, credentials: &Path) -> Result<WithPasswords> {
    let directory = Some(directory.to_owned());
    open_backend_in(directory, Backend::Tpm2, Some(credentials), &nobody_to_ask, true)
}

pub(crate) fn open_backend_in(
    directory: Option<PathBuf>,
    backend: Backend,
    credentials: Option<&Path>,
    ask: AskPassphrase,
    create: bool,
) -> Result<WithPasswords> {
    match backend {
        Backend::Keyring => {
            let profile = open_profile_in(directory, &KeyringKey::new(PROFILE), create)?;
            Ok((profile, Passwords::system()))
        }
        Backend::Tpm2 | Backend::DeviceUnlock => {
            let database = database_in(directory)?;
            let keys = key_file(database, backend, credentials, ask, create)?;
            let (profile, sealed) = open_sealed(keys, create)?;
            Ok((profile, Ok(Passwords::sealed(sealed))))
        }
        #[cfg(any(test, feature = "testing"))]
        Backend::Test => {
            let profile = open_profile_in(directory, &TestKey, create)?;
            Ok((profile, Ok(Passwords::in_memory())))
        }
    }
}

fn database_in(directory: Option<PathBuf>) -> Result<PathBuf> {
    Ok(directory.ok_or(Error::NoProfileDirectory)?.join(DATABASE))
}

/// The key file beside `database`, with the root key from a server's `backend`.
fn key_file(
    database: PathBuf,
    backend: Backend,
    credentials: Option<&Path>,
    ask: AskPassphrase,
    create: bool,
) -> Result<KeyFile> {
    match backend {
        Backend::Tpm2 => Ok(KeyFile::beside(database, RootKey::from_credentials(credentials)?)),
        Backend::DeviceUnlock => KeyFile::unlock(database, ask, create),
        _ => Err(Error::Unavailable("only a server has one".into())),
    }
}

fn open_sealed(keys: KeyFile, create: bool) -> Result<(OpenedProfile, Sealed)> {
    keys.check()?;
    let directory = keys.database.parent().map(Path::to_owned);
    let profile = open_profile_in(directory, &keys, create)?;
    let sealed = Sealed::new(keys, Store::open(&profile.database, &profile.key)?)?;
    Ok((profile, sealed))
}

/// The root key of the server profile in `directory`, wrapped under a passphrase its owner chooses now. It
/// opens this profile, or a copy of it, wherever [`import_root_key`] brings it.
pub fn export_root_key(
    directory: Option<PathBuf>,
    backend: Backend,
    ask: AskPassphrase,
) -> Result<RootKeyExport> {
    let keys = key_file(
        database_in(directory)?,
        backend,
        credentials().as_deref(),
        ask,
        false,
    )?;
    let (_, sealed) = open_sealed(keys, false)?;
    let wrapped = Wrapped::wrap(sealed.root(), &ask(Passphrase::ForExport)?)?;
    Ok(RootKeyExport(wrapped))
}

/// Makes `export` the way into the server profile in `directory`, if there is one, and fails if it is of
/// another profile. For [`Backend::DeviceUnlock`] its passphrase unlocks the profile from now on. For
/// [`Backend::Tpm2`] this returns the root key, which only root can seal.
pub fn import_root_key(
    directory: Option<PathBuf>,
    backend: Backend,
    export: RootKeyExport,
    ask: AskPassphrase,
) -> Result<Option<Key>> {
    let root = export.0.open(&ask(Passphrase::OfExport)?)?;
    let key = root.0.clone();
    let keys = KeyFile::beside(database_in(directory)?, root);
    match backend {
        Backend::DeviceUnlock => keys.unlock_with(export.0).map(|()| None),
        Backend::Tpm2 => keys.check().map(|()| Some(key)),
        _ => Err(Error::Unavailable("only a server has one".into())),
    }
}

/// Puts the server profile in `directory` under a new root key, while no server runs on it. For
/// [`Backend::Tpm2`] this returns the new key, which only root can seal. Until systemd passes that one, the old
/// one opens the profile, and another call returns the same key again.
pub fn rotate_root_key(
    directory: Option<PathBuf>,
    backend: Backend,
    ask: AskPassphrase,
) -> Result<Option<Key>> {
    rotate_in(directory, backend, credentials().as_deref(), ask)
}

pub(crate) fn rotate_in(
    directory: Option<PathBuf>,
    backend: Backend,
    credentials: Option<&Path>,
    ask: AskPassphrase,
) -> Result<Option<Key>> {
    let database = database_in(directory)?;
    if !database.exists() {
        return Err(Error::NoProfile(database.display().to_string()));
    }
    let _syncing = SyncLock::take(&database, Holder::Server)?;
    let keys = key_file(database, backend, credentials, ask, false)?;
    let already_replaced = keys.was_replaced()?;
    let (_, mut sealed) = open_sealed(keys, false)?;
    if !already_replaced {
        sealed.rotate()?;
    }
    Ok((backend == Backend::Tpm2).then(|| sealed.root().0.clone()))
}

fn open_profile_in(directory: Option<PathBuf>, keys: &dyn KeySource, create: bool) -> Result<OpenedProfile> {
    let directory = directory.ok_or(Error::NoProfileDirectory)?;
    let database = directory.join(DATABASE);
    if create {
        create_private(&directory)
            .map_err(|error| Error::Database(format!("{}: {error}", directory.display())))?;
    } else if !database.exists() {
        return Err(Error::NoProfile(database.display().to_string()));
    }
    let (store, key) = Store::open_keyed(&database, keys)?;
    Ok(OpenedProfile { database, key, store })
}

/// Creates `directory` and those above it that don't exist yet, for their owner only where file modes say so.
pub fn create_private(directory: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.recursive(true).create(directory)
}

/// Why the backend kept or gave back no account password.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PasswordError {
    #[error("The system keyring is unavailable: {0}")]
    Unavailable(String),
    #[error("The keyring didn't read the password: {0}")]
    Read(String),
    #[error("The keyring didn't save the password: {0}")]
    Save(String),
    #[error("The keyring didn't remove the password: {0}")]
    Remove(String),
    #[error("The saved password doesn't open: its row was changed, or sealed for another login or root key.")]
    Sealed,
}

/// Account passwords, or OAuth refresh tokens, by [`password_login`].
#[derive(Clone)]
pub struct Passwords(Keeper);

#[derive(Clone)]
enum Keeper {
    Keyring(Arc<CredentialStore>),
    Sealed(Arc<Sealed>),
}

impl Passwords {
    /// The OS keyring.
    pub fn system() -> std::result::Result<Passwords, PasswordError> {
        keyring::Entry::store_status()
            .as_ref()
            .map_err(|error| PasswordError::Unavailable(error.to_string()))?;
        keyring_core::get_default_store()
            .map(|store| Passwords(Keeper::Keyring(store)))
            .ok_or_else(|| PasswordError::Unavailable("it has no default store".into()))
    }

    /// A keyring in memory only, for tests and scripted runs.
    pub fn in_memory() -> Passwords {
        let store = keyring_core::mock::Store::new().expect("the in-memory keyring always opens");
        Passwords(Keeper::Keyring(store))
    }

    pub(crate) fn sealed(sealed: Sealed) -> Passwords {
        Passwords(Keeper::Sealed(Arc::new(sealed)))
    }

    /// The password saved for `username` at `host`, or `None` if there is none.
    pub fn get(&self, host: &str, username: &str) -> std::result::Result<Option<Secret>, PasswordError> {
        let store = match &self.0 {
            Keeper::Keyring(store) => store,
            Keeper::Sealed(sealed) => return sealed.get(&password_login(host, username)),
        };
        match entry(store, host, username).and_then(|entry| entry.get_password()) {
            Ok(password) => Ok(Some(password.into())),
            Err(keyring_core::Error::NoEntry) => Ok(None),
            Err(error) => Err(PasswordError::Read(error.to_string())),
        }
    }

    pub fn set(&self, host: &str, username: &str, password: &str) -> std::result::Result<(), PasswordError> {
        let store = match &self.0 {
            Keeper::Keyring(store) => store,
            Keeper::Sealed(sealed) => return sealed.set(&password_login(host, username), password),
        };
        entry(store, host, username)
            .and_then(|entry| entry.set_password(password))
            .map_err(|error| PasswordError::Save(error.to_string()))
    }

    /// Removes the password saved for `username` at `host`; removing one that isn't there is fine.
    pub fn delete(&self, host: &str, username: &str) -> std::result::Result<(), PasswordError> {
        let store = match &self.0 {
            Keeper::Keyring(store) => store,
            Keeper::Sealed(sealed) => return sealed.delete(&password_login(host, username)),
        };
        match entry(store, host, username).and_then(|entry| entry.delete_credential()) {
            Ok(()) | Err(keyring_core::Error::NoEntry) => Ok(()),
            Err(error) => Err(PasswordError::Remove(error.to_string())),
        }
    }

    /// Makes an [`in_memory`](Passwords::in_memory) keyring fail the next call for `username` at `host`.
    #[cfg(any(test, feature = "testing"))]
    pub fn fail_next(&self, host: &str, username: &str) {
        let Keeper::Keyring(store) = &self.0 else {
            panic!("only a keyring in memory fails on demand");
        };
        let entry = entry(store, host, username).expect("the mock makes any entry");
        let credential: &keyring_core::mock::Cred =
            entry.as_any().downcast_ref().expect("the keyring is in memory");
        credential.set_error(keyring_core::Error::PlatformFailure("locked".into()));
    }
}

fn entry(
    store: &Arc<CredentialStore>,
    host: &str,
    username: &str,
) -> keyring_core::Result<keyring_core::Entry> {
    keyring_core::Entry::new_in_store(store, KEYRING_SERVICE, &password_login(host, username))
}

/// How `account` signs in, from the secret saved in `passwords` at sign-in: its password, or the
/// refresh token of its OAuth grant, with this build's client.
pub fn account_credential(passwords: Passwords, account: &engine::Account) -> Result<Credential> {
    credential_in(passwords, account, account.oauth.and_then(Provider::client))
}

/// A refresh token the provider rotates replaces the one in `passwords`.
pub(crate) fn credential_in(
    passwords: Passwords,
    account: &engine::Account,
    client: Option<Client>,
) -> Result<Credential> {
    let secret = passwords
        .get(&account.host, &account.username)?
        .ok_or(Error::NoSuchSecret(account.id.0))?;
    let Some(provider) = account.oauth else {
        return Ok(Credential::Password(secret));
    };
    let client =
        client.ok_or_else(|| Error::Key(format!("this build can't sign in with {}", provider.name())))?;
    let keeper = RotatedToken {
        passwords,
        host: account.host.clone(),
        username: account.username.clone(),
    };
    Ok(Credential::OAuth(
        Grant::new(client, secret).kept_by(Arc::new(keeper)),
    ))
}

struct RotatedToken {
    passwords: Passwords,
    host: String,
    username: String,
}

impl RefreshKeeper for RotatedToken {
    fn keep(&self, refresh_token: &Secret) {
        // ponytail: a failed save keeps the old token, which the provider still takes for a while.
        if let Err(error) = self
            .passwords
            .set(&self.host, &self.username, refresh_token.expose())
        {
            log::warn!("a new refresh token wasn't saved: {error}");
        }
    }
}

fn key_in(entry: &keyring::Entry) -> Result<Key> {
    kept_key(entry)?.ok_or_else(|| {
        Error::Key("the keyring lost it. Restore the keyring to open the mail kept here.".into())
    })
}

fn new_key_in(entry: &keyring::Entry) -> Result<Key> {
    if let Some(key) = kept_key(entry)? {
        return Ok(key);
    }
    let key = Key::generate()?;
    entry.set_secret(&key.0).map_err(keyring_error)?;
    Ok(key)
}

fn kept_key(entry: &keyring::Entry) -> Result<Option<Key>> {
    match entry.get_secret() {
        Ok(secret) => <[u8; KEY_LEN]>::try_from(Zeroizing::new(secret).as_slice())
            .map(|key| Some(Key::from_bytes(key)))
            .map_err(|_| Error::Key("the keyring entry is not a 32-byte key".into())),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(keyring_error(e)),
    }
}

fn keyring_error(error: keyring::Error) -> Error {
    match error {
        keyring::Error::BadEncoding(_) | keyring::Error::BadDataFormat(..) => {
            Error::Key("the keyring entry is malformed".into())
        }
        other => Error::Key(other.to_string()),
    }
}

/// A fixed key, so tests never touch the OS keyring.
#[cfg(any(test, feature = "testing"))]
#[derive(Debug, Clone, Copy)]
pub struct TestKey;

#[cfg(any(test, feature = "testing"))]
impl KeySource for TestKey {
    fn key(&self) -> Result<Key> {
        Ok(Key::from_bytes([0x5a; KEY_LEN]))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn the_default_profile_directory_on_windows_is_in_appdata() {
        let appdata = PathBuf::from(std::env::var_os("APPDATA").unwrap());
        assert_eq!(default_profile_directory(), Some(appdata.join("rust-mail")));
    }

    #[cfg(windows)]
    #[test]
    fn the_keyring_on_windows_is_credential_manager() {
        assert!(keyring::Entry::store_status().is_ok());
        let store = keyring_core::get_default_store().unwrap();
        assert!(
            store.vendor().contains("Windows Credential Manager"),
            "{}",
            store.vendor()
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_default_profile_directory_on_macos_is_in_application_support() {
        let home = std::env::home_dir().unwrap();
        assert_eq!(
            default_profile_directory(),
            Some(home.join("Library/Application Support/rust-mail"))
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_default_profile_directory_on_linux_is_in_the_xdg_data_directory() {
        let data = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .unwrap_or_else(|| std::env::home_dir().unwrap().join(".local/share"));
        assert_eq!(default_profile_directory(), Some(data.join("rust-mail")));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_keyring_on_macos_is_the_keychain() {
        assert!(keyring::Entry::store_status().is_ok());
        let store = keyring_core::get_default_store().unwrap();
        assert!(store.vendor().starts_with("macOS Keychain"), "{}", store.vendor());
    }

    #[test]
    fn stored_names_are_unchanged() {
        assert_eq!(KEYRING_SERVICE, "rust-mail");
        if std::env::var_os(HOME_VARIABLE).is_none() {
            assert_eq!(profile_directory().unwrap().file_name().unwrap(), "rust-mail");
        }
    }

    fn mock_entry() -> keyring::Entry {
        let store: Arc<keyring_core::CredentialStore> = keyring_core::mock::Store::new().unwrap();
        keyring::Entry {
            inner: keyring_core::Entry::new_in_store(&store, KEYRING_SERVICE, "profile").unwrap(),
        }
    }

    #[test]
    fn an_account_whose_keyring_has_no_password_is_told_there_is_no_such_secret() {
        let error = credential_in(Passwords::in_memory(), &account(7), None).unwrap_err();
        assert_eq!(error, Error::NoSuchSecret(7));
    }

    #[cfg(unix)]
    #[test]
    fn a_new_profile_directory_is_its_owners_only() {
        use std::os::unix::fs::PermissionsExt as _;

        let directory = tempfile::tempdir().unwrap();
        let profile = directory.path().join("merle");
        drop(open_profile(Some(profile.clone()), Backend::Test, true).unwrap());
        let mode = std::fs::metadata(profile).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
    }

    #[test]
    fn passwords_are_named_by_login_with_a_lowercase_host() {
        assert_eq!(password_login("IMAP.Example.com", "Ada"), "Ada@imap.example.com");
    }

    #[test]
    fn an_account_signs_in_with_the_password_the_app_saved() {
        let passwords = Passwords::in_memory();
        passwords.set("imap.example.com", "ada", "hunter2").unwrap();
        let credential = credential_in(passwords, &account(1), None).unwrap();
        assert_eq!(credential.secret().expose(), "hunter2");
    }

    #[test]
    fn a_keyring_that_fails_to_answer_is_an_error_not_a_missing_password() {
        let passwords = Passwords::in_memory();
        passwords.set("imap.example.com", "ada", "one").unwrap();
        passwords.fail_next("imap.example.com", "ada");
        let failed = passwords.get("imap.example.com", "ada");
        assert!(matches!(failed, Err(PasswordError::Read(_))), "{failed:?}");
        passwords.fail_next("imap.example.com", "ada");
        let refused = credential_in(passwords, &account(1), None).unwrap_err();
        assert!(
            matches!(refused, Error::Password(PasswordError::Read(_))),
            "{refused:?}"
        );
    }

    #[test]
    fn a_keyring_that_fails_to_save_or_remove_says_so() {
        let passwords = Passwords::in_memory();
        passwords.fail_next("imap.example.org", "ada");
        let saved = passwords.set("imap.example.org", "ada", "one");
        passwords.set("imap.example.org", "ada", "one").unwrap();
        passwords.fail_next("imap.example.org", "ada");
        let removed = passwords.delete("imap.example.org", "ada");
        assert!(
            matches!(
                (&saved, &removed),
                (Err(PasswordError::Save(_)), Err(PasswordError::Remove(_)))
            ),
            "{saved:?} {removed:?}"
        );
    }

    #[test]
    fn a_keyring_keeps_passwords_per_login_and_has_none_for_another() {
        let passwords = Passwords::in_memory();
        passwords.set("imap.example.org", "ada", "one").unwrap();
        passwords.set("imap.example.org", "grace", "two").unwrap();
        assert_eq!(
            (
                passwords.get("IMAP.example.org", "ada"),
                passwords.get("imap.example.org", "grace"),
                passwords.get("imap.example.com", "ada")
            ),
            (Ok(Some("one".into())), Ok(Some("two".into())), Ok(None))
        );
    }

    #[test]
    fn a_removed_password_reads_as_none_and_removing_it_again_is_fine() {
        let passwords = Passwords::in_memory();
        passwords.set("imap.example.org", "ada", "one").unwrap();
        passwords.delete("imap.example.org", "ada").unwrap();
        assert_eq!(
            (
                passwords.get("imap.example.org", "ada"),
                passwords.delete("imap.example.org", "ada")
            ),
            (Ok(None), Ok(()))
        );
    }

    #[test]
    fn opening_the_profile_creates_its_directory_and_database() {
        let home = tempfile::tempdir().unwrap();
        let directory = home.path().join("profile");
        let opened = open_profile_in(Some(directory.clone()), &TestKey, true).unwrap();
        assert_eq!(
            (opened.database, opened.key, directory.join(DATABASE).exists()),
            (directory.join(DATABASE), TestKey.key().unwrap(), true)
        );
    }

    #[test]
    fn opening_a_profile_that_has_no_database_without_creating_it_is_refused() {
        let home = tempfile::tempdir().unwrap();
        let database = home.path().join(DATABASE);
        let refused = open_profile_in(Some(home.path().to_owned()), &TestKey, false).err();
        assert_eq!(
            (refused, database.exists()),
            (Some(Error::NoProfile(database.display().to_string())), false)
        );
    }

    #[test]
    fn opening_an_existing_profile_without_creating_it_opens_its_database() {
        let home = tempfile::tempdir().unwrap();
        open_profile_in(Some(home.path().to_owned()), &TestKey, true).unwrap();
        let opened = open_profile_in(Some(home.path().to_owned()), &TestKey, false);
        assert!(opened.is_ok());
    }

    #[test]
    fn opening_without_a_profile_directory_is_refused() {
        let refused = open_profile_in(None, &TestKey, true).err();
        assert_eq!(refused, Some(Error::NoProfileDirectory));
    }

    #[test]
    fn an_oauth_account_signs_in_with_the_refresh_token_in_passwords_and_saves_a_rotated_one_there() {
        let endpoint = engine::testing::TokenEndpoint::start(vec![(
            200,
            engine::testing::TokenEndpoint::tokens("access", Some("rotated"), 3600),
        )]);
        let passwords = Passwords::in_memory();
        passwords.set("imap.example.com", "ada", "first").unwrap();
        let mut account = account(1);
        account.oauth = Some(Provider::Google);
        let client = engine::testing::test_client(&endpoint);
        let Credential::OAuth(grant) = credential_in(passwords.clone(), &account, Some(client)).unwrap()
        else {
            panic!("an OAuth account signs in with a grant");
        };
        let access = grant.access_token().unwrap();
        let sent = engine::testing::TokenEndpoint::field(&endpoint.requests()[0], "refresh_token");
        assert_eq!(
            (
                access.expose(),
                sent.as_deref(),
                passwords.get("imap.example.com", "ada")
            ),
            ("access", Some("first"), Ok(Some("rotated".into())))
        );
    }

    #[test]
    fn an_oauth_account_with_a_saved_refresh_token_cannot_sign_in_without_this_builds_client() {
        let passwords = Passwords::in_memory();
        passwords.set("imap.example.com", "ada", "refresh").unwrap();
        let mut account = account(1);
        account.oauth = Some(Provider::Microsoft);
        assert!(matches!(
            credential_in(passwords, &account, None),
            Err(Error::Key(_))
        ));
    }

    pub(crate) fn account(id: u64) -> engine::Account {
        engine::Account {
            id: engine::AccountId(id),
            name: None,
            protocol: engine::Protocol::Imap,
            host: "imap.example.com".into(),
            port: 993,
            tls: engine::TlsMode::Implicit,
            username: "ada".into(),
            smtp: engine::SmtpServer::named_like("imap.example.com", "ada"),
            identities: engine::Identities::new(engine::Identity {
                name: None,
                email: "ada@example.com".into(),
                reply_to: None,
                signature: String::new(),
            }),
            oauth: None,
        }
    }

    #[test]
    fn debug_output_hides_the_key() {
        let key = TestKey.key().unwrap();
        assert_eq!(format!("{key:?}"), "Key(redacted)");
    }

    #[test]
    fn generated_keys_differ() {
        assert_ne!(Key::generate().unwrap(), Key::generate().unwrap());
    }

    #[test]
    fn keyring_key_is_created_once_and_then_reused() {
        let entry = mock_entry();
        let first = new_key_in(&entry).unwrap();
        assert_eq!(
            (new_key_in(&entry).unwrap(), key_in(&entry).unwrap()),
            (first.clone(), first)
        );
    }

    #[test]
    fn a_keyring_that_lost_the_key_of_a_store_says_so_and_is_given_no_new_one() {
        let entry = mock_entry();
        let lost = key_in(&entry);
        assert!(
            matches!(&lost, Err(Error::Key(why)) if why.contains("lost")),
            "{lost:?}"
        );
        assert!(matches!(entry.get_secret(), Err(keyring::Error::NoEntry)));
    }

    #[test]
    fn keyring_key_is_stored_as_raw_bytes() {
        let entry = mock_entry();
        let key = new_key_in(&entry).unwrap();
        assert_eq!(entry.get_secret().unwrap(), key.0);
    }

    #[test]
    fn keyring_entry_of_wrong_length_is_rejected_without_echoing_it() {
        let entry = mock_entry();
        entry.set_secret(b"hunter2").unwrap();
        let error = key_in(&entry).unwrap_err().to_string();
        assert!(!error.contains("hunter2"), "{error}");
    }
}
