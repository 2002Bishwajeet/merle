//! `imap::Session` against the local Stalwart fixture (scripts/fixture/). Each test resets the
//! server, so nextest runs them one at a time (`.config/nextest.toml`).

use std::future::pending;
use std::time::{Duration, Instant};

use engine::{
    AccountId, BodyPart, Credential, Error, Flags, Identities, Identity, IdleEvent, ImapSession, MailboxRole,
    PartBytes, Section, SmtpServer, StoreMode, SyncState, TlsMode, Uid, UidRange,
};
use fixture::Account;
use imap::Session;

fn uid(n: u32) -> Uid {
    Uid::new(n).unwrap()
}

fn range(first: u32, last: u32) -> UidRange {
    UidRange::new(uid(first), uid(last)).unwrap()
}

fn flagged() -> Flags {
    Flags {
        flagged: true,
        ..Flags::default()
    }
}

fn deleted() -> Flags {
    Flags {
        deleted: true,
        ..Flags::default()
    }
}

/// Starts and resets the fixture; `false` (test skipped) without podman.
fn fresh_fixture() -> bool {
    if !fixture::start() {
        return false;
    }
    fixture::reset();
    true
}

async fn connect() -> Session {
    Session::connect(fixture::HOST, fixture::IMAPS_PORT, fixture::tls_config())
        .await
        .unwrap()
}

async fn login(account: Account) -> Session {
    let mut session = connect().await;
    session.login(account.email, account.password).await.unwrap();
    session
}

async fn inbox(account: Account) -> (Session, SyncState) {
    let mut session = login(account).await;
    let state = session.select("INBOX").await.unwrap();
    (session, state)
}

fn corpus(path: &str) -> Vec<u8> {
    std::fs::read(fixture::scripts().join("corpus").join(path)).unwrap()
}

fn message(n: usize) -> Vec<u8> {
    format!(
        "From: Load <load@rust-mail.test>\r\nTo: Bob <bob@rust-mail.test>\r\n\
         Subject: Load {n}\r\nMessage-ID: <load-{n}@rust-mail.test>\r\n\r\nBody {n}\r\n"
    )
    .into_bytes()
}

/// `VmHWM` or `VmRSS` from /proc/self/status, in KiB.
fn proc_status_kib(field: &str) -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = status.lines().find(|l| l.starts_with(field)).unwrap();
    line.split_whitespace().nth(1).unwrap().parse().unwrap()
}

fn account(tls: TlsMode) -> engine::Account {
    engine::Account {
        id: AccountId(1),
        name: None,
        protocol: engine::Protocol::Imap,
        host: fixture::HOST.into(),
        port: fixture::IMAPS_PORT,
        tls,
        username: fixture::ALICE.email.into(),
        smtp: SmtpServer::named_like(fixture::HOST, fixture::ALICE.email),
        identities: Identities::new(Identity {
            name: None,
            email: fixture::ALICE.email.into(),
            reply_to: None,
            signature: String::new(),
        }),
        oauth: None,
    }
}

fn password(password: &str) -> Credential {
    Credential::Password(password.into())
}

const SIGN_IN: Duration = Duration::from_secs(10);

#[tokio::test]
async fn sign_in_tells_a_wrong_password_and_an_unknown_certificate_apart() {
    if !fresh_fixture() {
        return;
    }
    let sign_in = async |secret: &str, tls| {
        imap::sign_in(&account(TlsMode::Implicit), &password(secret), tls, SIGN_IN).await
    };
    let right = fixture::ALICE.password;
    let mut session = sign_in(right, fixture::tls_config()).await.unwrap();
    assert!(!session.list_mailboxes().await.unwrap().is_empty());

    let wrong = sign_in("wrong", fixture::tls_config()).await;
    assert!(matches!(wrong, Err(Error::Auth(_))), "{:?}", wrong.err());
    let unknown = sign_in(right, imap::web_tls()).await;
    assert!(
        matches!(unknown, Err(Error::Certificate(_))),
        "{:?}",
        unknown.err()
    );
}

