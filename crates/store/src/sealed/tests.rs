use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::process::{Command, Output};

use engine::testing::{TokenEndpoint, test_client};
use engine::{Credential, Provider};
use mail_mime::Draft;
use mail_pgp::{Fingerprint, Protection, ReadOnlyKeys, SecretKeyStore, testing::secret_parts};
use tempfile::TempDir;
use zeroize::ZeroizeOnDrop;

use super::*;
use crate::key::tests::account as mail_account;
use crate::key::{account_credential, open_backend_in, rotate_in};
use crate::passphrase::derive;
use crate::{
    Backend, DATABASE, HOME_VARIABLE, Holder, Passwords, RootKeyExport, ServerConfig, SyncLock,
    WithPasswords, export_root_key, import_root_key, open_profile, open_profile_asking, profile_directory,
    rotate_root_key,
};

const HOST: &str = "imap.example.com";

/// A server's profile and the credentials systemd gives it, in a temporary directory.
struct Server {
    directory: TempDir,
    root: Vec<u8>,
}

impl Server {
    fn new() -> Server {
        let server = Server {
            directory: tempfile::tempdir().unwrap(),
            root: random().to_vec(),
        };
        fs::create_dir(server.credentials()).unwrap();
        write_credentials(&server.credentials(), &server.root, PINNED_SRK);
        server
    }

    #[cfg(unix)]
    fn copy(&self) -> Server {
        let copy = Server {
            directory: tempfile::tempdir().unwrap(),
            root: self.root.clone(),
        };
        let copied = Command::new("cp")
            .arg("-a")
            .args([self.credentials(), self.profile()])
            .arg(copy.directory.path())
            .status();
        assert!(copied.unwrap().success());
        copy
    }

    fn credentials(&self) -> PathBuf {
        self.directory.path().join("credentials")
    }

    fn profile(&self) -> PathBuf {
        self.directory.path().join("profile")
    }

    fn key_file(&self) -> PathBuf {
        self.profile().join(KEY_FILE)
    }

    fn open(&self, create: bool) -> Result<WithPasswords> {
        open_backend_in(
            Some(self.profile()),
            Backend::Tpm2,
            Some(&self.credentials()),
            &nobody,
            create,
        )
    }

    /// Opens the profile with a passphrase, which `typed` is asked for.
    fn unlock(&self, typed: AskPassphrase, create: bool) -> Result<WithPasswords> {
        open_backend_in(Some(self.profile()), Backend::DeviceUnlock, None, typed, create)
    }

    /// The new root key.
    fn rotate(&self) -> Result<Key> {
        let credentials = self.credentials();
        let new = rotate_in(Some(self.profile()), Backend::Tpm2, Some(&credentials), &nobody)?;
        Ok(new.expect("only root can seal it"))
    }

    fn give(&self, root: &Key) {
        give_root_key(&self.credentials(), root.0);
    }

    fn password_of_ada(&self) -> Result<Option<Secret>> {
        Ok(self.open(false)?.1?.get(HOST, "ada")?)
    }

    fn keys(&self) -> Keys {
        Keys::read(&self.key_file()).unwrap()
    }

    fn root_key(&self) -> RootKey {
        RootKey(Key::from_bytes(self.root.as_slice().try_into().unwrap()))
    }

    fn passwords(&self) -> Passwords {
        self.open(true).unwrap().1.unwrap()
    }
}

fn nobody(asked: Passphrase) -> Result<Secret> {
    panic!("nobody is there to be asked for {asked:?}");
}

fn random() -> [u8; KEY_LEN] {
    let mut bytes = [0; KEY_LEN];
    getrandom::fill(&mut bytes).unwrap();
    bytes
}

fn random_password() -> String {
    BASE64_STANDARD.encode(random())
}

/// Every file in `directory`, by name.
fn files(directory: &Path) -> BTreeMap<String, Vec<u8>> {
    fs::read_dir(directory)
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            let name = entry.file_name().into_string().unwrap();
            (name, fs::read(entry.path()).unwrap())
        })
        .collect()
}

fn holds(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|window| window == needle)
}

fn sealed_row(store: &Store, login: &str) -> Vec<u8> {
    let sql = "SELECT sealed FROM credentials WHERE login = ?1";
    store.conn.query_row(sql, [login], |row| row.get(0)).unwrap()
}

/// A stand-in for a private key, too long for one page of the database.
fn private_key() -> Vec<u8> {
    std::iter::repeat_with(random).take(200).flatten().collect()
}

/// Keeps `openpgp` and `smime` as a version that didn't seal them did, both as `AB12`.
fn keep_unsealed(store: &Store, openpgp: &[u8], smime: &[u8]) {
    let save = "INSERT OR REPLACE INTO secret_keys (fingerprint, key) VALUES ('AB12', ?1)";
    store.conn.execute(save, [openpgp]).unwrap();
    let save = "INSERT OR REPLACE INTO smime_identities (fingerprint, key, chain) VALUES ('AB12', ?1, CAST('chain' AS BLOB))";
    store.conn.execute(save, [smime]).unwrap();
}

/// The row `AB12` of `table`, and whether it says it is sealed.
fn private_key_row(store: &Store, table: &str) -> (Vec<u8>, bool) {
    let sql = format!("SELECT key, sealed FROM {table} WHERE fingerprint = 'AB12'");
    let row = store
        .conn
        .query_row(&sql, [], |row| Ok((row.get(0)?, row.get(1)?)));
    row.unwrap()
}

/// The OpenPGP secret keys, and the S/MIME private keys with their chains.
type PrivateKeys = (Vec<Vec<u8>>, Vec<(Vec<u8>, Vec<u8>)>);

fn private_keys(store: &Store) -> PrivateKeys {
    (store.secret_keys().unwrap(), store.smime_identities().unwrap())
}

/// What [`private_keys`] returns of `openpgp` and `smime`.
fn both(openpgp: &[u8], smime: &[u8]) -> PrivateKeys {
    (vec![openpgp.to_vec()], vec![(smime.to_vec(), b"chain".to_vec())])
}

/// Whether any 16 bytes in a row of one of `keys` are in the decrypted database, its unused pages too.
fn decrypted_holds_any(store: &mut Store, keys: &[&[u8]]) -> bool {
    let parts: HashSet<&[u8]> = keys
        .iter()
        .flat_map(|key| key.as_chunks::<16>().0)
        .map(<[u8; 16]>::as_slice)
        .collect();
    let database = store.conn.serialize("main").unwrap();
    database.windows(16).any(|window| parts.contains(window))
}

/// Saves a password for `ada` and one for `grace`, then swaps their rows.
fn swap_two_rows(store: &Store, passwords: &Passwords, ada: &str, grace: &str) {
    passwords.set(HOST, "ada", ada).unwrap();
    passwords.set(HOST, "grace", grace).unwrap();
    let logins = ["ada@imap.example.com", "grace@imap.example.com"];
    let rows = logins.map(|login| sealed_row(store, login));
    for (login, row) in logins.iter().zip(rows.iter().rev()) {
        let sql = "UPDATE credentials SET sealed = ?2 WHERE login = ?1";
        store.conn.execute(sql, rusqlite::params![login, row]).unwrap();
    }
}

