//! The local mail database: SQLCipher-encrypted SQLite with an FTS5 search index (ADR-0003).

mod accounts;
mod address_book;
mod agent_changes;
mod agent_log;
mod categories;
mod client_log;
mod config;
mod contacts;
mod drafts;
mod files;
mod grants;
mod import;
mod junk;
mod key;
mod listing;
mod local;
mod meetings;
mod messages;
mod outbox;
mod parts;
mod passkeys;
mod passphrase;
mod places;
mod pop3;
mod remote;
mod rules;
mod sealed;
mod search;
mod sender_photos;
mod sends;
mod settings;
mod snooze;
mod tab_preview;
mod tabs;
mod templates;
mod thread;
mod trust;
mod writer;

use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Once};
use std::time::{Duration, Instant};

use rusqlite::config::DbConfig;
use rusqlite::{Connection, ErrorCode, TransactionBehavior};

pub use accounts::GravatarAnswer;
pub use address_book::{BookImport, BookRow, KeptContact, ServedCard, WaitingCard, random_name};
pub use agent_changes::{
    AGENT_CHANGES_PER_DAY, AGENT_CHANGES_PER_MINUTE, AgentChange, ChangeRefused, GRANTS_COUNT_AS,
    LoggedChange, Undone,
};
pub use agent_log::{
    AGENT_DRAFTS, AGENT_SENDS_PER_DAY, AGENT_SENDS_PER_HOUR, AgentCall, AgentDraft, AgentSend,
    AgentSendState, SendRefused,
};
pub use categories::FormerCategory;
pub use client_log::ClientAction;
pub use config::{PublicEndpoint, ServerConfig};
pub use drafts::{Departure, UNDO_SEND_MAX, UNDO_SEND_MIN, UNDO_SEND_SECONDS};
pub use files::ReadKept;
pub use grants::{Agent, AgentGrant, AuthRefused, GrantName, TokenKey, new_secret};
pub use import::{FoundFolder, FoundMail, IMPORTED, ImportReport, Place, Skipped, Unimportable, find_mail};
pub use key::{
    Backend, DATABASE, HOME_VARIABLE, KEYRING_SERVICE, Key, KeySource, KeyringKey, OpenedProfile, PROFILE,
    PasswordError, Passwords, WithPasswords, account_credential, create_private, export_root_key,
    import_root_key, open_profile, open_profile_asking, password_login, profile_directory, rotate_root_key,
};
#[cfg(any(test, feature = "testing"))]
pub use key::{TestKey, open_server_profile};
pub use listing::{DatedThread, ThreadRow};
pub use meetings::{Meeting, MeetingChange};
#[cfg(any(test, feature = "testing"))]
pub use messages::bodies_loaded;
pub use messages::{SNIPPET_CHARS, StoredMessage};
pub use outbox::FailedDraft;
pub use parts::KEPT_PARTS_LIMIT;
pub use passkeys::Passkey;
pub use passphrase::{AskPassphrase, Passphrase, RootKeyExport};
pub use places::AttachmentPlace;
pub use remote::{Agreement, CodeTrade, Tokens, Traded};
#[cfg(any(test, feature = "testing"))]
pub use sealed::give_root_key;
use sealed::{KeyFile, ROOT_KEY, SEALED_ROOT_KEY};
pub use sealed::{SEAL_COMMAND, to_journal};
pub use search::{Found, Order};
pub use sends::{AskedBy, Leave, QueuedSend, SEND_WAITS, SENDS_WAITING, SendDigest};
pub use settings::{KeptKey, KeyBackup};
pub use tab_preview::{TabPreview, TakenBy};
pub use tabs::DeletedTab;
pub use templates::Template;
pub use trust::{FORMER_KEY, KnownSender, MessageTrust};
pub use writer::{Holder, SyncLock};

/// Store errors. Messages are owned strings so the enum crosses FFI unchanged (ADR-0005).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("wrong database key, or not a Merle database")]
    WrongKey,
    #[error("database key: {0}")]
    Key(String),
    #[error("database: {0}")]
    Database(String),
    #[error("no stored message {0}")]
    NoSuchMessage(u64),
    #[error("no stored mailbox {0:?}")]
    NoSuchMailbox(String),
    #[error("a mailbox named {0:?} exists already")]
    MailboxExists(String),
    #[error("UIDVALIDITY of {0:?} is not the one the action was made under")]
    StaleUidValidity(String),
    #[error("the server made that change already, and it can't be taken back")]
    Irreversible,
    #[error("this profile is open in {holder} (pid {pid}). Stop it or use another profile.")]
    InUse { holder: Holder, pid: u32 },
    #[error(transparent)]
    Tab(#[from] engine::TabRefused),
    #[error(transparent)]
    Rule(#[from] engine::RuleRefused),
    #[error(transparent)]
    Password(#[from] PasswordError),
    #[error("no password saved for account {0}")]
    NoSuchSecret(u64),
    #[error("there is no secret backend {0:?}: use keyring, tpm2 or device-unlock")]
    UnknownBackend(String),
    #[error("the configuration is refused: {0}")]
    Config(String),
    #[error("the root key is unavailable: {0}")]
    Unavailable(String),
    #[error(
        "the root key isn't sealed to this machine and its TPM2. As root, run `{SEAL_COMMAND}`, and load what it writes both decrypted, as {ROOT_KEY}, and as it is, as {SEALED_ROOT_KEY}"
    )]
    NotTpmBound,
    #[error("the root key can't be set here. As root, run `{SEAL_COMMAND}`, then restart the server")]
    RootKeySetOutside,
    #[error("the root key is not the one this profile was made with")]
    WrongRootKey,
    #[error("the root key was replaced meanwhile, so try again")]
    RootKeyReplaced,
    #[error(
        "the private key {0} doesn't open: its row was changed, or sealed for another key or under another root key"
    )]
    SealedPrivateKey(String),
    #[error("the key file is corrupt: {0}")]
    CorruptKeyFile(String),
    #[error("no passphrase was given: {0}")]
    Untyped(String),
    #[error("the passphrase is wrong")]
    WrongPassphrase,
    #[error("no passphrase unlocks this profile yet. Import an export of its root key here first.")]
    NoPassphrase,
    #[error("the export is corrupt: {0}")]
    CorruptExport(String),
    #[error("the mail here can't be opened, because its key file {0} is missing. Restore it from a backup.")]
    NoKeyFile(String),
    #[error("there is no data directory to keep mail in: set RUST_MAIL_HOME")]
    NoProfileDirectory,
    #[error("there is no mail store at {0}. Start Merle and add an account first.")]
    NoProfile(String),
}

