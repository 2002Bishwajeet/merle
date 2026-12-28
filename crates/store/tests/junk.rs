//! Marking mail junk and not junk (#164), what the filter learns from it, and the new Inbox mail
//! it moves, from the engine's fake server into a real store.

mod common;

use common::{account, key, open};
use engine::testing::{FakeServer, FakeSession};
use engine::{
    Account, AccountId, Action, Error, Flags, ImapSession, JUNK, Listed, MailboxId, MailboxRole, Messages,
    NOT_JUNK, NewMail, Pop3Store, Protocol, Uid, UidValidity, filter_junk, filter_stored_junk, replay,
    sync_account, sync_mailbox,
};
use mail_store::Store;

const ACCOUNT: AccountId = AccountId(1);
/// The mail each test starts from: junk, then good, ten of each.
const JUNK_UIDS: std::ops::RangeInclusive<u32> = 1..=10;
const GOOD_UIDS: std::ops::RangeInclusive<u32> = 11..=20;

const PILLS: &str = "Buy cheap pills now, limited offer, claim your prize money";
const LUNCH: &str = "Shall we have lunch on Friday after the meeting, thanks";

fn raw(id: &str, from: &str, headers: &str, text: &str) -> Vec<u8> {
    format!(
        "{headers}From: <{from}>\r\nTo: <alice1@example.com>\r\nSubject: Hello\r\n\
         Message-ID: <{id}@example.org>\r\n\r\n{text}\r\n"
    )
    .into_bytes()
}

fn server() -> FakeServer {
    let server = FakeServer::new("ada", "secret");
    server.add_mailbox("Spam", Some(MailboxRole::Junk));
    server
}

async fn session(server: &FakeServer) -> FakeSession {
    let mut session = server.session();
    session.login("ada", "secret").await.unwrap();
    session
}

async fn sync(server: &FakeServer, store: &mut Store) {
    let mut imap = session(server).await;
    let replayed = replay(&mut imap, store, ACCOUNT).await;
    assert_eq!((replayed.refused, replayed.stopped), (vec![], None));
    sync_account(&mut imap, store, ACCOUNT, |_| {}).await.unwrap();
}

/// Delivers a message, syncs it, and lets the filter judge it: how many it moved.
async fn arrives(server: &FakeServer, store: &mut Store, raw: &[u8]) -> usize {
    server.deliver("INBOX", raw).unwrap();
    sync(server, store).await;
    filter(server, store, ACCOUNT).await
}

/// Lets the filter judge the new mail: how many it moved.
async fn filter(server: &FakeServer, store: &mut Store, account: AccountId) -> usize {
    let mut moved = Vec::new();
    let mut imap = session(server).await;
    filter_junk(&mut imap, store, account, &mut moved).await.unwrap();
    moved.len()
}

fn mailbox(store: &Store, name: &str) -> MailboxId {
    let mailboxes = store.mailboxes(ACCOUNT).unwrap();
    mailboxes.into_iter().find(|(_, m)| m.name == name).unwrap().0
}

fn mark(mailbox: &str, uids: impl IntoIterator<Item = u32>, junk: bool) -> Action {
    Action::Junk {
        messages: Messages {
            mailbox: mailbox.into(),
            uid_validity: UidValidity::new(1).unwrap(),
            uids: uids.into_iter().filter_map(Uid::new).collect(),
        },
        junk,
    }
}

/// The keywords of each message in the mailbox called `name`.
fn keywords(store: &Store, name: &str) -> Vec<Vec<String>> {
    let id = mailbox(store, name);
    let threads = store.threads(id).unwrap();
    threads
        .into_iter()
        .flat_map(|thread| store.thread_messages(id, thread).unwrap())
        .map(|message| message.flags.keywords)
        .collect()
}

fn count(store: &Store, name: &str) -> usize {
    keywords(store, name).len()
}

/// A server with ten junk and ten good messages, synced, none of them marked.
async fn stocked() -> (FakeServer, common::Fixture) {
    let server = server();
    for n in JUNK_UIDS {
        server
            .deliver(
                "INBOX",
                &raw(&format!("junk{n}"), "shop@pills.example", "", PILLS),
            )
            .unwrap();
    }
    for n in GOOD_UIDS {
        server
            .deliver("INBOX", &raw(&format!("good{n}"), "bob@example.com", "", LUNCH))
            .unwrap();
    }
    let mut fixture = open();
    sync(&server, &mut fixture.store).await;
    let inbox = mailbox(&fixture.store, "INBOX");
    for (uids, text) in [(JUNK_UIDS, PILLS), (GOOD_UIDS, LUNCH)] {
        for uid in uids {
            let id = fixture
                .store
                .message_at(inbox, Uid::new(uid).unwrap())
                .unwrap()
                .unwrap()
                .id;
            let from = if text == PILLS {
                "shop@pills.example"
            } else {
                "bob@example.com"
            };
            fixture
                .store
                .save_body(id, &raw(&uid.to_string(), from, "", text))
                .unwrap();
        }
    }
    (server, fixture)
}

