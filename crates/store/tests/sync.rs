//! Sync, bodies, queued actions and the Inbox watcher, from the engine's fake server into a real
//! store.

mod common;

use std::cell::RefCell;
use std::future::{pending, ready};
use std::pin::pin;
use std::sync::Mutex;
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

use common::{key, open, search};
use engine::testing::{FakeServer, FakeSession, advance_clock};
use engine::{
    AccountId, Action, Address, CategoryStore as _, Check, Error, Flags, ImapSession, InboxChange,
    InboxChanges, LocalDraft, LocalStore, MailKey, MailboxId, MailboxRole, MessageId, Messages, Pacing,
    Queued, Replay, SavedDraft, StoreMode, SyncEvent, Uid, UidRange, UidValidity, Wake, cancel_draft,
    fetch_body, fetch_source, replay, save_draft, sync_account, sync_mailbox, watch_inbox,
};
use mail_store::{FailedDraft, Store, StoredMessage};
use tokio::sync::Notify;

const ACCOUNT: AccountId = AccountId(1);
const SECOND: Duration = Duration::from_secs(1);
const MINUTE: Duration = Duration::from_secs(60);

fn uid(n: u32) -> Uid {
    Uid::new(n).unwrap()
}

fn all() -> UidRange {
    UidRange::new(uid(1), uid(u32::MAX)).unwrap()
}

fn raw(n: u32) -> Vec<u8> {
    format!(
        "From: Bob <bob@example.org>\r\nTo: ada@example.org\r\nSubject: Message {n}\r\n\
         Message-ID: <{n}@example.org>\r\n\r\nBody of message {n}.\r\n"
    )
    .into_bytes()
}

fn flagged() -> Flags {
    Flags {
        flagged: true,
        ..Flags::default()
    }
}

fn seen() -> Flags {
    Flags {
        seen: true,
        ..Flags::default()
    }
}

fn server() -> FakeServer {
    let server = FakeServer::new("ada", "secret");
    server.add_mailbox("Archive", Some(MailboxRole::Archive));
    server.add_mailbox("Drafts", Some(MailboxRole::Drafts));
    server
}

fn deliver(server: &FakeServer, mailbox: &str, numbers: impl IntoIterator<Item = u32>) {
    for n in numbers {
        server.deliver(mailbox, &raw(n)).unwrap();
    }
}

async fn session(server: &FakeServer) -> FakeSession {
    let mut session = server.session();
    session.login("ada", "secret").await.unwrap();
    session
}

async fn connection(server: FakeServer, attempt: usize, last: usize) -> engine::Result<FakeSession> {
    if attempt > last {
        return Err(Error::Auth("stop the test".into()));
    }
    let mut session = server.session();
    session.login("ada", "secret").await?;
    Ok(session)
}

async fn sync(server: &FakeServer, store: &mut Store) -> Vec<SyncEvent> {
    let mut events = Vec::new();
    sync_account(&mut session(server).await, store, ACCOUNT, |e| events.push(e))
        .await
        .unwrap();
    events
}

fn mailbox(store: &Store, name: &str) -> MailboxId {
    let mailboxes = store.mailboxes(ACCOUNT).unwrap();
    mailboxes.into_iter().find(|(_, m)| m.name == name).unwrap().0
}

fn uids(store: &Store, name: &str) -> Vec<u32> {
    let stored = store.uids(mailbox(store, name)).unwrap();
    stored.into_iter().map(Uid::get).collect()
}

fn at(store: &Store, name: &str, n: u32) -> StoredMessage {
    store.message_at(mailbox(store, name), uid(n)).unwrap().unwrap()
}

async fn on_server(server: &FakeServer, name: &str) -> Vec<(u32, Flags)> {
    let mut session = session(server).await;
    session.select(name).await.unwrap();
    let summaries = session.fetch_summaries(all()).await.unwrap();
    summaries.into_iter().map(|s| (s.uid.get(), s.flags)).collect()
}

async fn drafts_on_server(server: &FakeServer) -> Vec<Vec<u8>> {
    let mut session = session(server).await;
    session.select("Drafts").await.unwrap();
    let mut drafts = Vec::new();
    for uid in session.list_uids().await.unwrap() {
        drafts.push(session.fetch_body_chunk(uid, 0, u32::MAX).await.unwrap());
    }
    drafts
}

fn inbox_messages(uids: &[u32]) -> Messages {
    Messages {
        mailbox: "INBOX".into(),
        uid_validity: UidValidity::new(1).unwrap(),
        uids: uids.iter().copied().map(uid).collect(),
    }
}

fn archive(uids: &[u32]) -> Action {
    Action::Move {
        messages: inbox_messages(uids),
        to: "Archive".into(),
    }
}

fn draft_save(n: u32) -> Action {
    draft_save_of(1, n)
}

fn draft_save_of(draft: u64, n: u32) -> Action {
    Action::AppendDraft {
        draft,
        message: raw(n),
        replaces: Vec::new(),
    }
}

fn refusal() -> Error {
    Error::Protocol("MOVE: NO [CANNOT] not allowed".into())
}

fn arrived(changes: &[InboxChange]) -> Vec<Vec<u32>> {
    changes
        .iter()
        .filter_map(|change| match change {
            InboxChange::Arrived(mail) => Some(mail.iter().map(|m| m.key.uid.get()).collect()),
            InboxChange::Gone(_) => None,
        })
        .collect()
}

async fn inbox_with_a_stored_body(server: &FakeServer) -> (Store, MessageId) {
    deliver(server, "INBOX", [1]);
    let mut store = open().store;
    sync(server, &mut store).await;
    let id = at(&store, "INBOX", 1).id;
    fetch_body(&mut session(server).await, &mut store, id)
        .await
        .unwrap();
    (store, id)
}

#[tokio::test]
async fn first_sync_stores_the_mailboxes_with_their_roles() {
    let server = server();
    let mut store = open().store;
    sync(&server, &mut store).await;
    let roles: Vec<_> = store
        .mailboxes(ACCOUNT)
        .unwrap()
        .into_iter()
        .map(|(_, m)| (m.name, m.role))
        .collect();
    assert_eq!(
        roles,
        [
            ("Archive".into(), Some(MailboxRole::Archive)),
            ("Drafts".into(), Some(MailboxRole::Drafts)),
            ("INBOX".into(), Some(MailboxRole::Inbox)),
        ]
    );
}

#[tokio::test]
async fn sync_records_when_each_mailbox_was_last_in_step() {
    let server = server();
    let mut store = open().store;
    let inbox = mailbox(&store, "INBOX");
    let before = store.synced_at(inbox).unwrap();
    let start = std::time::SystemTime::now() - Duration::from_secs(1);
    sync(&server, &mut store).await;
    let after = store.synced_at(inbox).unwrap();
    assert_eq!((before, after.is_some_and(|t| t >= start)), (None, true));
}

#[tokio::test]
async fn mailbox_the_server_no_longer_lists_is_dropped_with_its_messages() {
    let server = server();
    deliver(&server, "Archive", [1]);
    let mut store = open().store;
    sync(&server, &mut store).await;
    let archived = at(&store, "Archive", 1).id;
    let renamed = FakeServer::new("ada", "secret");
    renamed.add_mailbox("Drafts", Some(MailboxRole::Drafts));
    sync(&renamed, &mut store).await;
    let names: Vec<String> = store
        .mailboxes(ACCOUNT)
        .unwrap()
        .into_iter()
        .map(|(_, m)| m.name)
        .collect();
    assert_eq!(
        (names, store.message(archived).unwrap()),
        (vec!["Drafts".to_owned(), "INBOX".to_owned()], None)
    );
}

#[tokio::test]
async fn first_sync_stores_envelopes_and_flags() {
    let server = server();
    deliver(&server, "INBOX", 1..=3);
    let mut writer = session(&server).await;
    writer.select("INBOX").await.unwrap();
    writer
        .store_flags(&[uid(2)], StoreMode::Add, &flagged())
        .await
        .unwrap();
    let mut store = open().store;
    sync(&server, &mut store).await;
    let second = at(&store, "INBOX", 2);
    assert_eq!(
        (uids(&store, "INBOX"), second.envelope.subject, second.flags),
        (vec![1, 2, 3], Some("Message 2".into()), flagged())
    );
}

#[tokio::test]
async fn first_sync_stores_the_newest_messages_first_and_reports_progress_per_batch() {
    let server = server();
    deliver(&server, "INBOX", 1..=450);
    let mut store = open().store;
    assert_eq!(
        sync(&server, &mut store).await,
        [200, 400, 450].map(|stored| history("INBOX", stored, 450))
    );
    assert!(at(&store, "INBOX", 450).id < at(&store, "INBOX", 1).id);
}

#[tokio::test]
async fn sync_of_a_store_not_shared_between_threads_runs_on_a_spawned_task() {
    let server = server();
    deliver(&server, "INBOX", 1..=450);
    let store = open().store;
    let synced = tokio::spawn(async move {
        let mut inbox = InboxChanges::new(store, drop);
        sync_account(&mut session(&server).await, &mut inbox, ACCOUNT, drop).await
    });
    assert_eq!(synced.await.unwrap(), Ok(()));
}

#[tokio::test]
async fn interrupted_first_sync_resumes_without_duplicates() {
    let server = server();
    deliver(&server, "INBOX", 1..=450);
    let mut store = open().store;
    let interrupt = |_| server.fail_next("fetch_summaries", Error::Network("reset".into()));
    let result = sync_account(&mut session(&server).await, &mut store, ACCOUNT, interrupt).await;
    assert_eq!(result, Err(Error::Network("reset".into())));
    assert_eq!(uids(&store, "INBOX").len(), 200);

    sync(&server, &mut store).await;
    assert_eq!(uids(&store, "INBOX"), (1..=450).collect::<Vec<_>>());
}

#[tokio::test]
async fn mailbox_that_cannot_be_selected_is_skipped() {
    let server = server();
    deliver(&server, "INBOX", [1]);
    deliver(&server, "Archive", [2]);
    server.fail_next("select", Error::NotFound("INBOX: \\Noselect".into()));
    let mut store = open().store;
    sync(&server, &mut store).await;
    assert_eq!(
        (uids(&store, "INBOX"), uids(&store, "Archive")),
        (vec![], vec![1])
    );
}

async fn changes_after_a_first_sync(server: &FakeServer) -> Store {
    deliver(server, "INBOX", 1..=5);
    let mut store = open().store;
    sync(server, &mut store).await;
    let mut writer = session(server).await;
    writer.select("INBOX").await.unwrap();
    writer
        .store_flags(&[uid(2)], StoreMode::Add, &flagged())
        .await
        .unwrap();
    let deleted = Flags {
        deleted: true,
        ..Flags::default()
    };
    writer
        .store_flags(&[uid(3)], StoreMode::Add, &deleted)
        .await
        .unwrap();
    writer.expunge(&[uid(3)]).await.unwrap();
    deliver(server, "INBOX", [6]);
    store
}

fn changes_are_stored(store: &Store) {
    assert_eq!(
        (uids(store, "INBOX"), at(store, "INBOX", 2).flags),
        (vec![1, 2, 4, 5, 6], flagged())
    );
}

#[tokio::test]
async fn incremental_sync_with_qresync_needs_no_uid_list() {
    let server = server();
    let mut store = changes_after_a_first_sync(&server).await;
    server.fail_next("list_uids", Error::Protocol("UID SEARCH not expected".into()));
    sync(&server, &mut store).await;
    changes_are_stored(&store);
}

#[tokio::test]
async fn a_uidnext_that_jumps_past_the_messages_asks_for_no_range_without_any() {
    let server = server();
    deliver(&server, "INBOX", 1..=2);
    let mut store = open().store;
    sync(&server, &mut store).await;
    server.skip_to_uid("INBOX", uid(4_000_000_000)).unwrap();
    deliver(&server, "INBOX", [3]);
    server.take_fetched();
    sync(&server, &mut store).await;
    let new = UidRange::new(uid(4_000_000_000), uid(4_000_000_000)).unwrap();
    assert_eq!(
        (server.take_fetched(), uids(&store, "INBOX")),
        (vec![new], vec![1, 2, 4_000_000_000])
    );
}

#[tokio::test]
async fn incremental_sync_with_condstore_fetches_only_changed_flags() {
    let server = server();
    server.without_qresync();
    let mut store = changes_after_a_first_sync(&server).await;
    server.fail_next(
        "fetch_flags",
        Error::Protocol("full flag fetch not expected".into()),
    );
    sync(&server, &mut store).await;
    changes_are_stored(&store);
}

#[tokio::test]
async fn incremental_sync_without_condstore_compares_uids_and_flags() {
    let server = server();
    server.without_condstore();
    let mut store = changes_after_a_first_sync(&server).await;
    sync(&server, &mut store).await;
    changes_are_stored(&store);
}

#[tokio::test]
async fn new_mail_is_fetched_without_the_stored_messages_around_it() {
    let server = server();
    server.without_qresync();
    deliver(&server, "INBOX", 1..=5);
    let mut store = open().store;
    sync(&server, &mut store).await;
    store
        .remove_messages(mailbox(&store, "INBOX"), &[uid(2)])
        .unwrap();
    deliver(&server, "INBOX", [6]);
    server.take_fetched();
    sync(&server, &mut store).await;
    let range = |first, last| UidRange::new(uid(first), uid(last)).unwrap();
    assert_eq!(server.take_fetched(), [range(6, 6), range(2, 2)]);
}

#[tokio::test]
async fn unchanged_mailbox_is_not_fetched_again() {
    let server = server();
    deliver(&server, "INBOX", 1..=3);
    let mut store = open().store;
    sync(&server, &mut store).await;
    for command in ["list_uids", "fetch_flags_changed_since", "fetch_summaries"] {
        server.fail_next(command, Error::Protocol(format!("{command} not expected")));
    }
    let mut events = Vec::new();
    let result = sync_account(&mut session(&server).await, &mut store, ACCOUNT, |e| {
        events.push(e);
    })
    .await;
    assert_eq!((result, events), (Ok(()), vec![]));
}

#[tokio::test]
async fn new_uid_validity_resyncs_the_mailbox() {
    let server = server();
    deliver(&server, "INBOX", 1..=3);
    let mut store = open().store;
    sync(&server, &mut store).await;
    let mut writer = session(&server).await;
    writer.select("INBOX").await.unwrap();
    writer.move_messages(&[uid(1)], "Archive").await.unwrap();
    server.change_uid_validity("INBOX").unwrap();
    sync(&server, &mut store).await;
    let subjects: Vec<_> = [1, 2]
        .map(|n| at(&store, "INBOX", n).envelope.subject.unwrap())
        .into();
    assert_eq!(
        (uids(&store, "INBOX"), subjects),
        (vec![1, 2], vec!["Message 2".to_owned(), "Message 3".to_owned()])
    );
}

#[tokio::test]
async fn failed_first_sync_leaves_the_mailbox_looking_changed() {
    let server = FakeServer::new("ada", "secret");
    server.without_condstore();
    deliver(&server, "INBOX", 1..=3);
    let mut store = open().store;
    for _failing in ["the sync", "the history it resumes in the same run"] {
        server.fail_next("list_uids", Error::Deferred("NO try later".into()));
    }
    let events = sync(&server, &mut store).await;
    assert!(
        events
            .iter()
            .any(|e| matches!(e, SyncEvent::Failed { mailbox, .. } if mailbox == "INBOX"))
    );

    let mut imap = session(&server).await;
    let on_server = imap.select("INBOX").await.unwrap();
    let stored = store
        .mailboxes(ACCOUNT)
        .unwrap()
        .into_iter()
        .find_map(|(_, m)| m.sync.filter(|_| m.name == "INBOX"))
        .unwrap();
    assert_ne!(stored, on_server);
    assert_eq!(stored.uid_validity, on_server.uid_validity);
    assert!(uids(&store, "INBOX").is_empty());

    sync_mailbox(&mut imap, &mut store, ACCOUNT, "INBOX", drop)
        .await
        .unwrap();
    assert_eq!(uids(&store, "INBOX"), [1, 2, 3]);
}

#[tokio::test]
async fn body_is_fetched_on_request_once_then_stored_and_searchable() {
    let server = server();
    deliver(&server, "INBOX", [1]);
    let mut store = open().store;
    sync(&server, &mut store).await;
    let id = at(&store, "INBOX", 1).id;
    let mut imap = session(&server).await;
    let body = fetch_body(&mut imap, &mut store, id).await.unwrap();
    assert_eq!((body, store.body(id).unwrap()), (raw(1), Some(raw(1))));
    let found: Vec<_> = search(&store, "body", 10).iter().map(|m| m.id).collect();
    assert_eq!(found, [id]);
    server.fail_next("fetch_body_chunk", Error::Network("offline".into()));
    assert_eq!(fetch_body(&mut imap, &mut store, id).await, Ok(raw(1)));
}

#[tokio::test]
async fn body_of_a_renumbered_mailbox_is_refused() {
    let server = server();
    deliver(&server, "INBOX", [1]);
    let mut store = open().store;
    sync(&server, &mut store).await;
    let id = at(&store, "INBOX", 1).id;
    server.change_uid_validity("INBOX").unwrap();
    let result = fetch_body(&mut session(&server).await, &mut store, id).await;
    assert_eq!(
        result,
        Err(Error::UidValidityChanged {
            mailbox: "INBOX".into()
        })
    );
}

#[tokio::test]
async fn opening_a_message_deleted_on_the_server_removes_it() {
    let server = server();
    deliver(&server, "INBOX", [1]);
    let mut store = open().store;
    sync(&server, &mut store).await;
    let id = at(&store, "INBOX", 1).id;
    server.expunge("INBOX", uid(1)).unwrap();
    let result = fetch_body(&mut session(&server).await, &mut store, id).await;
    assert_eq!(
        (result, store.message(id).unwrap().is_none()),
        (Err(Error::Gone), true)
    );
}

#[tokio::test]
async fn opening_a_message_moved_on_the_server_reads_its_other_copy() {
    let server = server();
    deliver(&server, "INBOX", [1]);
    deliver(&server, "Archive", [1]);
    let mut store = open().store;
    sync(&server, &mut store).await;
    let id = at(&store, "INBOX", 1).id;
    server.expunge("INBOX", uid(1)).unwrap();
    let body = fetch_body(&mut session(&server).await, &mut store, id).await;
    assert_eq!(
        (body, uids(&store, "INBOX"), at(&store, "Archive", 1).id),
        (Ok(raw(1)), vec![], id)
    );
}

#[tokio::test]
async fn opening_a_message_in_a_mailbox_the_server_cannot_open_now_keeps_it() {
    let server = server();
    deliver(&server, "INBOX", [1]);
    let mut store = open().store;
    sync(&server, &mut store).await;
    let id = at(&store, "INBOX", 1).id;
    let unavailable = Error::NotFound("SELECT INBOX: [UNAVAILABLE] try later".into());
    server.fail_next("select", unavailable.clone());
    let result = fetch_body(&mut session(&server).await, &mut store, id).await;
    assert_eq!((result, uids(&store, "INBOX")), (Err(unavailable), vec![1]));
}

