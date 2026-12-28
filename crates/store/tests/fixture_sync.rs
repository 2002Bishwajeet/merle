//! Sync, bodies, IDLE and queued actions against the local Stalwart fixture (scripts/fixture/),
//! through `imap::Session` into a real store. Each test resets the server, so nextest runs them
//! one at a time (`.config/nextest.toml`).

mod common;

use std::time::{Duration, Instant, SystemTime};

use common::{key, open};
use engine::{
    AccountId, Action, ByteBudget, Error, Flags, ImapSession, Mailbox, MailboxId, MailboxRole,
    MessageSummary, Messages, Pacing, Query, Result, ServerSearch, StoreMode, SyncEvent, Uid, UidRange,
    UidValidity, Wake, fetch_bodies, fetch_source, replay, sync_account, watch_inbox,
};
use fixture::{ALICE, Account, BOB};
use imap::Session;
use mail_store::{Order, Store, StoredMessage};
use tokio::sync::Mutex;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

const ACCOUNT: AccountId = AccountId(1);

fn uid(n: u32) -> Uid {
    Uid::new(n).unwrap()
}

fn all() -> UidRange {
    UidRange::new(uid(1), uid(u32::MAX)).unwrap()
}

fn flagged() -> Flags {
    Flags {
        flagged: true,
        ..Flags::default()
    }
}

fn fresh_fixture() -> bool {
    if !fixture::start() {
        return false;
    }
    fixture::reset();
    true
}

async fn login(account: Account) -> Result<Session> {
    let mut session = Session::connect(fixture::HOST, fixture::IMAPS_PORT, fixture::tls_config()).await?;
    session.login(account.email, account.password).await?;
    Ok(session)
}

async fn sync(imap: &mut impl ImapSession, store: &mut Store) -> Vec<SyncEvent> {
    let mut events = Vec::new();
    sync_account(imap, store, ACCOUNT, |e| events.push(e))
        .await
        .unwrap();
    events
}

fn message(n: usize) -> Vec<u8> {
    format!(
        "From: Load <load@rust-mail.test>\r\nTo: Bob <bob@rust-mail.test>\r\n\
         Subject: Load {n}\r\nMessage-ID: <load-{n}@rust-mail.test>\r\n\r\nBody {n}\r\n"
    )
    .into_bytes()
}