/// Refreshes the grant of `ada`, whose provider rotates its refresh token to `token`, and returns the
/// refresh token it was sent.
fn refresh(passwords: &Passwords, token: &str) -> Option<String> {
    let endpoint = TokenEndpoint::start(vec![(200, TokenEndpoint::tokens("access", Some(token), 3600))]);
    let client = test_client(&endpoint);
    let mut account = mail_account(1);
    account.oauth = Some(Provider::Google);
    let Credential::OAuth(grant) = account_credential(passwords.clone(), &account, Some(client)).unwrap()
    else {
        panic!("an OAuth account signs in with a grant");
    };
    grant.access_token().unwrap();
    TokenEndpoint::field(&endpoint.requests()[0], "refresh_token")
}

#[test]
fn only_keyring_tpm2_and_device_unlock_are_backends() {
    assert_eq!(
        ["keyring", "tpm2", "device-unlock", "TPM2", "", "passphrase"].map(str::parse::<Backend>),
        [
            Ok(Backend::Keyring),
            Ok(Backend::Tpm2),
            Ok(Backend::DeviceUnlock),
            Err(Error::UnknownBackend("TPM2".into())),
            Err(Error::UnknownBackend(String::new())),
            Err(Error::UnknownBackend("passphrase".into())),
        ]
    );
}

#[test]
fn a_server_uses_the_tpm2_unless_its_configuration_names_device_unlock_alone() {
    let server = Server::new();
    fs::create_dir(server.profile()).unwrap();
    let unlock = |server: &Server| ServerConfig::read(&server.profile()).map(|config| config.unlock);
    let configured = |text: &str| {
        fs::write(server.profile().join("merle.conf"), text).unwrap();
        unlock(&server).ok()
    };
    assert_eq!(unlock(&server), Ok(Backend::Tpm2));
    assert_eq!(
        [
            "",
            "# unlock = keyring\n",
            "unlock=tpm2",
            "\n# locked\n  unlock = device-unlock\n"
        ]
        .map(configured),
        [Backend::Tpm2, Backend::Tpm2, Backend::Tpm2, Backend::DeviceUnlock].map(Some)
    );
    for text in [
        "unlock = keyring",
        "unlock = passphrase",
        "unlock =",
        "unlock",
        "lock = tpm2",
        "unlock = device-unlock\nunlock = tpm2",
        "unlock = device-unlock\npassphrase = correct horse",
    ] {
        assert_eq!(configured(text), None, "{text}");
    }
}

#[test]
fn a_new_root_key_revokes_every_token() {
    let server = Server::new();
    let make = |label| {
        let (profile, passwords) = server.open(true).unwrap();
        let (mut store, key) = (profile.store, passwords.unwrap().token_key().unwrap());
        let (_, token) = store
            .create_local_token(label, &["read"], &key, SystemTime::now())
            .unwrap();
        assert!(store.grant_of(token.expose(), &key).unwrap().is_some());
        store
    };
    let store = make("before");
    let new = server.rotate().unwrap();
    assert!(store.grants(SystemTime::now()).unwrap().is_empty());
    server.give(&new);
    assert_eq!(make("after").grants(SystemTime::now()).unwrap().len(), 1);
}

#[test]
fn tpm2_without_a_credentials_directory_fails_and_never_touches_the_keyring() {
    let keyring = keyring_core::mock::Store::new().unwrap();
    keyring_core::set_default_store(keyring.clone());
    let server = Server::new();
    let refused = open_backend_in(Some(server.profile()), Backend::Tpm2, None, &nobody, true).err();
    assert_eq!(
        (
            refused,
            server.profile().exists(),
            keyring.inner.lock().unwrap().borrow().len(),
            keyring_core::get_default_store().unwrap().id()
        ),
        (
            Some(Error::Unavailable("systemd passed no credentials".into())),
            false,
            0,
            keyring_core::api::CredentialStoreApi::id(&*keyring)
        )
    );
}

#[test]
fn a_missing_root_key_credential_is_an_unavailable_backend() {
    let server = Server::new();
    fs::remove_file(server.credentials().join(ROOT_KEY)).unwrap();
    let refused = server.open(true).err();
    assert!(
        matches!(&refused, Some(Error::Unavailable(why)) if why.contains(ROOT_KEY)),
        "{refused:?}"
    );
}

#[test]
fn a_root_key_that_is_not_32_bytes_is_refused() {
    let server = Server::new();
    for length in [0, 31, 33, 64] {
        write_credentials(&server.credentials(), &vec![7; length], PINNED_SRK);
        assert_eq!(
            server.open(true).err(),
            Some(Error::Unavailable("merle-root-key is not 32 bytes".into())),
            "{length}"
        );
    }
}

#[test]
fn setting_the_root_key_is_refused_with_the_command_that_seals_one() {
    let refused = Backend::Tpm2.set_root_key(&Key::generate().unwrap()).unwrap_err();
    let command = "systemd-creds encrypt --with-key=host+tpm2 --name=merle-root-key";
    assert_eq!(refused, Error::RootKeySetOutside);
    assert!(refused.to_string().contains(command), "{refused}");
}

#[test]
fn a_root_key_not_sealed_to_the_host_and_its_tpm_is_refused() {
    let server = Server::new();
    let sealed = server.credentials().join(SEALED_ROOT_KEY);
    let headers = [
        ("host only", 0x5a1c_6a86_df9d_4096_b1d5_a65e_0862_f19a),
        ("TPM2 only", 0x0c7c_c07b_1176_4591_9c4b_0bea_08bc_20fe),
        ("null", 0x0584_69da_f6f5_4324_8005_49da_0f8e_a2fb),
        ("user-scoped", 0xef4a_c136_79a9_480e_a7db_6889_7f9f_165d),
        ("unknown", 0x0123_4567_89ab_cdef_0123_4567_89ab_cdef),
    ];
    for (name, header) in headers {
        write_credentials(&server.credentials(), &server.root, header);
        assert_eq!(server.open(true).err(), Some(Error::NotTpmBound), "{name}");
    }
    for (name, copy) in [("not base64", "*"), ("cut short", "FBQljBiiQM2Q")] {
        fs::write(&sealed, copy).unwrap();
        assert_eq!(server.open(true).err(), Some(Error::NotTpmBound), "{name}");
    }
    fs::remove_file(&sealed).unwrap();
    assert_eq!(server.open(true).err(), Some(Error::NotTpmBound), "missing");
    assert!(!server.profile().exists());
}

#[test]
fn each_system_scoped_host_and_tpm2_header_is_accepted() {
    let server = Server::new();
    for header in [
        0x93a8_9409_4874_4490_90ca_f2fc_93ca_b553,
        0xaf49_50a8_4913_4eb1_a738_4630_4ff3_0c05,
        0x1414_2588_18a2_40cd_900b_ce86_2db5_c7b9,
        0xafbf_eaac_eb6a_4a37_9541_9d13_5c47_f37b,
    ] {
        write_credentials(&server.credentials(), &server.root, header);
        assert_eq!(server.open(true).err(), None, "{header:x}");
    }
}