pub type Result<T> = std::result::Result<T, Error>;

impl From<rusqlite::Error> for Error {
    fn from(error: rusqlite::Error) -> Self {
        Error::Database(error.to_string())
    }
}

const MIGRATIONS: &[&str] = &[
    include_str!("../migrations/0001_init.sql"),
    include_str!("../migrations/0002_contacts.sql"),
    include_str!("../migrations/0003_outbox_actions.sql"),
    include_str!("../migrations/0004_body_fetch.sql"),
    include_str!("../migrations/0005_draft_cancelled.sql"),
    include_str!("../migrations/0006_history_below.sql"),
    include_str!("../migrations/0007_synced_at.sql"),
    include_str!("../migrations/0008_outbox_refusals.sql"),
    include_str!("../migrations/0009_drafts_and_contacts.sql"),
    include_str!("../migrations/0010_undo.sql"),
    include_str!("../migrations/0011_settings.sql"),
    include_str!("../migrations/0012_remote_content.sql"),
    include_str!("../migrations/0013_cached_parts.sql"),
    include_str!("../migrations/0014_account_name.sql"),
    include_str!("../migrations/0015_openpgp.sql"),
    include_str!("../migrations/0016_snooze_and_schedule.sql"),
    include_str!("../migrations/0017_rich_drafts.sql"),
    include_str!("../migrations/0018_key_discovery.sql"),
    include_str!("../migrations/0019_smime.sql"),
    include_str!("../migrations/0020_smtp_server.sql"),
    include_str!("../migrations/0021_agent_sends.sql"),
    include_str!("../migrations/0022_full_compare_owed.sql"),
    include_str!("../migrations/0023_pop3.sql"),
    include_str!("../migrations/0024_oauth.sql"),
    include_str!("../migrations/0025_agent_recipients.sql"),
    include_str!("../migrations/0026_pending_keys.sql"),
    include_str!("../migrations/0027_snippets.sql"),
    include_str!("../migrations/0028_kept_files.sql"),
    include_str!("../migrations/0029_attachment_places.sql"),
    include_str!("../migrations/0030_mailbox_threads.sql"),
    include_str!("../migrations/0031_drafts_owed.sql"),
    include_str!("../migrations/0032_agent_changes.sql"),
    include_str!("../migrations/0033_attachment_charsets.sql"),
    include_str!("../migrations/0034_written_html.sql"),
    include_str!("../migrations/0035_junk.sql"),
    include_str!("../migrations/0036_named_text_charsets.sql"),
    include_str!("../migrations/0037_junk_undo.sql"),
    include_str!("../migrations/0038_account_photo.sql"),
    include_str!("../migrations/0039_categories.sql"),
    include_str!("../migrations/0040_spare_roles.sql"),
    include_str!("../migrations/0041_trashed_drafts.sql"),
    include_str!("../migrations/0042_agent_log_append_only.sql"),
    include_str!("../migrations/0043_draft_copies.sql"),
    include_str!("../migrations/0044_credentials.sql"),
    include_str!("../migrations/0045_client_log.sql"),
    include_str!("../migrations/0046_identity_addresses.sql"),
    include_str!("../migrations/0047_sealed_private_keys.sql"),
    include_str!("../migrations/0048_key_dates.sql"),
    include_str!("../migrations/0049_agent_access.sql"),
    include_str!("../migrations/0050_agent_grants.sql"),
    include_str!("../migrations/0051_google_photo.sql"),
    include_str!("../migrations/0052_agent_agreement.sql"),
    include_str!("../migrations/0053_login_refused.sql"),
    include_str!("../migrations/0054_remote_grants.sql"),
    include_str!("../migrations/0055_server_sends.sql"),
    include_str!("../migrations/0056_own_tabs.sql"),
    include_str!("../migrations/0057_noted_marks.sql"),
    include_str!("../migrations/0058_gravatar_answer.sql"),
    include_str!("../migrations/0059_google_name_offered.sql"),
    include_str!("../migrations/0060_meetings.sql"),
    include_str!("../migrations/0061_rules.sql"),
    include_str!("../migrations/0062_imported.sql"),
    include_str!("../migrations/0063_wrote_at.sql"),
    include_str!("../migrations/0064_words_per_tab.sql"),
    include_str!("../migrations/0065_sender_photos.sql"),
    include_str!("../migrations/0066_photo_offer_declined.sql"),
    include_str!("../migrations/0067_subject_order.sql"),
    include_str!("../migrations/0068_draft_formatting.sql"),
    include_str!("../migrations/0069_address_book.sql"),
    include_str!("../migrations/0070_trust.sql"),
    include_str!("../migrations/0071_templates.sql"),
];