#[tokio::test]
async fn source_of_a_message_deleted_on_the_server_is_gone() {
    let server = server();
    deliver(&server, "INBOX", [1]);
    let mut store = open().store;
    sync(&server, &mut store).await;
    let id = at(&store, "INBOX", 1).id;
    server.expunge("INBOX", uid(1)).unwrap();
    let result = fetch_source(&mut session(&server).await, &mut store, id).await;
    assert_eq!(result, Err(Error::Gone));
}

#[tokio::test]
async fn queued_flag_shows_at_once() {
    let server = server();
    deliver(&server, "INBOX", 1..=2);
    let mut store = open().store;
    sync(&server, &mut store).await;
    let flag = Action::Flag {
        messages: inbox_messages(&[1]),
        mode: StoreMode::Add,
        flags: flagged(),
    };
    store.queue(ACCOUNT, &flag).unwrap();
    assert_eq!(at(&store, "INBOX", 1).flags, flagged());
}

#[tokio::test]
async fn queued_move_keeps_the_body_and_search_entry() {
    let server = server();
    let (mut store, id) = inbox_with_a_stored_body(&server).await;
    store.queue(ACCOUNT, &archive(&[1])).unwrap();
    let found: Vec<_> = search(&store, "body", 10)
        .into_iter()
        .map(|m| (m.id, m.mailbox, m.uid))
        .collect();
    assert_eq!(
        (store.body(id).unwrap(), found),
        (Some(raw(1)), vec![(id, mailbox(&store, "Archive"), None)])
    );
}

#[tokio::test]
async fn replayed_move_lands_in_the_target_with_its_body() {
    let server = server();
    let (mut store, id) = inbox_with_a_stored_body(&server).await;
    store.queue(ACCOUNT, &archive(&[1])).unwrap();
    replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    sync(&server, &mut store).await;
    let stored = store.message(id).unwrap().unwrap();
    assert_eq!(
        (
            uids(&store, "INBOX"),
            uids(&store, "Archive"),
            (stored.mailbox, stored.uid),
            store.body(id).unwrap()
        ),
        (
            vec![],
            vec![1],
            (mailbox(&store, "Archive"), Some(uid(1))),
            Some(raw(1))
        )
    );
}

#[tokio::test]
async fn a_queued_move_into_the_inbox_raises_no_alert_once_replayed_and_synced() {
    let server = server();
    deliver(&server, "Archive", [1]);
    let mut store = open().store;
    sync(&server, &mut store).await;
    let not_archived = Action::Move {
        messages: Messages {
            mailbox: "Archive".into(),
            uid_validity: UidValidity::new(1).unwrap(),
            uids: vec![uid(1)],
        },
        to: "INBOX".into(),
    };
    store.queue(ACCOUNT, &not_archived).unwrap();
    deliver(&server, "INBOX", [2]);
    let mut changes = Vec::new();
    let mut inbox = InboxChanges::new(store, |change| changes.push(change));
    replay(&mut session(&server).await, &mut inbox, ACCOUNT).await;
    sync_account(&mut session(&server).await, &mut inbox, ACCOUNT, drop)
        .await
        .unwrap();
    drop(inbox);
    assert_eq!(arrived(&changes), [vec![1]]);
}

#[tokio::test]
async fn a_full_flag_compare_with_no_seen_or_deleted_change_reports_nothing_gone() {
    let server = server();
    server.without_condstore();
    deliver(&server, "INBOX", 1..=3);
    let mut writer = session(&server).await;
    writer.select("INBOX").await.unwrap();
    writer
        .store_flags(&[uid(1), uid(2)], StoreMode::Add, &seen())
        .await
        .unwrap();
    let mut store = open().store;
    sync(&server, &mut store).await;
    let inbox_id = mailbox(&store, "INBOX");
    let changes = RefCell::new(Vec::new());
    let mut inbox = InboxChanges::new(store, |change| changes.borrow_mut().push(change));
    sync_account(&mut session(&server).await, &mut inbox, ACCOUNT, drop)
        .await
        .unwrap();
    let unchanged = changes.take();
    writer
        .store_flags(&[uid(3)], StoreMode::Add, &seen())
        .await
        .unwrap();
    sync_account(&mut session(&server).await, &mut inbox, ACCOUNT, drop)
        .await
        .unwrap();
    drop(inbox);
    let read_three = InboxChange::Gone(vec![MailKey {
        account: ACCOUNT,
        mailbox: inbox_id,
        uid: uid(3),
    }]);
    assert_eq!((unchanged, changes.take()), (vec![], vec![read_three]));
}

#[tokio::test]
async fn queued_move_and_delete_leave_the_mailbox_at_once() {
    let server = server();
    deliver(&server, "INBOX", 1..=3);
    let mut store = open().store;
    sync(&server, &mut store).await;
    let delete_two = Action::Delete {
        messages: inbox_messages(&[2]),
    };
    store.queue(ACCOUNT, &archive(&[1])).unwrap();
    store.queue(ACCOUNT, &delete_two).unwrap();
    assert_eq!(uids(&store, "INBOX"), [3]);
}

#[tokio::test]
async fn replay_makes_the_queued_actions_on_the_server() {
    let server = server();
    deliver(&server, "INBOX", 1..=4);
    let mut store = open().store;
    sync(&server, &mut store).await;
    let actions = [
        Action::Flag {
            messages: inbox_messages(&[1]),
            mode: StoreMode::Add,
            flags: flagged(),
        },
        archive(&[2]),
        Action::Delete {
            messages: inbox_messages(&[3]),
        },
        draft_save(9),
    ];
    for action in &actions {
        store.queue(ACCOUNT, action).unwrap();
    }
    let replayed = replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    let inbox: Vec<_> = on_server(&server, "INBOX").await;
    assert_eq!(
        (
            replayed,
            inbox,
            on_server(&server, "Archive").await.len(),
            on_server(&server, "Drafts").await.len(),
            store.next_action(ACCOUNT).unwrap(),
        ),
        (
            Replay {
                moved_to: vec!["Archive".into()],
                ..Replay::default()
            },
            vec![(1, flagged()), (4, Flags::default())],
            1,
            1,
            None
        )
    );
}

#[tokio::test]
async fn actions_wait_while_offline_and_replay_in_order() {
    let server = server();
    deliver(&server, "INBOX", [1]);
    let mut store = open().store;
    sync(&server, &mut store).await;
    store
        .queue(
            ACCOUNT,
            &Action::Flag {
                messages: inbox_messages(&[1]),
                mode: StoreMode::Add,
                flags: flagged(),
            },
        )
        .unwrap();
    store.queue(ACCOUNT, &archive(&[1])).unwrap();
    let mut imap = session(&server).await;
    server.fail_next("select", Error::Network("connection refused".into()));
    let offline = replay(&mut imap, &mut store, ACCOUNT).await;
    assert_eq!(offline.stopped, Some(Error::Network("connection refused".into())));
    assert!(matches!(
        store.next_action(ACCOUNT),
        Ok(Some(Queued {
            action: Action::Flag { .. },
            ..
        }))
    ));

    assert_eq!(replay(&mut imap, &mut store, ACCOUNT).await.stopped, None);
    assert_eq!(on_server(&server, "Archive").await, [(1, flagged())]);
}

#[tokio::test]
async fn refused_action_is_dropped_and_reported() {
    let server = server();
    deliver(&server, "INBOX", [1]);
    let mut store = open().store;
    sync(&server, &mut store).await;
    store.queue(ACCOUNT, &archive(&[1])).unwrap();
    server.fail_next("move_messages", refusal());
    let replayed = replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    let expected = Replay {
        refused: vec![(archive(&[1]), refusal())],
        ..Replay::default()
    };
    assert_eq!((replayed, store.next_action(ACCOUNT).unwrap()), (expected, None));
}

#[tokio::test]
async fn refusal_before_a_lost_connection_is_still_reported() {
    let server = server();
    deliver(&server, "INBOX", [1]);
    let mut store = open().store;
    sync(&server, &mut store).await;
    let draft = draft_save(9);
    let flag = Action::Flag {
        messages: inbox_messages(&[1]),
        mode: StoreMode::Add,
        flags: flagged(),
    };
    store.queue(ACCOUNT, &draft).unwrap();
    store.queue(ACCOUNT, &flag).unwrap();
    let no_permission = Error::Protocol("APPEND: NO [NOPERM] read-only".into());
    let reset = Error::Network("connection reset".into());
    server.fail_next("append", no_permission.clone());
    server.fail_next("store_flags", reset.clone());
    let replayed = replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    let expected = Replay {
        refused: vec![(draft, no_permission)],
        stopped: Some(reset),
        ..Replay::default()
    };
    let queued = store.next_action(ACCOUNT).unwrap().map(|queued| queued.action);
    assert_eq!((replayed, queued), (expected, Some(flag)));
}

#[tokio::test]
async fn message_of_a_refused_move_returns_with_its_body_on_the_next_sync() {
    let server = server();
    let (mut store, id) = inbox_with_a_stored_body(&server).await;
    store.queue(ACCOUNT, &archive(&[1])).unwrap();
    server.fail_next("move_messages", refusal());
    replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    sync(&server, &mut store).await;
    let stored = store.message(id).unwrap().unwrap();
    assert_eq!(
        (
            uids(&store, "INBOX"),
            (stored.mailbox, stored.uid),
            store.body(id).unwrap()
        ),
        (vec![1], (mailbox(&store, "INBOX"), Some(uid(1))), Some(raw(1)))
    );
}

#[tokio::test]
async fn refused_move_puts_the_message_back_at_once_and_leaves_no_copy_in_the_target() {
    let server = server();
    let (mut store, id) = inbox_with_a_stored_body(&server).await;
    store.queue(ACCOUNT, &archive(&[1])).unwrap();
    server.fail_next("move_messages", refusal());
    replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    let back = (uids(&store, "INBOX"), store.body(id).unwrap());
    store
        .remove_messages(mailbox(&store, "INBOX"), &[uid(1)])
        .unwrap();
    let anywhere_else = store.message(id).unwrap();
    assert_eq!((back, anywhere_else), ((vec![1], Some(raw(1))), None));
}

#[tokio::test]
async fn message_of_a_refused_delete_returns_when_its_mailbox_syncs() {
    let server = server();
    deliver(&server, "INBOX", [1]);
    let mut store = open().store;
    sync(&server, &mut store).await;
    let delete = Action::Delete {
        messages: inbox_messages(&[1]),
    };
    store.queue(ACCOUNT, &delete).unwrap();
    server.fail_next("store_flags", refusal());
    replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    let gone = uids(&store, "INBOX");
    sync_mailbox(&mut session(&server).await, &mut store, ACCOUNT, "INBOX", drop)
        .await
        .unwrap();
    assert_eq!((gone, uids(&store, "INBOX")), (vec![], vec![1]));
}

fn in_use() -> Error {
    Error::Deferred("[INUSE] IMAP MOVE failed: NO mailbox in use".into())
}

fn queued_actions(store: &Store) -> Option<Action> {
    store.next_action(ACCOUNT).unwrap().map(|queued| queued.action)
}

#[tokio::test]
async fn a_snooze_stays_local_where_the_server_keeps_no_keywords() {
    let mut store = open().store;
    let server = server();
    server.without_keywords();
    deliver(&server, "INBOX", [1]);
    sync(&server, &mut store).await;
    let inbox = mailbox(&store, "INBOX");
    let now = std::time::SystemTime::now();
    store.snooze(inbox, at(&store, "INBOX", 1).thread, now).unwrap();
    let snoozed = queued_actions(&store);
    store.wake_snoozed(now).unwrap();
    let unread = Flags {
        seen: true,
        ..Flags::default()
    };
    assert_eq!(
        (snoozed, queued_actions(&store)),
        (
            None,
            Some(Action::Flag {
                messages: inbox_messages(&[1]),
                mode: StoreMode::Remove,
                flags: unread,
            })
        )
    );
}

#[tokio::test]
async fn deferred_action_stays_queued_and_holds_back_the_later_ones_until_its_retry() {
    let server = server();
    deliver(&server, "INBOX", 1..=2);
    let mut store = open().store;
    sync(&server, &mut store).await;
    let star_two = Action::Flag {
        messages: inbox_messages(&[2]),
        mode: StoreMode::Add,
        flags: flagged(),
    };
    store.queue(ACCOUNT, &archive(&[1])).unwrap();
    store.queue(ACCOUNT, &star_two).unwrap();
    server.fail_next("move_messages", in_use());
    let first = replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    let again = replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    let held = |replayed: Replay| {
        let retry_at = replayed.retry_at.is_some();
        (
            retry_at,
            Replay {
                retry_at: None,
                ..replayed
            },
        )
    };
    assert_eq!(
        (
            held(first),
            held(again),
            queued_actions(&store),
            on_server(&server, "INBOX").await
        ),
        (
            (true, Replay::default()),
            (true, Replay::default()),
            Some(archive(&[1])),
            vec![(1, Flags::default()), (2, Flags::default())]
        )
    );
}

#[tokio::test]
async fn duplicate_check_failing_on_a_malformed_draft_still_saves() {
    let server = server();
    let mut imap = session(&server).await;
    save_draft(&mut imap, &raw(1), &[]).await.unwrap();
    server.fail_next("fetch_body_chunk", Error::Protocol("malformed FETCH".into()));
    let saved = save_draft(&mut imap, &raw(2), &[]).await.unwrap();
    assert_eq!(
        (saved.saved.is_some(), drafts_on_server(&server).await.len()),
        (true, 2)
    );
}

#[tokio::test]
async fn duplicate_check_deferred_on_listing_still_saves() {
    let server = server();
    let mut imap = session(&server).await;
    server.fail_next("list_uids", in_use());
    let saved = save_draft(&mut imap, &raw(1), &[]).await.unwrap();
    assert!(saved.saved.is_some());
}

#[tokio::test]
async fn deferred_action_waits_a_minute_from_when_it_was_turned_away() {
    let server = server();
    deliver(&server, "INBOX", [1]);
    let mut store = open().store;
    sync(&server, &mut store).await;
    store.queue(ACCOUNT, &draft_save(1)).unwrap();
    store.queue(ACCOUNT, &archive(&[1])).unwrap();
    let draft_saved = std::sync::Arc::new(std::sync::Mutex::new(None));
    let saved = draft_saved.clone();
    server.after_next("append", move || {
        std::thread::sleep(Duration::from_millis(20));
        *saved.lock().unwrap() = Some(std::time::SystemTime::now());
    });
    server.fail_next("move_messages", in_use());
    let replayed = replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    let turned_away = draft_saved.lock().unwrap().unwrap();
    assert!(replayed.retry_at.unwrap() >= turned_away + MINUTE);
}

#[tokio::test]
async fn deferred_action_waits_a_minute_and_is_made_once_its_retry_is_due() {
    let server = server();
    deliver(&server, "INBOX", [1]);
    let mut store = open().store;
    sync(&server, &mut store).await;
    store.queue(ACCOUNT, &archive(&[1])).unwrap();
    server.fail_next("move_messages", in_use());
    let before = std::time::SystemTime::now();
    replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    let held = store.next_action(ACCOUNT).unwrap().unwrap();
    let wait = held.retry_at.unwrap().duration_since(before).unwrap();
    assert_eq!(
        (held.deferrals, wait > 50 * SECOND && wait <= 2 * MINUTE),
        (1, true),
        "{wait:?}"
    );
    store
        .defer(held.id, held.deferrals, std::time::UNIX_EPOCH)
        .unwrap();
    replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    assert_eq!(
        (queued_actions(&store), on_server(&server, "Archive").await.len()),
        (None, 1)
    );
}

#[tokio::test]
async fn watcher_idles_only_until_a_deferred_action_is_due() {
    let server = server();
    deliver(&server, "INBOX", [1]);
    let mut store = open().store;
    sync(&server, &mut store).await;
    store.queue(ACCOUNT, &archive(&[1])).unwrap();
    server.fail_next("move_messages", in_use());
    let mut attempts = 0;
    let connect = || {
        attempts += 1;
        connection(server.clone(), attempts, 1)
    };
    let on_event = |event: SyncEvent| {
        if event == SyncEvent::Watching {
            server.fail_next("idle", Error::Network("connection reset".into()));
        }
    };
    watch_inbox(
        connect,
        |_| ready(()),
        pending,
        &mut Pacing::default(),
        &mut store,
        ACCOUNT,
        on_event,
    )
    .await;
    let timeouts = server.take_idle_timeouts();
    assert!(
        matches!(timeouts[..], [timeout] if timeout > 50 * SECOND && timeout <= MINUTE),
        "{timeouts:?}"
    );
}

#[tokio::test]
async fn watcher_polls_again_when_a_deferred_action_is_due() {
    let server = server();
    server.without_idle();
    deliver(&server, "INBOX", [1]);
    let mut store = open().store;
    sync(&server, &mut store).await;
    store.queue(ACCOUNT, &archive(&[1])).unwrap();
    server.fail_next("move_messages", in_use());
    let mut attempts = 0;
    let connect = || {
        attempts += 1;
        connection(server.clone(), attempts, 1)
    };
    let mut pauses = Vec::new();
    let sleep = |pause| {
        pauses.push(pause);
        server.fail_next("select", Error::Network("connection reset".into()));
        ready(())
    };
    watch_inbox(
        connect,
        sleep,
        pending,
        &mut Pacing::default(),
        &mut store,
        ACCOUNT,
        drop,
    )
    .await;
    assert!(
        pauses
            .first()
            .is_some_and(|&poll| poll > 50 * SECOND && poll <= MINUTE),
        "{pauses:?}"
    );
}

#[tokio::test]
async fn action_deferred_too_often_is_refused_and_undone() {
    let server = server();
    deliver(&server, "INBOX", [1]);
    let mut store = open().store;
    sync(&server, &mut store).await;
    store.queue(ACCOUNT, &archive(&[1])).unwrap();
    let mut replayed = Replay::default();
    for _ in 0..10 {
        if let Some(held) = store.next_action(ACCOUNT).unwrap() {
            store
                .defer(held.id, held.deferrals, std::time::UNIX_EPOCH)
                .unwrap();
        }
        server.fail_next("move_messages", in_use());
        replayed = replay(&mut session(&server).await, &mut store, ACCOUNT).await;
        if !replayed.refused.is_empty() {
            break;
        }
    }
    assert_eq!(
        (replayed.refused, queued_actions(&store), uids(&store, "INBOX")),
        (vec![(archive(&[1]), in_use())], None, vec![1])
    );
}

#[tokio::test]
async fn refused_draft_save_is_kept_as_a_failed_draft() {
    let server = server();
    let mut store = open().store;
    sync(&server, &mut store).await;
    store.queue(ACCOUNT, &draft_save(1)).unwrap();
    let read_only = Error::NotFound("Drafts: [NOPERM] IMAP APPEND failed: NO read-only".into());
    server.fail_next("append", read_only.clone());
    let replayed = replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    let failed = FailedDraft {
        draft: 1,
        message: raw(1),
        error: read_only.to_string(),
    };
    assert_eq!(
        (
            replayed.refused,
            queued_actions(&store),
            store.failed_drafts(ACCOUNT).unwrap()
        ),
        (vec![(draft_save(1), read_only)], None, vec![failed])
    );
}