#[test]
fn a_new_profile_gets_a_store_and_a_key_file() {
    let server = Server::new();
    let refused = server.open(false).err();
    let first = server.open(true).unwrap().0.key;
    let again = server.open(false).unwrap().0.key;
    assert!(matches!(refused, Some(Error::NoProfile(_))), "{refused:?}");
    assert!(server.profile().join(DATABASE).exists());
    assert_eq!(first, again);
    assert_ne!(first, Server::new().open(true).unwrap().0.key);
}

#[test]
fn the_key_file_is_versioned_whole_and_wraps_the_store_key_as_store_key() {
    let server = Server::new();
    let key = server.open(true).unwrap().0.key;
    let written = files(&server.profile());
    let others: Vec<&str> = written
        .keys()
        .map(String::as_str)
        .filter(|name| !name.starts_with(DATABASE))
        .collect();
    let file = &written[KEY_FILE];
    let sealed = &file[KEY_FILE_MAGIC.len() + 1..file.len() - CHECKSUM_LEN];
    let root = server.root_key();
    assert_eq!(others, [KEY_FILE]);
    assert!(file.starts_with(b"merle-keys\x01"));
    assert_eq!(root.0.unseal("store-key", sealed).unwrap().as_slice(), key.0);
    assert!(root.0.unseal("account:store-key", sealed).is_none());
}

#[cfg(unix)]
#[test]
fn only_the_owner_can_read_the_key_file() {
    use std::os::unix::fs::PermissionsExt;
    let server = Server::new();
    server.passwords();
    let mode = fs::metadata(server.key_file()).unwrap().permissions().mode();
    assert_eq!(mode & 0o7777, 0o600);
}

#[test]
fn a_store_whose_key_file_is_missing_is_refused_and_nothing_is_written() {
    let server = Server::new();
    server.passwords();
    fs::remove_file(server.key_file()).unwrap();
    fs::remove_file(server.profile().join("mail.db.open.lock")).unwrap();
    let before = files(&server.profile());
    for create in [true, false] {
        assert_eq!(
            server.open(create).err(),
            Some(Error::NoKeyFile(server.key_file().display().to_string()))
        );
    }
    assert!(files(&server.profile()) == before);
}

#[test]
fn another_root_key_is_the_wrong_root_key_not_a_corrupt_file() {
    let server = Server::new();
    server.passwords();
    write_credentials(&server.credentials(), &random(), PINNED_SRK);
    assert_eq!(server.open(true).err(), Some(Error::WrongRootKey));
}

#[test]
fn a_key_file_that_is_cut_changed_or_newer_is_corrupt() {
    let server = Server::new();
    server.passwords();
    let whole = fs::read(server.key_file()).unwrap();
    let body = whole.len() - CHECKSUM_LEN;
    let cut = [0, 1, CHECKSUM_LEN, body, whole.len() - 1].map(|length| whole[..length].to_vec());
    let changed = [0, KEY_FILE_MAGIC.len(), body - 1, body].map(|at| {
        let mut file = whole.clone();
        file[at] ^= 1;
        file
    });
    let mut newer = whole[..body].to_vec();
    newer[KEY_FILE_MAGIC.len()] = KEY_FILE_VERSION_WITH_MORE + 1;
    newer.extend(Sha256::digest(&newer));
    let more = [
        b"x".as_slice(),
        b"s",
        &[SUCCESSOR_FOLLOWS; 70],
        &[WRAPPED_FOLLOWS; WRAPPED_LEN],
    ]
    .map(|more| {
        framed(
            KEY_FILE_MAGIC,
            KEY_FILE_VERSION_WITH_MORE,
            &[&whole[KEY_FILE_MAGIC.len() + 1..body], more].concat(),
        )
    });
    for file in cut.into_iter().chain(changed).chain([newer]).chain(more) {
        fs::write(server.key_file(), &file).unwrap();
        let refused = server.open(true).err();
        assert!(matches!(refused, Some(Error::CorruptKeyFile(_))), "{refused:?}");
        assert!(fs::read(server.key_file()).unwrap() == file);
    }
}

#[test]
fn each_save_seals_the_password_under_a_fresh_nonce_for_its_account() {
    let server = Server::new();
    let (opened, passwords) = server.open(true).unwrap();
    let passwords = passwords.unwrap();
    let rows = [(); 2].map(|()| {
        passwords.set("IMAP.example.com", "ada", "hunter2").unwrap();
        sealed_row(&opened.store, "ada@imap.example.com")
    });
    let root = server.root_key();
    assert_ne!(rows[0][..NONCE_LEN], rows[1][..NONCE_LEN]);
    for row in &rows {
        assert_eq!(
            root.0
                .unseal("account:ada@imap.example.com", row)
                .unwrap()
                .as_slice(),
            b"hunter2"
        );
        assert!(root.0.unseal("ada@imap.example.com", row).is_none());
    }
}

#[test]
fn two_sealed_rows_swapped_in_the_table_do_not_open() {
    let server = Server::new();
    let (opened, passwords) = server.open(true).unwrap();
    let passwords = passwords.unwrap();
    swap_two_rows(&opened.store, &passwords, "one", "two");
    assert_eq!(
        ["ada", "grace"].map(|username| passwords.get(HOST, username)),
        [Err(PasswordError::Sealed), Err(PasswordError::Sealed)]
    );
}

#[test]
fn sealed_passwords_are_kept_per_login_and_there_is_none_for_another() {
    let server = Server::new();
    let passwords = server.passwords();
    passwords.set("imap.example.org", "ada", "one").unwrap();
    passwords.set("imap.example.org", "grace", "two").unwrap();
    assert_eq!(
        (
            passwords.get("IMAP.example.org", "ada"),
            passwords.get("imap.example.org", "grace"),
            passwords.get(HOST, "ada")
        ),
        (Ok(Some("one".into())), Ok(Some("two".into())), Ok(None))
    );
}

#[test]
fn a_sealed_password_that_was_removed_reads_as_none_and_removing_it_again_is_fine() {
    let server = Server::new();
    let passwords = server.passwords();
    passwords.set(HOST, "ada", "one").unwrap();
    passwords.delete(HOST, "ada").unwrap();
    assert_eq!(
        (passwords.get(HOST, "ada"), passwords.delete(HOST, "ada")),
        (Ok(None), Ok(()))
    );
}

#[test]
fn a_sealed_password_signs_its_account_in() {
    let server = Server::new();
    let passwords = server.passwords();
    let account = mail_account(7);
    let refused = account_credential(passwords.clone(), &account, None).unwrap_err();
    passwords.set(HOST, "ada", "hunter2").unwrap();
    let credential = account_credential(passwords, &account, None).unwrap();
    assert_eq!(
        (refused, credential.secret().expose()),
        (Error::NoSuchSecret(7), "hunter2")
    );
}