/// [`stocked`], with all of it marked: the filter has learned enough to judge.
async fn trained() -> (FakeServer, common::Fixture) {
    let (server, mut fixture) = stocked().await;
    fixture
        .store
        .queue(ACCOUNT, &mark("INBOX", JUNK_UIDS, true))
        .unwrap();
    fixture
        .store
        .queue(ACCOUNT, &mark("INBOX", GOOD_UIDS, false))
        .unwrap();
    sync(&server, &mut fixture.store).await;
    (server, fixture)
}

fn new_junk() -> Vec<u8> {
    raw("new", "deals@pills.example", "", PILLS)
}

/// Good mail its server calls junk.
fn flagged(id: &str) -> Vec<u8> {
    raw(id, "erin@example.com", "X-Spam-Status: Yes, score=9\r\n", LUNCH)
}

fn trust_server(store: &mut Store) {
    let mut settings = store.settings().unwrap();
    settings.junk.trust_server(ACCOUNT, true);
    store.save_settings(&settings).unwrap();
}

#[tokio::test]
async fn marking_junk_moves_mail_to_junk_and_undo_brings_it_back() {
    let (_, mut fixture) = stocked().await;
    let store = &mut fixture.store;
    let undo = store.queue(ACCOUNT, &mark("INBOX", [1], true)).unwrap();
    let marked = (count(store, "INBOX"), keywords(store, "Spam"));
    store.undo(&undo).unwrap();
    assert_eq!(
        (marked, count(store, "INBOX"), count(store, "Spam")),
        ((19, vec![vec![JUNK.to_owned()]]), 20, 0)
    );
    assert!(keywords(store, "INBOX").iter().all(Vec::is_empty));
}

#[tokio::test]
async fn marking_undone_after_the_server_made_it_leaves_no_mark_there() {
    let (server, mut fixture) = stocked().await;
    let store = &mut fixture.store;
    let undo = store.queue(ACCOUNT, &mark("INBOX", [1], true)).unwrap();
    sync(&server, store).await;
    let marked = keywords(store, "Spam");
    store.undo(&undo).unwrap();
    sync(&server, store).await;
    assert_eq!(
        (marked, count(store, "INBOX"), count(store, "Spam")),
        (vec![vec![JUNK.to_owned()]], 20, 0)
    );
    assert!(keywords(store, "INBOX").iter().all(Vec::is_empty));
}

#[tokio::test]
async fn marking_not_junk_moves_mail_from_junk_to_the_inbox() {
    let (server, mut fixture) = stocked().await;
    let store = &mut fixture.store;
    store.queue(ACCOUNT, &mark("INBOX", [1], true)).unwrap();
    sync(&server, store).await;
    store.queue(ACCOUNT, &mark("Spam", [1], false)).unwrap();
    let here = (count(store, "INBOX"), count(store, "Spam"));
    sync(&server, store).await;
    let marked: Vec<Vec<String>> = keywords(store, "INBOX")
        .into_iter()
        .filter(|keywords| !keywords.is_empty())
        .collect();
    assert_eq!((here, marked), ((20, 0), vec![vec![NOT_JUNK.to_owned()]]));
}

#[tokio::test]
async fn marking_mail_in_the_inbox_not_junk_keeps_it_there_and_undo_takes_the_mark_off() {
    let (server, mut fixture) = stocked().await;
    let store = &mut fixture.store;
    let undo = store.queue(ACCOUNT, &mark("INBOX", [1], false)).unwrap();
    sync(&server, store).await;
    let marked = keywords(store, "INBOX").into_iter().flatten().collect::<Vec<_>>();
    store.undo(&undo).unwrap();
    sync(&server, store).await;
    assert_eq!((marked, count(store, "INBOX")), (vec![NOT_JUNK.to_owned()], 20));
    assert!(keywords(store, "INBOX").iter().all(Vec::is_empty));
}

