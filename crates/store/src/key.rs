use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

use keyring_core::CredentialStore;

use crate::{Error, Result, Store};

const KEY_LEN: usize = 32;
/// The keyring service of the database key and the account passwords.
pub const KEYRING_SERVICE: &str = "rust-mail";
/// The keyring entry of the default profile's database key.
pub const PROFILE: &str = "default";
/// The database file in the profile's directory.
pub const DATABASE: &str = "mail.db";
/// Overrides the directory the profile lives in.
pub const HOME_VARIABLE: &str = "RUST_MAIL_HOME";

/// The directory the user's profile lives in: `$RUST_MAIL_HOME`, else `rust-mail` in the
/// platform's data directory.
pub fn profile_directory() -> Option<PathBuf> {
    match std::env::var_os(HOME_VARIABLE) {
        Some(directory) => Some(PathBuf::from(directory)),
        None => dirs::data_dir().map(|data| data.join("rust-mail")),
    }
}

/// The name of an account's password in the keyring: its login. Every profile shares the OS
/// keyring, and account ids are only unique within one profile.
pub fn password_login(host: &str, username: &str) -> String {
    format!("{username}@{}", host.to_lowercase())
}

/// A 256-bit SQLCipher database key. `Debug` never prints the bytes.
#[derive(Clone, PartialEq, Eq)]
pub struct Key([u8; KEY_LEN]);

impl Key {
    pub fn generate() -> Result<Key> {
        let mut bytes = [0; KEY_LEN];
        getrandom::fill(&mut bytes).map_err(|e| Error::Key(e.to_string()))?;
        Ok(Key(bytes))
    }

    pub const fn from_bytes(bytes: [u8; KEY_LEN]) -> Key {
        Key(bytes)
    }

    pub(crate) fn hex(&self) -> String {
        self.0.iter().map(|b| format!("{b:02x}")).collect()
    }
}

impl fmt::Debug for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Key(redacted)")
    }
}

/// Where the database key comes from.
pub trait KeySource {
    fn key(&self) -> Result<Key>;
}

/// The key of one profile's database in the OS keyring; created on first use. Open the store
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
}

impl KeySource for KeyringKey {
    fn key(&self) -> Result<Key> {
        let entry = keyring::Entry::new(KEYRING_SERVICE, &self.profile).map_err(keyring_error)?;
        key_in(&entry)
    }
}

/// The user's profile, opened by [`open_profile`].
pub struct OpenedProfile {
    pub database: PathBuf,
    pub key: Key,
    pub store: Store,
}

/// Opens the database in [`profile_directory`] with its key from `keys`. With `create`, a
/// profile that doesn't exist yet is created; without, that is [`Error::NoProfile`].
pub fn open_profile(keys: &dyn KeySource, create: bool) -> Result<OpenedProfile> {
    open_profile_in(profile_directory(), keys, create)
}

fn open_profile_in(directory: Option<PathBuf>, keys: &dyn KeySource, create: bool) -> Result<OpenedProfile> {
    let directory = directory.ok_or(Error::NoProfileDirectory)?;
    let database = directory.join(DATABASE);
    if create {
        std::fs::create_dir_all(&directory)
            .map_err(|error| Error::Database(format!("{}: {error}", directory.display())))?;
    } else if !database.exists() {
        return Err(Error::NoProfile(database.display().to_string()));
    }
    let store = Store::open_with(&database, keys)?;
    let key = keys.key()?;
    Ok(OpenedProfile { database, key, store })
}

/// The IMAP password of `account` in the OS keyring, where the app saves it at sign-in.
pub fn account_password(account: &engine::Account) -> Result<String> {
    Passwords::system()?
        .get(&account.host, &account.username)?
        .ok_or_else(|| Error::Key(format!("no password saved for account {}", account.id.0)))
}

/// Why the keyring kept or gave back no account password.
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
}

/// Account passwords in a keyring, by [`password_login`].
#[derive(Clone)]
pub struct Passwords(Arc<CredentialStore>);