/// Stores older than this schema version hold messages whose senders and recipients were never
/// counted as contacts.
const CONTACTS_BACKFILLED: usize = 9;
/// Stores older than this schema version hold bodies stored before messages had a snippet.
const SNIPPETS_BACKFILLED: usize = 27;
/// Stores older than this schema version don't say when a contact last wrote.
const WROTE_AT_BACKFILLED: usize = 63;
/// Stores older than this schema version hold drafts written as Markdown.
const FORMATTING_BACKFILLED: usize = 68;

/// SQLite counts itself as ready before it runs SQLCipher's own set-up, so a second thread opening its
/// first database in that gap would have its key refused. The first open of a process does both here.
static SQLCIPHER_SET_UP: Once = Once::new();

/// One profile's database. Not `Sync`: give each thread its own `Store`.
pub struct Store {
    conn: Connection,
    next_draft: u64,
    /// On a server, what the private keys in the database are sealed under.
    root: Option<Arc<KeyFile>>,
}

/// Page cache of [`Store::open_with_large_cache`], in KiB. SQLite's default (about 2 MB) is smaller
/// than the `contacts_rank` index at 20,000 contacts, so autocomplete would re-read and decrypt pages
/// on every keystroke and miss its 5 ms target. The cost is at most 6 MB more resident memory, and
/// only after a large table has been scanned.
const PAGE_CACHE_KIB: u32 = 8000;

/// Prepared statements kept per connection: storing one message runs more different ones than
/// rusqlite's default of 16 holds.
const STATEMENT_CACHE: usize = 64;

impl Store {
    /// Opens or creates the database at `path`, encrypted with `key`, and brings its schema up to
    /// date.
    pub fn open(path: &Path, key: &Key) -> Result<Store> {
        SQLCIPHER_SET_UP.call_once(|| drop(Connection::open_in_memory()));
        let conn = Connection::open(path)?;
        conn.set_prepared_statement_cache_capacity(STATEMENT_CACHE);
        // Without it SQLite plans by the bound values, so it parses a cached statement again for each new one.
        conn.set_db_config(DbConfig::SQLITE_DBCONFIG_ENABLE_QPSG, true)?;
        conn.execute_batch(&key.pragma())
            .map_err(|_| Error::Key("SQLCipher refused the key".into()))?;
        match conn.query_row("SELECT count(*) FROM sqlite_master", [], |_| Ok(())) {
            Err(rusqlite::Error::SqliteFailure(e, _)) if e.code == ErrorCode::NotADatabase => {
                return Err(Error::WrongKey);
            }
            other => other?,
        }
        enable_wal(&conn)?;
        conn.execute_batch("PRAGMA synchronous = NORMAL; PRAGMA foreign_keys = ON;")?;
        let mut store = Store {
            conn,
            next_draft: 1,
            root: key.1.clone(),
        };
        store.migrate()?;
        store.next_draft = outbox::first_free_draft_id(&store.conn)?;
        Ok(store)
    }

    /// [`Store::open`] of a new file, for tests. It is a copy of an empty store kept beside the test
    /// program: running every migration again would be most of what a test's store costs.
    #[cfg(any(test, feature = "testing"))]
    pub fn open_new(path: &Path, key: &Key) -> Result<Store> {
        use std::hash::{DefaultHasher, Hash as _, Hasher as _};

        let failed = |error: std::io::Error| Error::Database(format!("cannot copy an empty store: {error}"));
        let mut hasher = DefaultHasher::new();
        (MIGRATIONS, key.pragma().as_str()).hash(&mut hasher);
        let program = std::env::current_exe().map_err(failed)?;
        let empty = program.with_file_name(format!("empty-store-{:016x}.db", hasher.finish()));
        if !empty.exists() {
            let made = tempfile::NamedTempFile::new_in(empty.parent().unwrap_or(Path::new(".")))
                .map_err(failed)?
                .into_temp_path();
            drop(Store::open(&made, key)?);
            if let Err(error) = made.persist(&empty)
                && !empty.exists()
            {
                return Err(failed(error.error));
            }
        }
        std::fs::copy(&empty, path).map_err(failed)?;
        Store::open(path, key)
    }

    /// [`Store::open`] with a page cache large enough to suggest contacts at every keystroke, for the
    /// one connection of a process that does.
    pub fn open_with_large_cache(path: &Path, key: &Key) -> Result<Store> {
        let store = Store::open(path, key)?;
        store
            .conn
            .execute_batch(&format!("PRAGMA cache_size = -{PAGE_CACHE_KIB};"))?;
        Ok(store)
    }

    /// Frees the pages this connection caches; it reads those it needs again.
    pub fn release_page_cache(&self) -> Result<()> {
        Ok(self.conn.execute_batch("PRAGMA shrink_memory;")?)
    }

    /// How many bytes of pages this connection caches, for tests.
    #[cfg(any(test, feature = "testing"))]
    pub fn page_cache_bytes(&self) -> i32 {
        self.connection_status(rusqlite::ffi::SQLITE_DBSTATUS_CACHE_USED)
    }

    /// How many pages this connection has read from the file, and so checked and decrypted, for tests.
    #[cfg(any(test, feature = "testing"))]
    pub fn pages_read(&self) -> i32 {
        self.connection_status(rusqlite::ffi::SQLITE_DBSTATUS_CACHE_MISS)
    }

    #[cfg(any(test, feature = "testing"))]
    fn connection_status(&self, asked: std::ffi::c_int) -> i32 {
        let (mut current, mut highest) = (0, 0);
        #[allow(unsafe_code)]
        // SAFETY: the connection is open as long as `self`, and SQLite only writes the two integers.
        let answer = unsafe {
            rusqlite::ffi::sqlite3_db_status(self.conn.handle(), asked, &raw mut current, &raw mut highest, 0)
        };
        assert_eq!(answer, rusqlite::ffi::SQLITE_OK);
        current
    }