fn corpus(path: &str) -> Vec<u8> {
    std::fs::read(fixture::scripts().join("corpus").join(path)).unwrap()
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

async fn on_server(account: Account, name: &str) -> Vec<MessageSummary> {
    let mut session = login(account).await.unwrap();
    session.select(name).await.unwrap();
    session.fetch_summaries(all()).await.unwrap()
}

fn inbox_messages(uid_validity: UidValidity, uids: &[u32]) -> Messages {
    Messages {
        mailbox: "INBOX".into(),
        uid_validity,
        uids: uids.iter().copied().map(uid).collect(),
    }
}

async fn wait_for(
    events: &mut UnboundedReceiver<SyncEvent>,
    wanted: impl Fn(&SyncEvent) -> bool,
) -> SyncEvent {
    let found = async {
        while let Some(event) = events.recv().await {
            if wanted(&event) {
                return event;
            }
        }
        panic!("the watcher stopped");
    };
    tokio::time::timeout(Duration::from_secs(20), found)
        .await
        .expect("no such event within 20 s")
}

fn progress_in(event: &SyncEvent, wanted: &str) -> bool {
    matches!(event, SyncEvent::Progress { mailbox, .. } if mailbox == wanted)
}

async fn watching(
    account: Account,
    store: &mut Store,
    test: impl AsyncFnOnce(&mut UnboundedReceiver<SyncEvent>, &UnboundedSender<Wake>),
) {
    let (sender, mut events) = unbounded_channel();
    let (wake, asked) = unbounded_channel();
    let asked = Mutex::new(asked);
    let mut pacing = Pacing::default();
    let watcher = watch_inbox(
        || login(account),
        tokio::time::sleep,
        || async {
            asked
                .lock()
                .await
                .recv()
                .await
                .expect("the test holds the sender")
        },
        &mut pacing,
        store,
        ACCOUNT,
        move |event| drop(sender.send(event)),
    );
    tokio::select! {
        stopped = watcher => panic!("the watcher stopped: {stopped:?}"),
        () = test(&mut events, &wake) => {}
    }
}

#[tokio::test]
async fn first_sync_stores_every_mailbox_and_message_with_progress_events() {
    if !fresh_fixture() {
        return;
    }
    let mut writer = login(ALICE).await.unwrap();
    writer.select("INBOX").await.unwrap();
    writer
        .store_flags(&[uid(23)], StoreMode::Add, &flagged())
        .await
        .unwrap();
    let mut store = open().store;
    let events = sync(&mut login(ALICE).await.unwrap(), &mut store).await;
    let roles: Vec<(String, Option<MailboxRole>)> = store
        .mailboxes(ACCOUNT)
        .unwrap()
        .into_iter()
        .map(|(_, m)| (m.name, m.role))
        .collect();
    assert_eq!(
        roles,
        [
            ("Archive".into(), Some(MailboxRole::Archive)),
            ("Deleted Items".into(), Some(MailboxRole::Trash)),
            ("Drafts".into(), Some(MailboxRole::Drafts)),
            ("INBOX".into(), Some(MailboxRole::Inbox)),
            ("Junk Mail".into(), Some(MailboxRole::Junk)),
            ("Sent Items".into(), Some(MailboxRole::Sent)),
        ]
    );
    let mut progress: Vec<(String, usize, usize)> = events
        .into_iter()
        .filter_map(|event| match event {
            SyncEvent::HistoryProgress {
                mailbox,
                stored,
                total,
            } => Some((mailbox, stored, total)),
            _ => None,
        })
        .collect();
    progress[1..].sort();
    let seeded = |mailbox: &str, seeded: &str| {
        let count = fixture::seeded(seeded);
        (mailbox.to_owned(), count, count)
    };
    assert_eq!(
        progress,
        [
            seeded("INBOX", "INBOX"),
            seeded("Archive", "Archive"),
            seeded("Sent Items", "Sent"),
        ]
    );
    let stored = at(&store, "INBOX", 23);
    assert_eq!(
        (stored.envelope.subject.as_deref(), stored.flags.flagged),
        (Some("Grüße aus München"), true)
    );
}

fn server_search(store: &Store, query: &str) -> ServerSearch {
    let mailboxes: Vec<Mailbox> = store
        .mailboxes(ACCOUNT)
        .unwrap()
        .into_iter()
        .map(|(_, m)| m)
        .collect();
    ServerSearch::new(ACCOUNT, &Query::parse(query), &mailboxes)
}

#[tokio::test]
async fn server_search_widens_local_results_with_body_matches() {
    if !fresh_fixture() {
        return;
    }
    let mut store = open().store;
    let mut imap = login(ALICE).await.unwrap();
    sync(&mut imap, &mut store).await;
    let mut found = store
        .search(&Query::parse("body:plain"), Order::Relevance, 50)
        .unwrap();
    let local = found.messages.len();
    let hits = server_search(&store, "body:plain")
        .next_page(&mut imap)
        .await
        .unwrap();
    let on_server = hits.len();
    store
        .widen(&Query::parse("body:plain"), &mut found, hits)
        .unwrap();
    let mut subjects: Vec<String> = found
        .messages
        .iter()
        .filter_map(|m| m.envelope.subject.clone())
        .collect();
    subjects.sort();
    assert_eq!(
        (local, on_server, found.server.len(), subjects.first().cloned()),
        (0, found.messages.len(), 0, Some("Plain note 1".to_owned()))
    );
}

async fn change_alices_inbox() {
    let mut writer = login(ALICE).await.unwrap();
    writer.select("INBOX").await.unwrap();
    writer
        .store_flags(&[uid(5)], StoreMode::Add, &flagged())
        .await
        .unwrap();
    let deleted = Flags {
        deleted: true,
        ..Flags::default()
    };
    writer
        .store_flags(&[uid(3), uid(4)], StoreMode::Add, &deleted)
        .await
        .unwrap();
    writer.expunge(&[uid(3), uid(4)]).await.unwrap();
    writer
        .append("INBOX", &message(1), &Flags::default())
        .await
        .unwrap();
}

fn alices_changed_inbox_is_stored(store: &Store) {
    let seeded = u32::try_from(fixture::seeded("INBOX")).unwrap();
    let expected: Vec<u32> = (1..=seeded + 1).filter(|n| ![3, 4].contains(n)).collect();
    let fifth = at(store, "INBOX", 5).flags.flagged;
    assert_eq!((uids(store, "INBOX"), fifth), (expected, true));
}

#[tokio::test]
async fn incremental_sync_stores_new_mail_flag_changes_and_deletions() {
    if !fresh_fixture() {
        return;
    }
    let mut store = open().store;
    let mut imap = login(ALICE).await.unwrap();
    sync(&mut imap, &mut store).await;
    change_alices_inbox().await;
    let events = sync(&mut imap, &mut store).await;
    alices_changed_inbox_is_stored(&store);
    let new_mail = SyncEvent::Progress {
        mailbox: "INBOX".into(),
        done: 1,
        total: 1,
    };
    assert_eq!(events, [new_mail]);

    // What sync asks a server without CONDSTORE instead.
    imap.select("INBOX").await.unwrap();
    let mut listed = imap.list_uids().await.unwrap();
    listed.sort_unstable();
    let flags = imap.fetch_flags(all()).await.unwrap();
    assert_eq!(listed, store.uids(mailbox(&store, "INBOX")).unwrap());
    assert_eq!(flags.len(), listed.len());
    assert!(flags.iter().any(|f| f.uid == uid(5) && f.flags.flagged));
}

fn raw_imap(account: &Account, commands: &[&str]) {
    let mut imap = fixture::Imap::login(account);
    for command in commands {
        let reply = imap.run(command, None).unwrap();
        assert!(reply.status.starts_with("OK"), "{command}: {}", reply.status);
    }
}

#[tokio::test]
async fn new_uid_validity_resyncs_the_mailbox() {
    if !fresh_fixture() {
        return;
    }
    raw_imap(&BOB, &["CREATE Lists"]);
    let mut writer = login(BOB).await.unwrap();
    for n in 1..=2 {
        writer
            .append("Lists", &message(n), &Flags::default())
            .await
            .unwrap();
    }
    let mut store = open().store;
    let mut imap = login(BOB).await.unwrap();
    sync(&mut imap, &mut store).await;
    let before = store.mailboxes(ACCOUNT).unwrap();

    raw_imap(&BOB, &["DELETE Lists", "CREATE Lists"]);
    writer
        .append("Lists", &message(3), &Flags::default())
        .await
        .unwrap();
    sync(&mut imap, &mut store).await;

    let validity = |mailboxes: &[(MailboxId, Mailbox)]| {
        let lists = mailboxes.iter().find(|(_, m)| m.name == "Lists").unwrap();
        lists.1.sync.unwrap().uid_validity
    };
    assert_ne!(validity(&before), validity(&store.mailboxes(ACCOUNT).unwrap()));
    let stored = uids(&store, "Lists");
    let subjects: Vec<String> = stored
        .iter()
        .map(|&n| at(&store, "Lists", n).envelope.subject.unwrap())
        .collect();
    assert_eq!(subjects, ["Load 3"]);
}

#[tokio::test]
async fn idle_on_the_inbox_brings_a_flag_change_and_new_mail() {
    if !fresh_fixture() {
        return;
    }
    let mut writer = login(BOB).await.unwrap();
    writer
        .append("INBOX", &message(1), &Flags::default())
        .await
        .unwrap();
    let mut store = open().store;
    watching(BOB, &mut store, async |events, _| {
        wait_for(events, |e| *e == SyncEvent::Watching).await;
        writer.select("INBOX").await.unwrap();
        writer
            .store_flags(&[uid(1)], StoreMode::Add, &flagged())
            .await
            .unwrap();
        wait_for(events, |e| *e == SyncEvent::Watching).await;
        writer
            .append("INBOX", &message(2), &Flags::default())
            .await
            .unwrap();
        wait_for(events, |e| progress_in(e, "INBOX")).await;
    })
    .await;
    assert_eq!(uids(&store, "INBOX"), [1, 2]);
    assert!(at(&store, "INBOX", 1).flags.flagged);
}

#[tokio::test]
async fn a_woken_watcher_brings_mail_another_session_appended_to_other_mailboxes() {
    if !fresh_fixture() {
        return;
    }
    let mut store = open().store;
    let mut appended = Vec::new();
    watching(ALICE, &mut store, async |events, wake| {
        let mut writer = login(ALICE).await.unwrap();
        for (mailbox, asked) in [
            ("Drafts", Wake::Replay),
            ("Archive", Wake::Mailbox("Archive".into())),
        ] {
            wait_for(events, |e| *e == SyncEvent::Watching).await;
            let uid = writer.append(mailbox, &message(1), &Flags::default()).await;
            appended.push((mailbox, uid.unwrap().unwrap().get()));
            wake.send(asked).unwrap();
            wait_for(events, |e| progress_in(e, mailbox)).await;
        }
    })
    .await;
    for (mailbox, uid) in appended {
        let subject = at(&store, mailbox, uid).envelope.subject;
        assert_eq!(subject.as_deref(), Some("Load 1"), "{mailbox}");
    }
}

#[tokio::test]
async fn offline_actions_replay_in_order_once_the_server_is_back() {
    if !fresh_fixture() {
        return;
    }
    let mut store = open().store;
    sync(&mut login(ALICE).await.unwrap(), &mut store).await;
    let validity = store.mailboxes(ACCOUNT).unwrap();
    let validity = validity
        .iter()
        .find(|(_, m)| m.name == "INBOX")
        .and_then(|(_, m)| m.sync)
        .unwrap()
        .uid_validity;
    let flag = |uids: &[u32]| Action::Flag {
        messages: inbox_messages(validity, uids),
        mode: StoreMode::Add,
        flags: flagged(),
    };
    let draft = message(1);
    let moved = at(&store, "INBOX", 8).id;

    fixture::stop();
    let actions = [
        flag(&[5]),
        flag(&[8]),
        Action::Move {
            messages: inbox_messages(validity, &[8]),
            to: "Archive".into(),
        },
        Action::Delete {
            messages: inbox_messages(validity, &[7]),
        },
        Action::AppendDraft {
            draft: 1,
            message: draft.clone(),
            replaces: Vec::new(),
        },
    ];
    for action in &actions {
        store.queue(ACCOUNT, action).unwrap();
    }
    let offline = login(ALICE).await.map(drop);
    assert!(matches!(offline, Err(Error::Network(_))), "{offline:?}");
    assert!(at(&store, "INBOX", 5).flags.flagged);
    assert!(!uids(&store, "INBOX").iter().any(|n| [7, 8].contains(n)));

    let mut refused = Vec::new();
    watching(ALICE, &mut store, async |events, _| {
        wait_for(events, |e| matches!(e, SyncEvent::Retrying { .. })).await;
        assert!(fixture::start());
        let back = |e: &SyncEvent| matches!(e, SyncEvent::Watching | SyncEvent::Refused { .. });
        while let event @ SyncEvent::Refused { .. } = wait_for(events, back).await {
            refused.push(event);
        }
    })
    .await;
    let archived = store.message(moved).unwrap().unwrap();
    assert_eq!(
        (
            refused,
            store.next_action(ACCOUNT).unwrap(),
            archived.mailbox,
            archived.uid.is_some()
        ),
        (vec![], None, mailbox(&store, "Archive"), true)
    );

    let inbox = on_server(ALICE, "INBOX").await;
    let inbox_uids: Vec<u32> = inbox.iter().map(|s| s.uid.get()).collect();
    assert!(inbox.iter().any(|s| s.uid == uid(5) && s.flags.flagged));
    assert!(!inbox_uids.contains(&7) && !inbox_uids.contains(&8));
    let archive = on_server(ALICE, "Archive").await;
    let moved = archive.last().unwrap();
    assert_eq!(
        (
            archive.len(),
            moved.envelope.message_id.as_deref(),
            moved.flags.flagged
        ),
        (
            fixture::seeded("Archive") + 1,
            Some("<7@corpus.rust-mail.test>"),
            true
        )
    );
    let mut drafts = login(ALICE).await.unwrap();
    drafts.select("Drafts").await.unwrap();
    let saved = drafts.list_uids().await.unwrap();
    let body = drafts.fetch_body_chunk(saved[0], 0, 1 << 20).await.unwrap();
    assert_eq!((saved.len(), body), (1, draft));
}

async fn inbox_validity(store: &Store) -> UidValidity {
    let mailboxes = store.mailboxes(ACCOUNT).unwrap();
    mailboxes
        .iter()
        .find(|(_, m)| m.name == "INBOX")
        .and_then(|(_, m)| m.sync)
        .unwrap()
        .uid_validity
}

#[tokio::test]
async fn trash_and_archive_move_to_the_role_mailboxes_and_trash_from_trash_deletes() {
    if !fresh_fixture() {
        return;
    }
    let mut store = open().store;
    let mut imap = login(ALICE).await.unwrap();
    sync(&mut imap, &mut store).await;
    let validity = inbox_validity(&store).await;
    let trashed = on_server(ALICE, "INBOX").await[0].uid.get();
    let archived = on_server(ALICE, "INBOX").await[1].uid.get();
    let trash_before = on_server(ALICE, "Deleted Items").await.len();
    store
        .queue(
            ACCOUNT,
            &Action::Trash {
                messages: inbox_messages(validity, &[trashed]),
            },
        )
        .unwrap();
    store
        .queue(
            ACCOUNT,
            &Action::Archive {
                messages: inbox_messages(validity, &[archived]),
            },
        )
        .unwrap();
    let done = replay(&mut imap, &mut store, ACCOUNT).await;
    assert_eq!(
        (done.refused.len(), done.stopped, done.moved_to),
        (0, None, vec!["Deleted Items".to_owned(), "Archive".to_owned()])
    );
    let inbox: Vec<u32> = on_server(ALICE, "INBOX")
        .await
        .iter()
        .map(|s| s.uid.get())
        .collect();
    assert!(!inbox.contains(&trashed) && !inbox.contains(&archived));
    assert_eq!(on_server(ALICE, "Deleted Items").await.len(), trash_before + 1);
    assert_eq!(
        on_server(ALICE, "Archive").await.len(),
        fixture::seeded("Archive") + 1
    );

    let mut trash = login(ALICE).await.unwrap();
    let state = trash.select("Deleted Items").await.unwrap();
    let in_trash = on_server(ALICE, "Deleted Items").await.last().unwrap().uid;
    let from_trash = Messages {
        mailbox: "Deleted Items".into(),
        uid_validity: state.uid_validity,
        uids: vec![in_trash],
    };
    store
        .queue(ACCOUNT, &Action::Trash { messages: from_trash })
        .unwrap();
    let done = replay(&mut imap, &mut store, ACCOUNT).await;
    assert_eq!((done.refused.len(), done.stopped), (0, None));
    assert_eq!(on_server(ALICE, "Deleted Items").await.len(), trash_before);
}

#[tokio::test]
async fn action_queued_while_the_watcher_idles_reaches_the_server_once_woken() {
    if !fresh_fixture() {
        return;
    }
    let fixture = open();
    let mut app = Store::open(&fixture.path, &key()).unwrap();
    let mut store = fixture.store;
    watching(ALICE, &mut store, async |events, wake| {
        wait_for(events, |e| *e == SyncEvent::Watching).await;
        let mailboxes = app.mailboxes(ACCOUNT).unwrap();
        let inbox = mailboxes.iter().find(|(_, m)| m.name == "INBOX").unwrap();
        let flag = Action::Flag {
            messages: inbox_messages(inbox.1.sync.unwrap().uid_validity, &[5]),
            mode: StoreMode::Add,
            flags: flagged(),
        };
        app.queue(ACCOUNT, &flag).unwrap();
        wake.send(Wake::Replay).unwrap();
        wait_for(events, |e| *e == SyncEvent::Watching).await;
    })
    .await;
    let inbox = on_server(ALICE, "INBOX").await;
    assert!(inbox.iter().any(|s| s.uid == uid(5) && s.flags.flagged));
}

fn proc_status_kib(field: &str) -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = status.lines().find(|l| l.starts_with(field)).unwrap();
    line.split_whitespace().nth(1).unwrap().parse().unwrap()
}