impl Passwords {
    /// The OS keyring.
    pub fn system() -> std::result::Result<Passwords, PasswordError> {
        keyring::Entry::store_status()
            .as_ref()
            .map_err(|error| PasswordError::Unavailable(error.to_string()))?;
        keyring_core::get_default_store()
            .map(Passwords)
            .ok_or_else(|| PasswordError::Unavailable("it has no default store".into()))
    }

    /// A keyring in memory only, for tests and scripted runs.
    pub fn in_memory() -> Passwords {
        Passwords(keyring_core::mock::Store::new().expect("the in-memory keyring always opens"))
    }

    /// The password saved for `username` at `host`, or `None` if there is none.
    pub fn get(&self, host: &str, username: &str) -> std::result::Result<Option<String>, PasswordError> {
        match self.entry(host, username).and_then(|entry| entry.get_password()) {
            Ok(password) => Ok(Some(password)),
            Err(keyring_core::Error::NoEntry) => Ok(None),
            Err(error) => Err(PasswordError::Read(error.to_string())),
        }
    }

    pub fn set(&self, host: &str, username: &str, password: &str) -> std::result::Result<(), PasswordError> {
        self.entry(host, username)
            .and_then(|entry| entry.set_password(password))
            .map_err(|error| PasswordError::Save(error.to_string()))
    }

    /// Removes the password saved for `username` at `host`; removing one that isn't there is fine.
    pub fn delete(&self, host: &str, username: &str) -> std::result::Result<(), PasswordError> {
        match self
            .entry(host, username)
            .and_then(|entry| entry.delete_credential())
        {
            Ok(()) | Err(keyring_core::Error::NoEntry) => Ok(()),
            Err(error) => Err(PasswordError::Remove(error.to_string())),
        }
    }

    fn entry(&self, host: &str, username: &str) -> keyring_core::Result<keyring_core::Entry> {
        keyring_core::Entry::new_in_store(&self.0, KEYRING_SERVICE, &password_login(host, username))
    }
}

fn key_in(entry: &keyring::Entry) -> Result<Key> {
    match entry.get_secret() {
        Ok(secret) => <[u8; KEY_LEN]>::try_from(secret)
            .map(Key)
            .map_err(|_| Error::Key("the keyring entry is not a 32-byte key".into())),
        Err(keyring::Error::NoEntry) => {
            let key = Key::generate()?;
            entry.set_secret(&key.0).map_err(keyring_error)?;
            Ok(key)
        }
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
        Ok(Key([0x5a; KEY_LEN]))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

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
            (Ok(Some("one".to_owned())), Ok(Some("two".to_owned())), Ok(None))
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

    /// Makes the keyring fail the next call on `username`'s entry at `host`.
    fn fail_next(passwords: &Passwords, host: &str, username: &str) {
        let entry = passwords.entry(host, username).unwrap();
        let credential: &keyring_core::mock::Cred = entry.as_any().downcast_ref().unwrap();
        credential.set_error(keyring_core::Error::PlatformFailure("locked".into()));
    }

    #[test]
    fn a_keyring_that_fails_to_answer_is_an_error_not_a_missing_password() {
        let passwords = Passwords::in_memory();
        passwords.set("imap.example.org", "ada", "one").unwrap();
        fail_next(&passwords, "imap.example.org", "ada");
        let failed = passwords.get("imap.example.org", "ada");
        assert!(matches!(failed, Err(PasswordError::Read(_))), "{failed:?}");
    }

    #[test]
    fn a_keyring_that_fails_to_save_or_remove_says_so() {
        let passwords = Passwords::in_memory();
        fail_next(&passwords, "imap.example.org", "ada");
        let saved = passwords.set("imap.example.org", "ada", "one");
        passwords.set("imap.example.org", "ada", "one").unwrap();
        fail_next(&passwords, "imap.example.org", "ada");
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
    fn passwords_are_named_by_login_with_a_lowercase_host() {
        assert_eq!(password_login("IMAP.Example.com", "Ada"), "Ada@imap.example.com");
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
        let first = key_in(&entry).unwrap();
        assert_eq!(key_in(&entry).unwrap(), first);
    }

    #[test]
    fn keyring_key_is_stored_as_raw_bytes() {
        let entry = mock_entry();
        let key = key_in(&entry).unwrap();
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