#[tokio::test]
async fn marking_junk_makes_a_junk_mailbox_where_there_is_none() {
    let server = FakeServer::new("ada", "secret");
    server
        .deliver("INBOX", &raw("1", "shop@pills.example", "", PILLS))
        .unwrap();
    let mut store = open().store;
    sync(&server, &mut store).await;
    store.queue(ACCOUNT, &mark("INBOX", [1], true)).unwrap();
    let here = count(&store, "Junk");
    sync(&server, &mut store).await;
    assert_eq!((here, count(&store, "Junk"), count(&store, "INBOX")), (1, 1, 0));
}

#[test]
fn marking_mail_of_a_pop3_account_moves_it_to_its_local_junk_and_undo_back() {
    let mut store = open().store;
    store
        .save_account(&Account {
            protocol: Protocol::Pop3 {
                delete_after_days: None,
            },
            ..account(1)
        })
        .unwrap();
    store
        .file_sent(ACCOUNT, &raw("1", "alice1@example.com", "", PILLS))
        .unwrap();
    let undo = store.queue(ACCOUNT, &mark("Sent", [1], true)).unwrap();
    let marked = (count(&store, "Sent"), count(&store, "Junk"));
    store.undo(&undo).unwrap();
    assert_eq!(
        (marked, count(&store, "Sent"), count(&store, "Junk")),
        ((0, 1), 1, 0)
    );
}

/// A store holding a POP3 account whose filter has learned from ten junk and ten good messages.
fn trained_pop3() -> common::Fixture {
    let mut fixture = open();
    let store = &mut fixture.store;
    // The IMAP Inbox `open` saved numbers no messages of its own.
    store.remove_mailbox(fixture.inbox).unwrap();
    store
        .save_account(&Account {
            protocol: Protocol::Pop3 {
                delete_after_days: None,
            },
            ..account(1)
        })
        .unwrap();
    for (uids, from, text) in [
        (JUNK_UIDS, "shop@pills.example", PILLS),
        (GOOD_UIDS, "bob@example.com", LUNCH),
    ] {
        for n in uids {
            let raw = raw(&n.to_string(), from, "", text);
            store
                .append_local(ACCOUNT, MailboxRole::Inbox, &raw, Flags::default())
                .unwrap();
        }
    }
    store.queue(ACCOUNT, &mark("INBOX", JUNK_UIDS, true)).unwrap();
    store.queue(ACCOUNT, &mark("INBOX", GOOD_UIDS, false)).unwrap();
    fixture
}

/// Stores `raw` as a poll does.
fn download(store: &mut Store, uidl: &str, raw: &[u8]) -> NewMail {
    let listed = Listed {
        number: 1,
        uidl: uidl.into(),
        size: raw.len() as u64,
    };
    store.save_download(ACCOUNT, &listed, raw).unwrap()
}

fn filter_stored(store: &mut Store) -> usize {
    let mut moved = Vec::new();
    filter_stored_junk(store, ACCOUNT, &mut moved).unwrap();
    moved.len()
}

#[test]
fn pop3_filter_moves_new_junk_once_the_filter_has_learned() {
    let mut fixture = trained_pop3();
    let store = &mut fixture.store;
    let mail = download(store, "new", &new_junk());
    Pop3Store::arrived(store, vec![mail]);
    let moved = filter_stored(store);
    assert_eq!((moved, count(store, "INBOX"), count(store, "Junk")), (1, 10, 11));
}

#[test]
fn pop3_filter_leaves_mail_marked_not_junk_and_mail_that_never_arrived() {
    let mut fixture = trained_pop3();
    let store = &mut fixture.store;
    download(store, "history", &raw("h", "deals@pills.example", "", PILLS));
    let marked = download(store, "new", &new_junk());
    store
        .queue(ACCOUNT, &mark("INBOX", [marked.key.uid.get()], false))
        .unwrap();
    Pop3Store::arrived(store, vec![marked]);
    let moved = filter_stored(store);
    assert_eq!((moved, count(store, "INBOX")), (0, 12));
}

#[tokio::test]
async fn training_on_ten_of_each_makes_the_filter_move_new_junk() {
    let (server, mut fixture) = trained().await;
    let moved = arrives(&server, &mut fixture.store, &new_junk()).await;
    assert_eq!(moved, 1);
}

#[tokio::test]
async fn training_survives_reopening_the_store() {
    let (server, fixture) = trained().await;
    drop(fixture.store);
    let mut store = Store::open(&fixture.path, &key()).unwrap();
    assert_eq!(arrives(&server, &mut store, &new_junk()).await, 1);
}