#[tokio::test]
async fn failed_draft_queued_again_lands_in_drafts() {
    let server = server();
    let mut store = open().store;
    sync(&server, &mut store).await;
    store.queue(ACCOUNT, &draft_save(1)).unwrap();
    server.fail_next("append", refusal());
    replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    let failed = store.failed_drafts(ACCOUNT).unwrap().remove(0);
    store.queue(ACCOUNT, &draft_save_of(failed.draft, 1)).unwrap();
    replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    assert_eq!(
        (
            store.failed_drafts(ACCOUNT).unwrap(),
            drafts_on_server(&server).await
        ),
        (vec![], vec![raw(1)])
    );
}

#[tokio::test]
async fn cancelling_a_failed_draft_drops_it() {
    let server = server();
    let mut store = open().store;
    sync(&server, &mut store).await;
    store.queue(ACCOUNT, &draft_save(1)).unwrap();
    server.fail_next("append", refusal());
    replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    cancel_draft(&mut session(&server).await, &mut store, ACCOUNT, 1)
        .await
        .unwrap();
    assert_eq!(store.failed_drafts(ACCOUNT).unwrap(), vec![]);
}

#[tokio::test]
async fn draft_appended_before_the_connection_dropped_counts_as_saved() {
    let server = server();
    let mut store = open().store;
    sync(&server, &mut store).await;
    store.queue(ACCOUNT, &draft_save(1)).unwrap();
    server.fail_after_next_append(Error::Network("connection reset".into()));
    let dropped = replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    store.queue(ACCOUNT, &draft_save(2)).unwrap();
    replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    assert_eq!(
        (dropped.stopped.is_some(), drafts_on_server(&server).await),
        (true, vec![raw(2)])
    );
}

fn within_jitter(pauses: &[Duration], bases: &[Duration]) -> bool {
    pauses.len() == bases.len()
        && pauses
            .iter()
            .zip(bases)
            .all(|(pause, base)| pause >= base && *pause <= base.mul_f64(1.25))
}

async fn watch_refused(failures: &[Error], pacing: &mut Pacing) -> (Error, Vec<Duration>) {
    let server = server();
    let mut store = open().store;
    let mut attempts = 0;
    let connect = || {
        if let Some(error) = failures.get(attempts) {
            server.fail_next("login", error.clone());
        }
        attempts += 1;
        connection(server.clone(), attempts, failures.len())
    };
    let mut pauses = Vec::new();
    let sleep = |pause| {
        pauses.push(pause);
        ready(())
    };
    let stopped = watch_inbox(connect, sleep, pending, pacing, &mut store, ACCOUNT, drop).await;
    (stopped, pauses)
}

#[tokio::test]
async fn watcher_retries_a_lost_network_after_pauses_that_double_up_to_five_minutes() {
    let failures = vec![Error::Network("connection refused".into()); 11];
    let (_, pauses) = watch_refused(&failures, &mut Pacing::default()).await;
    let bases = [1, 2, 4, 8, 16, 32, 64, 128, 256, 300, 300].map(|s| s * SECOND);
    assert!(within_jitter(&pauses, &bases), "{pauses:?}");
}

#[tokio::test]
async fn watcher_leaves_a_busy_server_alone_from_one_minute_to_one_hour() {
    let (_, pauses) = watch_refused(&vec![unavailable(); 8], &mut Pacing::default()).await;
    let bases = [1, 2, 4, 8, 16, 32, 60, 60].map(|m| m * MINUTE);
    assert!(within_jitter(&pauses, &bases), "{pauses:?}");
}

#[tokio::test]
async fn watcher_waits_as_long_as_the_server_says() {
    let throttled = Error::Busy {
        reason: "NO Request is throttled. Suggested Backoff Time: 1800000 milliseconds".into(),
        wait: Some(30 * MINUTE),
    };
    let (_, pauses) = watch_refused(&[throttled], &mut Pacing::default()).await;
    assert!(
        pauses.len() == 1 && (30 * MINUTE..=33 * MINUTE).contains(&pauses[0]),
        "{pauses:?}"
    );
}

fn too_many_connections() -> Error {
    Error::TooManyConnections("NO Too many simultaneous connections".into())
}

fn unavailable() -> Error {
    Error::Busy {
        reason: "NO [UNAVAILABLE] try later".into(),
        wait: None,
    }
}

#[tokio::test]
async fn watcher_turned_away_for_too_many_connections_waits() {
    let failures = [too_many_connections(), too_many_connections()];
    let (_, pauses) = watch_refused(&failures, &mut Pacing::default()).await;
    assert!(within_jitter(&pauses, &[MINUTE, 2 * MINUTE]), "{pauses:?}");
}

#[tokio::test]
async fn watcher_stops_on_a_refused_password_and_asks_for_it() {
    let mut pacing = Pacing::default();
    let (stopped, pauses) = watch_refused(&[], &mut pacing).await;
    assert_eq!(
        (stopped, pauses, pacing.needs_password()),
        (Error::Auth("stop the test".into()), vec![], true)
    );
}

#[tokio::test]
async fn refused_password_is_tried_again_after_five_minutes_then_ten() {
    let mut pacing = Pacing::default();
    let mut pauses = Vec::new();
    for _ in 0..3 {
        pauses.extend(watch_refused(&[], &mut pacing).await.1);
    }
    let bases = [5 * MINUTE, 10 * MINUTE];
    let started_late_by_at_most_a_second = pauses.len() == 2
        && pauses
            .iter()
            .zip(bases)
            .all(|(pause, base)| (base - SECOND..=base.mul_f64(1.25)).contains(pause));
    assert!(started_late_by_at_most_a_second, "{pauses:?}");
}

#[tokio::test]
async fn a_sign_in_that_works_starts_refused_passwords_over() {
    let mut pacing = Pacing::default();
    watch_refused(&[], &mut pacing).await;
    let server = server();
    server.fail_next("list_mailboxes", Error::Network("reset".into()));
    let mut store = open().store;
    let mut attempts = 0;
    let connect = || {
        attempts += 1;
        connection(server.clone(), attempts, 1)
    };
    let mut pauses = Vec::new();
    let sleep = |pause| {
        pauses.push(pause);
        ready(())
    };
    watch_inbox(connect, sleep, pending, &mut pacing, &mut store, ACCOUNT, drop).await;
    let left = pacing.wait(Instant::now(), Check::Background);
    assert!(
        pauses.len() == 2 && within_jitter(&pauses[1..], &[SECOND]) && left <= Some(5 * MINUTE.mul_f64(1.25)),
        "{pauses:?} {left:?}"
    );
}

#[tokio::test]
async fn new_password_is_tried_at_once() {
    let mut pacing = Pacing::default();
    watch_refused(&[], &mut pacing).await;
    pacing.password_changed();
    let (_, pauses) = watch_refused(&[], &mut pacing).await;
    assert_eq!(pauses, []);
}

async fn woken_during_the_first_pause(
    failures: &[Error],
    pacing: &mut Pacing,
) -> (Vec<Duration>, Vec<SyncEvent>) {
    let server = server();
    let mut store = open().store;
    let mut attempts = 0;
    let connect = || {
        if let Some(error) = failures.get(attempts) {
            server.fail_next("login", error.clone());
        }
        attempts += 1;
        connection(server.clone(), attempts, failures.len())
    };
    let (mut pauses, mut events) = (Vec::new(), Vec::new());
    let sleep = |pause| {
        pauses.push(pause);
        let first = pauses.len() == 1;
        async move {
            if first {
                pending::<()>().await;
            }
        }
    };
    watch_inbox(
        connect,
        sleep,
        || ready(Wake::Replay),
        pacing,
        &mut store,
        ACCOUNT,
        |event| events.push(event),
    )
    .await;
    (pauses, events)
}

#[tokio::test]
async fn woken_watcher_skips_a_network_backoff() {
    let lost = Error::Network("connection refused".into());
    let (pauses, _) = woken_during_the_first_pause(&[lost], &mut Pacing::default()).await;
    assert!(within_jitter(&pauses, &[SECOND]), "{pauses:?}");
}

#[tokio::test]
async fn woken_watcher_still_waits_out_a_busy_server_and_a_refused_password() {
    let throttled = Error::Busy {
        reason: "NO Request is throttled. Suggested Backoff Time: 1800000 milliseconds".into(),
        wait: Some(30 * MINUTE),
    };
    let mut password_refused = Pacing::default();
    watch_refused(&[], &mut password_refused).await;
    for (failures, mut pacing) in [
        (vec![unavailable()], Pacing::default()),
        (vec![too_many_connections()], Pacing::default()),
        (vec![throttled], Pacing::default()),
        (vec![], password_refused),
    ] {
        let (pauses, _) = woken_during_the_first_pause(&failures, &mut pacing).await;
        let waited_out = pauses.len() == 2 && (pauses[0] - SECOND..=pauses[0]).contains(&pauses[1]);
        assert!(waited_out, "{failures:?}: {pauses:?}");
    }
}

#[tokio::test]
async fn woken_while_a_busy_server_is_left_alone_the_watcher_says_so_again() {
    let (_, events) = woken_during_the_first_pause(&[unavailable()], &mut Pacing::default()).await;
    let told = |event: &&SyncEvent| matches!(event, SyncEvent::Retrying { after, error: Error::Busy { .. } } if *after > MINUTE - SECOND);
    assert_eq!(events.iter().filter(told).count(), 2, "{events:?}");
}

#[tokio::test]
async fn watcher_syncs_the_inbox_when_idle_reports_a_change() {
    let server = server();
    deliver(&server, "INBOX", [1]);
    let mut store = open().store;
    let mut attempts = 0;
    let connect = || {
        attempts += 1;
        connection(server.clone(), attempts, 1)
    };
    let mut watching = 0;
    let on_event = |event: SyncEvent| {
        if event == SyncEvent::Watching {
            watching += 1;
            match watching {
                1 => deliver(&server, "INBOX", [2]),
                _ => server.fail_next("idle", Error::Network("connection reset".into())),
            }
        }
    };
    watch_inbox(
        connect,
        |_| ready(()),
        pending,
        &mut Pacing::default(),
        &mut store,
        ACCOUNT,
        on_event,
    )
    .await;
    assert_eq!((watching, uids(&store, "INBOX")), (2, vec![1, 2]));
}

#[tokio::test]
async fn watcher_backoff_grows_until_idle_has_run() {
    let server = server();
    let mut store = open().store;
    let mut attempts = 0;
    let connect = || {
        attempts += 1;
        connection(server.clone(), attempts, 3)
    };
    let mut watching = 0;
    let on_event = |event: SyncEvent| {
        if event == SyncEvent::Watching {
            watching += 1;
            if watching != 3 {
                server.fail_next("idle", Error::Network("connection reset".into()));
            }
        }
    };
    let mut pauses = Vec::new();
    let sleep = |pause| {
        pauses.push(pause);
        ready(())
    };
    watch_inbox(
        connect,
        sleep,
        pending,
        &mut Pacing::default(),
        &mut store,
        ACCOUNT,
        on_event,
    )
    .await;
    assert!(
        within_jitter(&pauses, &[SECOND, 2 * SECOND, SECOND]),
        "{pauses:?}"
    );
}

#[tokio::test]
async fn watcher_polls_the_inbox_on_a_server_without_idle() {
    let server = server();
    server.without_idle();
    deliver(&server, "INBOX", [1]);
    let mut store = open().store;
    let mut attempts = 0;
    let connect = || {
        attempts += 1;
        connection(server.clone(), attempts, 1)
    };
    let mut pauses = Vec::new();
    let sleep = |pause| {
        pauses.push(pause);
        match pauses.len() {
            1 => deliver(&server, "INBOX", [2]),
            2 => server.fail_next("select", Error::Network("connection reset".into())),
            _ => {}
        }
        ready(())
    };
    watch_inbox(
        connect,
        sleep,
        pending,
        &mut Pacing::default(),
        &mut store,
        ACCOUNT,
        drop,
    )
    .await;
    let poll = Duration::from_secs(5 * 60);
    assert_eq!(
        (
            &pauses[..2],
            within_jitter(&pauses[2..], &[SECOND]),
            uids(&store, "INBOX")
        ),
        (&[poll, poll][..], true, vec![1, 2])
    );
}

#[tokio::test]
async fn watcher_keeps_watching_when_one_mailbox_fails() {
    let server = server();
    let broken = Error::Protocol("FETCH: 1 response could not be decoded".into());
    server.break_mailbox("Archive", broken.clone());
    let mut store = open().store;
    let mut attempts = 0;
    let connect = || {
        attempts += 1;
        connection(server.clone(), attempts, 1)
    };
    let mut events = Vec::new();
    let on_event = |event: SyncEvent| {
        if event == SyncEvent::Watching {
            server.fail_next("idle", Error::Network("connection reset".into()));
        }
        events.push(event);
    };
    watch_inbox(
        connect,
        |_| ready(()),
        pending,
        &mut Pacing::default(),
        &mut store,
        ACCOUNT,
        on_event,
    )
    .await;
    let failed = SyncEvent::Failed {
        mailbox: "Archive".into(),
        error: broken,
    };
    assert_eq!(events[..2], [failed, SyncEvent::Watching]);
}

#[tokio::test]
async fn watcher_replays_the_queue_once_back_online() {
    let server = server();
    deliver(&server, "INBOX", 1..=2);
    let mut store = open().store;
    sync(&server, &mut store).await;
    server.without_condstore();
    store.queue(ACCOUNT, &archive(&[1])).unwrap();
    let flag = Action::Flag {
        messages: inbox_messages(&[2]),
        mode: StoreMode::Add,
        flags: flagged(),
    };
    store.queue(ACCOUNT, &flag).unwrap();
    let mut attempts = 0;
    let connect = || {
        attempts += 1;
        let (server, attempt) = (server.clone(), attempts);
        async move {
            match attempt {
                1 => Err(Error::Network("connection refused".into())),
                _ => connection(server, attempt, 2).await,
            }
        }
    };
    let mut progress = Vec::new();
    let on_event = |event: SyncEvent| match event {
        SyncEvent::Watching => server.fail_next("idle", Error::Network("connection reset".into())),
        SyncEvent::Progress { mailbox, .. } => progress.push(mailbox),
        _ => {}
    };
    watch_inbox(
        connect,
        |_| ready(()),
        pending,
        &mut Pacing::default(),
        &mut store,
        ACCOUNT,
        on_event,
    )
    .await;
    assert_eq!(
        (
            on_server(&server, "INBOX").await,
            progress,
            uids(&store, "INBOX"),
            uids(&store, "Archive"),
            at(&store, "INBOX", 2).flags
        ),
        (
            vec![(2, flagged())],
            vec!["Archive".to_owned()],
            vec![2],
            vec![1],
            flagged()
        )
    );
}

#[tokio::test]
async fn watcher_reports_refused_actions_in_words() {
    let server = server();
    deliver(&server, "INBOX", [1]);
    let mut store = open().store;
    sync(&server, &mut store).await;
    store.queue(ACCOUNT, &archive(&[1])).unwrap();
    let read_only = Error::Protocol("[NOPERM] IMAP MOVE failed: NO read-only".into());
    server.fail_next("move_messages", read_only.clone());
    let mut attempts = 0;
    let connect = || {
        attempts += 1;
        connection(server.clone(), attempts, 1)
    };
    let mut events = Vec::new();
    let on_event = |event: SyncEvent| {
        if event == SyncEvent::Watching {
            server.fail_next("idle", Error::Network("connection reset".into()));
        }
        events.push(event);
    };
    watch_inbox(
        connect,
        |_| ready(()),
        pending,
        &mut Pacing::default(),
        &mut store,
        ACCOUNT,
        on_event,
    )
    .await;
    let refused = SyncEvent::Refused {
        action: archive(&[1]),
        error: read_only,
        summary: "Couldn't move 1 message to Archive: no permission".into(),
    };
    assert_eq!(events.first(), Some(&refused));
}

#[tokio::test]
async fn sync_does_not_fetch_again_what_a_queued_move_or_delete_took_out() {
    for without in [FakeServer::without_qresync, FakeServer::without_condstore] {
        let server = server();
        without(&server);
        deliver(&server, "INBOX", 1..=3);
        let mut store = open().store;
        sync(&server, &mut store).await;
        let delete_two = Action::Delete {
            messages: inbox_messages(&[2]),
        };
        store.queue(ACCOUNT, &archive(&[1])).unwrap();
        store.queue(ACCOUNT, &delete_two).unwrap();
        deliver(&server, "INBOX", [4]);
        server.take_fetched();
        sync(&server, &mut store).await;
        let four = UidRange::new(uid(4), uid(4)).unwrap();
        assert_eq!(
            (uids(&store, "INBOX"), server.take_fetched()),
            (vec![3, 4], vec![four])
        );
    }
}

#[tokio::test]
async fn sync_keeps_a_queued_flag_change_on_top_of_the_servers_flags() {
    let server = server();
    server.without_condstore();
    deliver(&server, "INBOX", [1]);
    let mut store = open().store;
    sync(&server, &mut store).await;
    let mark_read = Action::Flag {
        messages: inbox_messages(&[1]),
        mode: StoreMode::Add,
        flags: seen(),
    };
    store.queue(ACCOUNT, &mark_read).unwrap();
    let mut other = session(&server).await;
    other.select("INBOX").await.unwrap();
    other
        .store_flags(&[uid(1)], StoreMode::Add, &flagged())
        .await
        .unwrap();
    sync(&server, &mut store).await;
    let both = Flags {
        seen: true,
        flagged: true,
        ..Flags::default()
    };
    assert_eq!(at(&store, "INBOX", 1).flags, both);
}

#[tokio::test]
async fn watcher_replays_a_move_queued_while_it_watches() {
    let server = server();
    server.without_qresync();
    deliver(&server, "INBOX", 1..=2);
    let fixture = open();
    let mut app = Store::open(&fixture.path, &key()).unwrap();
    let mut store = fixture.store;
    let mut attempts = 0;
    let connect = || {
        attempts += 1;
        connection(server.clone(), attempts, 1)
    };
    let mut watching = 0;
    let on_event = |event: SyncEvent| {
        if event == SyncEvent::Watching {
            watching += 1;
            match watching {
                1 => {
                    app.queue(ACCOUNT, &archive(&[1])).unwrap();
                    deliver(&server, "INBOX", [3]);
                }
                _ => server.fail_next("idle", Error::Network("connection reset".into())),
            }
        }
    };
    watch_inbox(
        connect,
        |_| ready(()),
        pending,
        &mut Pacing::default(),
        &mut store,
        ACCOUNT,
        on_event,
    )
    .await;
    assert_eq!(
        (
            on_server(&server, "Archive").await.len(),
            uids(&store, "INBOX"),
            at(&store, "Archive", 1).envelope.subject
        ),
        (1, vec![2, 3], Some("Message 1".into()))
    );
}

#[tokio::test]
async fn watcher_lists_the_folder_an_archive_made() {
    let server = FakeServer::new("ada", "secret");
    deliver(&server, "INBOX", [1]);
    let fixture = open();
    let mut app = Store::open(&fixture.path, &key()).unwrap();
    let mut store = fixture.store;
    woken_after_each_pass(&server, &mut store, |pass| {
        (pass == 1).then(|| {
            app.queue(ACCOUNT, &in_inbox(archive_action, &[1])).unwrap();
            Wake::Replay
        })
    })
    .await;
    assert_eq!(
        (uids(&store, "INBOX"), uids(&store, "Archive")),
        (vec![], vec![1])
    );
}

