use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

use engine::oauth::{Client, Grant, RefreshKeeper};
use engine::{Credential, Provider};

use crate::{Error, Result};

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

/// How `account` signs in, from the secret the app saved in the OS keyring at sign-in: its
/// password, or the refresh token of its OAuth grant, with this build's client.
pub fn account_credential(account: &engine::Account) -> Result<Credential> {
    let login = password_login(&account.host, &account.username);
    let entry = keyring::Entry::new(KEYRING_SERVICE, &login).map_err(keyring_error)?;
    credential_in(entry, account, account.oauth.and_then(Provider::client))
}

/// A refresh token the provider rotates replaces the one in `entry`.
fn credential_in(
    entry: keyring::Entry,
    account: &engine::Account,
    client: Option<Client>,
) -> Result<Credential> {
    let secret = password_in(&entry, account.id)?;
    let Some(provider) = account.oauth else {
        return Ok(Credential::Password(secret));
    };
    let client =
        client.ok_or_else(|| Error::Key(format!("this build can't sign in with {}", provider.name())))?;
    Ok(Credential::OAuth(
        Grant::new(client, secret).kept_by(Arc::new(KeyringKeeper(entry))),
    ))
}

struct KeyringKeeper(keyring::Entry);

impl RefreshKeeper for KeyringKeeper {
    fn keep(&self, refresh_token: String) {
        // ponytail: a failed save keeps the old token, which the provider still takes for a while.
        drop(self.0.set_password(&refresh_token));
    }
}

fn password_in(entry: &keyring::Entry, account: engine::AccountId) -> Result<String> {
    entry.get_password().map_err(|error| match error {
        keyring::Error::NoEntry => Error::Key(format!("no password saved for account {}", account.0)),
        other => keyring_error(other),
    })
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
    fn a_missing_account_password_says_which_account() {
        let error = password_in(&mock_entry(), engine::AccountId(7)).unwrap_err();
        assert_eq!(error, Error::Key("no password saved for account 7".into()));
    }

    #[test]
    fn passwords_are_named_by_login_with_a_lowercase_host() {
        assert_eq!(password_login("IMAP.Example.com", "Ada"), "Ada@imap.example.com");
    }

    #[test]
    fn a_password_saved_the_way_the_app_saves_it_is_returned() {
        let store: Arc<keyring_core::CredentialStore> = keyring_core::mock::Store::new().unwrap();
        let login = password_login("imap.example.com", "ada");
        let saved = keyring_core::Entry::new_in_store(&store, KEYRING_SERVICE, &login).unwrap();
        saved.set_password("hunter2").unwrap();
        let entry = keyring::Entry {
            inner: keyring_core::Entry::new_in_store(&store, KEYRING_SERVICE, &login).unwrap(),
        };
        assert_eq!(password_in(&entry, engine::AccountId(1)).unwrap(), "hunter2");
    }

    #[test]
    fn a_saved_account_password_is_returned() {
        let entry = mock_entry();
        entry.set_password("hunter2").unwrap();
        assert_eq!(password_in(&entry, engine::AccountId(1)).unwrap(), "hunter2");
    }

    #[test]
    fn an_oauth_account_signs_in_with_its_refresh_token_and_keeps_a_rotated_one() {
        let endpoint = engine::testing::TokenEndpoint::start(vec![(
            200,
            engine::testing::TokenEndpoint::tokens("access", Some("rotated"), 3600),
        )]);
        let store: Arc<keyring_core::CredentialStore> = keyring_core::mock::Store::new().unwrap();
        let entry = || keyring::Entry {
            inner: keyring_core::Entry::new_in_store(&store, KEYRING_SERVICE, "ada@imap.example.com")
                .unwrap(),
        };
        let (saved, entry) = (entry(), entry());
        saved.set_password("first").unwrap();
        let mut account = account(1);
        account.oauth = Some(Provider::Google);
        let Credential::OAuth(grant) =
            credential_in(entry, &account, Some(engine::testing::test_client(&endpoint))).unwrap()
        else {
            panic!("an OAuth account signs in with a grant");
        };
        let access = grant.access_token().unwrap();
        let sent = engine::testing::TokenEndpoint::field(&endpoint.requests()[0], "refresh_token");
        assert_eq!(
            (
                access.as_str(),
                sent.as_deref(),
                saved.get_password().unwrap().as_str()
            ),
            ("access", Some("first"), "rotated")
        );
    }

    #[test]
    fn an_oauth_account_in_a_build_without_its_client_cannot_sign_in() {
        let entry = mock_entry();
        entry.set_password("refresh").unwrap();
        let mut account = account(1);
        account.oauth = Some(Provider::Microsoft);
        assert!(matches!(credential_in(entry, &account, None), Err(Error::Key(_))));
    }

    fn account(id: u64) -> engine::Account {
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