fn reply(conn: &mut fixture::Connection, tag: &str) -> String {
    loop {
        let line = conn.line().unwrap();
        if let Some(status) = line.strip_prefix(tag) {
            return status.trim().to_owned();
        }
    }
}

/// Appends `messages` to the INBOX of `account` in one MULTIAPPEND (RFC 3502) with LITERAL+
/// (RFC 7888) literals: the fixture refuses thousands of separate APPENDs a minute.
fn multiappend(account: &Account, messages: impl Iterator<Item = Vec<u8>>) {
    let mut conn = fixture::Connection::open(fixture::IMAPS_PORT).unwrap();
    conn.line().unwrap();
    conn.send(&format!("a LOGIN \"{}\" \"{}\"", account.email, account.password))
        .unwrap();
    assert!(reply(&mut conn, "a ").starts_with("OK"));
    let mut command = b"b APPEND INBOX".to_vec();
    for message in messages {
        command.extend(format!(" {{{}+}}\r\n", message.len()).as_bytes());
        command.extend(message);
    }
    command.extend(b"\r\n");
    conn.write(&command).unwrap();
    let status = reply(&mut conn, "b ");
    assert!(status.starts_with("OK"), "{status}");
}

#[tokio::test]
async fn perf_inbox_mail_arrives_within_5_s_during_a_10000_message_first_sync() {
    const HISTORY: usize = 10_000;
    if !fresh_fixture() {
        return;
    }
    multiappend(&BOB, (0..HISTORY).map(message));
    let mut store = open().store;
    let mut backfilled = 0;
    let mut waited = Duration::MAX;
    watching(BOB, &mut store, async |events, _| {
        let progress =
            |e: &SyncEvent| matches!(e, SyncEvent::Progress { .. } | SyncEvent::HistoryProgress { .. });
        wait_for(events, progress).await;
        let mut writer = login(BOB).await.unwrap();
        writer
            .append("INBOX", &message(HISTORY), &Flags::default())
            .await
            .unwrap();
        let delivered = Instant::now();
        while let SyncEvent::HistoryProgress { stored, .. } = wait_for(events, progress).await {
            backfilled = stored;
        }
        waited = delivered.elapsed();
    })
    .await;
    assert!(
        waited < Duration::from_secs(5) && backfilled < HISTORY,
        "new mail took {waited:?}, after {backfilled} of {HISTORY} history messages"
    );
}