#[test]
fn a_sealed_refresh_token_cannot_sign_in_without_this_builds_client() {
    let server = Server::new();
    let passwords = server.passwords();
    passwords.set(HOST, "ada", "refresh").unwrap();
    let mut account = mail_account(1);
    account.oauth = Some(Provider::Microsoft);
    assert!(matches!(
        account_credential(passwords, &account, None),
        Err(Error::Key(_))
    ));
}

#[test]
fn a_store_that_fails_to_read_save_or_remove_a_sealed_password_says_which() {
    let server = Server::new();
    let (opened, passwords) = server.open(true).unwrap();
    let passwords = passwords.unwrap();
    passwords.set(HOST, "ada", "one").unwrap();
    opened.store.conn.execute_batch("DROP TABLE credentials").unwrap();
    let read = passwords.get(HOST, "ada");
    let sign_in = account_credential(passwords.clone(), &mail_account(1), None).unwrap_err();
    let saved = passwords.set(HOST, "ada", "two");
    let removed = passwords.delete(HOST, "ada");
    assert!(
        matches!(
            (&read, &sign_in, &saved, &removed),
            (
                Err(PasswordError::Read(_)),
                Error::Password(PasswordError::Read(_)),
                Err(PasswordError::Save(_)),
                Err(PasswordError::Remove(_))
            )
        ),
        "{read:?} {sign_in:?} {saved:?} {removed:?}"
    );
}

#[test]
fn a_rotated_refresh_token_is_read_back_after_the_store_is_reopened() {
    let server = Server::new();
    let passwords = server.passwords();
    passwords.set(HOST, "ada", "first").unwrap();
    assert_eq!(refresh(&passwords, "rotated").as_deref(), Some("first"));
    drop(passwords);
    assert_eq!(server.passwords().get(HOST, "ada"), Ok(Some("rotated".into())));
}

#[test]
fn the_files_on_disk_hold_no_secret_in_the_clear() {
    let server = Server::new();
    let password = random_password();
    let (opened, passwords) = server.open(true).unwrap();
    passwords.unwrap().set(HOST, "ada", &password).unwrap();
    let mut written = files(&server.profile());
    drop(opened.store);
    written.extend(
        files(&server.profile())
            .into_iter()
            .map(|(name, file)| (format!("{name} closed"), file)),
    );
    let (key, root) = (opened.key, server.root_key().0);
    for (name, file) in &written {
        for secret in [
            password.as_bytes(),
            &key.0,
            &root.0,
            key.hex().as_bytes(),
            root.hex().as_bytes(),
        ] {
            assert!(!holds(file, secret), "{name}");
        }
    }
}

#[test]
fn secrets_redact_debug_and_are_wiped_on_drop() {
    fn wiped_on_drop(_: &impl ZeroizeOnDrop) {}
    let key = Key::from_bytes([0x5a; KEY_LEN]);
    let root = RootKey(key.clone());
    let secret = Secret::from("hunter2");
    wiped_on_drop(&key);
    wiped_on_drop(&root.0);
    let derived: Key = derive(&secret, &[7; 16], [8, 1, 1]).unwrap();
    wiped_on_drop(&derived);
    let typed: AskPassphrase = &|_| Ok("hunter2".into());
    let passphrase: Secret = typed(Passphrase::Unlock).unwrap();
    assert_eq!(
        format!("{key:?} {root:?} {secret:?} {derived:?} {passphrase:?}"),
        "Key(redacted) RootKey(Key(redacted)) Secret(redacted) Key(redacted) Secret(redacted)"
    );
}

/// Set in a test that runs itself again as a child process.
const CHILD: &str = "MERLE_TEST_CHILD";

/// The test `name`, run again in a process of its own that logs to its standard error.
fn child(name: &str, server: &Server) -> Command {
    let mut child = Command::new(std::env::current_exe().unwrap());
    child
        .args([&format!("sealed::tests::{name}"), "--exact", "--nocapture"])
        .env(CHILD, "1")
        .env("RUST_BACKTRACE", "full")
        .env(HOME_VARIABLE, server.profile())
        .env("CREDENTIALS_DIRECTORY", server.credentials())
        .current_dir(server.directory.path());
    child
}

#[test]
fn a_root_key_in_the_environment_is_ignored() {
    if std::env::var_os(CHILD).is_some() {
        let refused = open_profile(profile_directory(), Backend::Tpm2, true).err();
        assert_eq!(
            refused,
            Some(Error::Unavailable("systemd passed no credentials".into()))
        );
        return;
    }
    let server = Server::new();
    let root = server.root_key().0.hex();
    let mut child = child("a_root_key_in_the_environment_is_ignored", &server);
    for variable in [ROOT_KEY, "MERLE_ROOT_KEY", "ROOT_KEY", "CREDENTIALS_DIRECTORY"] {
        child.env(variable, &root);
    }
    let output = child.output().unwrap();
    assert!(output.status.success(), "{}", shown(&output));
    assert!(!server.profile().exists());
}

fn shown(output: &Output) -> String {
    let (out, err) = (&output.stdout, &output.stderr);
    format!("{}{}", String::from_utf8_lossy(out), String::from_utf8_lossy(err))
}

/// The libraries that log payloads below `info`, which SEC-3 makes the server's logger cap.
const LOG_PAYLOADS: [&str; 8] = [
    "ureq",
    "ureq_proto",
    "io_imap",
    "rmcp",
    "rustls",
    "hyper",
    "h2",
    "pgp",
];

/// Logs everything a server may: all levels, but `LOG_PAYLOADS` from `info` up.
struct StderrLog;

impl log::Log for StderrLog {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        let library = metadata.target().split("::").next().unwrap();
        metadata.level() <= log::Level::Info || !LOG_PAYLOADS.contains(&library)
    }

    fn log(&self, record: &log::Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let line = format!("{} {}: {}\n", record.level(), record.target(), record.args());
        std::io::stderr().write_all(line.as_bytes()).unwrap();
    }

    fn flush(&self) {}
}