#[tokio::test]
async fn sign_in_refuses_a_tls_mode_it_does_not_support() {
    for tls in [TlsMode::StartTls, TlsMode::Plain] {
        let result = imap::sign_in(
            &account(tls),
            &password(fixture::ALICE.password),
            fixture::tls_config(),
            SIGN_IN,
        )
        .await;
        assert!(
            matches!(result, Err(Error::Network(_))),
            "{tls:?}: {:?}",
            result.err()
        );
    }
}

#[tokio::test]
async fn sign_in_to_a_server_that_never_answers_times_out() {
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let server = engine::Account {
        host: "127.0.0.1".into(),
        port: silent.local_addr().unwrap().port(),
        ..account(TlsMode::Implicit)
    };
    let result = imap::sign_in(
        &server,
        &password(fixture::ALICE.password),
        fixture::tls_config(),
        Duration::from_millis(100),
    )
    .await;
    assert_eq!(
        result.err(),
        Some(Error::Network("no answer within 100ms".into()))
    );
}

#[tokio::test]
async fn mailboxes_report_their_role_and_state_and_a_missing_one_is_not_found() {
    if !fresh_fixture() {
        return;
    }
    let mut session = login(fixture::ALICE).await;
    let mut roles: Vec<(String, Option<MailboxRole>)> = session
        .list_mailboxes()
        .await
        .unwrap()
        .into_iter()
        .map(|m| (m.name, m.role))
        .collect();
    roles.sort_by(|a, b| a.0.cmp(&b.0));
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

    let status = session.status("Archive").await.unwrap();
    assert_eq!(status, session.select("Archive").await.unwrap());
    let state = session.select("INBOX").await.unwrap();
    let seeded = u32::try_from(fixture::seeded("INBOX")).unwrap();
    assert_eq!(
        (
            state.message_count,
            state.uid_next.get(),
            state.highest_modseq.is_some()
        ),
        (seeded, seeded + 1, true)
    );

    for missing in [session.status("Nope").await, session.select("Nope").await] {
        assert!(matches!(missing, Err(Error::NotFound(_))), "{missing:?}");
    }
}

#[tokio::test]
async fn fetch_summaries_returns_envelopes_for_a_uid_range() {
    if !fresh_fixture() {
        return;
    }
    let (mut session, _) = inbox(fixture::ALICE).await;
    let summaries = session.fetch_summaries(range(23, 29)).await.unwrap();
    let uids: Vec<u32> = summaries.iter().map(|s| s.uid.get()).collect();
    assert_eq!(uids, (23..=29).collect::<Vec<_>>());
    let first = &summaries[0].envelope;
    assert_eq!(first.subject.as_deref(), Some("Grüße aus München"));
    assert_eq!(first.from[0].name.as_deref(), Some("Dave Müller"));
    assert!(first.date.is_some());
    assert_eq!(
        summaries[6].envelope.references,
        ["<30@corpus.rust-mail.test>", "<31@corpus.rust-mail.test>"]
    );
    assert!(summaries.iter().all(|s| s.modseq.is_some()));
}

#[tokio::test]
async fn flags_are_added_replaced_and_removed_and_a_change_is_listed_since_its_modseq() {
    if !fresh_fixture() {
        return;
    }
    let (mut session, state) = inbox(fixture::ALICE).await;
    let before = state.highest_modseq.unwrap();
    session
        .store_flags(&[uid(5)], StoreMode::Add, &flagged())
        .await
        .unwrap();
    let updates = session.fetch_flags_changed_since(before).await.unwrap();
    assert_eq!(updates.len(), 1, "{updates:?}");
    assert_eq!(updates[0].uid, uid(5));
    assert!(updates[0].flags.flagged);
    assert!(updates[0].modseq > Some(before));

    let work = Flags {
        flagged: true,
        keywords: vec!["$Work".into()],
        ..Flags::default()
    };
    session
        .store_flags(&[uid(1), uid(2)], StoreMode::Replace, &work)
        .await
        .unwrap();
    session
        .store_flags(&[uid(2)], StoreMode::Remove, &flagged())
        .await
        .unwrap();
    let flags: Vec<Flags> = session
        .fetch_summaries(range(1, 2))
        .await
        .unwrap()
        .into_iter()
        .map(|s| {
            let mut flags = s.flags;
            // Stalwart sets $hasnoattachment itself and keeps it through a FLAGS replace.
            flags.keywords.retain(|k| k != "$hasnoattachment");
            flags
        })
        .collect();
    let keyword_only = Flags {
        keywords: vec!["$Work".into()],
        ..Flags::default()
    };
    assert_eq!(flags, [work, keyword_only]);
}

