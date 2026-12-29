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

/// The searches that cost the most, each with its name in `benches/search.rs`: a word in every message,
/// filters alone, and the second search when no message has every word.
pub const COSTLY_QUERIES: [(&str, &str); 5] = [
    ("word_in_every_message", "example"),
    ("filter_alone", "is:unread"),
    ("negated_word", "-w1ord"),
    ("sender_and_either_word", "from:sender42 (w2a OR w3) -is:starred"),
    ("three_words", "w10ord w20ord w30ord"),
];

/// Deterministic xorshift so the corpus is the same on every run.
fn next(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state
}

fn words(state: &mut u64, vocabulary: &[String], count: usize) -> String {
    let picked: Vec<&str> = (0..count)
        .map(|_| vocabulary[next(state) as usize % vocabulary.len()].as_str())
        .collect();
    picked.join(" ")
}

/// Adds `count` messages of random words out of 5,000 (`w0ord`, `w1ord`, …) from 300 senders, with
/// their bodies in the search index.
pub fn fill_with_words(fixture: &mut Fixture, count: u32) {
    let vocabulary: Vec<String> = (0..5000).map(|i| format!("w{i:x}ord")).collect();
    let mut state = 0x2545_f491_4f6c_dd1d;
    let messages: Vec<MessageSummary> = (1..=count)
        .map(|uid| {
            let mut m = message(uid, &words(&mut state, &vocabulary, 6));
            m.envelope.from[0].email = format!("sender{}@example.com", uid % 300);
            m
        })
        .collect();
    let ids = fixture.store.add_messages(fixture.inbox, &messages).unwrap();
    let mut database = database(fixture);
    let filling = database.transaction().unwrap();
    for (id, message) in ids.iter().zip(&messages) {
        let body = words(&mut state, &vocabulary, 50);
        let sender = &message.envelope.from[0].email;
        filling
            .prepare_cached(
                "INSERT OR REPLACE INTO search (rowid, sender, recipients, subject, body)
                 VALUES (?1, ?2, 'alice1@example.com', ?3, ?4)",
            )
            .unwrap()
            .execute((id.0, sender, &message.envelope.subject, body))
            .unwrap();
    }
    filling.commit().unwrap();
}