fn progress(mailbox: &str, done: usize, total: usize) -> SyncEvent {
    SyncEvent::Progress {
        mailbox: mailbox.into(),
        done,
        total,
    }
}

fn history(mailbox: &str, stored: usize, total: usize) -> SyncEvent {
    SyncEvent::HistoryProgress {
        mailbox: mailbox.into(),
        stored,
        total,
    }
}

async fn watch_until_idle(server: &FakeServer, store: &mut Store, on_event: impl FnMut(SyncEvent)) {
    watch_sessions(server, store, 1, on_event).await;
}

/// Runs the watcher over `sessions` connections, each ended once it waits for news; returns
/// the error it stopped with.
async fn watch_sessions(
    server: &FakeServer,
    store: &mut Store,
    sessions: usize,
    mut on_event: impl FnMut(SyncEvent),
) -> Error {
    let mut attempts = 0;
    let connect = || {
        attempts += 1;
        connection(server.clone(), attempts, sessions)
    };
    let on_event = |event: SyncEvent| {
        if event == SyncEvent::Watching {
            server.fail_next("idle", Error::Network("connection reset".into()));
        }
        on_event(event);
    };
    watch_inbox(
        connect,
        |_| ready(()),
        pending,
        &mut Pacing::default(),
        store,
        ACCOUNT,
        on_event,
    )
    .await
}

#[tokio::test]
async fn watcher_stores_new_inbox_mail_before_the_next_history_batch() {
    let server = server();
    deliver(&server, "INBOX", 1..=1000);
    let mut store = open().store;
    let mut events = Vec::new();
    watch_until_idle(&server, &mut store, |event| {
        if event == history("INBOX", 200, 1000) {
            deliver(&server, "INBOX", [1001]);
        }
        events.push(event);
    })
    .await;
    assert_eq!(
        events[..4],
        [
            SyncEvent::Live,
            history("INBOX", 200, 1000),
            progress("INBOX", 1, 1),
            history("INBOX", 401, 1001)
        ]
    );
}

#[tokio::test]
async fn watcher_without_condstore_compares_flags_during_the_history_only_when_the_inbox_changed() {
    let server = server();
    server.without_condstore();
    deliver(&server, "INBOX", 1..=1000);
    let mut store = open().store;
    let mut events = Vec::new();
    watch_until_idle(&server, &mut store, |event| {
        if event == history("INBOX", 200, 1000) {
            deliver(&server, "INBOX", [1001]);
        }
        events.push(event);
    })
    .await;
    assert_eq!(
        events[..3],
        [
            SyncEvent::Live,
            history("INBOX", 200, 1000),
            progress("INBOX", 1, 1)
        ]
    );
    assert_eq!(
        server.take_flags_fetched(),
        [UidRange::new(uid(801), uid(1000)).unwrap()]
    );
    assert_eq!(uids(&store, "INBOX"), (1..=1001).collect::<Vec<_>>());
}

#[tokio::test]
async fn watcher_without_condstore_applies_an_expunge_during_the_history() {
    let server = server();
    server.without_condstore();
    deliver(&server, "INBOX", 1..=1000);
    let mut store = open().store;
    watch_until_idle(&server, &mut store, |event| {
        if event == history("INBOX", 200, 1000) {
            server.expunge("INBOX", uid(1000)).unwrap();
        }
    })
    .await;
    let compared = UidRange::new(uid(801), uid(999)).unwrap();
    assert_eq!(server.take_flags_fetched(), [compared]);
    assert_eq!(uids(&store, "INBOX"), (1..=999).collect::<Vec<_>>());
}

#[tokio::test]
async fn watcher_fetches_history_newest_first_in_batches_inbox_first() {
    let server = server();
    deliver(&server, "Archive", 1..=2);
    deliver(&server, "INBOX", 3..=452);
    let mut store = open().store;
    watch_until_idle(&server, &mut store, drop).await;
    let range = |first, last| UidRange::new(uid(first), uid(last)).unwrap();
    assert_eq!(
        server.take_fetched(),
        [range(251, 450), range(51, 250), range(1, 50), range(1, 2)]
    );
}

#[tokio::test]
async fn history_skips_a_message_whose_summary_cannot_be_read_for_good() {
    let server = server();
    deliver(&server, "INBOX", 1..=450);
    server.break_summary("INBOX", uid(100));
    let mut store = open().store;
    watch_until_idle(&server, &mut store, drop).await;
    let expected: Vec<u32> = (1..=450).filter(|&n| n != 100).collect();
    assert_eq!(uids(&store, "INBOX"), expected);
    server.take_fetched();
    watch_until_idle(&server, &mut store, drop).await;
    assert_eq!(server.take_fetched(), []);
}

#[tokio::test]
async fn new_mail_skips_a_message_whose_summary_cannot_be_read() {
    for qresync in [true, false] {
        let server = server();
        if !qresync {
            server.without_qresync();
        }
        deliver(&server, "INBOX", 1..=3);
        let mut store = open().store;
        sync(&server, &mut store).await;
        deliver(&server, "INBOX", 4..=6);
        server.break_summary("INBOX", uid(5));
        sync(&server, &mut store).await;
        assert_eq!(uids(&store, "INBOX"), [1, 2, 3, 4, 6], "QRESYNC: {qresync}");
    }
}

#[tokio::test]
async fn new_mail_refused_once_arrives_on_the_next_sync() {
    for qresync in [true, false] {
        let server = server();
        if !qresync {
            server.without_qresync();
        }
        deliver(&server, "INBOX", 1..=3);
        let mut store = open().store;
        sync(&server, &mut store).await;
        deliver(&server, "INBOX", 4..=6);
        server.refuse_summaries(true);
        let refused = sync(&server, &mut store).await;
        server.refuse_summaries(false);
        sync(&server, &mut store).await;
        let failed = refused.iter().any(|e| {
            matches!(
                e,
                SyncEvent::Failed {
                    error: Error::Deferred(_),
                    ..
                }
            )
        });
        assert!(failed, "QRESYNC: {qresync}, {refused:?}");
        assert_eq!(uids(&store, "INBOX"), [1, 2, 3, 4, 5, 6], "QRESYNC: {qresync}");
    }
}

#[tokio::test]
async fn history_refused_once_is_fetched_on_the_next_pass() {
    let server = server();
    deliver(&server, "INBOX", 1..=450);
    let mut store = open().store;
    watch_until_idle(&server, &mut store, |event| {
        if event == history("INBOX", 200, 450) {
            server.refuse_summaries(true);
        }
    })
    .await;
    let after_refusal = uids(&store, "INBOX").len();
    server.refuse_summaries(false);
    watch_until_idle(&server, &mut store, drop).await;
    assert_eq!(after_refusal, 200);
    assert_eq!(uids(&store, "INBOX"), (1..=450).collect::<Vec<_>>());
}

#[tokio::test]
async fn first_history_batch_refused_is_fetched_once_the_server_answers() {
    let server = server();
    deliver(&server, "INBOX", 1..=450);
    let mut store = open().store;
    server.refuse_summaries(true);
    sync(&server, &mut store).await;
    let after_refusal = uids(&store, "INBOX").len();
    server.refuse_summaries(false);
    sync(&server, &mut store).await;
    assert_eq!(after_refusal, 0);
    assert_eq!(uids(&store, "INBOX"), (1..=450).collect::<Vec<_>>());
}

#[tokio::test]
async fn history_probe_of_a_message_gone_from_the_server_keeps_the_batch() {
    let server = server();
    deliver(&server, "INBOX", 1..=450);
    let mut store = open().store;
    let refuse = |event: SyncEvent| {
        if event == history("INBOX", 200, 450) {
            server.refuse_summaries(true);
            server.expunge("INBOX", uid(450)).unwrap();
        }
    };
    sync_account(&mut session(&server).await, &mut store, ACCOUNT, refuse)
        .await
        .unwrap();
    let after_refusal = uids(&store, "INBOX").len();
    server.refuse_summaries(false);
    sync(&server, &mut store).await;
    assert_eq!(after_refusal, 200);
    assert_eq!(uids(&store, "INBOX"), (1..=449).collect::<Vec<_>>());
}

#[tokio::test]
async fn empty_mailbox_with_new_mail_refused_saves_its_state_and_fetches_it_later() {
    let server = server();
    let mut store = open().store;
    sync(&server, &mut store).await;
    deliver(&server, "INBOX", 1..=3);
    server.refuse_summaries(true);
    sync(&server, &mut store).await;
    let saved = store
        .mailboxes(ACCOUNT)
        .unwrap()
        .into_iter()
        .find_map(|(_, m)| m.sync.filter(|_| m.name == "INBOX"))
        .unwrap();
    server.refuse_summaries(false);
    sync(&server, &mut store).await;
    assert_eq!((saved.message_count, saved.uid_next), (3, uid(1)));
    assert_eq!(uids(&store, "INBOX"), [1, 2, 3]);
}

#[tokio::test]
async fn new_mail_moves_past_a_batch_whose_every_summary_cannot_be_read() {
    let server = server();
    deliver(&server, "INBOX", 1..=3);
    let mut store = open().store;
    sync(&server, &mut store).await;
    deliver(&server, "INBOX", 4..=5);
    server.break_summary("INBOX", uid(4));
    server.break_summary("INBOX", uid(5));
    sync(&server, &mut store).await;
    server.take_fetched();
    sync(&server, &mut store).await;
    assert_eq!(server.take_fetched(), []);
    assert_eq!(uids(&store, "INBOX"), [1, 2, 3]);
}

#[tokio::test]
async fn watcher_resumes_history_left_by_an_earlier_connection() {
    let server = server();
    deliver(&server, "INBOX", 1..=450);
    let mut store = open().store;
    let interrupt = |_| server.fail_next("fetch_summaries", Error::Network("reset".into()));
    let interrupted = sync_account(&mut session(&server).await, &mut store, ACCOUNT, interrupt).await;
    assert!(interrupted.is_err());
    watch_until_idle(&server, &mut store, drop).await;
    assert_eq!(uids(&store, "INBOX"), (1..=450).collect::<Vec<_>>());
}

#[tokio::test]
async fn history_progress_counts_the_whole_mailbox_across_connections() {
    let server = server();
    deliver(&server, "INBOX", 1..=450);
    let mut store = open().store;
    history_left_after_one_batch(&server, &mut store).await;
    deliver(&server, "INBOX", [451]);
    let mut events = Vec::new();
    watch_until_idle(&server, &mut store, |event| events.push(event)).await;
    assert_eq!(
        events[..5],
        [
            progress("INBOX", 1, 1),
            SyncEvent::Live,
            history("INBOX", 401, 451),
            history("INBOX", 451, 451),
            SyncEvent::Watching
        ]
    );
}

#[tokio::test]
async fn watcher_is_live_before_the_history_is_stored() {
    let server = server();
    deliver(&server, "Archive", 1..=2);
    deliver(&server, "INBOX", 3..=452);
    let mut store = open().store;
    let mut events = Vec::new();
    watch_sessions(&server, &mut store, 2, |event| {
        if !matches!(event, SyncEvent::Retrying { .. }) {
            events.push(event);
        }
    })
    .await;
    assert_eq!(
        events,
        [
            SyncEvent::Live,
            history("INBOX", 200, 450),
            history("INBOX", 400, 450),
            history("INBOX", 450, 450),
            history("Archive", 2, 2),
            SyncEvent::Watching,
            SyncEvent::Watching
        ]
    );
}

#[tokio::test]
async fn watcher_fetches_again_the_inbox_history_a_failed_batch_left() {
    let server = server();
    deliver(&server, "INBOX", 1..=450);
    let mut store = open().store;
    let unavailable = Error::Deferred("NO [UNAVAILABLE] try again later".into());
    let mut attempts = 0;
    let connect = || {
        attempts += 1;
        connection(server.clone(), attempts, 1)
    };
    let mut events = Vec::new();
    let on_event = |event: SyncEvent| {
        if event == history("INBOX", 200, 450) {
            server.fail_next("fetch_summaries", unavailable.clone());
        }
        if events.contains(&SyncEvent::Watching) && event == SyncEvent::Watching {
            server.fail_next("idle", Error::Network("connection reset".into()));
        }
        events.push(event);
    };
    watch_inbox(
        connect,
        |_| ready(()),
        pending,
        &mut Pacing::default(),
        &mut store,
        ACCOUNT,
        on_event,
    )
    .await;
    let failed = SyncEvent::Failed {
        mailbox: "INBOX".into(),
        error: unavailable,
    };
    assert_eq!(
        events[..7],
        [
            SyncEvent::Live,
            history("INBOX", 200, 450),
            failed,
            SyncEvent::Watching,
            history("INBOX", 400, 450),
            history("INBOX", 450, 450),
            SyncEvent::Watching
        ]
    );
    assert_eq!(uids(&store, "INBOX"), (1..=450).collect::<Vec<_>>());
}

#[tokio::test]
async fn watcher_idles_on_the_inbox_after_the_last_history_batch_failed_in_another_mailbox() {
    let server = server();
    deliver(&server, "INBOX", 1..=2);
    deliver(&server, "Archive", 3..=4);
    let mut store = open().store;
    let unavailable = Error::Deferred("NO [UNAVAILABLE] try again later".into());
    let (mut failed, mut selected_when_idling) = (false, None);
    watch_until_idle(&server, &mut store, |event| match event {
        SyncEvent::HistoryProgress { mailbox, .. } if mailbox == "INBOX" => {
            server.fail_next("fetch_summaries", unavailable.clone());
        }
        SyncEvent::Failed { mailbox, .. } => failed = mailbox == "Archive",
        SyncEvent::Watching => selected_when_idling = server.take_opened().pop(),
        _ => {}
    })
    .await;
    assert_eq!((failed, selected_when_idling.as_deref()), (true, Some("INBOX")));
}

#[tokio::test]
async fn watcher_restarts_history_of_a_mailbox_renumbered_while_it_backfills() {
    let server = server();
    deliver(&server, "INBOX", 1..=450);
    let mut writer = session(&server).await;
    writer.select("INBOX").await.unwrap();
    let deleted = Flags {
        deleted: true,
        ..Flags::default()
    };
    writer
        .store_flags(&[uid(1)], StoreMode::Add, &deleted)
        .await
        .unwrap();
    writer.expunge(&[uid(1)]).await.unwrap();
    let mut store = open().store;
    let mut renumbered = false;
    watch_until_idle(&server, &mut store, |event| {
        if !renumbered && matches!(event, SyncEvent::HistoryProgress { .. }) {
            server.change_uid_validity("INBOX").unwrap();
            renumbered = true;
        }
    })
    .await;
    let subjects: Vec<String> = [1, 449]
        .into_iter()
        .map(|n| at(&store, "INBOX", n).envelope.subject.unwrap())
        .collect();
    assert_eq!(
        (uids(&store, "INBOX").len(), subjects),
        (449, vec!["Message 2".into(), "Message 450".into()])
    );
}

#[tokio::test]
async fn watcher_stores_mail_appended_to_sent_during_a_long_history() {
    let server = server();
    server.add_mailbox("Sent", Some(MailboxRole::Sent));
    deliver(&server, "INBOX", 1..=2400);
    let mut store = open().store;
    let mut events = Vec::new();
    watch_until_idle(&server, &mut store, |event| {
        if event == history("INBOX", 200, 2400) {
            deliver(&server, "Sent", [2401]);
        }
        events.push(event);
    })
    .await;
    assert_eq!(
        events[10..13],
        [
            history("INBOX", 2000, 2400),
            progress("Sent", 1, 1),
            history("INBOX", 2200, 2400)
        ]
    );
}

#[tokio::test]
async fn watcher_compares_the_inbox_flags_every_few_history_batches() {
    let server = server();
    server.without_condstore();
    deliver(&server, "INBOX", 1..=2400);
    let mut store = open().store;
    watch_until_idle(&server, &mut store, |event| {
        if event == history("INBOX", 200, 2400) {
            flag_on_server(&server, "INBOX", &[2400]);
        }
    })
    .await;
    let compared = UidRange::new(uid(1401), uid(2400)).unwrap();
    assert_eq!(
        (server.take_flags_fetched(), at(&store, "INBOX", 2400).flags),
        (vec![compared], flagged())
    );
}

#[tokio::test]
async fn watcher_opens_every_mailbox_once_15_minutes_into_a_long_history() {
    let server = server();
    server.without_condstore();
    deliver(&server, "Archive", [1001]);
    deliver(&server, "INBOX", 1..=1000);
    let mut store = open().store;
    sync(&server, &mut store).await;
    server.change_uid_validity("INBOX").unwrap();
    watch_until_idle(&server, &mut store, |event| {
        if event == history("INBOX", 200, 1000) {
            flag_on_server(&server, "Archive", &[1]);
            advance_clock(15 * MINUTE);
        }
    })
    .await;
    assert_eq!(at(&store, "Archive", 1).flags, flagged());
}

async fn history_left_after_one_batch(server: &FakeServer, store: &mut Store) {
    let interrupt = |_| server.fail_next("fetch_summaries", Error::Network("reset".into()));
    let interrupted = sync_account(&mut session(server).await, store, ACCOUNT, interrupt).await;
    assert!(interrupted.is_err());
}

#[tokio::test]
async fn mailbox_sync_stores_a_bounded_part_of_the_history_and_leaves_the_rest_to_the_watcher() {
    let server = server();
    deliver(&server, "INBOX", 1..=1400);
    let mut store = open().store;
    history_left_after_one_batch(&server, &mut store).await;
    sync_mailbox(&mut session(&server).await, &mut store, ACCOUNT, "INBOX", drop)
        .await
        .unwrap();
    let after_mailbox_sync = uids(&store, "INBOX").len();
    watch_until_idle(&server, &mut store, drop).await;
    assert_eq!((after_mailbox_sync, uids(&store, "INBOX").len()), (1200, 1400));
}

#[tokio::test]
async fn two_connections_backfilling_one_mailbox_never_raise_history_below_or_fetch_a_range_twice() {
    let server = server();
    deliver(&server, "INBOX", 1..=3000);
    let fixture = open();
    let (path, _dir) = (fixture.path.clone(), fixture.dir);
    let mut store = fixture.store;
    history_left_after_one_batch(&server, &mut store).await;
    server.take_fetched();
    let mut other = Store::open(&path, &key()).unwrap();
    let inbox = mailbox(&other, "INBOX");
    let mut below = Vec::new();
    let on_event = |_| {
        below.push(LocalStore::history_below(&other, inbox).unwrap());
        if below.len() == 1 {
            at_once(async {
                let mut imap = session(&server).await;
                sync_mailbox(&mut imap, &mut other, ACCOUNT, "INBOX", drop)
                    .await
                    .unwrap();
            });
            below.push(LocalStore::history_below(&other, inbox).unwrap());
        }
    };
    sync_mailbox(
        &mut session(&server).await,
        &mut store,
        ACCOUNT,
        "INBOX",
        on_event,
    )
    .await
    .unwrap();
    let fetched = server.take_fetched();
    let disjoint = fetched.windows(2).all(|w| w[1].last() < w[0].first());
    let expected = [2601, 1601, 1401, 1201, 1001, 801].map(|n| Some(uid(n)));
    assert_eq!((&below[..], disjoint), (&expected[..], true), "{fetched:?}");
}