/// Part 3 of message 22, fetched 16 bytes at a time as `bytes`.
async fn streamed_part(session: &mut Session, bytes: PartBytes) -> Vec<u8> {
    let mut body = Vec::new();
    loop {
        let offset = u64::try_from(body.len()).unwrap();
        let chunk = session
            .fetch_part_chunk(uid(22), &[3], offset, 16, bytes)
            .await
            .unwrap();
        let last = chunk.len() < 16;
        body.extend_from_slice(&chunk);
        if last {
            return body;
        }
    }
}

#[tokio::test]
async fn a_message_and_its_parts_stream_in_chunks_that_add_up() {
    if !fresh_fixture() {
        return;
    }
    let (mut session, _) = inbox(fixture::ALICE).await;
    const CHUNK: u32 = 256;
    let mut body = Vec::new();
    let mut chunks = 0;
    loop {
        let offset = u64::try_from(body.len()).unwrap();
        let chunk = session.fetch_body_chunk(uid(22), offset, CHUNK).await.unwrap();
        assert!(chunk.len() <= CHUNK as usize);
        let last = chunk.len() < CHUNK as usize;
        body.extend_from_slice(&chunk);
        chunks += 1;
        if last {
            break;
        }
    }
    assert!(chunks > 1);
    let raw = corpus("INBOX/22-attachments.eml");
    assert_eq!(body, raw);

    let whole = session
        .fetch_sections(&[uid(22)], &[Section::Part(vec![3])])
        .await
        .unwrap()
        .remove(0)
        .1
        .remove(0);
    let part = streamed_part(&mut session, PartBytes::Encoded).await;
    assert!(whole.len() > 16 && part == whole, "{part:?} {whole:?}");

    if !session.can_decode() {
        return;
    }
    let message = mail_parser::MessageParser::new().parse(&raw).unwrap();
    let decoded = message
        .root_part()
        .children()
        .nth(2)
        .unwrap()
        .decoded()
        .into_owned();
    let part = streamed_part(&mut session, PartBytes::Decoded).await;
    assert!(decoded.len() > 16 && part == decoded, "{part:?} {decoded:?}");
}

fn part(content_type: &str, attachment: bool) -> (String, bool) {
    (content_type.to_owned(), attachment)
}

#[tokio::test]
async fn bodystructure_lists_the_size_the_parts_and_the_attachments() {
    if !fresh_fixture() {
        return;
    }
    let (mut session, _) = inbox(fixture::ALICE).await;
    let structures = session.fetch_structures(&[uid(21), uid(22)]).await.unwrap();
    let sizes: Vec<(u32, u64)> = structures.iter().map(|s| (s.uid.get(), s.size)).collect();
    let expected = |n: u32, name: &str| (n, corpus(&format!("INBOX/{name}")).len() as u64);
    assert_eq!(
        sizes,
        [
            expected(21, "21-attachments.eml"),
            expected(22, "22-attachments.eml")
        ]
    );
    let leaves: Vec<(String, bool)> = structures[1]
        .body
        .parts
        .iter()
        .map(|p: &BodyPart| (p.content_type.clone(), p.attachment))
        .collect();
    assert_eq!(
        (structures[1].body.content_type.as_str(), leaves),
        (
            "multipart/mixed",
            vec![
                part("text/plain", false),
                part("text/plain", true),
                part("application/pdf", true)
            ]
        )
    );
}