#[tokio::test]
async fn training_undone_is_forgotten() {
    let (server, mut fixture) = stocked().await;
    let store = &mut fixture.store;
    store.queue(ACCOUNT, &mark("INBOX", GOOD_UIDS, false)).unwrap();
    store.queue(ACCOUNT, &mark("INBOX", 1..=9, true)).unwrap();
    let undo = store.queue(ACCOUNT, &mark("INBOX", [10], true)).unwrap();
    store.undo(&undo).unwrap();
    assert_eq!(arrives(&server, store, &new_junk()).await, 0);
}

#[tokio::test]
async fn training_undone_after_the_server_made_it_is_forgotten() {
    let (server, mut fixture) = stocked().await;
    let store = &mut fixture.store;
    store.queue(ACCOUNT, &mark("INBOX", GOOD_UIDS, false)).unwrap();
    store.queue(ACCOUNT, &mark("INBOX", 1..=9, true)).unwrap();
    let undo = store.queue(ACCOUNT, &mark("INBOX", [10], true)).unwrap();
    sync(&server, store).await;
    store.undo(&undo).unwrap();
    assert_eq!(arrives(&server, store, &new_junk()).await, 0);
}

#[tokio::test]
async fn training_undone_is_forgotten_where_the_server_keeps_no_keywords() {
    let (server, mut fixture) = stocked().await;
    server.without_keywords();
    let store = &mut fixture.store;
    sync(&server, store).await;
    store.queue(ACCOUNT, &mark("INBOX", JUNK_UIDS, true)).unwrap();
    store.queue(ACCOUNT, &mark("INBOX", 11..=19, false)).unwrap();
    let undo = store.queue(ACCOUNT, &mark("INBOX", [20], false)).unwrap();
    sync(&server, store).await;
    store.undo(&undo).unwrap();
    assert_eq!(arrives(&server, store, &new_junk()).await, 0);
}

/// The UID the junk marked at UID 10 of the Inbox has in Spam.
fn last_junk(store: &Store) -> u32 {
    store.uids(mailbox(store, "Spam")).unwrap().last().unwrap().get()
}

#[tokio::test]
async fn training_as_junk_survives_a_not_junk_taken_back() {
    let mut moved = Vec::new();
    for replayed in [false, true] {
        let (server, mut fixture) = trained().await;
        let store = &mut fixture.store;
        let undo = store
            .queue(ACCOUNT, &mark("Spam", [last_junk(store)], false))
            .unwrap();
        if replayed {
            sync(&server, store).await;
            store.learn_junk_marks(ACCOUNT).unwrap();
        }
        store.undo(&undo).unwrap();
        moved.push(arrives(&server, store, &new_junk()).await);
    }
    assert_eq!(moved, [1, 1]);
}

#[tokio::test]
async fn training_as_junk_survives_a_not_junk_the_server_refused() {
    let (server, mut fixture) = trained().await;
    let store = &mut fixture.store;
    store
        .queue(ACCOUNT, &mark("Spam", [last_junk(store)], false))
        .unwrap();
    server.fail_next("move_messages", Error::Protocol("NO [NOPERM]".into()));
    let replayed = replay(&mut session(&server).await, store, ACCOUNT).await;
    assert_eq!(replayed.refused.len(), 1);
    assert_eq!(arrives(&server, store, &new_junk()).await, 1);
}

#[tokio::test]
async fn training_as_good_survives_a_junk_taken_back() {
    let (server, mut fixture) = trained().await;
    let store = &mut fixture.store;
    let undo = store.queue(ACCOUNT, &mark("INBOX", [20], true)).unwrap();
    sync(&server, store).await;
    store.learn_junk_marks(ACCOUNT).unwrap();
    store.undo(&undo).unwrap();
    assert_eq!(arrives(&server, store, &new_junk()).await, 1);
}

#[tokio::test]
async fn training_as_junk_survives_a_move_of_the_filter_the_server_refused() {
    let (server, mut fixture) = trained().await;
    let store = &mut fixture.store;
    store.learn_junk_marks(ACCOUNT).unwrap();
    let again = arrives(&server, store, &raw("junk1", "shop@pills.example", "", PILLS)).await;
    server.fail_next("move_messages", Error::Protocol("NO [NOPERM]".into()));
    let replayed = replay(&mut session(&server).await, store, ACCOUNT).await;
    assert_eq!((again, replayed.refused.len()), (1, 1));
    assert_eq!(arrives(&server, store, &new_junk()).await, 1);
}