/// Holds the secrets, meets every error, and panics.
fn log_everything_fail_and_crash() {
    log::set_logger(&StderrLog).unwrap();
    log::set_max_level(log::LevelFilter::Trace);
    log::info!("a harmless marker");
    let profile = PathBuf::from(std::env::var_os(HOME_VARIABLE).unwrap());
    let credentials = PathBuf::from(std::env::var_os("CREDENTIALS_DIRECTORY").unwrap());
    let [password, token] = ["password", "token"].map(|name| fs::read_to_string(name).unwrap());
    let root = fs::read(credentials.join(ROOT_KEY)).unwrap();
    let fail = || {
        let error = open_profile(profile_directory(), Backend::Tpm2, true)
            .err()
            .unwrap();
        log::error!("{error} {error:?}");
    };

    let (mut opened, passwords) = open_profile(profile_directory(), Backend::Tpm2, true).unwrap();
    let passwords = passwords.unwrap();
    read_encrypted_mail_and_fail_to(&mut opened.store);
    passwords.set(HOST, "ada", &password).unwrap();
    let held = passwords.get(HOST, "ada").unwrap().unwrap();
    assert_eq!(held.expose(), password);
    log::trace!(
        "{held:?} {:?} {:?}",
        opened.key,
        RootKey::from_credentials(Some(&credentials))
    );
    let mut stranger = mail_account(9);
    stranger.username = "nobody".into();
    let error = account_credential(passwords.clone(), &stranger, None)
        .err()
        .unwrap();
    log::error!("{error} {error:?}");

    write_credentials(&credentials, &root[..31], PINNED_SRK);
    fail();
    write_credentials(&credentials, &root, 0);
    fail();
    write_credentials(&credentials, &random(), PINNED_SRK);
    fail();
    write_credentials(&credentials, &root, PINNED_SRK);
    let key_file = fs::read(profile.join(KEY_FILE)).unwrap();
    fs::write(profile.join(KEY_FILE), &key_file[1..]).unwrap();
    fail();
    fs::remove_file(profile.join(KEY_FILE)).unwrap();
    fail();
    fs::write(profile.join(KEY_FILE), &key_file).unwrap();

    unlock_export_import_and_rotate(&PathBuf::from("locked"));

    swap_two_rows(&opened.store, &passwords, &password, &token);
    let error = passwords.get(HOST, "ada").unwrap_err();
    log::error!("{error} {error:?}");
    passwords.set(HOST, "ada", &password).unwrap();
    let refuse = "CREATE TRIGGER refuse BEFORE INSERT ON credentials
                  BEGIN SELECT RAISE(ABORT, 'no room'); END";
    opened.store.conn.execute_batch(refuse).unwrap();
    refresh(&passwords, &token);
    panic!("crashed while it held {held:?}");
}

/// Reads mail with the secret key in the file `openpgp`, kept in `store`, and then can't, since the row was copied.
fn read_encrypted_mail_and_fail_to(store: &mut Store) {
    let key = fs::read("openpgp").unwrap();
    store.save_secret_key("AB12", &key).unwrap();
    let keys = ReadOnlyKeys(store.secret_keys().unwrap());
    let ada = mail_account(1).identities.sending_from("ada@example.com");
    let draft = Draft {
        to: vec![engine::Address {
            name: None,
            email: ada.email.clone(),
        }],
        text: "Meet at noon.".into(),
        ..Draft::new(&ada)
    };
    let encrypted = mail_pgp::protect(&draft, Protection::SignAndEncrypt, &[], &keys).unwrap();
    let opened = mail_pgp::open(&encrypted, &[], &keys).unwrap();
    log::info!("encrypted mail was read: {}", opened.encrypted);
    store.copy_secret_keys("CD34").unwrap();
    let error = store.secret_keys().unwrap_err();
    log::error!("{error} {error:?}");
}

/// Does all that takes the passphrase in the file `passphrase`, in a profile of its own, and what refuses it.
fn unlock_export_import_and_rotate(profile: &Path) {
    let passphrase = fs::read_to_string("passphrase").unwrap();
    let directory = || Some(profile.to_owned());
    let right = |_| Ok(passphrase.as_str().into());
    let wrong = |_| Ok(passphrase[1..].into());
    let fail = |error: Error| log::error!("{error} {error:?}");
    drop(open_profile_asking(directory(), Backend::DeviceUnlock, &right, true).unwrap());
    let export = export_root_key(directory(), Backend::DeviceUnlock, &right).unwrap();
    log::trace!("{export:?}");
    fail(
        open_profile_asking(directory(), Backend::DeviceUnlock, &wrong, false)
            .err()
            .unwrap(),
    );
    fail(import_root_key(directory(), Backend::Tpm2, export.clone(), &wrong).unwrap_err());
    let key = import_root_key(directory(), Backend::Tpm2, export, &right).unwrap();
    log::trace!("{key:?}");
    rotate_root_key(directory(), Backend::DeviceUnlock, &right).unwrap();
    fail("hunter2".parse::<RootKeyExport>().unwrap_err());
}

#[test]
fn no_secret_reaches_the_output_of_a_process_that_logs_everything_fails_and_crashes() {
    if std::env::var_os(CHILD).is_some() {
        log_everything_fail_and_crash();
    }
    let server = Server::new();
    let [password, token, passphrase] = [random_password(), random_password(), random_password()];
    fs::write(server.directory.path().join("password"), &password).unwrap();
    fs::write(server.directory.path().join("passphrase"), &passphrase).unwrap();
    fs::write(server.directory.path().join("token"), &token).unwrap();
    let ada = engine::Address {
        name: None,
        email: "ada@example.com".into(),
    };
    let mut generated = Generated::default();
    mail_pgp::generate_key(&ada, &mut generated).unwrap();
    let openpgp = generated.0;
    fs::write(server.directory.path().join("openpgp"), &openpgp).unwrap();
    let output = child(
        "no_secret_reaches_the_output_of_a_process_that_logs_everything_fails_and_crashes",
        &server,
    )
    .env("RUST_LOG", "trace")
    .output()
    .unwrap();
    let text = shown(&output);
    let capture = [output.stdout, output.stderr].concat();

    let expected = [
        "a harmless marker",
        "encrypted mail was read: true",
        "SealedPrivateKey(\"CD34\")",
        "Secret(redacted) Key(redacted) Ok(RootKey(Key(redacted)))",
        "NoSuchSecret(9)",
        "Unavailable(",
        "NotTpmBound",
        "WrongRootKey",
        "CorruptKeyFile(",
        "NoKeyFile(",
        "the passphrase unlocked the profile",
        "WrongPassphrase",
        "CorruptExport(",
        "Some(Key(redacted))",
        "Sealed",
        "a new refresh token wasn't saved: The keyring didn't save the password: no room",
        "crashed while it held Secret(redacted)",
    ];
    for expected in expected {
        assert!(text.contains(expected), "no {expected:?} in {text}");
    }
    let key = server.open(false).unwrap().0.key;
    let root = server.root_key().0;
    let locked = Keys::read(&server.directory.path().join("locked").join(KEY_FILE)).unwrap();
    let (derived, unlocked) = opened_by(&locked, &passphrase);
    let secrets: [(&str, &[u8]); 7] = [
        ("passphrase", passphrase.as_bytes()),
        ("key derived from it", &derived.0),
        ("root key it unlocks", &unlocked.0),
        ("password", password.as_bytes()),
        ("refresh token", token.as_bytes()),
        ("store key", &key.0),
        ("root key", &root.0),
    ];
    let openpgp = secret_parts(&openpgp);
    assert!(openpgp.len() > 3, "{}", openpgp.len());
    let openpgp = openpgp.iter().map(|part| ("OpenPGP secret key", part.as_slice()));
    for (name, secret) in secrets.into_iter().chain(openpgp) {
        assert!(!fixture::shows(&capture, secret), "the {name} is in the output");
    }
    let left: Vec<_> = files_named(server.directory.path(), "core");
    assert!(!output.status.success() && left.is_empty(), "{left:?}");
}

/// The secret key that was generated last.
#[derive(Default)]
struct Generated(Vec<u8>);