#[tokio::test]
#[allow(clippy::print_stderr)] // guard: the test reports its measured growth
async fn syncing_2000_messages_grows_peak_rss_by_less_than_50_mb() {
    if !fresh_fixture() {
        return;
    }
    multiappend(&BOB, (0..2000).map(message));
    let mut store = open().store;
    let mut imap = login(BOB).await.unwrap();

    // Writing 5 resets VmHWM to the current RSS (proc(5), /proc/pid/clear_refs).
    std::fs::write("/proc/self/clear_refs", "5").unwrap();
    let baseline = proc_status_kib("VmRSS:");
    sync(&mut imap, &mut store).await;
    let peak = proc_status_kib("VmHWM:");

    let newest_first = at(&store, "INBOX", 2000).id < at(&store, "INBOX", 1).id;
    assert_eq!((uids(&store, "INBOX").len(), newest_first), (2000, true));
    let growth_kib = peak.saturating_sub(baseline);
    eprintln!("2000 messages: peak RSS grew {growth_kib} KiB");
    assert!(growth_kib < 50 * 1024, "peak RSS grew {growth_kib} KiB");
}

async fn fetch_all_bodies(imap: &mut impl ImapSession, store: &mut Store) -> Vec<SyncEvent> {
    let mut events = Vec::new();
    let budget = ByteBudget::new(16 * 1024 * 1024);
    fetch_bodies(imap, store, &budget, ACCOUNT, SystemTime::now(), |e| {
        events.push(e);
    })
    .await
    .unwrap();
    events
}