#[tokio::test]
async fn training_as_good_survives_a_junk_of_two_copies_taken_back() {
    let mut moved = Vec::new();
    for replayed in [false, true] {
        let (server, mut fixture) = trained().await;
        let store = &mut fixture.store;
        let second = raw("good20", "bob@example.com", "", LUNCH);
        assert_eq!(arrives(&server, store, &second).await, 0);
        let undo = store.queue(ACCOUNT, &mark("INBOX", [20, 21], true)).unwrap();
        if replayed {
            sync(&server, store).await;
            store.learn_junk_marks(ACCOUNT).unwrap();
        }
        let left = count(store, "INBOX");
        store.undo(&undo).unwrap();
        moved.push((left, arrives(&server, store, &new_junk()).await));
    }
    assert_eq!(moved, [(9, 1), (9, 1)]);
}

#[tokio::test]
async fn undoing_a_mark_puts_the_earlier_keyword_back_here_and_on_the_server() {
    let mut found = Vec::new();
    for replayed in [false, true] {
        let (server, mut fixture) = stocked().await;
        let store = &mut fixture.store;
        store.queue(ACCOUNT, &mark("INBOX", [1], false)).unwrap();
        sync(&server, store).await;
        let undo = store.queue(ACCOUNT, &mark("INBOX", [1, 2], true)).unwrap();
        if replayed {
            sync(&server, store).await;
        }
        store.undo(&undo).unwrap();
        found.push(keywords(store, "INBOX").concat());
        sync(&server, store).await;
        let mut other = open().store;
        sync(&server, &mut other).await;
        found.push(keywords(&other, "INBOX").concat());
    }
    assert_eq!(found, vec![vec![NOT_JUNK.to_owned()]; 4]);
}

#[tokio::test]
async fn undoing_a_mark_that_moved_nothing_puts_the_earlier_keyword_back() {
    let (server, mut fixture) = stocked().await;
    let store = &mut fixture.store;
    let called_junk = Action::Flag {
        messages: Messages {
            mailbox: "INBOX".into(),
            uid_validity: UidValidity::new(1).unwrap(),
            uids: vec![Uid::new(1).unwrap()],
        },
        mode: engine::StoreMode::Add,
        flags: Flags {
            keywords: vec![JUNK.into()],
            ..Flags::default()
        },
    };
    store.queue(ACCOUNT, &called_junk).unwrap();
    let undo = store.queue(ACCOUNT, &mark("INBOX", [1, 2], false)).unwrap();
    sync(&server, store).await;
    store.undo(&undo).unwrap();
    sync(&server, store).await;
    assert_eq!(keywords(store, "INBOX").concat(), [JUNK]);
}

#[tokio::test]
async fn training_counts_a_message_marked_twice_once() {
    let (server, mut fixture) = stocked().await;
    let store = &mut fixture.store;
    store.queue(ACCOUNT, &mark("INBOX", JUNK_UIDS, true)).unwrap();
    for _ in 0..2 {
        store.queue(ACCOUNT, &mark("INBOX", 11..=19, false)).unwrap();
    }
    assert_eq!(arrives(&server, store, &new_junk()).await, 0);
}

#[tokio::test]
async fn training_stays_with_its_account() {
    let (_, mut fixture) = trained().await;
    let store = &mut fixture.store;
    let other = AccountId(2);
    store.save_account(&account(2)).unwrap();
    let server = server();
    server
        .deliver("INBOX", &raw("0", "bob@example.com", "", LUNCH))
        .unwrap();
    let mut imap = session(&server).await;
    sync_account(&mut imap, store, other, |_| {}).await.unwrap();
    server.deliver("INBOX", &new_junk()).unwrap();
    sync_account(&mut imap, store, other, |_| {}).await.unwrap();
    assert_eq!(filter(&server, store, other).await, 0);
}

#[tokio::test]
async fn filter_moves_new_junk_on_the_server_and_keeps_good_mail() {
    let (server, mut fixture) = trained().await;
    let store = &mut fixture.store;
    let good = arrives(&server, store, &raw("fine", "erin@example.com", "", LUNCH)).await;
    let junk = arrives(&server, store, &new_junk()).await;
    let here = (count(store, "INBOX"), count(store, "Spam"));
    sync(&server, store).await;
    assert_eq!((good, junk, here, count(store, "Spam")), (0, 1, (11, 11), 11));
}

#[tokio::test]
async fn filter_never_moves_mail_from_someone_the_user_wrote_to() {
    let (server, mut fixture) = trained().await;
    let store = &mut fixture.store;
    let friend = common::address("Deals@Pills.example");
    store
        .record_sent("<sent@example.com>", &[friend], std::time::SystemTime::now())
        .unwrap();
    trust_server(store);
    let mail = raw("new", "deals@pills.example", "X-Spam-Flag: YES\r\n", PILLS);
    assert_eq!(arrives(&server, store, &mail).await, 0);
}