impl SecretKeyStore for Generated {
    fn save_secret_key(&mut self, _: &Fingerprint, key: Vec<u8>) -> mail_pgp::Result<()> {
        self.0 = key;
        Ok(())
    }

    fn secret_keys(&self) -> mail_pgp::Result<Vec<Vec<u8>>> {
        Ok(vec![self.0.clone()])
    }
}

fn files_named(directory: &Path, start: &str) -> Vec<String> {
    fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.starts_with(start))
        .collect()
}

/// The key derived from `passphrase` and the root key it unwraps, both worked out apart from [`Wrapped`].
fn opened_by(keys: &Keys, passphrase: &str) -> (Key, Key) {
    let wrapped = keys.wrapped.as_ref().unwrap().to_bytes();
    let (cost, rest) = wrapped.split_at(12);
    let (salt, sealed) = rest.split_at(16);
    // RFC 9106's second recommended parameters, as big-endian numbers: 65536 KiB, 3 passes, 4 lanes.
    assert_eq!(cost, [0, 1, 0, 0, 0, 0, 0, 3, 0, 0, 0, 4]);
    let params = argon2::Params::new(65536, 3, 4, Some(32)).unwrap();
    let argon2 = argon2::Argon2::new(
        argon2::Algorithm::Argon2id,
        argon2::Version::V0x13,
        params.clone(),
    );
    let mut derived = Key::from_bytes([0; KEY_LEN]);
    let mut blocks = vec![argon2::Block::new(); params.block_count()];
    argon2
        .hash_password_into_with_memory(passphrase.as_bytes(), salt, &mut derived.0, &mut blocks)
        .unwrap();
    let root = derived
        .unseal_key("root-key", sealed.try_into().unwrap())
        .unwrap();
    (derived, root)
}

#[test]
fn the_root_key_is_wrapped_with_argon2id_beside_its_salt_and_parameters() {
    let salts = [(); 2].map(|()| {
        let server = Server::new();
        let (opened, _) = server.unlock(&|_| Ok("correct horse".into()), true).unwrap();
        let (_, root) = opened_by(&server.keys(), "correct horse");
        let store_key = root.unseal_key("store-key", &server.keys().store_key);
        assert_eq!(store_key, Some(opened.key));
        server.keys().wrapped.unwrap().to_bytes()[12..28].to_vec()
    });
    assert_ne!(salts[0], salts[1]);
}

#[test]
fn a_passphrase_opens_a_new_device_unlock_profile_again() {
    let server = Server::new();
    let asked = std::cell::RefCell::new(Vec::new());
    let typed = |what| {
        asked.borrow_mut().push(what);
        Ok("correct horse".into())
    };
    let passwords = server.unlock(&typed, true).unwrap().1.unwrap();
    passwords.set(HOST, "ada", "hunter2").unwrap();
    drop(passwords);
    let passwords = server.unlock(&typed, true).unwrap().1.unwrap();
    assert_eq!(passwords.get(HOST, "ada"), Ok(Some("hunter2".into())));
    assert_eq!(*asked.borrow(), [Passphrase::New, Passphrase::Unlock]);
}

#[test]
fn a_wrong_passphrase_and_a_corrupt_key_file_are_different_errors() {
    let server = Server::new();
    drop(server.unlock(&|_| Ok("correct horse".into()), true).unwrap());
    let wrong = server.unlock(&|_| Ok("correct horse ".into()), true).err();
    let whole = fs::read(server.key_file()).unwrap();
    let mut refused = Vec::new();
    for at in [
        whole.len() - 1,
        whole.len() - CHECKSUM_LEN - 1,
        whole.len() - CHECKSUM_LEN - WRAPPED_LEN,
    ] {
        let mut changed = whole.clone();
        changed[at] ^= 1;
        fs::write(server.key_file(), changed).unwrap();
        refused.push(server.unlock(&nobody, true).err());
    }
    assert_eq!(wrong, Some(Error::WrongPassphrase));
    let corrupt = Some(Error::CorruptKeyFile("its checksum is wrong".into()));
    assert_eq!(refused, vec![corrupt; 3]);
}

#[test]
fn device_unlock_never_falls_back_to_another_way_to_the_root_key() {
    let server = Server::new();
    let missing = server.unlock(&nobody, false).err();
    server.passwords();
    let sealed_by_the_tpm = server.unlock(&nobody, true).err();
    fs::remove_file(server.key_file()).unwrap();
    let no_key_file = server.unlock(&nobody, true).err();
    assert!(matches!(missing, Some(Error::NoProfile(_))), "{missing:?}");
    assert_eq!(sealed_by_the_tpm, Some(Error::NoPassphrase));
    assert_eq!(
        no_key_file,
        Some(Error::NoKeyFile(server.key_file().display().to_string()))
    );

    let locked = Server::new();
    drop(locked.unlock(&|_| Ok("correct horse".into()), true).unwrap());
    let with_the_tpm = locked.open(true).err();
    let unasked = open_profile(Some(locked.profile()), Backend::DeviceUnlock, true).err();
    assert_eq!(with_the_tpm, Some(Error::WrongRootKey));
    assert!(matches!(unasked, Some(Error::Untyped(_))), "{unasked:?}");
}

#[test]
fn an_import_gives_a_profile_the_passphrase_of_its_export_and_refuses_another_profiles() {
    let (server, stranger) = (Server::new(), Server::new());
    server.passwords().set(HOST, "ada", "hunter2").unwrap();
    stranger.passwords();
    let typed = |_| Ok("correct horse".into());
    let export = RootKeyExport(Wrapped::wrap(&server.root_key(), &"correct horse".into()).unwrap());
    let import = |server: &Server| {
        import_root_key(
            Some(server.profile()),
            Backend::DeviceUnlock,
            export.clone(),
            &typed,
        )
    };
    assert_eq!(
        (import(&stranger), import(&server)),
        (Err(Error::WrongRootKey), Ok(None))
    );
    let passwords = server.unlock(&typed, false).unwrap().1.unwrap();
    assert_eq!(passwords.get(HOST, "ada"), Ok(Some("hunter2".into())));
}

#[test]
fn an_export_that_was_cut_changed_or_asks_for_too_much_memory_is_corrupt() {
    let wrapped = Wrapped::wrap(&Server::new().root_key(), &"correct horse".into()).unwrap();
    let text = RootKeyExport(wrapped.clone()).to_string();
    let (first, second) = text.split_at(80);
    let broken_into_lines = format!("{first}\r\n  {second}\n").parse::<RootKeyExport>();
    assert_eq!(broken_into_lines, Ok(RootKeyExport(wrapped.clone())));
    let mut greedy = wrapped.to_bytes();
    greedy[..4].copy_from_slice(&u32::MAX.to_be_bytes());
    let export = |magic: &[u8], version, body: &[u8]| BASE64_STANDARD.encode(framed(magic, version, body));
    for text in [
        "",
        "*",
        first,
        &text.replacen('b', "c", 1),
        &export(KEY_FILE_MAGIC, 1, &wrapped.to_bytes()),
        &export(b"merle-root-key", 2, &wrapped.to_bytes()),
        &export(b"merle-root-key", 1, &wrapped.to_bytes()[1..]),
        &export(b"merle-root-key", 1, &greedy),
    ] {
        let refused = text.parse::<RootKeyExport>();
        assert!(
            matches!(refused, Err(Error::CorruptExport(_))),
            "{text}: {refused:?}"
        );
    }
}