    /// Opens the database at `path` with the key from `keys`, holding an exclusive lock on
    /// `<path>.open.lock` throughout. A key source that creates its key on first use (`KeyringKey`)
    /// is check-then-act: two processes or threads opening a new profile at once would each
    /// create a key, and the database would end up encrypted with the one that was overwritten.
    pub fn open_with(path: &Path, keys: &dyn KeySource) -> Result<Store> {
        Ok(Store::open_keyed(path, keys)?.0)
    }

    /// [`Store::open_with`], and the key it read.
    fn open_keyed(path: &Path, keys: &dyn KeySource) -> Result<(Store, Key)> {
        let _opening = opening(path)?;
        let key = if holds_mail(path) {
            keys.key()
        } else {
            keys.new_key()
        }?;
        Ok((Store::open(path, &key)?, key))
    }

    /// What SQLite finds wrong with the database file and with its rows' references, for tests.
    #[cfg(any(test, feature = "testing"))]
    pub fn damage(&self) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT * FROM pragma_integrity_check WHERE integrity_check <> 'ok'
             UNION ALL SELECT \"table\" || ' refers to a row that is not in ' || parent FROM pragma_foreign_key_check",
        )?;
        let rows = stmt.query_map([], |row| row.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn migrate(&mut self) -> Result<()> {
        let tx = self.write()?;
        let applied: usize = tx.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if applied < MIGRATIONS.len() {
            for sql in &MIGRATIONS[applied..] {
                tx.execute_batch(sql)?;
            }
            tx.pragma_update(None, "user_version", MIGRATIONS.len())?;
        }
        if applied < CONTACTS_BACKFILLED {
            contacts::backfill(&tx)?;
        }
        if applied < WROTE_AT_BACKFILLED {
            contacts::backfill_wrote_at(&tx)?;
        }
        if applied < SNIPPETS_BACKFILLED {
            messages::mark_snippets_owed(&tx)?;
        }
        if applied < FORMATTING_BACKFILLED {
            drafts::backfill_formatting(&tx)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// What `read` returns, with everything it reads as of one moment: a write another
    /// connection commits meanwhile shows in none of it.
    pub fn snapshot<T>(&self, read: impl FnOnce(&Self) -> T) -> Result<T> {
        let _reading = self.conn.unchecked_transaction()?;
        Ok(read(self))
    }

    /// Has every write fail from now on, as on a disk turned read-only, for tests.
    #[cfg(any(test, feature = "testing"))]
    pub fn refuse_writes(&self) {
        self.conn
            .pragma_update(None, "query_only", true)
            .expect("SQLite knows query_only");
    }

    /// Takes the write lock up front: a deferred transaction that reads first fails with
    /// SQLITE_BUSY, without waiting, when another connection commits before its first write.
    fn write(&mut self) -> Result<rusqlite::Transaction<'_>> {
        Ok(self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?)
    }
}

/// The lock on opening the database at `path`, and on changing the key file beside it.
fn opening(path: &Path) -> Result<File> {
    let lock = File::create(beside(path, ".open.lock")).map_err(lock_error)?;
    lock.lock().map_err(lock_error)?;
    Ok(lock)
}

/// Whether the database at `path` was written to. SQLite creates it empty.
fn holds_mail(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|file| file.len() > 0)
}

/// The file named as the database at `path` with `suffix` added.
fn beside(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

#[allow(clippy::needless_pass_by_value)] // guard: used as a `map_err` callback, which hands the error over
fn lock_error(error: std::io::Error) -> Error {
    Error::Database(format!("cannot lock the database: {error}"))
}

/// SQLite does not call the busy handler for the switch to WAL, which upgrades a read lock: a
/// connection racing another one on a new file gets SQLITE_BUSY at once, so retry it ourselves.
fn enable_wal(conn: &Connection) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match conn.query_row("PRAGMA journal_mode = WAL", [], |_| Ok(())) {
            Err(rusqlite::Error::SqliteFailure(e, _))
                if e.code == ErrorCode::DatabaseBusy && Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(10));
            }
            other => return Ok(other?),
        }
    }
}