#[tokio::test]
async fn sections_come_back_in_the_order_asked_and_whole_messages_in_one_fetch() {
    if !fresh_fixture() {
        return;
    }
    let (mut session, _) = inbox(fixture::ALICE).await;
    let sections = [Section::Part(vec![1]), Section::Mime(vec![1]), Section::Header];
    let fetched = session.fetch_sections(&[uid(22)], &sections).await.unwrap();
    let (fetched_uid, parts) = &fetched[0];
    let parts: Vec<String> = parts
        .iter()
        .map(|p| String::from_utf8_lossy(p).into_owned())
        .collect();
    assert_eq!(
        (
            *fetched_uid,
            parts[0].trim(),
            parts[1].starts_with("Content-Type: text/plain"),
            parts[2].contains("Subject: Meeting invite and notes"),
        ),
        (uid(22), "See attached.", true, true),
        "{parts:?}"
    );

    let mut fetched = session
        .fetch_sections(&[uid(1), uid(22)], &[Section::Full])
        .await
        .unwrap();
    fetched.sort_unstable();
    let expected = [
        (uid(1), vec![corpus("INBOX/01-plain.eml")]),
        (uid(22), vec![corpus("INBOX/22-attachments.eml")]),
    ];
    assert_eq!(fetched, expected);

    let missing = session.fetch_body_chunk(uid(999), 0, 64).await;
    assert!(matches!(missing, Err(Error::NotFound(_))), "{missing:?}");
}

#[tokio::test]
async fn move_takes_messages_out_of_the_mailbox_into_a_new_one() {
    if !fresh_fixture() {
        return;
    }
    let (mut session, _) = inbox(fixture::ALICE).await;
    session.create_mailbox("Receipts").await.unwrap();
    session
        .move_messages(&[uid(1), uid(2)], "Receipts")
        .await
        .unwrap();
    let left = session.list_uids().await.unwrap();
    let receipts = session.select("Receipts").await.unwrap();
    assert_eq!((left.first().copied(), receipts.message_count), (Some(uid(3)), 2));
}

#[tokio::test]
async fn folders_are_created_renamed_and_deleted() {
    if !fresh_fixture() {
        return;
    }
    let mut session = login(fixture::ALICE).await;
    let names = |mut session: Session| async move {
        let mut names: Vec<String> = session
            .list_mailboxes()
            .await
            .unwrap()
            .into_iter()
            .map(|m| m.name)
            .collect();
        names.sort();
        names
    };
    session.create_mailbox("Re\u{e7}us 2024").await.unwrap();
    assert!(
        names(login(fixture::ALICE).await)
            .await
            .contains(&"Re\u{e7}us 2024".to_owned())
    );
    let refused = session.create_mailbox("Re\u{e7}us 2024").await;
    assert!(refused.is_err(), "{refused:?}");

    session
        .append("Re\u{e7}us 2024", &message(1), &flagged())
        .await
        .unwrap();
    let before = session.select("Re\u{e7}us 2024").await.unwrap();
    session.rename_mailbox("Re\u{e7}us 2024", "Bills").await.unwrap();
    let after = session.select("Bills").await.unwrap();
    assert_eq!(
        (
            before.uid_validity,
            before.message_count,
            session.list_uids().await.unwrap()
        ),
        (after.uid_validity, after.message_count, vec![uid(1)])
    );
    let listed = names(login(fixture::ALICE).await).await;
    assert!(listed.contains(&"Bills".to_owned()) && !listed.contains(&"Re\u{e7}us 2024".to_owned()));

    session.delete_mailbox("Bills").await.unwrap();
    assert!(
        !names(login(fixture::ALICE).await)
            .await
            .contains(&"Bills".to_owned())
    );
}

#[tokio::test]
async fn expunge_removes_only_the_named_deleted_messages() {
    if !fresh_fixture() {
        return;
    }
    let (mut session, _) = inbox(fixture::ALICE).await;
    session
        .store_flags(&[uid(1), uid(2)], StoreMode::Add, &deleted())
        .await
        .unwrap();
    session.expunge(&[uid(1)]).await.unwrap();
    let uids = session.list_uids().await.unwrap();
    assert_eq!(&uids[..2], [uid(2), uid(3)]);
}

#[tokio::test]
async fn append_reports_the_new_uid() {
    if !fresh_fixture() {
        return;
    }
    let mut session = login(fixture::BOB).await;
    let appended = session.append("INBOX", &message(1), &flagged()).await.unwrap();
    let state = session.select("INBOX").await.unwrap();
    let summary = session
        .fetch_summaries(range(1, state.uid_next.get()))
        .await
        .unwrap();
    assert_eq!(appended, Some(summary[0].uid));
    assert!(summary[0].flags.flagged);
}