#[tokio::test]
async fn woken_watcher_replays_without_waiting_for_the_next_poll() {
    let server = server();
    server.without_idle();
    deliver(&server, "INBOX", [1]);
    let fixture = open();
    let mut app = Store::open(&fixture.path, &key()).unwrap();
    let mut store = fixture.store;
    let queued = Notify::new();
    let mut attempts = 0;
    let connect = || {
        attempts += 1;
        connection(server.clone(), attempts, 1)
    };
    let mut watching = 0;
    let on_event = |event: SyncEvent| {
        if event == SyncEvent::Watching {
            watching += 1;
            match watching {
                1 => drop(app.queue(ACCOUNT, &archive(&[1])).unwrap()),
                _ => server.fail_next("select", Error::Network("connection reset".into())),
            }
            queued.notify_one();
        }
    };
    let poll = Duration::from_secs(5 * 60);
    let sleep = |pause: Duration| async move {
        if pause == poll {
            pending::<()>().await;
        }
    };
    watch_inbox(
        connect,
        sleep,
        || async {
            queued.notified().await;
            Wake::Replay
        },
        &mut Pacing::default(),
        &mut store,
        ACCOUNT,
        on_event,
    )
    .await;
    assert_eq!(on_server(&server, "Archive").await.len(), 1);
}

async fn woken_after_each_pass(
    server: &FakeServer,
    store: &mut Store,
    mut asked: impl FnMut(usize) -> Option<Wake>,
) {
    server.without_idle();
    let mut attempts = 0;
    let connect = || {
        attempts += 1;
        connection(server.clone(), attempts, 1)
    };
    let next = Mutex::new(None);
    let mut watching = 0;
    let on_event = |event: SyncEvent| {
        if event == SyncEvent::Watching {
            watching += 1;
            let wake = asked(watching).unwrap_or_else(|| {
                server.fail_next("select", Error::Network("connection reset".into()));
                Wake::Replay
            });
            *next.lock().unwrap() = Some(wake);
        }
    };
    let poll = Duration::from_secs(5 * 60);
    let sleep = |pause: Duration| async move {
        if pause == poll {
            pending::<()>().await;
        }
    };
    let wake = || {
        let asked = next.lock().unwrap().take();
        async move {
            match asked {
                Some(wake) => wake,
                None => pending().await,
            }
        }
    };
    watch_inbox(
        connect,
        sleep,
        wake,
        &mut Pacing::default(),
        store,
        ACCOUNT,
        on_event,
    )
    .await;
}

#[tokio::test]
async fn watcher_asked_for_a_mailbox_compares_it_at_once() {
    let server = server();
    server.without_condstore();
    deliver(&server, "Archive", [1]);
    let mut store = open().store;
    woken_after_each_pass(&server, &mut store, |pass| {
        (pass == 1).then(|| {
            flag_on_server(&server, "Archive", &[1]);
            Wake::Mailbox("Archive".into())
        })
    })
    .await;
    assert_eq!(at(&store, "Archive", 1).flags, flagged());
}

#[tokio::test]
async fn watcher_asked_for_everything_finds_a_mailbox_created_on_the_server() {
    let server = server();
    let mut store = open().store;
    woken_after_each_pass(&server, &mut store, |pass| {
        (pass == 1).then(|| {
            server.add_mailbox("Receipts", None);
            deliver(&server, "Receipts", [1]);
            Wake::Everything
        })
    })
    .await;
    assert_eq!(uids(&store, "Receipts"), [1]);
}

#[tokio::test]
async fn watcher_asked_for_a_mailbox_during_the_history_fetches_its_history_next() {
    let server = server();
    deliver(&server, "INBOX", 1..=450);
    deliver(&server, "Archive", 451..=452);
    let mut store = open().store;
    let mut attempts = 0;
    let connect = || {
        attempts += 1;
        connection(server.clone(), attempts, 1)
    };
    let mut asked = Some(Wake::Mailbox("Archive".into()));
    let wake = || {
        let asked = asked.take();
        async move {
            match asked {
                Some(wake) => wake,
                None => pending().await,
            }
        }
    };
    let on_event = |event: SyncEvent| {
        if event == SyncEvent::Watching {
            server.fail_next("idle", Error::Network("connection reset".into()));
        }
    };
    watch_inbox(
        connect,
        |_| ready(()),
        wake,
        &mut Pacing::default(),
        &mut store,
        ACCOUNT,
        on_event,
    )
    .await;
    let range = |first, last| UidRange::new(uid(first), uid(last)).unwrap();
    assert_eq!(
        server.take_fetched(),
        [range(251, 450), range(1, 2), range(51, 250), range(1, 50)]
    );
}

#[tokio::test]
async fn watcher_idles_at_most_15_minutes_between_syncs_of_every_mailbox() {
    let server = server();
    let mut store = open().store;
    opened_per_pass(&server, &mut store, 1, drop).await;
    let timeouts = server.take_idle_timeouts();
    let fifteen_minutes = 15 * MINUTE;
    assert!(
        timeouts.len() == 1 && (fifteen_minutes - SECOND..=fifteen_minutes).contains(&timeouts[0]),
        "{timeouts:?}"
    );
}

#[tokio::test]
async fn watcher_opens_every_mailbox_once_15_minutes_have_passed() {
    let server = server();
    server.without_condstore();
    deliver(&server, "Archive", [1]);
    let mut store = open().store;
    let opened = opened_per_pass(&server, &mut store, 3, |pass| {
        if pass == 1 {
            flag_on_server(&server, "Archive", &[1]);
            server.take_opened();
            advance_clock(15 * MINUTE);
        }
    })
    .await;
    let sweep = names(&["INBOX", "Archive", "Drafts", "INBOX"]);
    assert_eq!(
        (&opened[1..], at(&store, "Archive", 1).flags),
        (&[sweep, names(&["INBOX"])][..], flagged())
    );
}

#[tokio::test]
async fn watcher_without_idle_polls_no_later_than_the_next_sweep() {
    let server = server();
    server.without_idle();
    server.without_condstore();
    let mut store = open().store;
    let mut attempts = 0;
    let connect = || {
        attempts += 1;
        connection(server.clone(), attempts, 1)
    };
    let mut pauses = Vec::new();
    let sleep = |pause| {
        pauses.push(pause);
        advance_clock(pause);
        ready(())
    };
    let mut opened = Vec::new();
    let on_event = |event: SyncEvent| {
        if event == SyncEvent::Watching {
            opened.push(server.take_opened());
            match opened.len() {
                1 => advance_clock(14 * MINUTE),
                _ => server.fail_next("select", Error::Network("connection reset".into())),
            }
        }
    };
    watch_inbox(
        connect,
        sleep,
        pending,
        &mut Pacing::default(),
        &mut store,
        ACCOUNT,
        on_event,
    )
    .await;
    assert!((MINUTE - SECOND..=MINUTE).contains(&pauses[0]), "{pauses:?}");
    assert_eq!(opened[1], names(&["INBOX", "Archive", "Drafts", "INBOX"]));
}

#[tokio::test]
async fn two_queued_saves_of_a_draft_leave_one_copy() {
    let server = server();
    let mut store = open().store;
    sync(&server, &mut store).await;
    let online = save_draft(&mut session(&server).await, &raw(1), &[])
        .await
        .unwrap();
    for n in [2, 3] {
        let save = Action::AppendDraft {
            draft: 1,
            message: raw(n),
            replaces: online.versions(),
        };
        store.queue(ACCOUNT, &save).unwrap();
    }
    replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    assert_eq!(drafts_on_server(&server).await, [raw(3)]);
}

#[tokio::test]
async fn queued_save_replaces_the_version_an_earlier_replay_saved() {
    let server = server();
    let mut store = open().store;
    sync(&server, &mut store).await;
    for n in [1, 2] {
        store.queue(ACCOUNT, &draft_save(n)).unwrap();
        replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    }
    assert_eq!(drafts_on_server(&server).await, [raw(2)]);
}

#[tokio::test]
async fn save_queued_while_an_earlier_one_is_on_its_way_replaces_what_that_one_saved() {
    let mut store = open().store;
    store.queue(ACCOUNT, &draft_save(1)).unwrap();
    let on_its_way = store.next_action(ACCOUNT).unwrap().unwrap().id;
    store.queue(ACCOUNT, &draft_save(2)).unwrap();
    let saved = SavedDraft {
        uid_validity: UidValidity::new(1).unwrap(),
        uid: uid(7),
    };
    store.draft_saved(ACCOUNT, on_its_way, 1, &[saved]).unwrap();
    let next = store.next_action(ACCOUNT).unwrap().map(|queued| queued.action);
    let expected = Action::AppendDraft {
        draft: 1,
        message: raw(2),
        replaces: vec![saved],
    };
    assert_eq!(next, Some(expected));
}

fn at_once<T>(future: impl Future<Output = T>) -> T {
    match pin!(future).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(value) => value,
        Poll::Pending => panic!("the fake server never waits"),
    }
}

fn flag_on_server(server: &FakeServer, mailbox: &str, uids: &[u32]) {
    at_once(async {
        let mut other = session(server).await;
        other.select(mailbox).await.unwrap();
        let uids: Vec<Uid> = uids.iter().copied().map(uid).collect();
        other
            .store_flags(&uids, StoreMode::Add, &flagged())
            .await
            .unwrap();
    });
}

fn flagged_in_inbox(store: &Store, numbers: &[u32]) -> Vec<bool> {
    numbers
        .iter()
        .map(|&n| at(store, "INBOX", n).flags.flagged)
        .collect()
}

#[tokio::test]
async fn without_condstore_a_mailbox_sync_compares_the_newest_1000_flags_and_an_account_sync_all() {
    let server = server();
    server.without_condstore();
    deliver(&server, "INBOX", 1..=1001);
    let mut store = open().store;
    sync(&server, &mut store).await;
    flag_on_server(&server, "INBOX", &[1, 1001]);
    sync_mailbox(&mut session(&server).await, &mut store, ACCOUNT, "INBOX", drop)
        .await
        .unwrap();
    assert_eq!(flagged_in_inbox(&store, &[1, 1001]), [false, true]);
    sync(&server, &mut store).await;
    assert_eq!(flagged_in_inbox(&store, &[1, 1001]), [true, true]);
}

async fn opened_per_pass(
    server: &FakeServer,
    store: &mut Store,
    passes: usize,
    mut between: impl FnMut(usize),
) -> Vec<Vec<String>> {
    let mut attempts = 0;
    let connect = || {
        attempts += 1;
        connection(server.clone(), attempts, 1)
    };
    let mut opened = Vec::new();
    let on_event = |event: SyncEvent| {
        if event == SyncEvent::Watching {
            opened.push(server.take_opened());
            between(opened.len());
            if opened.len() == passes {
                server.fail_next("idle", Error::Network("connection reset".into()));
            }
        }
    };
    let mut pacing = Pacing::default();
    watch_inbox(
        connect,
        |_| ready(()),
        pending,
        &mut pacing,
        store,
        ACCOUNT,
        on_event,
    )
    .await;
    opened
}

fn names(names: &[&str]) -> Vec<String> {
    names.iter().map(|&n| n.to_owned()).collect()
}

#[tokio::test]
async fn watcher_opens_only_the_mailboxes_whose_status_changed() {
    let server = server();
    server.without_condstore();
    let mut store = open().store;
    let opened = opened_per_pass(&server, &mut store, 2, |pass| {
        if pass == 1 {
            deliver(&server, "Archive", [1]);
        }
    })
    .await;
    assert_eq!(
        (&opened[1], uids(&store, "Archive")),
        (&names(&["Archive", "INBOX"]), vec![1])
    );
}

#[tokio::test]
async fn watcher_opens_every_mailbox_on_every_fifth_pass() {
    let server = server();
    server.without_condstore();
    let mut store = open().store;
    let opened = opened_per_pass(&server, &mut store, 7, drop).await;
    let sweep = names(&["INBOX", "Archive", "Drafts", "INBOX"]);
    let inbox = names(&["INBOX"]);
    assert_eq!(
        opened,
        [&sweep, &inbox, &inbox, &inbox, &inbox, &sweep, &inbox].map(Clone::clone)
    );
}

#[tokio::test]
async fn watcher_with_condstore_opens_on_later_sweeps_only_the_mailboxes_whose_status_changed() {
    let server = server();
    let mut store = open().store;
    let opened = opened_per_pass(&server, &mut store, 6, drop).await;
    assert_eq!(opened[5], names(&["INBOX"]));
}

#[tokio::test]
async fn later_sweep_without_condstore_compares_the_flags_of_the_newest_1000_messages() {
    let server = server();
    server.without_condstore();
    deliver(&server, "INBOX", 1..=1001);
    let mut store = open().store;
    opened_per_pass(&server, &mut store, 6, |pass| {
        if pass == 5 {
            flag_on_server(&server, "INBOX", &[1, 1001]);
        }
    })
    .await;
    assert_eq!(flagged_in_inbox(&store, &[1, 1001]), [false, true]);
}

#[tokio::test]
async fn later_sweep_without_condstore_compares_every_flag_of_a_refused_actions_mailbox() {
    let server = server();
    server.without_condstore();
    deliver(&server, "INBOX", 1..=1001);
    let fixture = open();
    let mut app = Store::open(&fixture.path, &key()).unwrap();
    let mut store = fixture.store;
    opened_per_pass(&server, &mut store, 6, |pass| {
        if pass == 5 {
            let flag = Action::Flag {
                messages: inbox_messages(&[1]),
                mode: StoreMode::Add,
                flags: flagged(),
            };
            app.queue(ACCOUNT, &flag).unwrap();
            server.fail_next("store_flags", refusal());
        }
    })
    .await;
    assert_eq!(flagged_in_inbox(&store, &[1]), [false]);
}

#[tokio::test]
async fn watcher_without_condstore_leaves_an_unchanged_inbox_alone() {
    let server = server();
    server.without_condstore();
    deliver(&server, "INBOX", [1]);
    let mut store = open().store;
    let mut attempts = 0;
    let connect = || {
        attempts += 1;
        connection(server.clone(), attempts, 1)
    };
    let mut events = Vec::new();
    let mut watching = 0;
    let on_event = |event: SyncEvent| {
        if event == SyncEvent::Watching {
            watching += 1;
            match watching {
                1 => {
                    for command in ["list_uids", "fetch_flags", "fetch_summaries"] {
                        let error = Error::Protocol(format!("{command} not expected"));
                        server.fail_next(command, error);
                    }
                }
                _ => server.fail_next("idle", Error::Network("connection reset".into())),
            }
        }
        events.push(event);
    };
    let mut pacing = Pacing::default();
    watch_inbox(
        connect,
        |_| ready(()),
        pending,
        &mut pacing,
        &mut store,
        ACCOUNT,
        on_event,
    )
    .await;
    let failed = events
        .iter()
        .filter(|e| matches!(e, SyncEvent::Failed { .. }))
        .count();
    assert_eq!((watching, failed), (2, 0));
}

#[tokio::test]
async fn watcher_without_condstore_compares_the_inbox_flags_when_idle_reports_a_change() {
    let server = server();
    server.without_condstore();
    deliver(&server, "INBOX", [1]);
    let mut store = open().store;
    opened_per_pass(&server, &mut store, 2, |pass| {
        if pass == 1 {
            flag_on_server(&server, "INBOX", &[1]);
        }
    })
    .await;
    assert_eq!(at(&store, "INBOX", 1).flags, flagged());
}

#[tokio::test]
async fn watcher_without_condstore_restores_the_message_of_a_refused_move() {
    let server = server();
    server.without_condstore();
    deliver(&server, "INBOX", 1..=2);
    let fixture = open();
    let mut app = Store::open(&fixture.path, &key()).unwrap();
    let mut store = fixture.store;
    opened_per_pass(&server, &mut store, 2, |pass| {
        if pass == 1 {
            app.queue(ACCOUNT, &archive(&[1])).unwrap();
            server.fail_next("move_messages", refusal());
        }
    })
    .await;
    assert_eq!(uids(&store, "INBOX"), [1, 2]);
}

fn flag_oldest_of_inbox() -> Action {
    Action::Flag {
        messages: inbox_messages(&[1]),
        mode: StoreMode::Add,
        flags: flagged(),
    }
}

#[tokio::test]
async fn mailbox_sync_with_condstore_after_a_refused_action_compares_every_flag() {
    let server = server();
    deliver(&server, "INBOX", 1..=1001);
    let mut store = open().store;
    sync(&server, &mut store).await;
    store.queue(ACCOUNT, &flag_oldest_of_inbox()).unwrap();
    server.fail_next("store_flags", refusal());
    replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    sync_mailbox(&mut session(&server).await, &mut store, ACCOUNT, "INBOX", drop)
        .await
        .unwrap();
    assert_eq!(flagged_in_inbox(&store, &[1]), [false]);
}

#[tokio::test]
async fn watcher_with_condstore_compares_every_flag_after_a_refused_actions_sync_failed() {
    let server = server();
    deliver(&server, "INBOX", 1..=1001);
    let fixture = open();
    let mut app = Store::open(&fixture.path, &key()).unwrap();
    let mut store = fixture.store;
    opened_per_pass(&server, &mut store, 3, |pass| {
        if pass == 1 {
            app.queue(ACCOUNT, &flag_oldest_of_inbox()).unwrap();
            server.fail_next("store_flags", refusal());
            server.fail_next("list_uids", Error::Protocol("list_uids failed".into()));
        }
    })
    .await;
    assert_eq!(flagged_in_inbox(&store, &[1]), [false]);
}

#[tokio::test]
async fn watcher_without_condstore_compares_every_flag_after_a_refused_actions_sync_failed() {
    let server = server();
    server.without_condstore();
    deliver(&server, "INBOX", 1..=1500);
    let fixture = open();
    let mut app = Store::open(&fixture.path, &key()).unwrap();
    let mut store = fixture.store;
    opened_per_pass(&server, &mut store, 3, |pass| {
        if pass == 1 {
            flag_on_server(&server, "INBOX", &[1]);
            app.queue(ACCOUNT, &flag_oldest_of_inbox()).unwrap();
            server.fail_next("store_flags", refusal());
            server.fail_next("list_uids", Error::Protocol("list_uids failed".into()));
        }
    })
    .await;
    assert_eq!(flagged_in_inbox(&store, &[1]), [true]);
}

#[tokio::test]
async fn watcher_without_condstore_compares_every_flag_after_a_reconnect_whose_compare_failed_too() {
    let server = server();
    server.without_condstore();
    deliver(&server, "INBOX", 1..=1001);
    let fixture = open();
    let mut app = Store::open(&fixture.path, &key()).unwrap();
    let mut store = fixture.store;
    let mut attempts = 0;
    let connect = || {
        attempts += 1;
        connection(server.clone(), attempts, 2)
    };
    let mut watching = 0;
    let on_event = |event: SyncEvent| {
        if event != SyncEvent::Watching {
            return;
        }
        watching += 1;
        match watching {
            1 => {
                flag_on_server(&server, "INBOX", &[1]);
                app.queue(ACCOUNT, &flag_oldest_of_inbox()).unwrap();
                server.fail_next("store_flags", refusal());
                for _ in 0..2 {
                    server.fail_next("list_uids", Error::Protocol("list_uids failed".into()));
                }
            }
            2 | 3 => server.fail_next("idle", Error::Network("connection reset".into())),
            _ => {}
        }
    };
    let mut pacing = Pacing::default();
    watch_inbox(
        connect,
        |_| ready(()),
        pending,
        &mut pacing,
        &mut store,
        ACCOUNT,
        on_event,
    )
    .await;
    assert_eq!(flagged_in_inbox(&store, &[1]), [true]);
}