#[tokio::test]
async fn filter_switched_off_moves_nothing_now_or_once_switched_on() {
    let (server, mut fixture) = trained().await;
    let store = &mut fixture.store;
    let mut settings = store.settings().unwrap();
    settings.junk.set_filter(ACCOUNT, false);
    store.save_settings(&settings).unwrap();
    let off = arrives(&server, store, &new_junk()).await;
    settings.junk.set_filter(ACCOUNT, true);
    store.save_settings(&settings).unwrap();
    let on = filter(&server, store, ACCOUNT).await;
    assert_eq!((off, on), (0, 0));
}

#[tokio::test]
async fn filter_leaves_the_mail_that_was_there_before_the_account_alone() {
    let server = server();
    server.deliver("INBOX", &flagged("old")).unwrap();
    let mut store = open().store;
    trust_server(&mut store);
    sync(&server, &mut store).await;
    let old = filter(&server, &mut store, ACCOUNT).await;
    let new = arrives(&server, &mut store, &flagged("new")).await;
    assert_eq!((old, new), (0, 1));
}

#[tokio::test]
async fn filter_leaves_the_mail_a_renumbered_inbox_starts_with_alone() {
    let server = server();
    let mut store = open().store;
    trust_server(&mut store);
    sync(&server, &mut store).await;
    server.deliver("INBOX", &flagged("old")).unwrap();
    server.change_uid_validity("INBOX").unwrap();
    sync(&server, &mut store).await;
    let old = filter(&server, &mut store, ACCOUNT).await;
    server.deliver("INBOX", &flagged("new")).unwrap();
    let new_copies = arrives(&server, &mut store, &flagged("new")).await;
    assert_eq!((old, new_copies), (0, 2));
}

#[tokio::test]
async fn filter_moves_junk_delivered_again_after_it_moved_the_first() {
    let (server, mut fixture) = trained().await;
    let store = &mut fixture.store;
    let first = arrives(&server, store, &new_junk()).await;
    let while_queued = arrives(&server, store, &new_junk()).await;
    let later = arrives(&server, store, &new_junk()).await;
    sync(&server, store).await;
    assert_eq!((first, while_queued, later), (1, 1, 1));
    assert_eq!(
        (
            count(store, "INBOX"),
            store.uids(mailbox(store, "Spam")).unwrap().len()
        ),
        (10, 13)
    );
}

#[tokio::test]
async fn filter_moves_mail_marked_junk_when_it_is_delivered_again() {
    let (server, mut fixture) = trained().await;
    let store = &mut fixture.store;
    trust_server(store);
    let again = raw("good11", "bob@example.com", "", LUNCH);
    store.queue(ACCOUNT, &mark("INBOX", [11], true)).unwrap();
    assert_eq!(arrives(&server, store, &again).await, 1);
}

#[tokio::test]
async fn filter_moves_both_copies_of_junk_delivered_twice_at_once() {
    let (server, mut fixture) = trained().await;
    let store = &mut fixture.store;
    server.deliver("INBOX", &new_junk()).unwrap();
    let moved = arrives(&server, store, &new_junk()).await;
    let here = count(store, "INBOX");
    sync(&server, store).await;
    assert_eq!((moved, here, count(store, "INBOX")), (2, 10, 10));
}

#[tokio::test]
async fn filter_tells_junk_delivered_again_from_junk_moved_back_elsewhere() {
    let mut moved = Vec::new();
    for delivered in [true, false] {
        let (server, mut fixture) = trained().await;
        let store = &mut fixture.store;
        arrives(&server, store, &new_junk()).await;
        sync(&server, store).await;
        let mut elsewhere = session(&server).await;
        if delivered {
            server.deliver("INBOX", &new_junk()).unwrap();
        } else {
            let uid = Uid::new(last_junk(store)).unwrap();
            elsewhere.select("Spam").await.unwrap();
            elsewhere.move_messages(&[uid], "INBOX").await.unwrap();
        }
        sync_mailbox(&mut elsewhere, store, ACCOUNT, "INBOX", |_| {})
            .await
            .unwrap();
        let again = filter(&server, store, ACCOUNT).await;
        sync(&server, store).await;
        moved.push((again, count(store, "INBOX")));
    }
    assert_eq!(moved, [(1, 10), (0, 11)]);
}