#[tokio::test]
async fn qresync_reports_vanished_uids_on_reconnect_after_a_delete() {
    if !fresh_fixture() {
        return;
    }
    let (_, before) = inbox(fixture::ALICE).await;

    let (mut other, _) = inbox(fixture::ALICE).await;
    other
        .store_flags(&[uid(3), uid(4)], StoreMode::Add, &deleted())
        .await
        .unwrap();
    other.expunge(&[uid(3), uid(4)]).await.unwrap();

    let mut reconnected = login(fixture::ALICE).await;
    let (after, vanished) = reconnected
        .select_qresync("INBOX", before.uid_validity, before.highest_modseq.unwrap())
        .await
        .unwrap();
    assert_eq!(vanished, Some(vec![range(3, 4)]));
    assert_eq!(after.message_count, before.message_count - 2);
}

#[tokio::test]
async fn idle_after_select_qresync_times_out_and_does_not_report_its_own_answer() {
    if !fresh_fixture() {
        return;
    }
    let (_, before) = inbox(fixture::BOB).await;
    let mut session = login(fixture::BOB).await;
    let (state, _) = session
        .select_qresync("INBOX", before.uid_validity, before.highest_modseq.unwrap())
        .await
        .unwrap();
    assert_eq!(state.message_count, before.message_count);
    let event = session.idle(Duration::from_millis(200), pending()).await.unwrap();
    assert_eq!(event, IdleEvent::TimedOut);
    assert!(session.list_uids().await.unwrap().is_empty());
}

#[tokio::test]
async fn idle_wakes_within_two_seconds_of_an_append_by_another_session() {
    if !fresh_fixture() {
        return;
    }
    let (mut watcher, _) = inbox(fixture::BOB).await;
    let mut writer = login(fixture::BOB).await;

    let append = async {
        tokio::time::sleep(Duration::from_millis(200)).await;
        writer
            .append("INBOX", &message(1), &Flags::default())
            .await
            .unwrap();
        Instant::now()
    };
    let idle = async {
        let event = watcher.idle(Duration::from_secs(10), pending()).await.unwrap();
        (event, Instant::now())
    };
    let (appended_at, (event, woke_at)) = tokio::join!(append, idle);

    assert_eq!(event, IdleEvent::Changed);
    let latency = woke_at.saturating_duration_since(appended_at);
    eprintln!("IDLE woke {latency:?} after the append");
    assert!(
        latency < Duration::from_secs(2),
        "woke {latency:?} after the append"
    );
    assert_eq!(watcher.list_uids().await.unwrap().len(), 1);
}

#[tokio::test]
async fn idle_reports_an_append_announced_during_an_earlier_command() {
    if !fresh_fixture() {
        return;
    }
    let (mut watcher, state) = inbox(fixture::BOB).await;
    let mut writer = login(fixture::BOB).await;
    writer
        .append("INBOX", &message(1), &Flags::default())
        .await
        .unwrap();
    watcher
        .fetch_flags_changed_since(state.highest_modseq.unwrap())
        .await
        .unwrap();

    let started = Instant::now();
    let event = watcher.idle(Duration::from_secs(10), pending()).await.unwrap();
    assert_eq!(event, IdleEvent::Changed);
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn fetching_1000_envelopes_grows_peak_rss_by_less_than_20_mb() {
    if !fresh_fixture() {
        return;
    }
    let mut writer = login(fixture::BOB).await;
    for n in 0..1000 {
        writer
            .append("INBOX", &message(n), &Flags::default())
            .await
            .unwrap();
    }
    let (mut session, state) = inbox(fixture::BOB).await;

    // Writing 5 resets VmHWM to the current RSS (proc(5), /proc/pid/clear_refs).
    std::fs::write("/proc/self/clear_refs", "5").unwrap();
    let baseline = proc_status_kib("VmRSS:");
    let summaries = session
        .fetch_summaries(range(1, state.uid_next.get() - 1))
        .await
        .unwrap();
    let peak = proc_status_kib("VmHWM:");

    assert_eq!(summaries.len(), 1000);
    let growth_kib = peak.saturating_sub(baseline);
    eprintln!("1000 envelopes: peak RSS grew {growth_kib} KiB");
    assert!(growth_kib < 20 * 1024, "peak RSS grew {growth_kib} KiB");
}