#[tokio::test]
async fn mailbox_sync_without_condstore_after_a_refused_action_compares_every_flag() {
    let server = server();
    server.without_condstore();
    deliver(&server, "INBOX", 1..=1001);
    let mut store = open().store;
    sync(&server, &mut store).await;
    flag_on_server(&server, "INBOX", &[1]);
    store.queue(ACCOUNT, &flag_oldest_of_inbox()).unwrap();
    server.fail_next("store_flags", refusal());
    replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    sync_mailbox(&mut session(&server).await, &mut store, ACCOUNT, "INBOX", drop)
        .await
        .unwrap();
    assert_eq!(flagged_in_inbox(&store, &[1]), [true]);
}

#[tokio::test]
async fn refused_actions_mailbox_is_compared_in_full_until_one_compare_succeeds() {
    let server = server();
    server.without_condstore();
    deliver(&server, "INBOX", 1..=1002);
    let fixture = open();
    let mut store = fixture.store;
    sync(&server, &mut store).await;
    flag_on_server(&server, "INBOX", &[1]);
    store.queue(ACCOUNT, &flag_oldest_of_inbox()).unwrap();
    server.fail_next("store_flags", refusal());
    replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    server.fail_next("list_uids", Error::Protocol("list_uids failed".into()));
    let failed = sync_mailbox(&mut session(&server).await, &mut store, ACCOUNT, "INBOX", drop).await;
    drop(store);
    let mut reopened = Store::open(&fixture.path, &key()).unwrap();
    sync_mailbox(&mut session(&server).await, &mut reopened, ACCOUNT, "INBOX", drop)
        .await
        .unwrap();
    let compared = flagged_in_inbox(&reopened, &[1]);
    flag_on_server(&server, "INBOX", &[2]);
    sync_mailbox(&mut session(&server).await, &mut reopened, ACCOUNT, "INBOX", drop)
        .await
        .unwrap();
    assert_eq!(
        (failed.is_err(), compared, flagged_in_inbox(&reopened, &[1, 2])),
        (true, vec![true], vec![true, false])
    );
}

#[tokio::test]
async fn watcher_without_condstore_compares_every_flag_of_2500_messages_on_every_fourth_sweep() {
    let server = server();
    server.without_condstore();
    deliver(&server, "INBOX", 1..=2500);
    let fixture = open();
    let app = Store::open(&fixture.path, &key()).unwrap();
    let mut store = fixture.store;
    let numbers = [1, 1500, 2500];
    let mut before_the_fourth = Vec::new();
    opened_per_pass(&server, &mut store, 21, |pass| match pass {
        1 => flag_on_server(&server, "INBOX", &numbers),
        20 => before_the_fourth = flagged_in_inbox(&app, &numbers),
        _ => {}
    })
    .await;
    assert_eq!(
        (before_the_fourth, flagged_in_inbox(&store, &numbers)),
        (vec![false, false, true], vec![true, true, true])
    );
}

#[tokio::test]
async fn watcher_sweeps_never_ask_the_status_of_the_selected_inbox() {
    let server = server();
    let mut store = open().store;
    let mut statused = Vec::new();
    opened_per_pass(&server, &mut store, 6, |_| {
        statused.extend(server.take_statused());
    })
    .await;
    assert!(!statused.is_empty() && !statused.contains(&"INBOX".to_owned()));
}

fn stale(action: Action) -> Action {
    match action {
        Action::Flag {
            messages,
            mode,
            flags,
        } => Action::Flag {
            messages: Messages {
                uid_validity: UidValidity::new(9).unwrap(),
                ..messages
            },
            mode,
            flags,
        },
        Action::Move { messages, to } => Action::Move {
            messages: Messages {
                uid_validity: UidValidity::new(9).unwrap(),
                ..messages
            },
            to,
        },
        Action::Delete { messages } => Action::Delete {
            messages: Messages {
                uid_validity: UidValidity::new(9).unwrap(),
                ..messages
            },
        },
        other => other,
    }
}

#[tokio::test]
async fn queue_refuses_uids_taken_under_another_uid_validity() {
    let server = server();
    deliver(&server, "INBOX", [1]);
    let mut store = open().store;
    sync(&server, &mut store).await;
    let flag = Action::Flag {
        messages: inbox_messages(&[1]),
        mode: StoreMode::Add,
        flags: seen(),
    };
    let delete = Action::Delete {
        messages: inbox_messages(&[1]),
    };
    for action in [flag, archive(&[1]), delete] {
        let result = store.queue(ACCOUNT, &stale(action));
        assert!(matches!(result, Err(mail_store::Error::StaleUidValidity(_))));
    }
    assert_eq!(store.next_action(ACCOUNT).unwrap(), None);
    assert_eq!(uids(&store, "INBOX"), [1]);
}

#[tokio::test]
async fn restart_keeps_the_saves_of_one_draft_apart_from_those_of_the_next() {
    for (sent, queued) in [(Some(1), None), (None, Some(2)), (Some(1), Some(2))] {
        let server = server();
        let fixture = open();
        let (path, _dir) = (fixture.path.clone(), fixture.dir);
        let mut store = fixture.store;
        sync(&server, &mut store).await;
        if let Some(version) = sent {
            store.queue(ACCOUNT, &draft_save(version)).unwrap();
            replay(&mut session(&server).await, &mut store, ACCOUNT).await;
        }
        if let Some(version) = queued {
            store.queue(ACCOUNT, &draft_save(version)).unwrap();
        }
        drop(store);
        let mut store = Store::open(&path, &key()).unwrap();
        let next = store.next_draft_id();
        assert_ne!(next, 1);
        store.queue(ACCOUNT, &draft_save_of(next, 3)).unwrap();
        replay(&mut session(&server).await, &mut store, ACCOUNT).await;
        let latest = queued.or(sent).unwrap();
        assert_eq!(
            drafts_on_server(&server).await,
            [raw(latest), raw(3)],
            "sent {sent:?}, queued {queued:?}"
        );
    }
}

#[tokio::test]
async fn a_second_handle_does_not_detach_the_queued_saves_of_the_running_app() {
    let server = server();
    let fixture = open();
    let (path, _dir) = (fixture.path.clone(), fixture.dir);
    let mut store = fixture.store;
    sync(&server, &mut store).await;
    store.queue(ACCOUNT, &draft_save(1)).unwrap();
    replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    store.queue(ACCOUNT, &draft_save(2)).unwrap();
    drop(Store::open(&path, &mail_store::Key::from_bytes([0x11; 32])).unwrap());
    store.queue(ACCOUNT, &draft_save(3)).unwrap();
    replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    assert_eq!(drafts_on_server(&server).await, [raw(3)]);
}

#[test]
fn draft_ids_are_not_handed_out_twice() {
    let mut store = open().store;
    let first = store.next_draft_id();
    assert_eq!(store.next_draft_id(), first + 1);
}

#[tokio::test]
async fn cancelled_draft_saves_are_not_replayed_and_its_versions_are_handed_back() {
    let server = server();
    let mut store = open().store;
    sync(&server, &mut store).await;
    store.queue(ACCOUNT, &draft_save(1)).unwrap();
    replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    store.queue(ACCOUNT, &draft_save(2)).unwrap();
    let versions = store.cancel_draft(ACCOUNT, 1).unwrap();
    assert_eq!(store.next_action(ACCOUNT).unwrap(), None);
    assert_eq!(versions.len(), 1);
    assert_eq!(store.cancel_draft(ACCOUNT, 1).unwrap(), versions);
    store.forget_draft(ACCOUNT, 1).unwrap();
    assert_eq!(store.cancel_draft(ACCOUNT, 1).unwrap(), []);
}

#[tokio::test]
async fn a_save_finishing_after_its_draft_was_cancelled_hands_its_versions_back() {
    let mut store = open().store;
    store.queue(ACCOUNT, &draft_save(1)).unwrap();
    let on_its_way = store.next_action(ACCOUNT).unwrap().unwrap().id;
    store.cancel_draft(ACCOUNT, 1).unwrap();
    let saved = SavedDraft {
        uid_validity: UidValidity::new(1).unwrap(),
        uid: uid(7),
    };
    let orphans = store.draft_saved(ACCOUNT, on_its_way, 1, &[saved]).unwrap();
    assert_eq!(orphans, [saved]);
    assert_eq!(store.cancel_draft(ACCOUNT, 1).unwrap(), [saved]);
}

#[tokio::test]
async fn a_save_dequeued_by_a_concurrent_replay_is_not_taken_for_a_cancelled_draft() {
    let mut store = open().store;
    store.queue(ACCOUNT, &draft_save(1)).unwrap();
    let id = store.next_action(ACCOUNT).unwrap().unwrap().id;
    store.dequeue(id).unwrap();
    let saved = SavedDraft {
        uid_validity: UidValidity::new(1).unwrap(),
        uid: uid(7),
    };
    assert_eq!(store.draft_saved(ACCOUNT, id, 1, &[saved]).unwrap(), []);
    assert_eq!(store.cancel_draft(ACCOUNT, 1).unwrap(), [saved]);
}

#[tokio::test]
async fn replaying_a_save_that_already_reached_the_server_leaves_one_copy() {
    let server = server();
    let mut store = open().store;
    sync(&server, &mut store).await;
    save_draft(&mut session(&server).await, &raw(1), &[])
        .await
        .unwrap();
    store.queue(ACCOUNT, &draft_save(1)).unwrap();
    replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    assert_eq!(drafts_on_server(&server).await, [raw(1)]);
}

#[tokio::test]
async fn cancelling_a_draft_deletes_its_versions_from_drafts() {
    let server = server();
    let mut store = open().store;
    sync(&server, &mut store).await;
    store.queue(ACCOUNT, &draft_save(1)).unwrap();
    replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    store.queue(ACCOUNT, &draft_save(2)).unwrap();
    cancel_draft(&mut session(&server).await, &mut store, ACCOUNT, 1)
        .await
        .unwrap();
    replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    assert_eq!(drafts_on_server(&server).await, Vec::<Vec<u8>>::new());
}

#[tokio::test]
async fn cancelling_a_draft_whose_delete_failed_can_be_retried() {
    let server = server();
    let mut store = open().store;
    sync(&server, &mut store).await;
    store.queue(ACCOUNT, &draft_save(1)).unwrap();
    replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    server.fail_next("expunge", Error::Network("connection reset".into()));
    let failed = cancel_draft(&mut session(&server).await, &mut store, ACCOUNT, 1).await;
    assert!(failed.is_err());
    cancel_draft(&mut session(&server).await, &mut store, ACCOUNT, 1)
        .await
        .unwrap();
    assert_eq!(drafts_on_server(&server).await, Vec::<Vec<u8>>::new());
}

#[tokio::test]
async fn replay_deletes_the_version_a_save_appended_while_its_draft_was_cancelled() {
    let server = server();
    let fixture = open();
    let path = fixture.path.clone();
    let mut store = fixture.store;
    sync(&server, &mut store).await;
    store.queue(ACCOUNT, &draft_save(1)).unwrap();
    server.after_next("append", move || {
        let mut app = Store::open(&path, &key()).unwrap();
        app.cancel_draft(ACCOUNT, 1).unwrap();
    });
    let done = replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    assert_eq!(done.stopped, None);
    assert_eq!(drafts_on_server(&server).await, Vec::<Vec<u8>>::new());
}

#[tokio::test]
async fn replay_reports_the_cancelled_draft_whose_copy_it_could_not_delete() {
    let server = server();
    let fixture = open();
    let path = fixture.path.clone();
    let mut store = fixture.store;
    sync(&server, &mut store).await;
    store.queue(ACCOUNT, &draft_save(1)).unwrap();
    server.after_next("append", move || {
        let mut app = Store::open(&path, &key()).unwrap();
        app.cancel_draft(ACCOUNT, 1).unwrap();
    });
    server.fail_next(
        "expunge",
        Error::Protocol("EXPUNGE: NO [CANNOT] not allowed".into()),
    );
    let done = replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    assert_eq!(done.undeleted, [1]);
    assert_eq!(done.stopped, None);
    cancel_draft(&mut session(&server).await, &mut store, ACCOUNT, 1)
        .await
        .unwrap();
    assert_eq!(drafts_on_server(&server).await, Vec::<Vec<u8>>::new());
}

#[tokio::test]
async fn the_watcher_retries_deleting_the_cancelled_draft_replay_could_not_delete() {
    let server = server();
    let fixture = open();
    let path = fixture.path.clone();
    let mut store = fixture.store;
    sync(&server, &mut store).await;
    store.queue(ACCOUNT, &draft_save(1)).unwrap();
    server.after_next("append", move || {
        let mut app = Store::open(&path, &key()).unwrap();
        app.cancel_draft(ACCOUNT, 1).unwrap();
    });
    server.fail_next(
        "expunge",
        Error::Protocol("EXPUNGE: NO [CANNOT] not allowed".into()),
    );
    let mut attempts = 0;
    let connect = || {
        attempts += 1;
        connection(server.clone(), attempts, 1)
    };
    let on_event = |event: SyncEvent| {
        if event == SyncEvent::Watching {
            server.fail_next("idle", Error::Network("connection reset".into()));
        }
    };
    watch_inbox(
        connect,
        |_| ready(()),
        pending,
        &mut Pacing::default(),
        &mut store,
        ACCOUNT,
        on_event,
    )
    .await;
    assert_eq!(
        (
            drafts_on_server(&server).await,
            store.cancel_draft(ACCOUNT, 1).unwrap()
        ),
        (Vec::<Vec<u8>>::new(), Vec::new())
    );
}

/// A store whose draft 1 was cancelled while its save was being appended, so the replay that
/// appends it has a copy in Drafts to delete.
fn draft_cancelled_during_its_save(server: &FakeServer, path: std::path::PathBuf, store: &mut Store) {
    store.queue(ACCOUNT, &draft_save(1)).unwrap();
    server.after_next("append", move || {
        let mut app = Store::open(&path, &key()).unwrap();
        app.cancel_draft(ACCOUNT, 1).unwrap();
    });
}

fn drafts_failures(events: &[SyncEvent]) -> usize {
    let failed = |e: &&SyncEvent| matches!(e, SyncEvent::Failed { mailbox, .. } if mailbox == "Drafts");
    events.iter().filter(failed).count()
}

#[tokio::test]
async fn cancelled_draft_left_by_a_lost_connection_is_deleted_by_the_next_session() {
    let server = server();
    let fixture = open();
    let mut store = fixture.store;
    sync(&server, &mut store).await;
    draft_cancelled_during_its_save(&server, fixture.path.clone(), &mut store);
    server.fail_next(
        "expunge",
        Error::Protocol("EXPUNGE: NO [CANNOT] not allowed".into()),
    );
    server.fail_next("expunge", Error::Network("connection reset".into()));
    watch_sessions(&server, &mut store, 2, drop).await;
    let mut reopened = Store::open(&fixture.path, &key()).unwrap();
    assert_eq!(
        (
            drafts_on_server(&server).await,
            reopened.cancelled_drafts(ACCOUNT).unwrap()
        ),
        (Vec::<Vec<u8>>::new(), Vec::new())
    );
    assert_eq!(reopened.cancel_draft(ACCOUNT, 1).unwrap(), Vec::new());
}

#[tokio::test]
async fn cancelled_draft_left_by_a_refused_login_is_deleted_by_a_later_replay() {
    let server = server();
    let fixture = open();
    let mut store = fixture.store;
    sync(&server, &mut store).await;
    draft_cancelled_during_its_save(&server, fixture.path.clone(), &mut store);
    server.fail_next(
        "expunge",
        Error::Protocol("EXPUNGE: NO [CANNOT] not allowed".into()),
    );
    server.fail_next("expunge", Error::Auth("session expired".into()));
    let stopped = watch_sessions(&server, &mut store, 2, drop).await;
    let left = (
        drafts_on_server(&server).await.len(),
        store.cancelled_drafts(ACCOUNT).unwrap(),
    );
    let mut reopened = Store::open(&fixture.path, &key()).unwrap();
    watch_until_idle(&server, &mut reopened, drop).await;
    assert_eq!(stopped, Error::Auth("session expired".into()));
    assert_eq!(left, (1, vec![1]));
    assert_eq!(drafts_on_server(&server).await, Vec::<Vec<u8>>::new());
    assert_eq!(reopened.cancelled_drafts(ACCOUNT).unwrap(), Vec::<u64>::new());
}

#[tokio::test]
async fn refused_drafts_expunge_keeps_the_draft_queued_and_reports_each_replay() {
    let server = server();
    let fixture = open();
    let mut store = fixture.store;
    sync(&server, &mut store).await;
    draft_cancelled_during_its_save(&server, fixture.path.clone(), &mut store);
    for _ in 0..3 {
        server.fail_next(
            "expunge",
            Error::Protocol("EXPUNGE: NO [CANNOT] not allowed".into()),
        );
    }
    let mut events = Vec::new();
    watch_sessions(&server, &mut store, 2, |event| events.push(event)).await;
    assert_eq!(drafts_failures(&events), 2, "{events:?}");
    assert_eq!(
        (
            drafts_on_server(&server).await.len(),
            store.cancelled_drafts(ACCOUNT).unwrap()
        ),
        (1, vec![1])
    );
}

#[tokio::test]
async fn session_ending_during_the_drafts_retry_leaves_the_draft_for_the_next_session() {
    let server = server();
    let fixture = open();
    let mut store = fixture.store;
    sync(&server, &mut store).await;
    draft_cancelled_during_its_save(&server, fixture.path.clone(), &mut store);
    server.fail_next("expunge", Error::Network("connection reset".into()));
    let done = replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    drop(store);
    let mut reopened = Store::open(&fixture.path, &key()).unwrap();
    let queued = reopened.cancelled_drafts(ACCOUNT).unwrap();
    watch_until_idle(&server, &mut reopened, drop).await;
    assert_eq!(
        (done.stopped, done.undeleted),
        (Some(Error::Network("connection reset".into())), vec![1])
    );
    assert_eq!(queued, [1]);
    assert_eq!(drafts_on_server(&server).await, Vec::<Vec<u8>>::new());
}

fn stored_names(store: &Store) -> Vec<String> {
    let mut names: Vec<String> = store
        .mailboxes(ACCOUNT)
        .unwrap()
        .into_iter()
        .map(|(_, m)| m.name)
        .collect();
    names.sort();
    names
}

async fn names_on_server(server: &FakeServer) -> Vec<String> {
    let mut names: Vec<String> = session(server)
        .await
        .list_mailboxes()
        .await
        .unwrap()
        .into_iter()
        .map(|m| m.name)
        .collect();
    names.sort();
    names
}