#[test]
fn a_rotation_reseals_the_store_key_and_every_row_under_a_new_root_key() {
    let server = Server::new();
    let (opened, passwords) = server.open(true).unwrap();
    let passwords = passwords.unwrap();
    swap_two_rows(&opened.store, &passwords, "one", "two");
    let damaged = sealed_row(&opened.store, "grace@imap.example.com");
    passwords.set(HOST, "ada", "hunter2").unwrap();
    let new = server.rotate().unwrap();
    let old = server.root_key().0;

    let keys = server.keys();
    let row = sealed_row(&opened.store, "ada@imap.example.com");
    assert_ne!(new, old);
    assert_eq!(new.unseal_key(STORE_KEY, &keys.store_key), Some(opened.key));
    assert!(old.unseal_key(STORE_KEY, &keys.store_key).is_none());
    let purpose = "account:ada@imap.example.com";
    assert_eq!(new.unseal(purpose, &row).unwrap().as_slice(), b"hunter2");
    assert!(old.unseal(purpose, &row).is_none());
    assert_eq!(sealed_row(&opened.store, "grace@imap.example.com"), damaged);

    assert_eq!(
        server.password_of_ada(),
        Ok(Some("hunter2".into())),
        "with the old key"
    );
    server.give(&new);
    assert_eq!(
        server.password_of_ada(),
        Ok(Some("hunter2".into())),
        "with the new key"
    );
    server.give(&old);
    assert_eq!(
        server.password_of_ada(),
        Err(Error::WrongRootKey),
        "once the new one was used"
    );
}

#[test]
fn a_rotation_whose_new_key_was_never_sealed_gives_the_same_key_again() {
    let server = Server::new();
    server.passwords();
    let new = server.rotate().unwrap();
    assert_eq!(server.rotate(), Ok(new.clone()));
    server.give(&new);
    assert_ne!(server.rotate(), Ok(new));
}

#[test]
fn a_rotation_is_refused_while_a_server_runs_and_without_a_profile() {
    let server = Server::new();
    let missing = server.rotate();
    server.passwords();
    let _syncing = SyncLock::take(&server.profile().join(DATABASE), Holder::Server).unwrap();
    let running = server.rotate();
    assert!(matches!(missing, Err(Error::NoProfile(_))), "{missing:?}");
    assert!(matches!(running, Err(Error::InUse { .. })), "{running:?}");
}

/// It would be under the old root key alone, which no longer opens anything.
#[test]
fn a_password_saved_by_a_process_that_missed_a_rotation_is_refused() {
    let server = Server::new();
    let passwords = server.passwords();
    passwords.set(HOST, "ada", "one").unwrap();
    server.rotate().unwrap();
    let refused = passwords.set(HOST, "ada", "two");
    assert!(matches!(refused, Err(PasswordError::Save(_))), "{refused:?}");
    assert_eq!(server.password_of_ada(), Ok(Some("one".into())));
}

/// Runs what the test `name` does as a child process, which is killed one step later each time until it gets to the
/// end, on a copy of `original` each. Returns how often it was killed, and calls `check` after each.
#[cfg(unix)]
fn killed_at_every_step(name: &str, original: &Server, check: impl Fn(&Server, usize)) -> usize {
    for step in 1.. {
        let server = original.copy();
        let mut child = child(name, &server);
        let output = child
            .env("MERLE_TEST_CRASH_AT", step.to_string())
            .output()
            .unwrap();
        check(&server, step);
        if output.status.success() {
            return step - 1;
        }
        assert_eq!(output.status.code(), None, "{}", shown(&output));
    }
    unreachable!("the child has an end");
}

#[cfg(unix)]
#[test]
fn a_tpm2_rotation_killed_at_any_step_opens_with_the_old_key_or_the_new() {
    if std::env::var_os(CHILD).is_some() {
        rotate_root_key(profile_directory(), Backend::Tpm2, &nobody).unwrap();
        return;
    }
    let original = Server::new();
    let passwords = original.passwords();
    passwords.set(HOST, "ada", "hunter2").unwrap();
    passwords.set(HOST, "grace", "secret").unwrap();
    drop(passwords);
    let check = |server: &Server, step| {
        let passwords = server.passwords();
        let kept = ["ada", "grace"].map(|name| passwords.get(HOST, name).unwrap());
        assert_eq!(
            kept,
            [Some("hunter2".into()), Some("secret".into())],
            "step {step}"
        );
        drop(passwords);
        server.give(&server.rotate().unwrap());
        assert_eq!(
            server.password_of_ada(),
            Ok(Some("hunter2".into())),
            "step {step}, rotated"
        );
    };
    let name = "a_tpm2_rotation_killed_at_any_step_opens_with_the_old_key_or_the_new";
    // Around putting the new key file in place, and around the commit of the rows.
    assert_eq!(killed_at_every_step(name, &original, check), 4);
}

#[cfg(unix)]
#[test]
fn a_device_unlock_rotation_killed_at_any_step_opens_with_the_passphrase() {
    let typed = |_| Ok("correct horse".into());
    if std::env::var_os(CHILD).is_some() {
        assert_eq!(
            rotate_root_key(profile_directory(), Backend::DeviceUnlock, &typed),
            Ok(None)
        );
        return;
    }
    let original = Server::new();
    let passwords = original.unlock(&typed, true).unwrap().1.unwrap();
    passwords.set(HOST, "ada", "hunter2").unwrap();
    drop(passwords);
    let check = |server: &Server, step| {
        let (_, passwords) = server.unlock(&typed, false).unwrap();
        assert_eq!(
            passwords.unwrap().get(HOST, "ada"),
            Ok(Some("hunter2".into())),
            "step {step}"
        );
        assert!(server.keys().successor.is_none(), "step {step}");
    };
    let name = "a_device_unlock_rotation_killed_at_any_step_opens_with_the_passphrase";
    // As with the TPM2, and around the key file that wraps the new root key under the passphrase.
    assert_eq!(killed_at_every_step(name, &original, check), 6);
}

#[test]
fn a_server_seals_each_private_key_for_its_purpose_and_fingerprint() {
    let server = Server::new();
    let mut store = server.open(true).unwrap().0.store;
    let (openpgp, smime) = (private_key(), private_key());
    store.save_secret_key("AB12", &openpgp).unwrap();
    store.save_smime_identity("AB12", &smime, b"chain").unwrap();
    let root = server.root_key().0;
    for (table, purpose, key) in [
        ("secret_keys", "openpgp:AB12", &openpgp),
        ("smime_identities", "smime:AB12", &smime),
    ] {
        let (row, sealed) = private_key_row(&store, table);
        assert!(sealed, "{table}");
        assert_eq!(root.unseal(purpose, &row).as_deref(), Some(key), "{table}");
    }
    assert_eq!(private_keys(&store), both(&openpgp, &smime));
}

