use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::process::{Command, Output};

use base64::prelude::{BASE64_STANDARD_NO_PAD, BASE64_URL_SAFE_NO_PAD};
use engine::testing::{TokenEndpoint, test_client};
use engine::{Credential, Provider};
use tempfile::TempDir;
use zeroize::ZeroizeOnDrop;

use super::*;
use crate::key::tests::account as mail_account;
use crate::key::{credential_in, open_backend_in};
use crate::{Backend, DATABASE, HOME_VARIABLE, Passwords, WithPasswords, open_profile};

const HOST: &str = "imap.example.com";
const PINNED_SRK: u128 = HOST_AND_TPM2[2];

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
        give_root_key(&server.credentials(), &server.root, PINNED_SRK);
        server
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
            create,
        )
    }

    fn root_key(&self) -> RootKey {
        RootKey(Key::from_bytes(self.root.as_slice().try_into().unwrap()))
    }

    fn passwords(&self) -> Passwords {
        self.open(true).unwrap().1.unwrap()
    }
}

fn random() -> [u8; KEY_LEN] {
    let mut bytes = [0; KEY_LEN];
    getrandom::fill(&mut bytes).unwrap();
    bytes
}

fn random_password() -> String {
    BASE64_STANDARD.encode(random())
}

fn give_root_key(credentials: &Path, root: &[u8], header: u128) {
    fs::write(credentials.join(ROOT_KEY), root).unwrap();
    let encrypted = BASE64_STANDARD.encode([header.to_be_bytes().as_slice(), &random(), &random()].concat());
    let (first, second) = encrypted.split_at(69);
    fs::write(credentials.join(SEALED_ROOT_KEY), format!("{first}\n{second}\n")).unwrap();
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
    let Credential::OAuth(grant) = credential_in(passwords.clone(), &account, Some(client)).unwrap() else {
        panic!("an OAuth account signs in with a grant");
    };
    grant.access_token().unwrap();
    TokenEndpoint::field(&endpoint.requests()[0], "refresh_token")
}

#[test]
fn only_keyring_and_tpm2_are_backends() {
    assert_eq!(
        ["keyring", "tpm2", "TPM2", "", "passphrase"].map(str::parse::<Backend>),
        [
            Ok(Backend::Keyring),
            Ok(Backend::Tpm2),
            Err(Error::UnknownBackend("TPM2".into())),
            Err(Error::UnknownBackend(String::new())),
            Err(Error::UnknownBackend("passphrase".into())),
        ]
    );
}

#[test]
fn tpm2_without_a_credentials_directory_fails_and_never_touches_the_keyring() {
    let keyring = keyring_core::mock::Store::new().unwrap();
    keyring_core::set_default_store(keyring.clone());
    let server = Server::new();
    let refused = open_backend_in(Some(server.profile()), Backend::Tpm2, None, true).err();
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
        give_root_key(&server.credentials(), &vec![7; length], PINNED_SRK);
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
        give_root_key(&server.credentials(), &server.root, header);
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
        give_root_key(&server.credentials(), &server.root, header);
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
    assert_eq!(root.unseal("store-key", sealed).unwrap().as_slice(), key.0);
    assert!(root.unseal("account:store-key", sealed).is_none());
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
    give_root_key(&server.credentials(), &random(), PINNED_SRK);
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
    newer[KEY_FILE_MAGIC.len()] = KEY_FILE_VERSION + 1;
    newer.extend(Sha256::digest(&newer));
    for file in cut.into_iter().chain(changed).chain([newer]) {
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
            root.unseal("account:ada@imap.example.com", row)
                .unwrap()
                .as_slice(),
            b"hunter2"
        );
        assert!(root.unseal("ada@imap.example.com", row).is_none());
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
    let passwords = Server::new().passwords();
    passwords.set("imap.example.org", "ada", "one").unwrap();
    passwords.set("imap.example.org", "grace", "two").unwrap();
    assert_eq!(
        (
            passwords.get("IMAP.example.org", "ada"),
            passwords.get("imap.example.org", "grace"),
            passwords.get(HOST, "ada")
        ),
        (Ok(Some("one".to_owned())), Ok(Some("two".to_owned())), Ok(None))
    );
}