#[tokio::test]
async fn a_second_copy_whose_move_is_refused_is_not_judged_again() {
    let (server, mut fixture) = trained().await;
    let store = &mut fixture.store;
    arrives(&server, store, &new_junk()).await;
    sync(&server, store).await;
    arrives(&server, store, &new_junk()).await;
    server.fail_next("move_messages", Error::Protocol("NO [NOPERM]".into()));
    let mut imap = session(&server).await;
    let refused = replay(&mut imap, store, ACCOUNT).await.refused.len();
    let back = count(store, "INBOX");
    sync(&server, store).await;
    let again = filter(&server, store, ACCOUNT).await;
    assert_eq!((refused, back, again), (1, 11, 0));
}

/// A server without a Junk mailbox that turns away making one for now, and a store whose filter
/// moved its one message there.
async fn without_junk() -> (FakeServer, common::Fixture) {
    let server = FakeServer::new("ada", "secret");
    let mut fixture = open();
    trust_server(&mut fixture.store);
    sync(&server, &mut fixture.store).await;
    assert_eq!(arrives(&server, &mut fixture.store, &flagged("won")).await, 1);
    server.fail_next("create_mailbox", Error::Deferred("NO [UNAVAILABLE]".into()));
    (server, fixture)
}

#[tokio::test]
async fn junk_stays_shown_while_the_server_refuses_to_make_a_junk_mailbox() {
    let (server, mut fixture) = without_junk().await;
    let store = &mut fixture.store;
    sync(&server, store).await;
    let waiting = (count(store, "Junk"), count(store, "INBOX"));
    let queued = store.next_action(ACCOUNT).unwrap().unwrap();
    store
        .defer(queued.id, queued.deferrals, std::time::SystemTime::UNIX_EPOCH)
        .unwrap();
    sync(&server, store).await;
    let made = (count(store, "Junk"), count(store, "INBOX"));
    assert_eq!((waiting, made), ((1, 0), (1, 0)));
}

#[tokio::test]
async fn junk_given_up_returns_to_the_inbox_judged() {
    let (server, mut fixture) = without_junk().await;
    let store = &mut fixture.store;
    sync(&server, store).await;
    let waiting = count(store, "Junk");
    let queued = store.next_action(ACCOUNT).unwrap().unwrap();
    let last = std::time::SystemTime::UNIX_EPOCH;
    store.defer(queued.id, 5, last).unwrap();
    server.fail_next("create_mailbox", Error::Deferred("NO [UNAVAILABLE]".into()));
    let mut imap = session(&server).await;
    let refused = replay(&mut imap, store, ACCOUNT).await.refused.len();
    sync(&server, store).await;
    let again = filter(&server, store, ACCOUNT).await;
    let left = store.mailboxes(ACCOUNT).unwrap().len();
    assert_eq!(
        (waiting, refused, again, count(store, "INBOX"), left),
        (1, 1, 0, 1, 1)
    );
}

/// [`trained`], on a server that keeps a copy of all mail in "All Mail" too.
async fn trained_with_all_mail() -> (FakeServer, common::Fixture) {
    let (server, mut fixture) = trained().await;
    server.add_mailbox("All Mail", None);
    sync(&server, &mut fixture.store).await;
    (server, fixture)
}

#[tokio::test]
async fn filter_judges_new_mail_another_mailbox_stored_first() {
    let (server, mut fixture) = trained_with_all_mail().await;
    let store = &mut fixture.store;
    server.deliver("All Mail", &new_junk()).unwrap();
    sync(&server, store).await;
    let before = filter(&server, store, ACCOUNT).await;
    let moved = arrives(&server, store, &new_junk()).await;
    let here = (count(store, "INBOX"), count(store, "Spam"));
    assert_eq!((before, moved, here), (0, 1, (10, 11)));
}

#[tokio::test]
async fn filter_trusts_headers_of_new_mail_another_mailbox_stored_first() {
    let server = server();
    server.add_mailbox("All Mail", None);
    let mut store = open().store;
    trust_server(&mut store);
    sync(&server, &mut store).await;
    server.deliver("All Mail", &flagged("new")).unwrap();
    sync(&server, &mut store).await;
    assert_eq!(arrives(&server, &mut store, &flagged("new")).await, 1);
}

