use std::sync::atomic::{AtomicUsize, Ordering};

use engine::{Connect, DEFAULT_MAX_BODY, Error};
use tokio::sync::Notify;
use tokio::sync::mpsc::unbounded_channel;

use super::*;
use crate::fetch::{BodyRequest, answer_while_answering, answer_within, newest};
use crate::{NotFetched, fetch_missing};

#[test]
fn only_the_newest_waiting_request_is_downloaded() {
    let (send, mut requests) = unbounded_channel();
    for message in [2, 3, 4] {
        send.send(MessageId(message)).unwrap();
    }
    assert_eq!(
        newest(MessageId(1), &mut requests),
        (MessageId(4), vec![MessageId(1), MessageId(2), MessageId(3)])
    );
}

#[test]
fn the_newest_request_keeps_its_size_limit() {
    let (send, mut requests) = unbounded_channel();
    let request = |message, up_to| BodyRequest {
        message: MessageId(message),
        up_to,
    };
    send.send(request(2, u64::MAX)).unwrap();
    assert_eq!(
        newest(request(1, DEFAULT_MAX_BODY), &mut requests),
        (request(2, u64::MAX), vec![MessageId(1)])
    );
}

#[test]
fn a_download_with_no_answer_fails_as_a_network_error() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let silent = std::future::pending::<engine::Result<()>>();
    let result = runtime.block_on(answer_within(Duration::from_millis(10), silent));
    assert!(matches!(result, Err(Error::Network(_))), "{result:?}");
}

#[test]
fn a_download_runs_past_its_limit_while_chunks_keep_coming() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let answered = Notify::new();
    let chunks = async {
        for _ in 0..20 {
            tokio::time::sleep(Duration::from_millis(10)).await;
            answered.notify_one();
        }
        Ok(())
    };
    let limit = Duration::from_millis(100);
    let result = runtime.block_on(answer_while_answering(limit, &answered, chunks));
    assert!(result.is_ok(), "{result:?}");
    let stalled = std::future::pending::<engine::Result<()>>();
    let result = runtime.block_on(answer_while_answering(limit, &answered, stalled));
    assert!(matches!(result, Err(Error::Network(_))), "{result:?}");
}

/// Sessions with a server, counted.
#[derive(Clone)]
struct Counted {
    server: FakeServer,
    opened: Arc<AtomicUsize>,
}

impl Connect for Counted {
    type Session = FakeSession;

    async fn connect(&self, _account: &Account) -> engine::Result<FakeSession> {
        self.opened.fetch_add(1, Ordering::Relaxed);
        let mut session = self.server.session();
        session.login("demo1@example.org", "secret").await?;
        Ok(session)
    }
}

/// The store synced with two mailboxes of a server, and every message by its subject.
fn two_mailboxes() -> (TempDir, Store, Counted, Vec<(String, MessageId)>) {
    let (directory, _profile, mut store, submission) = handed_over();
    let account = submission.account.id;
    let server = FakeServer::new("demo1@example.org", "secret");
    server.add_mailbox("Lists", None);
    for (mailbox, subject, lines) in [
        ("INBOX", "first", 1),
        ("INBOX", "removed", 1),
        ("INBOX", "large", 100),
        ("INBOX", "last", 1),
        ("Lists", "renumbered", 1),
    ] {
        let text = "See you.\r\n".repeat(lines);
        let raw = format!("Message-ID: <{subject}@example.net>\r\nSubject: {subject}\r\n\r\n{text}");
        server.deliver(mailbox, raw.as_bytes()).unwrap();
    }
    first_synced(&server, &mut store, account);
    let mut messages = Vec::new();
    for (mailbox, _) in store.mailboxes(account).unwrap() {
        for uid in 1..=4 {
            let uid = engine::Uid::new(uid).unwrap();
            if let Some(message) = store.message_at(mailbox, uid).unwrap() {
                messages.push((message.envelope.subject.unwrap_or_default(), message.id));
            }
        }
    }
    let connect = Counted {
        server,
        opened: Arc::default(),
    };
    (directory, store, connect, messages)
}

#[test]
fn missing_bodies_are_fetched_over_one_session_and_those_that_cannot_be_had_say_why() {
    let (_directory, mut store, connect, messages) = two_mailboxes();
    connect
        .server
        .expunge("INBOX", engine::Uid::new(2).unwrap())
        .unwrap();
    connect.server.change_uid_validity("Lists").unwrap();
    let accounts = store.accounts().unwrap();
    let missing = messages.iter().map(|(_, id)| (*id, AccountId(1))).collect();
    let not_fetched = runtime()
        .block_on(fetch_missing(&connect, &mut store, &accounts, missing, 100))
        .unwrap();
    let mut outcomes: Vec<_> = messages
        .into_iter()
        .map(|(subject, id)| {
            let why = not_fetched.iter().find(|(message, _)| *message == id);
            (
                subject,
                store.body(id).unwrap().is_some(),
                why.map(|(_, why)| *why),
            )
        })
        .collect();
    outcomes.sort_by(|a, b| a.0.cmp(&b.0));
    let expected = [
        ("first", true, None),
        ("large", false, Some(NotFetched::TooLarge)),
        ("last", true, None),
        ("removed", false, Some(NotFetched::Gone)),
        ("renumbered", false, Some(NotFetched::Rebuilt)),
    ];
    assert_eq!(
        (outcomes, connect.opened.load(Ordering::Relaxed)),
        (
            expected
                .map(|(subject, stored, why)| (subject.to_owned(), stored, why))
                .to_vec(),
            1
        )
    );
}

#[test]
fn missing_bodies_stop_at_a_connection_that_fails() {
    let (_directory, mut store, connect, messages) = two_mailboxes();
    connect
        .server
        .fail_next("login", Error::Network("connection reset".into()));
    let accounts = store.accounts().unwrap();
    let missing = messages.iter().map(|(_, id)| (*id, AccountId(1))).collect();
    let fetched = runtime().block_on(fetch_missing(&connect, &mut store, &accounts, missing, 1 << 20));
    let stored = messages
        .iter()
        .filter(|(_, id)| store.body(*id).unwrap().is_some());
    assert!(matches!(fetched, Err(Error::Network(_))), "{fetched:?}");
    assert_eq!(stored.count(), 0);
}