/// The `detail` column of SQLite's plan for `sql`.
#[cfg(test)]
pub(crate) fn query_plan(
    store: &Store,
    sql: &str,
    params: impl IntoIterator<Item: rusqlite::ToSql>,
) -> Vec<String> {
    let mut stmt = store.conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
    stmt.query_map(rusqlite::params_from_iter(params), |row| row.get(3))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

#[cfg(test)]
mod tests {
    use std::fs;

    use engine::{MailboxId, Uid};
    use tempfile::TempDir;

    use super::*;

    pub(crate) fn test_key() -> Key {
        TestKey.key().unwrap()
    }

    /// A profile at `path` as a version of the app with only the first `applied` migrations left it.
    /// One transaction, like [`Store::migrate`]: syncing the disk per statement is slow on Windows.
    pub(crate) fn old_profile(path: &Path, applied: usize) -> Connection {
        let conn = Connection::open(path).unwrap();
        conn.execute_batch(&format!("PRAGMA key = \"x'{}'\"; BEGIN;", test_key().hex()))
            .unwrap();
        for sql in &MIGRATIONS[..applied] {
            conn.execute_batch(sql).unwrap();
        }
        conn.pragma_update(None, "user_version", applied).unwrap();
        conn.execute_batch("COMMIT").unwrap();
        conn
    }

    /// How many migrations come before the one containing `sql`.
    pub(crate) fn migrations_before(sql: &str) -> usize {
        MIGRATIONS
            .iter()
            .position(|migration| migration.contains(sql))
            .unwrap()
    }

    /// The median of `runs` timed runs of `f`, after one run to warm the page cache.
    pub(crate) fn median<T>(runs: usize, mut f: impl FnMut() -> T) -> Duration {
        std::hint::black_box(f());
        let mut times: Vec<Duration> = (0..runs)
            .map(|_| {
                let started = Instant::now();
                std::hint::black_box(f());
                started.elapsed()
            })
            .collect();
        times.sort_unstable();
        times[times.len() / 2]
    }

    fn create(dir: &TempDir) -> std::path::PathBuf {
        let path = dir.path().join("mail.db");
        Store::open_new(&path, &test_key()).unwrap();
        path
    }

    #[test]
    fn only_a_connection_that_asks_has_the_large_page_cache() {
        let dir = TempDir::new().unwrap();
        let path = create(&dir);
        let cache_size = |store: Store| -> i64 {
            store
                .conn
                .query_row("PRAGMA cache_size", [], |row| row.get(0))
                .unwrap()
        };
        let sqlites_own: i64 = Connection::open_in_memory()
            .unwrap()
            .query_row("PRAGMA cache_size", [], |row| row.get(0))
            .unwrap();
        assert_eq!(
            [
                cache_size(Store::open(&path, &test_key()).unwrap()),
                cache_size(Store::open_with_large_cache(&path, &test_key()).unwrap()),
            ],
            [sqlites_own, -8000]
        );
    }

    #[test]
    fn releasing_the_page_cache_lets_go_of_the_pages_read() {
        let dir = TempDir::new().unwrap();
        let store = Store::open_with_large_cache(&create(&dir), &test_key()).unwrap();
        store
            .conn
            .execute_batch(
                "CREATE TABLE filler AS WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n
                 LIMIT 1000) SELECT randomblob(1000) AS bytes FROM n; SELECT sum(length(bytes)) FROM filler;",
            )
            .unwrap();
        let before = store.page_cache_bytes();
        store.release_page_cache().unwrap();
        let after = store.page_cache_bytes();
        assert!(
            before > 1_000_000 && after < 100_000,
            "{before} bytes, then {after}"
        );
    }

    /// A store at the schema version before snippets, holding a body for each of `texts`.
    fn store_from_before_snippets(dir: &TempDir, texts: &[&str]) -> std::path::PathBuf {
        let before = migrations_before("ADD COLUMN snippet");
        let path = dir.path().join("mail.db");
        let conn = old_profile(&path, before);
        conn.execute(
            "INSERT INTO accounts (id, host, port, tls, username) VALUES (1, 'h', 993, 'implicit', 'u')",
            [],
        )
        .unwrap();
        for (id, text) in (1..).zip(texts) {
            conn.execute(
                "INSERT INTO messages (id, account_id, sender, recipients, cc, refs) VALUES (?1, 1, '', '', '', '')",
                [id],
            )
            .unwrap();
            let raw = format!("Subject: Note\r\nContent-Type: text/plain\r\n\r\n{text}\r\n");
            conn.execute(
                "INSERT INTO bodies (message_id, raw, complete) VALUES (?1, ?2, 1)",
                rusqlite::params![id, miniz_oxide::deflate::compress_to_vec(raw.as_bytes(), 6)],
            )
            .unwrap();
        }
        path
    }

    fn snippets(store: &Store) -> Vec<String> {
        store
            .conn
            .prepare("SELECT snippet FROM messages ORDER BY id")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    #[test]
    fn a_cached_statement_is_not_parsed_again_for_new_values() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&create(&dir), &test_key()).unwrap();
        let mailboxes_of = "SELECT b.name FROM mailbox_messages c JOIN mailboxes b
                            ON b.id = c.mailbox_id WHERE c.message_id = ?1";
        for id in 1..=3 {
            let mut mailboxes = store.conn.prepare_cached(mailboxes_of).unwrap();
            assert!(!mailboxes.exists([id]).unwrap());
        }
        let mailboxes = store.conn.prepare_cached(mailboxes_of).unwrap();
        assert_eq!(mailboxes.get_status(rusqlite::StatementStatus::RePrepare), 0);
    }

    #[test]
    fn a_wrong_key_is_refused_without_naming_either_key() {
        let dir = TempDir::new().unwrap();
        let path = create(&dir);
        let other = Key::from_bytes([7; 32]);
        let error = Store::open(&path, &other).err().unwrap();
        assert_eq!(error, Error::WrongKey);
        let shown = format!("{error} {error:?}");
        assert!(!shown.contains(&other.hex()) && !shown.contains(&test_key().hex()));
    }

    #[test]
    fn plain_sqlite_cannot_read_the_file() {
        let dir = TempDir::new().unwrap();
        let path = create(&dir);
        let plain = Connection::open(&path).unwrap();
        let read = plain.query_row("SELECT count(*) FROM sqlite_master", [], |_| Ok(()));
        assert!(matches!(
            read,
            Err(rusqlite::Error::SqliteFailure(e, _)) if e.code == ErrorCode::NotADatabase
        ));
    }

    #[test]
    fn migrations_run_in_the_order_of_their_numbered_files() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/migrations");
        let mut files: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        files.sort();
        let numbers: Vec<String> = files.iter().map(|name| name[..4].to_owned()).collect();
        let contents: Vec<String> = files
            .iter()
            .map(|name| fs::read_to_string(format!("{dir}/{name}")).unwrap())
            .collect();
        let expected: Vec<String> = (1..=MIGRATIONS.len()).map(|n| format!("{n:04}")).collect();
        let migrations: Vec<String> = MIGRATIONS.iter().map(std::string::ToString::to_string).collect();
        assert_eq!((numbers, contents), (expected, migrations));
    }

    #[test]
    fn profile_at_any_earlier_schema_version_upgrades_with_its_messages() {
        for applied in 1..MIGRATIONS.len() {
            let dir = TempDir::new().unwrap();
            let path = dir.path().join("mail.db");
            let conn = old_profile(&path, applied);
            conn.execute_batch(
                "INSERT INTO accounts (id, host, port, tls, username) VALUES (1, 'h', 993, 'implicit', 'u');
                 INSERT INTO mailboxes (id, account_id, name) VALUES (1, 1, 'INBOX');
                 INSERT INTO messages (id, account_id, sender, recipients, cc, refs) VALUES (1, 1, '', '', '', '');
                 INSERT INTO mailbox_messages (message_id, mailbox_id, uid, flags, keywords)
                     VALUES (1, 1, 7, 0, '');",
            )
            .unwrap();
            drop(conn);
            let store = Store::open(&path, &test_key()).unwrap();
            let uids = store.uids(MailboxId(1)).unwrap();
            assert_eq!(uids, [Uid::new(7).unwrap()], "from version {applied}");
        }
    }

    #[test]
    fn owed_snippets_are_filled_after_open_a_batch_at_a_time_and_resume_after_a_restart() {
        let dir = TempDir::new().unwrap();
        let path = store_from_before_snippets(&dir, &["One.", "Two.", "Three."]);
        let mut store = Store::open(&path, &test_key()).unwrap();
        let at_open = (snippets(&store), store.owes_snippets().unwrap());
        assert_eq!(at_open, (vec![String::new(); 3], true));
        assert_eq!(store.fill_owed_snippets(2).unwrap(), 2);
        drop(store);
        let mut store = Store::open(&path, &test_key()).unwrap();
        assert_eq!(snippets(&store), ["One.", "Two.", ""]);
        assert_eq!(store.fill_owed_snippets(2).unwrap(), 1);
        assert_eq!(store.fill_owed_snippets(2).unwrap(), 0);
        assert_eq!(snippets(&store), ["One.", "Two.", "Three."]);
        assert!(!store.owes_snippets().unwrap());
    }

    #[test]
    fn another_connection_can_write_while_owed_snippets_are_parsed() {
        let dir = TempDir::new().unwrap();
        let path = store_from_before_snippets(&dir, &["One.", "Two.", "Three."]);
        let mut store = Store::open(&path, &test_key()).unwrap();
        let other = Store::open(&path, &test_key()).unwrap();
        other.conn.busy_timeout(Duration::ZERO).unwrap();
        let filled = store
            .fill_owed_snippets_with(10, |_| {
                other
                    .conn
                    .execute("UPDATE messages SET snippet = 'Newer.' WHERE id = 2", [])
                    .unwrap();
                "Older.".to_owned()
            })
            .unwrap();
        assert_eq!(
            (filled, snippets(&store)),
            (
                3,
                vec!["Older.".to_owned(), "Newer.".to_owned(), "Older.".to_owned()]
            )
        );
    }

    #[test]
    fn an_attachment_read_as_text_by_its_name_gets_its_charset_on_upgrade() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("mail.db");
        let conn = old_profile(&path, migrations_before("'%.csv'"));
        let raw = b"MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"b\"\r\n\r\n\
            --b\r\nContent-Type: text/plain\r\n\r\nOne file.\r\n\
            --b\r\nContent-Type: application/csv; charset=windows-1252; name=\"a.csv\"\r\n\
            Content-Disposition: attachment\r\n\r\nM\xfcller\r\n--b--\r\n";
        conn.execute_batch(
            "INSERT INTO accounts (id, host, port, tls, username) VALUES (1, 'h', 993, 'implicit', 'u');
             INSERT INTO messages (id, account_id, sender, recipients, cc, refs) VALUES (1, 1, '', '', '', '');
             INSERT INTO attachments (message_id, part, filename, mime_type, size, section, encoding, body_start, body_end)
             VALUES (1, '0', 'a.csv', 'application/csv', 6, '2', 'plain', 0, 6);",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO bodies (message_id, raw, complete) VALUES (1, ?1, 1)",
            [miniz_oxide::deflate::compress_to_vec(raw, 6)],
        )
        .unwrap();
        drop(conn);
        let mut store = Store::open(&path, &test_key()).unwrap();
        let place = store.attachment_place(engine::MessageId(1), 0).unwrap().unwrap();
        assert_eq!(place.charset.as_deref(), Some("windows-1252"));
    }

    /// Adds an account with an identity for each of `emails`, the one at `default` the default.
    fn account_with_identities(conn: &Connection, emails: &[&str], default: usize) -> rusqlite::Result<()> {
        conn.execute(
            "INSERT INTO accounts (id, host, port, tls, username) VALUES (1, 'h', 993, 'implicit', 'u')",
            [],
        )?;
        for (position, email) in emails.iter().enumerate() {
            conn.execute(
                "INSERT INTO identities (account_id, position, email, signature, is_default)
                 VALUES (1, ?1, ?2, 'signature ' || ?1, ?3)",
                rusqlite::params![position, email, position == default],
            )?;
        }
        Ok(())
    }

    #[test]
    fn an_update_counts_the_accounts_agents_see_as_agreed_to() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("mail.db");
        let conn = old_profile(&path, migrations_before("agreed INTEGER"));
        conn.execute_batch(
            "INSERT INTO accounts (id, host, port, tls, username)
                 VALUES (1, 'h', 993, 'implicit', 'a'), (2, 'h', 993, 'implicit', 'b'),
                     (3, 'h', 993, 'implicit', 'c');
             INSERT INTO agent_accounts (account_id, access, decrypt)
                 VALUES (1, 'read', 0), (2, 'nothing', 1), (3, 'send', 0);
             INSERT INTO settings (name, value) VALUES ('agents_enabled', '1');",
        )
        .unwrap();
        drop(conn);
        let agents = Store::open(&path, &test_key())
            .unwrap()
            .settings()
            .unwrap()
            .agents;
        let seen: Vec<_> = (1..=3)
            .map(|id| agents.sees_account(engine::AccountId(id)))
            .collect();
        assert_eq!(
            (agents.agreed_accounts, seen),
            (
                vec![engine::AccountId(1), engine::AccountId(3)],
                vec![true, false, true]
            )
        );
    }

    #[test]
    fn a_profile_with_an_address_twice_keeps_the_default_one() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("mail.db");
        let conn = old_profile(&path, migrations_before("identities_by_address"));
        let emails = [
            "me@example.org",
            "b@example.org",
            "ME@example.org",
            "B@example.org",
        ];
        account_with_identities(&conn, &emails, 2).unwrap();
        drop(conn);
        let identities = Store::open(&path, &test_key())
            .unwrap()
            .identities(engine::AccountId(1))
            .unwrap();
        let kept: Vec<_> = identities
            .all()
            .into_iter()
            .map(|identity| (identity.email, identity.signature))
            .collect();
        assert_eq!(
            (identities.default_identity().email.as_str(), kept),
            (
                "ME@example.org",
                vec![
                    ("b@example.org".to_owned(), "signature 1".to_owned()),
                    ("ME@example.org".to_owned(), "signature 2".to_owned()),
                ]
            )
        );
    }

    #[test]
    fn keys_from_before_dates_were_kept_have_none_and_keep_their_state() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("mail.db");
        let conn = old_profile(&path, migrations_before("ADD COLUMN backup_at"));
        conn.execute_batch(
            "INSERT INTO secret_keys (fingerprint, key) VALUES ('AB12', x'01');
             INSERT INTO public_keys (address, key, autocrypt_at, origin, acceptance, pending_key, pending_at)
             VALUES ('bob@example.org', x'02', 100, 'autocrypt', 'verified', x'03', 200);",
        )
        .unwrap();
        drop(conn);
        let store = Store::open(&path, &test_key()).unwrap();
        assert_eq!(
            (
                store.secret_keys().unwrap(),
                store.key_backup("AB12").unwrap(),
                store.public_key("bob@example.org").unwrap()
            ),
            (
                vec![vec![1]],
                None,
                Some(KeptKey {
                    key: vec![2],
                    origin: engine::KeyOrigin::Autocrypt,
                    acceptance: engine::Acceptance::Verified,
                    checked_at: None,
                    pending: Some(vec![3]),
                })
            )
        );
    }

    #[test]
    fn the_store_refuses_an_address_an_account_already_sends_from() {
        let dir = TempDir::new().unwrap();
        let store = Store::open(&create(&dir), &test_key()).unwrap();
        let twice = account_with_identities(&store.conn, &["me@example.org", "Me@Example.org"], 0);
        assert_eq!(
            twice.unwrap_err().sqlite_error_code(),
            Some(rusqlite::ErrorCode::ConstraintViolation)
        );
    }

    #[test]
    fn an_account_from_before_smtp_servers_submits_where_it_did() {
        let before = migrations_before("ADD COLUMN smtp_host");
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("mail.db");
        let conn = old_profile(&path, before);
        let logins = [
            ("imap.example.org", "ada"),
            ("mail.example.org", "grace@example.org"),
            ("IMAP.example.net", "alan"),
            ("imap.", "edsger"),
        ];
        for (id, (host, username)) in logins.iter().enumerate() {
            conn.execute(
                "INSERT INTO accounts (id, host, port, tls, username) VALUES (?1, ?2, 993, 'implicit', ?3)",
                rusqlite::params![id, host, username],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO identities (account_id, position, email, signature, is_default)
                 VALUES (?1, 0, 'me@example.org', '', 1)",
                [id],
            )
            .unwrap();
        }
        drop(conn);
        let store = Store::open(&path, &test_key()).unwrap();
        let servers: Vec<_> = store
            .accounts()
            .unwrap()
            .into_iter()
            .map(|account| account.smtp)
            .collect();
        let guessed: Vec<_> = logins
            .iter()
            .map(|(host, username)| engine::SmtpServer::named_like(host, username))
            .collect();
        let hosts: Vec<_> = servers.iter().map(|server| server.host.as_str()).collect();
        assert_eq!(
            (&servers, hosts),
            (
                &guessed,
                vec![
                    "smtp.example.org",
                    "mail.example.org",
                    "IMAP.example.net",
                    "smtp."
                ]
            )
        );
    }

    /// A store from before contacts were ranked, holding `sql`'s rows, opened and upgraded.
    fn upgraded_from_before_contact_ranking(dir: &TempDir, sql: &str) -> Store {
        let path = dir.path().join("mail.db");
        let conn = old_profile(&path, CONTACTS_BACKFILLED - 1);
        conn.execute_batch(
            "INSERT INTO accounts (id, host, port, tls, username) VALUES (1, 'h', 993, 'implicit', 'u');
             INSERT INTO mailboxes (id, account_id, name, role) VALUES (1, 1, 'INBOX', 'inbox');",
        )
        .unwrap();
        conn.execute_batch(sql).unwrap();
        drop(conn);
        drop(Store::open(&path, &test_key()).unwrap());
        Store::open(&path, &test_key()).unwrap()
    }

    fn suggested(store: &Store, prefix: &str) -> Vec<(Option<String>, String)> {
        let found = store.suggest(prefix, 5).unwrap();
        found
            .into_iter()
            .map(|address| (address.name, address.email))
            .collect()
    }

    #[test]
    fn a_store_from_before_contact_counting_counts_its_messages_on_upgrade() {
        let dir = TempDir::new().unwrap();
        let store = upgraded_from_before_contact_ranking(
            &dir,
            "INSERT INTO messages (id, account_id, sender, recipients, cc, refs, date, message_id)
                 VALUES (1, 1, 'Sam\u{1f}sam@example.com', '', '', '', 10, 'm@example.com');
             INSERT INTO mailbox_messages (message_id, mailbox_id, uid, flags, keywords)
                 VALUES (1, 1, 7, 0, '');",
        );
        let counted: u32 = store
            .conn
            .query_row("SELECT received_count FROM contacts", [], |row| row.get(0))
            .unwrap();
        assert_eq!((store.suggest("sam", 5).unwrap().len(), counted), (1, 1));
    }

    #[test]
    fn a_contact_seen_in_the_future_before_the_upgrade_takes_the_name_of_later_mail() {
        let dir = TempDir::new().unwrap();
        let mut store = upgraded_from_before_contact_ranking(
            &dir,
            "INSERT INTO contacts (address, name, words, last_seen, sent_count, received_count)
                 VALUES ('sam@example.com', 'Spoofed', ' spoofed sam@example.com', 4102444800, 0, 1);",
        );
        let real = engine::Address {
            name: Some("Sam Real".into()),
            email: "sam@example.com".into(),
        };
        store
            .record_sent("m@example.com", &[real], std::time::SystemTime::now())
            .unwrap();
        assert_eq!(
            suggested(&store, "sam"),
            [(Some("Sam Real".into()), "sam@example.com".into())]
        );
    }

    #[test]
    fn a_contact_only_received_from_before_the_upgrade_is_hidden_by_its_next_list_mail() {
        let dir = TempDir::new().unwrap();
        let mut store = upgraded_from_before_contact_ranking(
            &dir,
            "INSERT INTO contacts (address, name, words, last_seen, sent_count, received_count) VALUES
                 ('rust-users@lists.example.org', NULL, ' rust-users@lists.example.org', 10, 0, 3),
                 ('rusty@example.org', NULL, ' rusty@example.org', 10, 0, 3);",
        );
        let before = suggested(&store, "rust").len();
        let list_mail = engine::MessageSummary {
            uid: Uid::new(8).unwrap(),
            flags: engine::Flags::default(),
            envelope: engine::Envelope {
                from: vec![engine::Address {
                    name: None,
                    email: "rust-users@lists.example.org".into(),
                }],
                message_id: Some("list@example.org".into()),
                marks: engine::HeaderMarks {
                    discussion: true,
                    ..engine::HeaderMarks::default()
                },
                ..engine::Envelope::default()
            },
            modseq: None,
        };
        store.add_messages(MailboxId(1), &[list_mail]).unwrap();
        assert_eq!(
            (before, suggested(&store, "rust")),
            (2, vec![(None, "rusty@example.org".into())])
        );
    }

    #[test]
    fn an_upgraded_store_says_when_each_contact_wrote_not_when_they_were_answered() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("mail.db");
        let conn = old_profile(&path, migrations_before("ADD COLUMN wrote_at"));
        conn.execute_batch(
            "INSERT INTO accounts (id, host, port, tls, username) VALUES (1, 'h', 993, 'implicit', 'u');
             INSERT INTO mailboxes (id, account_id, name, role)
                 VALUES (1, 1, 'INBOX', 'inbox'), (2, 1, 'Junk', NULL);
             INSERT INTO contacts (address, words, last_seen, sent_count, received_count) VALUES
                 ('reader@example.com', '', 10, 0, 1),
                 ('answered@example.com', '', 900, 1, 2),
                 ('deleted@example.com', '', 900, 1, 1),
                 ('silent@example.com', '', 900, 1, 0);
             INSERT INTO messages (id, account_id, sender, recipients, cc, refs, date) VALUES
                 (1, 1, 'Ann\u{1f}Answered@example.com', '', '', '', 20),
                 (2, 1, 'Ann\u{1f}answered@example.com', '', '', '', 15),
                 (3, 1, 'Ann\u{1f}answered@example.com', '', '', '', 800);
             INSERT INTO mailbox_messages (message_id, mailbox_id, uid, flags, keywords)
                 VALUES (1, 1, 1, 0, ''), (2, 1, 2, 0, ''), (3, 2, 1, 0, '');",
        )
        .unwrap();
        drop(conn);
        let store = Store::open(&path, &test_key()).unwrap();
        let wrote = ["reader", "answered", "deleted", "silent"].map(|who| {
            let contact = store.contact(&format!("{who}@example.com")).unwrap().unwrap();
            contact
                .wrote_at
                .map(|at| at.duration_since(std::time::UNIX_EPOCH).unwrap().as_secs())
        });
        assert_eq!(wrote, [Some(10), Some(20), None, None]);
    }

    #[test]
    fn every_foreign_key_is_indexed() {
        let dir = TempDir::new().unwrap();
        let store = Store::open(&create(&dir), &test_key()).unwrap();
        let mut stmt = store
            .conn
            .prepare(
                "SELECT t.name, f.\"from\" FROM sqlite_master t, pragma_foreign_key_list(t.name) f
                 WHERE t.type = 'table'
                 AND NOT EXISTS (SELECT 1 FROM pragma_index_list(t.name) i,
                     pragma_index_info(i.name) c WHERE c.seqno = 0 AND c.name = f.\"from\")
                 AND NOT EXISTS (SELECT 1 FROM pragma_table_info(t.name) p
                     WHERE p.pk = 1 AND p.type = 'INTEGER' AND p.name = f.\"from\")",
            )
            .unwrap();
        let unindexed: Vec<(String, String)> = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert!(unindexed.is_empty(), "{unindexed:?}");
    }
}