#[tokio::test]
async fn filter_moves_the_new_copy_of_junk_sent_again() {
    let server = server();
    server.deliver("INBOX", &flagged("again")).unwrap();
    let mut store = open().store;
    trust_server(&mut store);
    sync(&server, &mut store).await;
    let moved = arrives(&server, &mut store, &flagged("again")).await;
    let left = store.uids(mailbox(&store, "INBOX")).unwrap();
    assert_eq!((moved, left), (1, vec![Uid::new(1).unwrap()]));
}

#[tokio::test]
async fn filter_leaves_mail_the_user_moved_to_the_inbox_there() {
    let (server, mut fixture) = trained_with_all_mail().await;
    let store = &mut fixture.store;
    let uid = server.deliver("All Mail", &new_junk()).unwrap();
    sync(&server, store).await;
    let to_inbox = Action::Move {
        messages: Messages {
            mailbox: "All Mail".into(),
            uid_validity: UidValidity::new(1).unwrap(),
            uids: vec![uid],
        },
        to: "INBOX".into(),
    };
    store.queue(ACCOUNT, &to_inbox).unwrap();
    sync(&server, store).await;
    let moved = filter(&server, store, ACCOUNT).await;
    assert_eq!((moved, count(store, "INBOX")), (0, 11));
}

#[tokio::test]
async fn filter_leaves_new_copies_of_mail_marked_not_junk_alone() {
    let (server, mut fixture) = trained_with_all_mail().await;
    let store = &mut fixture.store;
    let uid = server.deliver("All Mail", &new_junk()).unwrap();
    sync(&server, store).await;
    store
        .queue(ACCOUNT, &mark("All Mail", [uid.get()], false))
        .unwrap();
    assert_eq!(arrives(&server, store, &new_junk()).await, 0);
}

#[tokio::test]
async fn filter_leaves_new_copies_of_mail_it_judged_alone() {
    let (server, mut fixture) = stocked().await;
    let store = &mut fixture.store;
    let untrusted = arrives(&server, store, &flagged("a")).await;
    trust_server(store);
    assert_eq!((untrusted, arrives(&server, store, &flagged("a")).await), (0, 0));
}

#[tokio::test]
async fn filter_leaves_mail_brought_back_from_junk_elsewhere_in_the_inbox() {
    let (server, mut fixture) = trained().await;
    let store = &mut fixture.store;
    server.deliver("Spam", &new_junk()).unwrap();
    sync(&server, store).await;
    assert_eq!(arrives(&server, store, &new_junk()).await, 0);
}

#[tokio::test]
async fn filter_judges_a_message_once() {
    let (server, mut fixture) = trained().await;
    let store = &mut fixture.store;
    arrives(&server, store, &new_junk()).await;
    sync(&server, store).await;
    let uid = store.uids(mailbox(store, "Spam")).unwrap().last().unwrap().get();
    store.queue(ACCOUNT, &mark("Spam", [uid], false)).unwrap();
    sync(&server, store).await;
    assert_eq!(filter(&server, store, ACCOUNT).await, 0);
}

#[tokio::test]
async fn filter_leaves_mail_read_meanwhile_in_the_inbox() {
    let (server, mut fixture) = trained().await;
    let store = &mut fixture.store;
    let uid = server.deliver("INBOX", &new_junk()).unwrap();
    sync(&server, store).await;
    let read = Action::Flag {
        messages: Messages {
            mailbox: "INBOX".into(),
            uid_validity: UidValidity::new(1).unwrap(),
            uids: vec![uid],
        },
        mode: engine::StoreMode::Add,
        flags: Flags {
            seen: true,
            ..Flags::default()
        },
    };
    store.queue(ACCOUNT, &read).unwrap();
    assert_eq!(filter(&server, store, ACCOUNT).await, 0);
}

#[tokio::test]
async fn trusted_headers_move_what_the_server_calls_junk_before_any_training() {
    let (server, mut fixture) = stocked().await;
    let store = &mut fixture.store;
    let untrusted = arrives(&server, store, &flagged("a")).await;
    let mut settings = store.settings().unwrap();
    settings.junk.set_filter(ACCOUNT, false);
    settings.junk.trust_server(ACCOUNT, true);
    store.save_settings(&settings).unwrap();
    let trusted = arrives(&server, store, &flagged("b")).await;
    assert_eq!((untrusted, trusted), (0, 1));
}

#[tokio::test]
async fn trusted_headers_that_say_no_keep_mail_the_filter_would_move() {
    let (server, mut fixture) = trained().await;
    let store = &mut fixture.store;
    trust_server(store);
    let mail = raw("new", "deals@pills.example", "X-Spam-Flag: NO\r\n", PILLS);
    assert_eq!(arrives(&server, store, &mail).await, 0);
}