#[tokio::test]
async fn background_fetch_stores_every_body_whole() {
    if !fresh_fixture() {
        return;
    }
    let mut store = open().store;
    let mut imap = login(ALICE).await.unwrap();
    sync(&mut imap, &mut store).await;
    let events = fetch_all_bodies(&mut imap, &mut store).await;
    let missing: usize = ["INBOX", "Archive", "Sent Items"]
        .iter()
        .map(|name| {
            store
                .bodies_wanted(mailbox(&store, name), SystemTime::now(), 100)
                .unwrap()
                .len()
        })
        .sum();
    let pgp = store.source(at(&store, "INBOX", 27).id).unwrap();
    assert_eq!(
        (events, missing, pgp),
        (Vec::new(), 0, Some(corpus("INBOX/27-pgp.eml")))
    );
}

/// Over 2 MiB: a text and an HTML alternative, then a 3 MiB attachment.
fn large_report() -> Vec<u8> {
    let attachment = "QVRUQUNIRUQ=\r\n".repeat(3 * 1024 * 1024 / 14);
    format!(
        "From: Load <load@rust-mail.test>\r\nTo: Bob <bob@rust-mail.test>\r\nSubject: Large report\r\n\
         Message-ID: <large@rust-mail.test>\r\nMIME-Version: 1.0\r\n\
         Content-Type: multipart/mixed; boundary=\"outer\"\r\n\r\n\
         --outer\r\nContent-Type: multipart/alternative; boundary=\"inner\"\r\n\r\n\
         --inner\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nThe pelican report.\r\n\
         --inner\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<p>The pelican report.</p>\r\n\
         --inner--\r\n\
         --outer\r\nContent-Type: application/octet-stream; name=\"data.bin\"\r\n\
         Content-Disposition: attachment; filename=\"data.bin\"\r\n\
         Content-Transfer-Encoding: base64\r\n\r\n{attachment}--outer--\r\n"
    )
    .into_bytes()
}