#[tokio::test]
async fn a_created_folder_is_listed_at_once_and_made_on_the_server_by_replay() {
    let server = server();
    let mut store = open().store;
    sync(&server, &mut store).await;
    store
        .queue(
            ACCOUNT,
            &Action::CreateMailbox {
                name: "Receipts".into(),
            },
        )
        .unwrap();
    assert!(stored_names(&store).contains(&"Receipts".to_owned()));
    let done = replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    assert_eq!((done.stopped, done.relist), (None, true));
    assert!(names_on_server(&server).await.contains(&"Receipts".to_owned()));
    sync(&server, &mut store).await;
    assert_eq!(stored_names(&store), names_on_server(&server).await);
}

#[tokio::test]
async fn a_renamed_folder_keeps_its_messages() {
    let server = server();
    server.add_mailbox("Old", None);
    deliver(&server, "Old", [1]);
    let mut store = open().store;
    sync(&server, &mut store).await;
    let rename = Action::RenameMailbox {
        from: "Old".into(),
        to: "New".into(),
    };
    store.queue(ACCOUNT, &rename).unwrap();
    assert_eq!(uids(&store, "New"), [1]);
    let done = replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    assert_eq!((done.stopped, done.relist), (None, true));
    sync(&server, &mut store).await;
    assert_eq!(
        (stored_names(&store), uids(&store, "New")),
        (names_on_server(&server).await, vec![1])
    );
}

#[tokio::test]
async fn a_renamed_folder_takes_its_children_and_their_messages_along() {
    let server = server();
    server.add_mailbox("Work", None);
    server.add_mailbox("Work/Bills", None);
    deliver(&server, "Work/Bills", [1]);
    let mut store = open().store;
    sync(&server, &mut store).await;
    let rename = Action::RenameMailbox {
        from: "Work".into(),
        to: "Job".into(),
    };
    store.queue(ACCOUNT, &rename).unwrap();
    assert_eq!(uids(&store, "Job/Bills"), [1]);
    replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    sync(&server, &mut store).await;
    assert_eq!(
        (stored_names(&store), uids(&store, "Job/Bills")),
        (names_on_server(&server).await, vec![1])
    );
    assert!(!stored_names(&store).contains(&"Work/Bills".to_owned()));
}

#[tokio::test]
async fn a_deleted_folder_leaves_the_store_at_once_and_the_server_by_replay() {
    let server = server();
    server.add_mailbox("Old", None);
    deliver(&server, "Old", [1]);
    let mut store = open().store;
    sync(&server, &mut store).await;
    store
        .queue(ACCOUNT, &Action::DeleteMailbox { name: "Old".into() })
        .unwrap();
    assert!(!stored_names(&store).contains(&"Old".to_owned()));
    replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    assert!(!names_on_server(&server).await.contains(&"Old".to_owned()));
}

#[tokio::test]
async fn a_refused_folder_change_is_reported_and_the_folder_comes_back_at_the_next_listing() {
    let server = server();
    server.add_mailbox("Old", None);
    let mut store = open().store;
    sync(&server, &mut store).await;
    store
        .queue(ACCOUNT, &Action::DeleteMailbox { name: "Old".into() })
        .unwrap();
    server.fail_next("delete_mailbox", Error::Protocol("DELETE: NO [NOPERM] no".into()));
    let done = replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    assert_eq!((done.refused.len(), done.relist), (1, true));
    sync(&server, &mut store).await;
    assert!(stored_names(&store).contains(&"Old".to_owned()));
}

#[tokio::test]
async fn actions_queued_before_a_rename_reach_the_server_under_the_old_name() {
    let server = server();
    server.add_mailbox("Old", None);
    deliver(&server, "Old", [1, 2]);
    let mut store = open().store;
    sync(&server, &mut store).await;
    let messages = |uids: &[u32]| Messages {
        mailbox: "Old".into(),
        uid_validity: UidValidity::new(1).unwrap(),
        uids: uids.iter().copied().map(uid).collect(),
    };
    store
        .queue(
            ACCOUNT,
            &Action::Flag {
                messages: messages(&[1]),
                mode: StoreMode::Add,
                flags: flagged(),
            },
        )
        .unwrap();
    store
        .queue(
            ACCOUNT,
            &Action::Move {
                messages: messages(&[2]),
                to: "Archive".into(),
            },
        )
        .unwrap();
    store
        .queue(
            ACCOUNT,
            &Action::RenameMailbox {
                from: "Old".into(),
                to: "New".into(),
            },
        )
        .unwrap();
    let done = replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    assert!(done.refused.is_empty(), "{:?}", done.refused);
    sync(&server, &mut store).await;
    assert_eq!(
        (
            stored_names(&store),
            uids(&store, "New"),
            uids(&store, "Archive"),
            at(&store, "New", 1).flags
        ),
        (names_on_server(&server).await, vec![1], vec![1], flagged())
    );
}

fn trash_role_server() -> FakeServer {
    let server = server();
    server.add_mailbox("Deleted Items", Some(MailboxRole::Trash));
    server
}

fn in_inbox(make: fn(Messages) -> Action, uids: &[u32]) -> Action {
    make(inbox_messages(uids))
}

fn trash(messages: Messages) -> Action {
    Action::Trash { messages }
}

fn archive_action(messages: Messages) -> Action {
    Action::Archive { messages }
}

async fn queue_and_replay(server: &FakeServer, action: &Action) -> (Store, Replay) {
    let mut store = open().store;
    sync(server, &mut store).await;
    store.queue(ACCOUNT, action).unwrap();
    let replayed = replay(&mut session(server).await, &mut store, ACCOUNT).await;
    (store, replayed)
}

#[tokio::test]
async fn trash_and_archive_move_to_the_mailbox_with_the_role() {
    for (action, target) in [
        (in_inbox(trash, &[1]), "Deleted Items"),
        (in_inbox(archive_action, &[1]), "Archive"),
    ] {
        let server = trash_role_server();
        deliver(&server, "INBOX", 1..=2);
        let (store, replayed) = queue_and_replay(&server, &action).await;
        assert_eq!(
            (
                replayed,
                on_server(&server, "INBOX").await.len(),
                on_server(&server, target).await.len(),
                uids(&store, "INBOX"),
            ),
            (
                Replay {
                    moved_to: vec![target.into()],
                    ..Replay::default()
                },
                1,
                1,
                vec![2]
            )
        );
    }
}

#[tokio::test]
async fn trash_and_archive_create_a_folder_when_the_server_has_none_with_the_role() {
    let server = FakeServer::new("ada", "secret");
    deliver(&server, "INBOX", 1..=2);
    let (_, trashed) = queue_and_replay(&server, &in_inbox(trash, &[1])).await;
    let (_, archived) = queue_and_replay(&server, &in_inbox(archive_action, &[2])).await;
    assert_eq!(
        (
            trashed.moved_to,
            archived.moved_to,
            on_server(&server, "INBOX").await.len(),
            on_server(&server, "Trash").await.len(),
            on_server(&server, "Archive").await.len(),
        ),
        (vec!["Trash".to_owned()], vec!["Archive".to_owned()], 0, 1, 1)
    );
}

#[tokio::test]
async fn trash_from_trash_deletes_for_good_and_archive_from_archive_does_nothing() {
    let server = trash_role_server();
    deliver(&server, "Deleted Items", [1]);
    deliver(&server, "Archive", [2]);
    let mut store = open().store;
    sync(&server, &mut store).await;
    let in_mailbox = |name: &str, n| Messages {
        mailbox: name.into(),
        ..inbox_messages(&[n])
    };
    store
        .queue(ACCOUNT, &trash(in_mailbox("Deleted Items", 1)))
        .unwrap();
    store
        .queue(ACCOUNT, &archive_action(in_mailbox("Archive", 1)))
        .unwrap();
    let replayed = replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    assert_eq!(
        (
            replayed,
            on_server(&server, "Deleted Items").await.len(),
            on_server(&server, "Archive").await.len(),
            uids(&store, "Deleted Items"),
            uids(&store, "Archive"),
        ),
        (Replay::default(), 0, 1, vec![], vec![1])
    );
}

#[tokio::test]
async fn delete_the_server_cannot_or_will_not_finish_is_refused_and_leaves_the_message_unflagged() {
    let without_uidplus: fn(&FakeServer) = FakeServer::without_uidplus;
    let expunge_refused: fn(&FakeServer) = |server| server.fail_next("expunge", refusal());
    let delete = |messages| Action::Delete { messages };
    for (mailbox, action, limit) in [
        ("INBOX", delete(inbox_messages(&[1])), without_uidplus),
        ("INBOX", delete(inbox_messages(&[1])), expunge_refused),
        (
            "Deleted Items",
            trash(Messages {
                mailbox: "Deleted Items".into(),
                ..inbox_messages(&[1])
            }),
            without_uidplus,
        ),
    ] {
        let server = trash_role_server();
        limit(&server);
        deliver(&server, mailbox, [1]);
        let (_, replayed) = queue_and_replay(&server, &action).await;
        assert_eq!(
            (replayed.refused.len(), on_server(&server, mailbox).await),
            (1, vec![(1, Flags::default())]),
            "{action:?}"
        );
    }
}

#[tokio::test]
async fn delete_whose_expunge_is_cut_off_stays_queued_and_finishes_on_the_retry() {
    let server = server();
    deliver(&server, "INBOX", [1]);
    server.fail_next("expunge", Error::Network("connection reset".into()));
    let delete = Action::Delete {
        messages: inbox_messages(&[1]),
    };
    let (mut store, first) = queue_and_replay(&server, &delete).await;
    let flagged = on_server(&server, "INBOX").await;
    replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    assert_eq!(
        (
            first.stopped.is_some(),
            first.refused.len(),
            flagged
                .iter()
                .map(|(uid, f)| (*uid, f.deleted))
                .collect::<Vec<_>>(),
            on_server(&server, "INBOX").await
        ),
        (true, 0, vec![(1, true)], vec![])
    );
}

#[tokio::test]
async fn delete_deferred_too_often_leaves_the_message_unflagged() {
    let server = server();
    deliver(&server, "INBOX", [1]);
    let delete = Action::Delete {
        messages: inbox_messages(&[1]),
    };
    let (replayed, store) = replay_deferred(&server, &delete, "expunge").await;
    assert_eq!(
        (
            replayed.refused.len(),
            queued_actions(&store),
            on_server(&server, "INBOX").await
        ),
        (1, None, vec![(1, Flags::default())])
    );
}

#[tokio::test]
async fn move_without_move_refused_for_good_leaves_the_source_unflagged_and_restores_it() {
    let server = server();
    server.without_move();
    deliver(&server, "INBOX", [1]);
    server.fail_next("expunge", refusal());
    let (store, replayed) = queue_and_replay(&server, &archive(&[1])).await;
    assert_eq!(
        (
            replayed.refused.len(),
            on_server(&server, "INBOX").await,
            uids(&store, "INBOX")
        ),
        (1, vec![(1, Flags::default())], vec![1])
    );
}

#[tokio::test]
async fn move_without_move_deferred_too_often_leaves_the_source_unflagged_and_restores_it() {
    let server = server();
    server.without_move();
    deliver(&server, "INBOX", [1]);
    let (replayed, store) = replay_deferred(&server, &archive(&[1]), "expunge").await;
    assert_eq!(
        (
            replayed.refused.len(),
            on_server(&server, "INBOX").await,
            uids(&store, "INBOX")
        ),
        (1, vec![(1, Flags::default())], vec![1])
    );
}

async fn replay_deferred(server: &FakeServer, action: &Action, step: &'static str) -> (Replay, Store) {
    let mut store = open().store;
    sync(server, &mut store).await;
    store.queue(ACCOUNT, action).unwrap();
    let mut replayed = Replay::default();
    for _ in 0..10 {
        if let Some(held) = store.next_action(ACCOUNT).unwrap() {
            store
                .defer(held.id, held.deferrals, std::time::UNIX_EPOCH)
                .unwrap();
        }
        server.fail_next(step, in_use());
        replayed = replay(&mut session(server).await, &mut store, ACCOUNT).await;
        if !replayed.refused.is_empty() {
            break;
        }
    }
    (replayed, store)
}

#[tokio::test]
async fn refused_trash_or_archive_puts_the_message_back_at_once_when_its_target_is_stored() {
    for (action, target) in [
        (in_inbox(trash, &[1]), "Deleted Items"),
        (in_inbox(archive_action, &[1]), "Archive"),
    ] {
        let server = trash_role_server();
        deliver(&server, "INBOX", [1]);
        let mut store = open().store;
        sync(&server, &mut store).await;
        store.queue(ACCOUNT, &action).unwrap();
        server.fail_next("move_messages", refusal());
        let replayed = replay(&mut session(&server).await, &mut store, ACCOUNT).await;
        assert_eq!(
            (
                replayed.refused.len(),
                uids(&store, "INBOX"),
                uids(&store, target)
            ),
            (1, vec![1], vec![]),
            "{target}"
        );
    }
}

#[tokio::test]
async fn trash_without_a_stored_trash_mailbox_hides_the_message_and_a_refusal_brings_it_back_on_sync() {
    let server = trash_role_server();
    deliver(&server, "INBOX", [1]);
    let mut store = open().store;
    sync(&server, &mut store).await;
    store.remove_mailbox(mailbox(&store, "Deleted Items")).unwrap();
    store.queue(ACCOUNT, &in_inbox(trash, &[1])).unwrap();
    let hidden = uids(&store, "INBOX");
    server.fail_next("move_messages", refusal());
    let replayed = replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    sync_mailbox(&mut session(&server).await, &mut store, ACCOUNT, "INBOX", drop)
        .await
        .unwrap();
    assert_eq!(
        (hidden, replayed.refused.len(), uids(&store, "INBOX")),
        (vec![], 1, vec![1])
    );
}

#[tokio::test]
async fn refused_creation_of_the_trash_mailbox_gives_the_message_back_on_sync() {
    let server = FakeServer::new("ada", "secret");
    deliver(&server, "INBOX", [1]);
    let mut store = open().store;
    sync(&server, &mut store).await;
    store.queue(ACCOUNT, &in_inbox(trash, &[1])).unwrap();
    server.fail_next("create_mailbox", refusal());
    let replayed = replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    sync_mailbox(&mut session(&server).await, &mut store, ACCOUNT, "INBOX", drop)
        .await
        .unwrap();
    assert_eq!((replayed.refused.len(), uids(&store, "INBOX")), (1, vec![1]));
}

#[tokio::test]
async fn archive_uses_an_existing_folder_named_like_the_role_in_another_case() {
    let server = FakeServer::new("ada", "secret");
    server.add_mailbox("archive", None);
    deliver(&server, "INBOX", [1]);
    let (_, replayed) = queue_and_replay(&server, &in_inbox(archive_action, &[1])).await;
    assert_eq!(
        (
            replayed.moved_to,
            replayed.refused.len(),
            on_server(&server, "archive").await.len()
        ),
        (vec!["archive".to_owned()], 0, 1)
    );
}

fn mark_read(uids: &[u32]) -> Action {
    Action::Flag {
        messages: inbox_messages(uids),
        mode: StoreMode::Add,
        flags: seen(),
    }
}

#[tokio::test]
async fn archive_undone_before_it_replays_is_back_at_its_uid_and_never_reaches_the_server() {
    let server = server();
    let (mut store, id) = inbox_with_a_stored_body(&server).await;
    let undo = store.queue(ACCOUNT, &archive(&[1])).unwrap();
    store.undo(&undo).unwrap();
    let local = (uids(&store, "INBOX"), store.message(id).unwrap().unwrap().uid);
    replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    assert_eq!(
        (
            local,
            store.next_action(ACCOUNT).unwrap(),
            on_server(&server, "INBOX").await
        ),
        ((vec![1], Some(uid(1))), None, vec![(1, Flags::default())])
    );
}

#[tokio::test]
async fn archive_undone_after_the_server_made_it_moves_the_message_back_there() {
    let server = server();
    let (mut store, id) = inbox_with_a_stored_body(&server).await;
    let undo = store.queue(ACCOUNT, &archive(&[1])).unwrap();
    replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    store.undo(&undo).unwrap();
    let local = store.message(id).unwrap().unwrap().mailbox;
    let replayed = replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    sync(&server, &mut store).await;
    let stored = store.message(id).unwrap().unwrap();
    assert_eq!(
        (
            local,
            replayed.refused,
            on_server(&server, "Archive").await.len(),
            on_server(&server, "INBOX").await.len(),
            (stored.mailbox, stored.uid.is_some(), store.body(id).unwrap()),
        ),
        (
            mailbox(&store, "INBOX"),
            vec![],
            0,
            1,
            (mailbox(&store, "INBOX"), true, Some(raw(1)))
        )
    );
}

#[tokio::test]
async fn archive_undone_while_the_replay_makes_it_is_moved_back_after_it() {
    let server = server();
    let (mut store, id) = inbox_with_a_stored_body(&server).await;
    let undo = store.queue(ACCOUNT, &archive(&[1])).unwrap();
    assert!(store.claim(undo.queued).unwrap());
    store.undo(&undo).unwrap();
    replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    sync(&server, &mut store).await;
    let stored = store.message(id).unwrap().unwrap();
    assert_eq!(
        (
            stored.mailbox,
            uids(&store, "Archive"),
            on_server(&server, "INBOX").await.len()
        ),
        (mailbox(&store, "INBOX"), vec![], 1)
    );
}

#[tokio::test]
async fn an_undone_action_cannot_be_claimed() {
    let server = server();
    deliver(&server, "INBOX", [1]);
    let mut store = open().store;
    sync(&server, &mut store).await;
    let undo = store.queue(ACCOUNT, &archive(&[1])).unwrap();
    store.undo(&undo).unwrap();
    assert!(!store.claim(undo.queued).unwrap());
}

#[tokio::test]
async fn mark_as_read_undone_before_it_replays_leaves_read_mail_read() {
    let server = server();
    deliver(&server, "INBOX", 1..=2);
    let mut store = open().store;
    sync(&server, &mut store).await;
    store.queue(ACCOUNT, &mark_read(&[1])).unwrap();
    replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    let undo = store.queue(ACCOUNT, &mark_read(&[1, 2])).unwrap();
    store.undo(&undo).unwrap();
    assert_eq!(
        (
            at(&store, "INBOX", 1).flags.seen,
            at(&store, "INBOX", 2).flags.seen,
            store.next_action(ACCOUNT).unwrap()
        ),
        (true, false, None)
    );
}

#[tokio::test]
async fn mark_as_read_undone_after_the_server_made_it_marks_only_what_it_changed_unread_there() {
    let server = server();
    deliver(&server, "INBOX", 1..=2);
    let mut store = open().store;
    sync(&server, &mut store).await;
    store.queue(ACCOUNT, &mark_read(&[1])).unwrap();
    let undo = store.queue(ACCOUNT, &mark_read(&[1, 2])).unwrap();
    replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    store.undo(&undo).unwrap();
    let local = (
        at(&store, "INBOX", 1).flags.seen,
        at(&store, "INBOX", 2).flags.seen,
    );
    replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    assert_eq!(
        (local, on_server(&server, "INBOX").await),
        ((true, false), vec![(1, seen()), (2, Flags::default())])
    );
}