#[test]
fn a_removed_secret_key_is_gone_and_the_others_stay() {
    let server = Server::new();
    let mut store = server.open(true).unwrap().0.store;
    store.save_secret_key("AB12", b"openpgp").unwrap();
    store.save_secret_key("CD34", b"another").unwrap();
    let removed = [(); 2].map(|()| store.remove_secret_key("AB12").unwrap());
    assert_eq!(
        (removed, store.secret_keys().unwrap()),
        ([true, false], vec![b"another".to_vec()])
    );
}

#[test]
fn a_private_key_copied_to_another_fingerprint_does_not_open() {
    let server = Server::new();
    let mut store = server.open(true).unwrap().0.store;
    store.save_secret_key("AB12", b"openpgp").unwrap();
    store.save_smime_identity("AB12", b"smime", b"chain").unwrap();
    store.copy_secret_keys("CD34").unwrap();
    let copy = "INSERT INTO smime_identities (fingerprint, key, chain, sealed)
                SELECT 'CD34', key, chain, sealed FROM smime_identities";
    store.conn.execute_batch(copy).unwrap();
    let copied = Error::SealedPrivateKey("CD34".into());
    assert_eq!(store.secret_keys(), Err(copied.clone()));
    assert_eq!(store.smime_identities(), Err(copied));

    let swap = "DELETE FROM secret_keys;
                INSERT INTO secret_keys (fingerprint, key, sealed)
                SELECT fingerprint, key, sealed FROM smime_identities WHERE fingerprint = 'AB12'";
    store.conn.execute_batch(swap).unwrap();
    assert_eq!(
        store.secret_keys(),
        Err(Error::SealedPrivateKey("AB12".into())),
        "an S/MIME key"
    );
}

#[test]
fn a_sealed_private_key_does_not_open_without_the_root_key() {
    let server = Server::new();
    let mut opened = server.open(true).unwrap().0;
    opened.store.save_secret_key("AB12", b"openpgp").unwrap();
    let mut rootless = Store::open(&opened.database, &Key::from_bytes(opened.key.0)).unwrap();
    let refused = Err(Error::SealedPrivateKey("AB12".into()));
    assert_eq!(rootless.secret_keys(), refused);
    assert_eq!(
        Store::open(&opened.database, &opened.key).unwrap().secret_keys(),
        Ok(vec![b"openpgp".to_vec()])
    );
    rootless.save_secret_key("AB12", b"planted").unwrap();
    assert_eq!(opened.store.secret_keys(), refused, "an unsealed key on a server");
}

#[test]
fn the_decrypted_database_of_a_server_holds_no_private_key() {
    let server = Server::new();
    // Short keys share a page, which splits as more come, and a long one runs over several.
    let mut keys: Vec<Vec<u8>> = (0..40).map(|_| [random(), random(), random()].concat()).collect();
    keys.push(private_key());
    let mut store = server.open(true).unwrap().0.store;
    for key in &keys {
        for save in [
            "INSERT INTO secret_keys (fingerprint, key) VALUES (hex(randomblob(20)), ?1)",
            "INSERT INTO smime_identities (fingerprint, key, chain) VALUES (hex(randomblob(20)), ?1, 'chain')",
        ] {
            store.conn.execute(save, [key]).unwrap();
        }
    }
    for key in [&keys[0], &keys[40]] {
        assert!(
            decrypted_holds_any(&mut store, &[key]),
            "the search finds nothing"
        );
    }
    drop(store);

    let mut store = server.open(true).unwrap().0.store;
    let log = server.profile().join(format!("{DATABASE}-wal"));
    assert_eq!(fs::metadata(log).unwrap().len(), 0);
    keys.push(private_key());
    store.save_secret_key("CD34", &keys[41]).unwrap();
    let all: Vec<&[u8]> = keys.iter().map(Vec::as_slice).collect();
    assert!(!decrypted_holds_any(&mut store, &all));
    assert_eq!(store.secret_keys(), Ok(keys));
}

#[cfg(unix)]
#[test]
fn sealing_the_keys_of_an_older_profile_killed_at_any_step_leaves_them_readable() {
    if std::env::var_os(CHILD).is_some() {
        drop(open_profile(profile_directory(), Backend::Tpm2, false).unwrap());
        return;
    }
    let (openpgp, smime) = (private_key(), private_key());
    let original = Server::new();
    keep_unsealed(&original.open(true).unwrap().0.store, &openpgp, &smime);
    let check = |server: &Server, step| {
        let mut store = server.open(false).unwrap().0.store;
        assert_eq!(private_keys(&store), both(&openpgp, &smime), "step {step}");
        for table in ["secret_keys", "smime_identities"] {
            assert!(private_key_row(&store, table).1, "step {step}, {table}");
        }
        assert!(
            !decrypted_holds_any(&mut store, &[&openpgp, &smime]),
            "step {step}"
        );
        let log = server.profile().join(format!("{DATABASE}-wal"));
        assert_eq!(fs::metadata(log).unwrap().len(), 0, "step {step}");
    };
    let name = "sealing_the_keys_of_an_older_profile_killed_at_any_step_leaves_them_readable";
    // After each row, and after the commit.
    assert_eq!(killed_at_every_step(name, &original, check), 3);
}

#[test]
fn a_rotation_reseals_the_private_keys() {
    let server = Server::new();
    let mut store = server.open(true).unwrap().0.store;
    store.save_secret_key("AB12", b"openpgp").unwrap();
    store.save_smime_identity("AB12", b"smime", b"chain").unwrap();
    let new = server.rotate().unwrap();
    let old = server.root_key().0;
    for (table, purpose) in [
        ("secret_keys", "openpgp:AB12"),
        ("smime_identities", "smime:AB12"),
    ] {
        let (row, _) = private_key_row(&store, table);
        assert!(new.unseal(purpose, &row).is_some(), "{table}");
        assert!(old.unseal(purpose, &row).is_none(), "{table}");
    }
    for root in [old, new] {
        server.give(&root);
        let store = server.open(false).unwrap().0.store;
        assert_eq!(private_keys(&store), both(b"openpgp", b"smime"));
    }
}

/// As with a password, it would be under a root key that no longer opens anything.
#[test]
fn a_private_key_saved_by_a_process_that_missed_a_rotation_is_refused() {
    let server = Server::new();
    let mut store = server.open(true).unwrap().0.store;
    store.save_secret_key("AB12", b"openpgp").unwrap();
    server.rotate().unwrap();
    assert_eq!(
        store.save_secret_key("AB12", b"another"),
        Err(Error::RootKeyReplaced)
    );
    assert_eq!(
        store.save_smime_identity("AB12", b"smime", b"chain"),
        Err(Error::RootKeyReplaced)
    );
    let store = server.open(false).unwrap().0.store;
    assert_eq!(private_keys(&store), (vec![b"openpgp".to_vec()], vec![]));
}