#[tokio::test]
async fn large_message_is_fetched_without_its_attachment_until_its_source_is_asked_for() {
    if !fresh_fixture() {
        return;
    }
    let mut imap = login(BOB).await.unwrap();
    imap.append("INBOX", &large_report(), &Flags::default())
        .await
        .unwrap();
    let mut store = open().store;
    sync(&mut imap, &mut store).await;
    fetch_all_bodies(&mut imap, &mut store).await;
    let id = at(&store, "INBOX", 1).id;
    let readable = store.body(id).unwrap().unwrap();
    let parsed = mail_mime::parse(&readable);
    let read = (
        parsed.text.as_deref().map(str::trim),
        parsed.html.is_some(),
        readable.len() < 4096,
        store.source(id).unwrap().is_none(),
    );
    let source = fetch_source(&mut imap, &mut store, id).await.unwrap();
    assert_eq!(
        (read, source == large_report()),
        ((Some("The pelican report."), true, true, true), true)
    );
}

fn message_ids(summaries: &[MessageSummary]) -> Vec<Option<String>> {
    let mut ids: Vec<_> = summaries.iter().map(|s| s.envelope.message_id.clone()).collect();
    ids.sort();
    ids
}

#[tokio::test]
async fn archive_undone_before_and_after_the_fixture_made_it_leaves_both_mailboxes_as_they_were() {
    if !fresh_fixture() {
        return;
    }
    let mut store = open().store;
    sync(&mut login(ALICE).await.unwrap(), &mut store).await;
    let validity = store.mailboxes(ACCOUNT).unwrap();
    let validity = validity
        .iter()
        .find(|(_, m)| m.name == "INBOX")
        .and_then(|(_, m)| m.sync)
        .unwrap()
        .uid_validity;
    let archive = Action::Move {
        messages: inbox_messages(validity, &[8]),
        to: "Archive".into(),
    };
    let (inbox, archived) = (on_server(ALICE, "INBOX").await, on_server(ALICE, "Archive").await);

    let undo = store.queue(ACCOUNT, &archive).unwrap();
    store.undo(&undo).unwrap();
    let before = replay(&mut login(ALICE).await.unwrap(), &mut store, ACCOUNT).await;
    let untouched = (on_server(ALICE, "INBOX").await, on_server(ALICE, "Archive").await);

    let undo = store.queue(ACCOUNT, &archive).unwrap();
    replay(&mut login(ALICE).await.unwrap(), &mut store, ACCOUNT).await;
    let made = message_ids(&on_server(ALICE, "Archive").await).len();
    store.undo(&undo).unwrap();
    let after = replay(&mut login(ALICE).await.unwrap(), &mut store, ACCOUNT).await;
    assert_eq!(
        (
            (before.refused, untouched),
            made,
            after.refused,
            message_ids(&on_server(ALICE, "INBOX").await),
            message_ids(&on_server(ALICE, "Archive").await),
        ),
        (
            (vec![], (inbox.clone(), archived.clone())),
            archived.len() + 1,
            vec![],
            message_ids(&inbox),
            message_ids(&archived),
        )
    );
}