#[tokio::test]
async fn a_refused_change_is_not_taken_back_from_a_message_changed_since() {
    let server = server();
    deliver(&server, "INBOX", 1..=2);
    let mut store = open().store;
    sync(&server, &mut store).await;
    store.queue(ACCOUNT, &mark_read(&[1, 2])).unwrap();
    let star = Action::Flag {
        messages: inbox_messages(&[2]),
        mode: StoreMode::Add,
        flags: flagged(),
    };
    store.queue(ACCOUNT, &star).unwrap();
    server.fail_next("store_flags", refusal());
    replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    assert_eq!(
        (
            at(&store, "INBOX", 1).flags.seen,
            at(&store, "INBOX", 2).flags.seen
        ),
        (false, true)
    );
}

#[tokio::test]
async fn a_refused_move_undone_while_it_was_made_is_not_put_back_twice() {
    let server = server();
    let (mut store, id) = inbox_with_a_stored_body(&server).await;
    let undo = store.queue(ACCOUNT, &archive(&[1])).unwrap();
    assert!(store.claim(undo.queued).unwrap());
    store.undo(&undo).unwrap();
    server.fail_next("move_messages", refusal());
    let replayed = replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    sync(&server, &mut store).await;
    let stored = store.message(id).unwrap().unwrap();
    assert_eq!(
        (
            replayed.refused.len(),
            uids(&store, "INBOX"),
            uids(&store, "Archive"),
            (stored.mailbox, stored.uid)
        ),
        (1, vec![1], vec![], (mailbox(&store, "INBOX"), Some(uid(1))))
    );
}

#[tokio::test]
async fn a_move_the_server_made_of_a_message_without_a_message_id_is_refused_by_undo() {
    let server = server();
    deliver(&server, "INBOX", [1]);
    server
        .deliver("INBOX", b"From: bob@example.org\r\nSubject: No ID\r\n\r\nHi.\r\n")
        .unwrap();
    let mut store = open().store;
    sync(&server, &mut store).await;
    let undo = store.queue(ACCOUNT, &archive(&[1, 2])).unwrap();
    replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    let undone = store.undo(&undo);
    assert_eq!(
        (
            matches!(undone, Err(mail_store::Error::Irreversible)),
            store.next_action(ACCOUNT).unwrap(),
            on_server(&server, "Archive").await.len()
        ),
        (true, None, 2)
    );
}

#[tokio::test]
async fn trash_undone_before_it_replays_is_back_and_never_reaches_the_server() {
    let server = trash_role_server();
    deliver(&server, "INBOX", [1]);
    let mut store = open().store;
    sync(&server, &mut store).await;
    let undo = store.queue(ACCOUNT, &in_inbox(trash, &[1])).unwrap();
    store.undo(&undo).unwrap();
    let local = (uids(&store, "INBOX"), uids(&store, "Deleted Items"));
    replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    assert_eq!(
        (local, on_server(&server, "Deleted Items").await.len()),
        ((vec![1], vec![]), 0)
    );
}

#[tokio::test]
async fn trash_undone_after_the_server_made_it_moves_the_message_back_there() {
    let server = trash_role_server();
    deliver(&server, "INBOX", [1]);
    let mut store = open().store;
    sync(&server, &mut store).await;
    let undo = store.queue(ACCOUNT, &in_inbox(trash, &[1])).unwrap();
    replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    store.undo(&undo).unwrap();
    let replayed = replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    sync(&server, &mut store).await;
    assert_eq!(
        (
            replayed.refused,
            on_server(&server, "Deleted Items").await.len(),
            on_server(&server, "INBOX").await.len(),
            uids(&store, "Deleted Items"),
        ),
        (vec![], 0, 1, vec![])
    );
}

#[tokio::test]
async fn archive_undone_after_more_than_100_messages_reached_archive_is_still_stored_there() {
    let server = server();
    deliver(&server, "INBOX", [1]);
    let mut store = open().store;
    sync(&server, &mut store).await;
    let undo = store.queue(ACCOUNT, &archive(&[1])).unwrap();
    replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    deliver(&server, "Archive", 2..=102);
    sync(&server, &mut store).await;
    store.undo(&undo).unwrap();
    let replayed = replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    sync(&server, &mut store).await;
    assert_eq!(
        (
            replayed.refused.len(),
            uids(&store, "INBOX"),
            uids(&store, "Archive"),
        ),
        (1, vec![], (1..=102).collect::<Vec<_>>())
    );
}

#[tokio::test]
async fn delete_undone_before_it_replays_is_refused_and_still_reaches_the_server() {
    let server = server();
    deliver(&server, "INBOX", [1]);
    let mut store = open().store;
    sync(&server, &mut store).await;
    let delete = Action::Delete {
        messages: inbox_messages(&[1]),
    };
    let undo = store.queue(ACCOUNT, &delete).unwrap();
    let undone = store.undo(&undo);
    replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    assert_eq!(
        (
            matches!(undone, Err(mail_store::Error::Irreversible)),
            uids(&store, "INBOX"),
            on_server(&server, "INBOX").await.len()
        ),
        (true, vec![], 0)
    );
}

#[tokio::test]
async fn trash_from_trash_undone_before_it_replays_is_refused_and_still_reaches_the_server() {
    let server = trash_role_server();
    deliver(&server, "Deleted Items", [1]);
    let mut store = open().store;
    sync(&server, &mut store).await;
    let messages = Messages {
        mailbox: "Deleted Items".into(),
        ..inbox_messages(&[1])
    };
    let undo = store.queue(ACCOUNT, &trash(messages)).unwrap();
    let undone = store.undo(&undo);
    replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    assert_eq!(
        (
            matches!(undone, Err(mail_store::Error::Irreversible)),
            uids(&store, "Deleted Items"),
            on_server(&server, "Deleted Items").await.len()
        ),
        (true, vec![], 0)
    );
}

const IN_DRAFTS_AND_TRASH: [&str; 2] = ["Drafts", "Trash"];

/// Draft 1 kept here and saved as message 1 of Drafts, on the server and synced, in an account with
/// a Trash.
async fn draft_saved_to_the_server() -> (FakeServer, Store) {
    let server = server();
    server.add_mailbox("Trash", Some(MailboxRole::Trash));
    let mut store = open().store;
    sync(&server, &mut store).await;
    keep_and_save(&mut store, 1);
    replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    sync(&server, &mut store).await;
    (server, store)
}

fn keep_and_save(store: &mut Store, n: u32) {
    let ada = Address {
        name: None,
        email: "ada@example.org".into(),
    };
    let draft = LocalDraft {
        subject: format!("Message {n}"),
        ..LocalDraft::new(1, ACCOUNT, ada)
    };
    store.put_draft(&draft).unwrap();
    store.queue(ACCOUNT, &draft_save(n)).unwrap();
    store.draft_queued_for_server(&draft).unwrap();
}

fn trash_first_draft(store: &mut Store, open: Option<u64>) -> engine::Undo {
    let messages = Messages {
        mailbox: "Drafts".into(),
        ..inbox_messages(&[1])
    };
    store
        .trash_drafts(ACCOUNT, &messages, Some("Trash"), open)
        .unwrap()
}

/// The subject of the new message being written that the next one goes on with.
fn being_written(store: &Store) -> Option<String> {
    store.draft_for(ACCOUNT, None).unwrap().map(|draft| draft.subject)
}

fn held(store: &Store) -> [usize; 2] {
    IN_DRAFTS_AND_TRASH.map(|name| store.threads(mailbox(store, name)).unwrap().len())
}

async fn held_on_server(server: &FakeServer) -> [usize; 2] {
    let [drafts, trash] = IN_DRAFTS_AND_TRASH.map(|name| on_server(server, name));
    [drafts.await.len(), trash.await.len()]
}

#[tokio::test]
async fn a_trashed_draft_is_gone_here_until_undone_before_or_after_the_server_moved_its_copy() {
    for replayed in [false, true] {
        let (server, mut store) = draft_saved_to_the_server().await;
        let undo = trash_first_draft(&mut store, None);
        if replayed {
            replay(&mut session(&server).await, &mut store, ACCOUNT).await;
            sync(&server, &mut store).await;
        }
        let trashed = (being_written(&store), store.draft(1).unwrap(), held(&store));
        store.undo(&undo).unwrap();
        let undone = (being_written(&store), held(&store));
        replay(&mut session(&server).await, &mut store, ACCOUNT).await;
        sync(&server, &mut store).await;
        let copy = uids(&store, "Drafts")[0];
        let linked = store
            .draft_saved_as(ACCOUNT, UidValidity::new(1).unwrap(), uid(copy))
            .unwrap()
            .map(|draft| draft.id);
        keep_and_save(&mut store, 2);
        replay(&mut session(&server).await, &mut store, ACCOUNT).await;
        assert_eq!(
            (
                trashed,
                undone,
                linked,
                drafts_on_server(&server).await,
                held_on_server(&server).await
            ),
            (
                (None, None, [0, 1]),
                (Some("Message 1".to_owned()), [1, 0]),
                Some(1),
                vec![raw(2)],
                [1, 0]
            ),
            "undone after the server moved it: {replayed}"
        );
    }
}

#[tokio::test]
async fn a_draft_whose_move_to_trash_the_server_refuses_is_back() {
    let (server, mut store) = draft_saved_to_the_server().await;
    trash_first_draft(&mut store, None);
    server.fail_next("move_messages", refusal());
    replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    assert_eq!(
        (being_written(&store), held(&store)),
        (Some("Message 1".to_owned()), [1, 0])
    );
}

#[tokio::test]
async fn a_draft_trashed_without_a_trash_mailbox_is_back_only_when_the_server_refuses() {
    for refused in [false, true] {
        let server = server();
        let mut store = open().store;
        sync(&server, &mut store).await;
        keep_and_save(&mut store, 1);
        replay(&mut session(&server).await, &mut store, ACCOUNT).await;
        sync(&server, &mut store).await;
        let copy = Messages {
            mailbox: "Drafts".into(),
            ..inbox_messages(&[1])
        };
        store.trash_drafts(ACCOUNT, &copy, None, None).unwrap();
        let trashed = being_written(&store);
        if refused {
            server.fail_next("create_mailbox", refusal());
        }
        replay(&mut session(&server).await, &mut store, ACCOUNT).await;
        sync(&server, &mut store).await;
        let linked = store
            .draft_saved_as(ACCOUNT, UidValidity::new(1).unwrap(), uid(1))
            .unwrap()
            .is_some();
        assert_eq!(
            (
                trashed,
                being_written(&store),
                linked,
                drafts_on_server(&server).await.len()
            ),
            (
                None,
                refused.then(|| "Message 1".to_owned()),
                refused,
                usize::from(refused)
            ),
            "refused: {refused}"
        );
    }
}

#[tokio::test]
async fn a_draft_trashed_from_a_second_drafts_mailbox_is_linked_to_its_copy_there_once_undone() {
    let server = server();
    server.add_mailbox("Trash", Some(MailboxRole::Trash));
    server.add_mailbox("Old Drafts", Some(MailboxRole::Drafts));
    deliver(&server, "Old Drafts", [1]);
    let mut store = open().store;
    sync(&server, &mut store).await;
    let ada = Address {
        name: None,
        email: "ada@example.org".into(),
    };
    let copy = SavedDraft {
        uid_validity: UidValidity::new(1).unwrap(),
        uid: uid(1),
    };
    store
        .adopt_draft(&LocalDraft::new(1, ACCOUNT, ada), copy)
        .unwrap();
    let messages = Messages {
        mailbox: "Old Drafts".into(),
        ..inbox_messages(&[1])
    };
    let undo = store
        .trash_drafts(ACCOUNT, &messages, Some("Trash"), None)
        .unwrap();
    replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    sync(&server, &mut store).await;
    let trashed = being_written(&store);
    store.undo(&undo).unwrap();
    replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    sync(&server, &mut store).await;
    let back = uids(&store, "Old Drafts");
    let linked = store.draft_saved_as(ACCOUNT, copy.uid_validity, uid(back[0]));
    assert_eq!(
        (trashed, back, linked.unwrap().map(|draft| draft.id)),
        (None, vec![2], Some(1))
    );
}

#[tokio::test]
async fn a_save_dropped_by_trashing_its_draft_is_owed_again_once_the_undone_copy_is_back() {
    let owed = |store: &Store| store.drafts_owed_since_trash().unwrap().len();
    for (replayed, once_undone) in [(false, 1), (true, 0)] {
        let (server, mut store) = draft_saved_to_the_server().await;
        keep_and_save(&mut store, 2);
        let undo = trash_first_draft(&mut store, None);
        if replayed {
            replay(&mut session(&server).await, &mut store, ACCOUNT).await;
        }
        let trashed = store.drafts_owed().unwrap().len();
        store.undo(&undo).unwrap();
        let undone = owed(&store);
        replay(&mut session(&server).await, &mut store, ACCOUNT).await;
        sync(&server, &mut store).await;
        let back = (
            owed(&store),
            being_written(&store),
            drafts_on_server(&server).await,
        );
        let draft = store.draft(1).unwrap().unwrap();
        store.put_draft(&draft).unwrap();
        assert_eq!(
            (trashed, undone, back, owed(&store)),
            (0, once_undone, (1, Some("Message 2".to_owned()), vec![raw(1)]), 0),
            "undone after the server moved it: {replayed}"
        );
    }
}

#[tokio::test]
async fn a_save_on_its_way_when_its_draft_is_trashed_follows_it_to_trash() {
    let (server, mut store) = draft_saved_to_the_server().await;
    keep_and_save(&mut store, 2);
    let on_its_way = store.next_action(ACCOUNT).unwrap().unwrap();
    store.claim(on_its_way.id).unwrap();
    let undo = trash_first_draft(&mut store, None);
    let Action::AppendDraft {
        message, replaces, ..
    } = on_its_way.action
    else {
        panic!("a draft save is queued first");
    };
    let saved = save_draft(&mut session(&server).await, &message, &replaces)
        .await
        .unwrap();
    store
        .draft_saved(ACCOUNT, on_its_way.id, 1, &saved.versions())
        .unwrap();
    replay(&mut session(&server).await, &mut store, ACCOUNT).await;
    sync(&server, &mut store).await;
    let trashed = (being_written(&store), held_on_server(&server).await);
    store.undo(&undo).unwrap();
    assert_eq!(
        (trashed, being_written(&store), store.drafts_owed().unwrap().len()),
        ((None, [0, 1]), Some("Message 2".to_owned()), 1)
    );
}

#[tokio::test]
async fn the_draft_being_written_stays_when_its_copy_is_trashed() {
    let (_server, mut store) = draft_saved_to_the_server().await;
    trash_first_draft(&mut store, Some(1));
    assert_eq!(
        (being_written(&store), held(&store)),
        (Some("Message 1".to_owned()), [0, 1])
    );
}

#[tokio::test]
async fn trashed_drafts_are_forgotten_and_those_brought_back_are_not() {
    let mut kept = Vec::new();
    for undone in [false, true] {
        let (_server, mut store) = draft_saved_to_the_server().await;
        let undo = trash_first_draft(&mut store, None);
        if undone {
            store.undo(&undo).unwrap();
        }
        store.forget_trashed_drafts().unwrap();
        store.undo(&undo).ok();
        kept.push(being_written(&store).is_some());
    }
    assert_eq!(kept, [false, true]);
}

/// Adds the pages `work` reads on `store` to `read`, as `part` of what opening a message takes.
fn counting<T>(
    read: &mut Vec<(&'static str, i32)>,
    part: &'static str,
    store: &mut Store,
    work: impl FnOnce(&mut Store) -> T,
) -> T {
    let before = store.pages_read();
    let done = work(store);
    read.push((part, store.pages_read() - before));
    done
}

/// Counts what the app reads for each stored message opened, unread and more than
/// `service::IDLE_STORE` after the one before: to show it, to list it as read, to tell the server, and
/// to list the mail again once that worker has written, which empties the other connections' caches.
#[tokio::test]
async fn opening_a_stored_message_reads_few_pages() {
    const BUDGET: i32 = 320;
    let server = server();
    deliver(&server, "INBOX", 1..=10_000);
    let mut fixture = open();
    let syncing = &mut fixture.store;
    sync(&server, syncing).await;
    let inbox = mailbox(syncing, "INBOX");
    for n in [9_999, 10_000] {
        let id = at(syncing, "INBOX", n).id;
        syncing.save_body(id, &raw(n)).unwrap();
    }
    common::database_at(&fixture.path)
        .execute("UPDATE messages SET category_due = 0", [])
        .unwrap();

    let mut window = Store::open_with_large_cache(&fixture.path, &key()).unwrap();
    let mut bodies = Store::open(&fixture.path, &key()).unwrap();
    let show = |window: &mut Store, read: &mut Vec<_>, n| {
        let shown = counting(read, "message_at", window, |store| {
            store.message_at(inbox, uid(n)).unwrap().unwrap()
        });
        counting(read, "message", window, |store| store.message(shown.id).unwrap());
        counting(read, "thread_messages", window, |store| {
            store.thread_messages(inbox, shown.thread).unwrap()
        });
        counting(read, "loads_remote_content", window, |store| {
            store.loads_remote_content("bob@example.org").unwrap()
        });
        shown.id
    };
    let list = |window: &mut Store, read: &mut Vec<_>| {
        counting(read, "mailboxes_with_unread", window, |store| {
            store.mailboxes_with_unread(ACCOUNT).unwrap()
        });
        let threads = counting(read, "threads", window, |store| store.threads(inbox).unwrap());
        counting(read, "thread_rows", window, |store| {
            store.thread_rows(inbox, &threads[..50]).unwrap()
        });
    };
    let mut imap = session(&server).await;
    let mut read = Vec::new();
    // The first one fills the caches.
    for n in [10_000, 9_999] {
        read.clear();
        let id = show(&mut window, &mut read, n);
        counting(&mut read, "bodies: message", &mut bodies, |store| {
            store.body(id).unwrap().unwrap();
            store.message(id).unwrap();
            store.secret_keys().unwrap();
            store.public_key("bob@example.org").unwrap();
        });
        let read_it = Action::Flag {
            messages: inbox_messages(&[n]),
            mode: StoreMode::Add,
            flags: seen(),
        };
        counting(&mut read, "queue", &mut window, |store| {
            store.queue(ACCOUNT, &read_it).unwrap()
        });
        list(&mut window, &mut read);
        show(&mut window, &mut read, n);

        let before = syncing.pages_read();
        assert_eq!(replay(&mut imap, syncing, ACCOUNT).await.stopped, None);
        sync_mailbox(&mut imap, syncing, ACCOUNT, "INBOX", drop)
            .await
            .unwrap();
        read.push(("sync: replay and update", syncing.pages_read() - before));
        let mut filing = Store::open(&fixture.path, &key()).unwrap();
        read.push(("categories: a new connection", filing.pages_read()));
        counting(&mut read, "categories: file_due", &mut filing, |store| {
            store.file_due(ACCOUNT, 50).unwrap()
        });
        list(&mut window, &mut read);
        show(&mut window, &mut read, n);
    }
    assert!(at(syncing, "INBOX", 9_999).flags.seen);
    let pages: i32 = read.iter().map(|(_, pages)| pages).sum();
    assert!(pages <= BUDGET, "{pages} pages, budget {BUDGET}: {read:#?}");
}
