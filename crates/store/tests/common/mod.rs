#![allow(dead_code)] // guard: each test binary uses a different subset of these helpers

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use engine::{
    Account, AccountId, Address, Envelope, Flags, Identities, Identity, Mailbox, MailboxId, MailboxRole,
    MessageSummary, Protocol, Query, TlsMode, Uid,
};
use mail_store::{Key, Order, Store, StoredMessage};
use tempfile::TempDir;

pub struct Fixture {
    pub dir: TempDir,
    pub path: PathBuf,
    pub store: Store,
    pub inbox: MailboxId,
}

pub fn key() -> Key {
    Key::from_bytes([0x11; 32])
}

pub fn account(id: u64) -> Account {
    Account {
        id: AccountId(id),
        name: None,
        protocol: Protocol::Imap,
        host: "127.0.0.1".into(),
        port: 3143,
        tls: TlsMode::Plain,
        username: format!("user{id}"),
        smtp: engine::SmtpServer::named_like("127.0.0.1", &format!("user{id}")),
        identities: Identities::new(Identity {
            name: Some("Alice".into()),
            email: format!("alice{id}@example.com"),
            reply_to: None,
            signature: String::new(),
        }),
        oauth: None,
    }
}

pub fn mailbox(name: &str) -> Mailbox {
    Mailbox {
        name: name.into(),
        delimiter: Some('/'),
        role: (name == "INBOX").then_some(MailboxRole::Inbox),
        spare_role: None,
        sync: None,
    }
}

/// A store with account 1 and its INBOX.
pub fn open() -> Fixture {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("mail.db");
    let mut store = Store::open_new(&path, &key()).unwrap();
    store.save_account(&account(1)).unwrap();
    let inbox = store.save_mailbox(AccountId(1), &mailbox("INBOX")).unwrap();
    Fixture {
        dir,
        path,
        store,
        inbox,
    }
}

/// The store's database, as other code with its key opens it.
pub fn database(fixture: &Fixture) -> rusqlite::Connection {
    database_at(&fixture.path)
}

/// The database at `path`, new when there is none, as other code with the store's key opens it.
pub fn database_at(path: &Path) -> rusqlite::Connection {
    let database = rusqlite::Connection::open(path).unwrap();
    let key = "11".repeat(32);
    database
        .execute_batch(&format!("PRAGMA key = \"x'{key}'\";"))
        .unwrap();
    database
}

pub fn address(email: &str) -> Address {
    Address {
        name: None,
        email: email.into(),
    }
}

pub fn message(uid: u32, subject: &str) -> MessageSummary {
    MessageSummary {
        uid: Uid::new(uid).unwrap(),
        flags: Flags::default(),
        envelope: Envelope {
            from: vec![address("bob@example.com")],
            to: vec![address("alice1@example.com")],
            subject: Some(subject.into()),
            message_id: Some(format!("{uid}@example.com")),
            ..Envelope::default()
        },
        modseq: None,
    }
}

/// The messages `query` finds, best match first.
pub fn search(store: &Store, query: &str, limit: usize) -> Vec<StoredMessage> {
    store
        .search(&Query::parse(query), Order::Relevance, limit)
        .unwrap()
        .messages
}

/// The stored copy as the server reported it.
pub fn summary(stored: &StoredMessage) -> MessageSummary {
    MessageSummary {
        uid: stored.uid.unwrap(),
        flags: stored.flags.clone(),
        envelope: stored.envelope.clone(),
        modseq: stored.modseq,
    }
}

/// The median of nine timed runs of `f`, after one run to warm the page cache: one slow run on a
/// shared CI runner doesn't move it.
pub fn median<T>(mut f: impl FnMut() -> T) -> Duration {
    std::hint::black_box(f());
    let mut times: Vec<Duration> = (0..9)
        .map(|_| {
            let start = Instant::now();
            std::hint::black_box(f());
            start.elapsed()
        })
        .collect();
    times.sort_unstable();
    times[times.len() / 2]
}

/// The [`median`] of `f`, failing when it is over `budget`.
pub fn median_under<T>(label: &str, budget: Duration, f: impl FnMut() -> T) -> Duration {
    let typical = median(f);
    assert!(typical < budget, "median {label}: {typical:?}, budget {budget:?}");
    typical
}