#[test]
fn a_sealed_password_that_was_removed_reads_as_none_and_removing_it_again_is_fine() {
    let passwords = Server::new().passwords();
    passwords.set(HOST, "ada", "one").unwrap();
    passwords.delete(HOST, "ada").unwrap();
    assert_eq!(
        (passwords.get(HOST, "ada"), passwords.delete(HOST, "ada")),
        (Ok(None), Ok(()))
    );
}

#[test]
fn a_sealed_password_signs_its_account_in() {
    let passwords = Server::new().passwords();
    let account = mail_account(7);
    let refused = credential_in(passwords.clone(), &account, None).unwrap_err();
    passwords.set(HOST, "ada", "hunter2").unwrap();
    let credential = credential_in(passwords, &account, None).unwrap();
    assert_eq!(
        (refused, credential.secret().as_str()),
        (Error::NoSuchSecret(7), "hunter2")
    );
}

#[test]
fn a_sealed_refresh_token_cannot_sign_in_without_this_builds_client() {
    let passwords = Server::new().passwords();
    passwords.set(HOST, "ada", "refresh").unwrap();
    let mut account = mail_account(1);
    account.oauth = Some(Provider::Microsoft);
    assert!(matches!(
        credential_in(passwords, &account, None),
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
    let sign_in = credential_in(passwords.clone(), &mail_account(1), None).unwrap_err();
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
    assert_eq!(
        server.passwords().get(HOST, "ada"),
        Ok(Some("rotated".to_owned()))
    );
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
    let secret = Secret::new("hunter2".into());
    wiped_on_drop(&key);
    wiped_on_drop(&root.0);
    wiped_on_drop(&secret.0);
    assert_eq!(
        format!("{key:?} {root:?} {secret:?}"),
        "Key(redacted) RootKey(Key(redacted)) Secret(redacted)"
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
        let refused = open_profile(Backend::Tpm2, true).err();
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
const LOG_PAYLOADS: [&str; 7] = ["ureq", "ureq_proto", "io_imap", "rmcp", "rustls", "hyper", "h2"];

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
        let error = open_profile(Backend::Tpm2, true).err().unwrap();
        log::error!("{error} {error:?}");
    };

    let (opened, passwords) = open_profile(Backend::Tpm2, true).unwrap();
    let passwords = passwords.unwrap();
    passwords.set(HOST, "ada", &password).unwrap();
    let held = passwords.secret(HOST, "ada").unwrap().unwrap();
    assert_eq!(held.expose(), password);
    log::trace!(
        "{held:?} {:?} {:?}",
        opened.key,
        RootKey::from_credentials(Some(&credentials))
    );
    let mut stranger = mail_account(9);
    stranger.username = "nobody".into();
    let error = credential_in(passwords.clone(), &stranger, None).err().unwrap();
    log::error!("{error} {error:?}");

    give_root_key(&credentials, &root[..31], PINNED_SRK);
    fail();
    give_root_key(&credentials, &root, 0);
    fail();
    give_root_key(&credentials, &random(), PINNED_SRK);
    fail();
    give_root_key(&credentials, &root, PINNED_SRK);
    let key_file = fs::read(profile.join(KEY_FILE)).unwrap();
    fs::write(profile.join(KEY_FILE), &key_file[1..]).unwrap();
    fail();
    fs::remove_file(profile.join(KEY_FILE)).unwrap();
    fail();
    fs::write(profile.join(KEY_FILE), &key_file).unwrap();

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

/// `secret` as a log could show it: as it is, in hex, base64, base64url and percent-encoded, and as
/// `Debug` prints bytes.
fn spellings(secret: &[u8]) -> Vec<Vec<u8>> {
    let hex: String = secret.iter().map(|byte| format!("{byte:02x}")).collect();
    let percent = secret.iter().fold(String::new(), |mut text, byte| {
        match byte.is_ascii_alphanumeric() {
            true => text.push(char::from(*byte)),
            false => write!(text, "%{byte:02X}").unwrap(),
        }
        text
    });
    let debug = format!("{secret:?}");
    vec![
        secret.to_vec(),
        hex.to_uppercase().into_bytes(),
        hex.into_bytes(),
        BASE64_STANDARD_NO_PAD.encode(secret).into_bytes(),
        BASE64_URL_SAFE_NO_PAD.encode(secret).into_bytes(),
        percent.into_bytes(),
        debug.trim_matches(['[', ']']).as_bytes().to_vec(),
    ]
}

const DUMP_ROW: usize = 16;

/// The bytes of a hex dump's row in `line`, in groups of one or two bytes, without the row's text
/// column. `--` stands for each byte a short row lacks.
fn hex_row(line: &str) -> Vec<u8> {
    let (mut longest, mut run) = (Vec::new(), Vec::new());
    for word in line.split_whitespace() {
        let digits = word.trim_end_matches('-');
        let is_group = matches!(digits.len(), 2 | 4) && digits.bytes().all(|byte| byte.is_ascii_hexdigit());
        if !is_group {
            run.clear();
            continue;
        }
        let bytes = (0..digits.len()).step_by(2);
        run.extend(bytes.map(|at| u8::from_str_radix(&digits[at..at + 2], 16).unwrap()));
        if run.len() > longest.len() {
            longest.clone_from(&run);
        }
    }
    longest.truncate(DUMP_ROW);
    longest
}

/// The bytes of every hex dump in `text`, whose rows would split a secret.
fn hex_dumps(text: &str) -> Vec<u8> {
    text.lines().flat_map(hex_row).collect()
}

#[test]
fn a_secret_split_across_the_rows_of_a_hex_dump_is_found() {
    let ureq_proto = "\
TRACE ureq_proto::util: 7b22 7265 6672 6573 685f 746f 6b65 6e22  {\"refresh_token\"
TRACE ureq_proto::util: 3a22 6875 6e74 6572 3268 756e 7465 7232  :\"hunter2hunter2
TRACE ureq_proto::util: 6875 6e74 6572 3222 7d-- ---- ---- ----  hunter2\"}.......
";
    let hexdump = "\
00000000  7b 22 72 65 66 72 65 73  68 5f 74 6f 6b 65 6e 22  |{\"refresh_token\"|
00000010  3a 22 68 75 6e 74 65 72  32 68 75 6e 74 65 72 32  |:\"hunter2hunter2|
00000020  68 75 6e 74 65 72 32 22  7d                       |hunter2\"}|
";
    for dump in [ureq_proto, hexdump] {
        let bytes = hex_dumps(dump);
        assert_eq!(bytes, br#"{"refresh_token":"hunter2hunter2hunter2"}"#, "{dump}");
    }
}

#[test]
fn no_secret_reaches_the_output_of_a_process_that_logs_everything_fails_and_crashes() {
    if std::env::var_os(CHILD).is_some() {
        log_everything_fail_and_crash();
    }
    let server = Server::new();
    let [password, token] = [random_password(), random_password()];
    fs::write(server.directory.path().join("password"), &password).unwrap();
    fs::write(server.directory.path().join("token"), &token).unwrap();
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
        "Secret(redacted) Key(redacted) Ok(RootKey(Key(redacted)))",
        "NoSuchSecret(9)",
        "Unavailable(",
        "NotTpmBound",
        "WrongRootKey",
        "CorruptKeyFile(",
        "NoKeyFile(",
        "Sealed",
        "a new refresh token wasn't saved: The keyring didn't save the password: no room",
        "crashed while it held Secret(redacted)",
    ];
    for expected in expected {
        assert!(text.contains(expected), "no {expected:?} in {text}");
    }
    let key = server.open(false).unwrap().0.key;
    let root = server.root_key().0;
    let dumped = hex_dumps(&text);
    let secrets: [(&str, &[u8]); 4] = [
        ("password", password.as_bytes()),
        ("refresh token", token.as_bytes()),
        ("store key", &key.0),
        ("root key", &root.0),
    ];
    for (name, secret) in secrets {
        for spelling in spellings(secret) {
            assert!(!holds(&capture, &spelling), "the {name} is in the output");
            assert!(
                !holds(&dumped, &spelling),
                "the {name} is in a hex dump in the output"
            );
        }
    }
    let left: Vec<_> = files_named(server.directory.path(), "core");
    assert!(!output.status.success() && left.is_empty(), "{left:?}");
}

fn files_named(directory: &Path, start: &str) -> Vec<String> {
    fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.starts_with(start))
        .collect()
}
