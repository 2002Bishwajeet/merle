//! An account added on the phone against the local mail fixture (scripts/fixture/). Each test resets the
//! server, so nextest runs them one at a time (`.config/nextest.toml`).

use std::sync::Arc;
use std::time::{Duration, Instant};

use engine::Acceptance;
use fixture::{ALICE, BOB};
use mail_pgp::testing::TestKey;
use mail_service::openpgp::Keys;
use mail_store::{Key, Store};
use mobile_core::{
    Body, FileDownload, FolderRole, InboxRule, InvitationAnswer, Look, MailError, MailStore, Mark, Matches,
    OpenedMessage, Operator, RichText, RuleCondition, RuleDeed, RulePart, Servers, SyncNews, SyncWatcher,
    Syncing, ThreadSummary, Writing, typed_people,
};
use tempfile::TempDir;

fn servers(port: u16) -> Servers {
    Servers {
        imap_host: fixture::HOST.to_owned(),
        imap_port: port,
        username: ALICE.email.to_owned(),
        smtp_host: fixture::HOST.to_owned(),
        smtp_port: fixture::SMTPS_PORT,
        smtp_starttls: false,
        smtp_username: ALICE.email.to_owned(),
    }
}

fn empty() -> (TempDir, MailStore) {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join("mail.db");
    let store = MailStore::open(&path.to_string_lossy(), vec![0x11; 32]).unwrap();
    (directory, store)
}

fn fresh_fixture() -> bool {
    let started = fixture::start();
    if started {
        fixture::reset();
    }
    started
}

#[test]
fn an_account_syncs_into_an_empty_store_and_its_mail_opens() {
    if !fresh_fixture() {
        return;
    }
    let (_directory, store) = empty();
    let account = store
        .add_account(ALICE.email, ALICE.password, servers(fixture::IMAPS_PORT))
        .unwrap();
    store.sync(account, ALICE.password).unwrap();

    let folders = store.folders().unwrap();
    let held = |role| {
        let folder = folders.iter().find(|folder| folder.role == role).unwrap();
        let ids: Vec<u64> = store
            .conversations(folder.id, None)
            .unwrap()
            .iter()
            .map(|listed| listed.id)
            .collect();
        let rows = store.threads(folder.id, ids).unwrap();
        (folder.id, rows)
    };
    let (inbox, rows) = held(FolderRole::Inbox);
    let messages = rows.iter().map(|row| row.messages).sum::<u64>();
    assert_eq!(messages, u64::try_from(fixture::seeded("INBOX")).unwrap());
    let archived = held(FolderRole::Archive)
        .1
        .iter()
        .map(|row| row.messages)
        .sum::<u64>();
    assert_eq!(archived, u64::try_from(fixture::seeded("Archive")).unwrap());

    // Every email opens once it is downloaded, HTML among them.
    let mut pages = 0;
    for row in &rows {
        for message in store.conversation(inbox, row.id).unwrap().messages {
            if store.open_message(message.id, false).unwrap().body == Body::NotDownloaded {
                store
                    .download(message.id, Some(ALICE.password.to_owned()))
                    .unwrap();
            }
            match store.open_message(message.id, false).unwrap().body {
                Body::NotDownloaded => panic!("{message:?} isn't downloaded"),
                Body::Html { .. } => pages += 1,
                _ => {}
            }
        }
    }
    assert!(pages > 5);

    // What was done on the phone reaches the server with the next sync: a second phone sees it.
    store.archive(inbox, rows[0].id).unwrap();
    store.set_starred(inbox, rows[1].id, true).unwrap();
    store.sync(account, ALICE.password).unwrap();
    let (_second, other) = empty();
    let account = other
        .add_account(ALICE.email, ALICE.password, servers(fixture::IMAPS_PORT))
        .unwrap();
    other.sync(account, ALICE.password).unwrap();
    let inbox = other
        .folders()
        .unwrap()
        .into_iter()
        .find(|folder| folder.role == FolderRole::Inbox)
        .unwrap()
        .id;
    let ids = other
        .conversations(inbox, None)
        .unwrap()
        .iter()
        .map(|listed| listed.id)
        .collect();
    let there = other.threads(inbox, ids).unwrap();
    assert!(there.iter().all(|row| row.subject != rows[0].subject));
    assert!(
        there
            .iter()
            .any(|row| row.subject == rows[1].subject && row.starred)
    );
}

#[test]
fn an_account_that_cannot_sign_in_says_why_and_is_not_kept() {
    if !fresh_fixture() {
        return;
    }
    let (_directory, store) = empty();
    let refused = store.add_account(ALICE.email, BOB.password, servers(fixture::IMAPS_PORT));
    assert!(
        matches!(refused, Err(MailError::SignInRefused { .. })),
        "{refused:?}"
    );
    let closed = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let away = store.add_account(ALICE.email, ALICE.password, servers(closed));
    assert!(
        matches!(&away, Err(MailError::Unreachable { port, .. }) if *port == closed),
        "{away:?}"
    );
    // By this name it gets no exception for the certificate it signed itself.
    let fixture = servers(fixture::IMAPS_PORT);
    let name = "localhost".to_owned();
    let imap = Servers {
        imap_host: name.clone(),
        ..fixture.clone()
    };
    let smtp = Servers {
        smtp_host: name,
        ..fixture
    };
    for untrusted in [imap, smtp] {
        let stopped = store.add_account(ALICE.email, ALICE.password, untrusted);
        assert!(
            matches!(&stopped, Err(MailError::Untrusted { host }) if host == "localhost"),
            "{stopped:?}"
        );
    }
    assert!(store.accounts().unwrap().is_empty());

    let account = store
        .add_account(ALICE.email, ALICE.password, servers(fixture::IMAPS_PORT))
        .unwrap();
    // Adding it again signs in anew and keeps the one account, which sends from the address typed now.
    let again = store.add_account(
        "alias@rust-mail.test",
        ALICE.password,
        servers(fixture::IMAPS_PORT),
    );
    assert_eq!(again.unwrap(), account);
    let accounts = store.accounts().unwrap();
    let sends_from: Vec<_> = accounts.iter().map(|account| &account.person.email).collect();
    assert_eq!(sends_from, ["alias@rust-mail.test"]);
    let refused = store.sign_in_again(account, BOB.password);
    assert!(
        matches!(refused, Err(MailError::SignInRefused { .. })),
        "{refused:?}"
    );
    store.sign_in_again(account, ALICE.password).unwrap();
    let refused = store.sync(account, BOB.password);
    assert!(
        matches!(refused, Err(MailError::SignInRefused { .. })),
        "{refused:?}"
    );
}

#[test]
fn a_search_adds_what_only_the_server_has_and_it_opens_once_synced() {
    if !fresh_fixture() {
        return;
    }
    let (_directory, store) = empty();
    let store = Arc::new(store);
    let account = store
        .add_account(ALICE.email, ALICE.password, servers(fixture::IMAPS_PORT))
        .unwrap();
    store.sync(account, ALICE.password).unwrap();
    let letter = "From: Bob <bob@rust-mail.test>\r\nTo: Alice <alice@rust-mail.test>\r\nSubject: Birds\r\n\
                  Message-ID: <birds@rust-mail.test>\r\n\r\nA quetzal, at last\r\n";
    fixture::Imap::login(&ALICE)
        .run(
            &format!("APPEND Archive {{{}}}", letter.len()),
            Some(letter.as_bytes()),
        )
        .unwrap();

    let search = store.clone().search("quetzal", None).unwrap().unwrap();
    let waiting = search.results();
    assert_eq!((waiting.ids.len(), &*waiting.unfinished), (0, &[account][..]));
    let refused = search.ask_server(account, Some(BOB.password.to_owned()));
    assert!(
        matches!(refused, Err(MailError::SignInRefused { .. })),
        "{refused:?}"
    );
    let found = search
        .ask_server(account, Some(ALICE.password.to_owned()))
        .unwrap();
    assert!(found.unfinished.is_empty());
    let row = &search.rows(found.ids.clone()).unwrap()[0];
    assert_eq!(
        (row.subject.as_deref(), row.folder, &row.opens),
        (Some("Birds"), folder_of(&store, FolderRole::Archive), &None)
    );

    store.sync(account, ALICE.password).unwrap();
    let row = search.rows(found.ids).unwrap().remove(0);
    let opens = row.opens.unwrap();
    let conversation = store.conversation(row.folder, opens.thread).unwrap();
    assert_eq!(conversation.messages[0].id, opens.message);

    let inbox = folder_of(&store, FolderRole::Inbox);
    let elsewhere = store.search("quetzal", Some(inbox)).unwrap().unwrap();
    let nothing = elsewhere
        .ask_server(account, Some(ALICE.password.to_owned()))
        .unwrap();
    assert!(nothing.ids.is_empty() && nothing.unfinished.is_empty());
}

struct Heard(std::sync::mpsc::Sender<SyncNews>);

impl SyncWatcher for Heard {
    fn heard(&self, news: SyncNews) {
        self.0.send(news).ok();
    }
}

/// Starts to sync `account` and gives what it says, a minute's silence being a failure.
fn watch(store: &MailStore, account: u64, password: &str) -> (Arc<Syncing>, impl Fn() -> SyncNews + use<>) {
    let (sender, news) = std::sync::mpsc::channel();
    let syncing = store
        .start_sync(account, Some(password.to_owned()), Arc::new(Heard(sender)))
        .unwrap();
    let next = move || news.recv_timeout(Duration::from_secs(60)).unwrap();
    (syncing, next)
}

#[test]
fn a_running_sync_counts_the_inbox_in_and_hears_of_new_mail() {
    if !fresh_fixture() {
        return;
    }
    let (_directory, store) = empty();
    let account = store
        .add_account(ALICE.email, ALICE.password, servers(fixture::IMAPS_PORT))
        .unwrap();
    let (syncing, next) = watch(&store, account, ALICE.password);
    let seeded = u64::try_from(fixture::seeded("INBOX")).unwrap();
    let mut counted = Vec::new();
    loop {
        match next() {
            SyncNews::Inbox { stored, total } => {
                assert!(stored < total && total == seeded, "{stored} of {total}");
                counted.push(stored);
            }
            SyncNews::InStep => break,
            SyncNews::Changed => {}
            other => panic!("{other:?}"),
        }
    }
    assert!(counted.is_sorted(), "{counted:?}");

    let inbox = || {
        let mut folders = store.folders().unwrap().into_iter();
        folders.find(|folder| folder.role == FolderRole::Inbox).unwrap()
    };
    let unread = inbox().unread;
    let letter = "From: Bob <bob@rust-mail.test>\r\nTo: Alice <alice@rust-mail.test>\r\nSubject: Just in\r\n\
                  Message-ID: <just-in@rust-mail.test>\r\n\r\nHello\r\n";
    fixture::Imap::login(&ALICE)
        .run(
            &format!("APPEND INBOX {{{}}}", letter.len()),
            Some(letter.as_bytes()),
        )
        .unwrap();
    while inbox().unread == unread {
        next();
    }
    syncing.stop();
    syncing.stop();
}

/// Bob writes to Alice about `subject`.
fn bob_writes(subject: &str) {
    let letter = format!(
        "From: Bob <{}>\r\nTo: Alice <{}>\r\nSubject: {subject}\r\n\
         Message-ID: <{}@rust-mail.test>\r\n\r\nHello\r\n",
        BOB.email,
        ALICE.email,
        subject.replace(' ', "-")
    );
    fixture::Imap::login(&ALICE)
        .run(
            &format!("APPEND INBOX {{{}}}", letter.len()),
            Some(letter.as_bytes()),
        )
        .unwrap();
}

#[test]
fn new_mail_is_told_once_by_a_check_or_a_running_sync_and_never_in_front() {
    if !fresh_fixture() {
        return;
    }
    let (_directory, store) = empty();
    let account = store
        .add_account(ALICE.email, ALICE.password, servers(fixture::IMAPS_PORT))
        .unwrap();
    store.set_notices_on(true).unwrap();
    let check = || {
        let checked = store.check_mail(account, Some(ALICE.password.to_owned()), 60, "UTC");
        let told = checked.unwrap().raise.into_iter();
        told.map(|notice| (notice.title, notice.body)).collect::<Vec<_>>()
    };
    assert_eq!(check(), [], "the mail that was there before isn't new");
    bob_writes("In a check");
    let from_bob = |subject: &str| ("Bob".to_owned(), subject.to_owned());
    assert_eq!(check(), [from_bob("In a check")]);
    assert_eq!(check(), []);

    store.set_in_front(true, "UTC").unwrap();
    let (syncing, next) = watch(&store, account, ALICE.password);
    while next() != SyncNews::InStep {}
    let inbox = folder_of(&store, FolderRole::Inbox);
    let is_here = |subject: &str| {
        let mut rows = rows(&store, inbox).into_iter();
        rows.any(|row| row.subject.as_deref() == Some(subject))
    };
    bob_writes("In front");
    while !is_here("In front") {
        let news = next();
        assert!(!matches!(news, SyncNews::Notices { .. }), "{news:?}");
    }
    // The junk filter may still be at it: what is here as the app leaves counts as seen all the same.
    store.set_in_front(false, "UTC").unwrap();
    bob_writes("In the background");
    let told = loop {
        if let SyncNews::Notices { raise, .. } = next() {
            break raise;
        }
    };
    let told: Vec<_> = told.into_iter().map(|notice| notice.body).collect();
    assert_eq!(told, ["In the background"]);
    syncing.stop();
    assert_eq!(check(), []);
}

#[test]
fn rules_file_new_mail_in_a_sync_and_in_a_check_and_older_mail_when_asked() {
    if !fresh_fixture() {
        return;
    }
    let (_directory, store) = empty();
    let account = store
        .add_account(ALICE.email, ALICE.password, servers(fixture::IMAPS_PORT))
        .unwrap();
    bob_writes("Receipt before");
    store.sync(account, ALICE.password).unwrap();
    let archived = || {
        let rows = rows(&store, folder_of(&store, FolderRole::Archive)).into_iter();
        let subjects = rows.filter_map(|row| row.subject);
        let mut receipts: Vec<_> = subjects
            .filter(|subject| subject.starts_with("Receipt"))
            .collect();
        receipts.sort();
        receipts
    };
    let subject = |value: &str| RuleCondition::Text {
        part: RulePart::Subject,
        operator: Operator::Contains,
        value: value.to_owned(),
    };
    let rule = |name: &str, value, deeds| InboxRule {
        id: None,
        account,
        name: name.to_owned(),
        on: true,
        matches: Matches::All,
        conditions: vec![subject(value)],
        deeds,
    };
    let to_archive = RuleDeed::Move {
        folder: "Archive".to_owned(),
    };
    store
        .save_rule(rule("Receipts", "receipt", vec![to_archive, RuleDeed::Stop]))
        .unwrap();
    store
        .save_rule(rule("After it", "receipt", vec![RuleDeed::Delete]))
        .unwrap();

    bob_writes("Receipt in a sync");
    store.sync(account, ALICE.password).unwrap();
    assert_eq!(archived(), ["Receipt in a sync"], "mail that was there stays");
    bob_writes("Receipt in a check");
    store
        .check_mail(account, Some(ALICE.password.to_owned()), 60, "UTC")
        .unwrap();
    assert_eq!(archived(), ["Receipt in a check", "Receipt in a sync"]);

    let inbox = folder_of(&store, FolderRole::Inbox);
    let run = store.run_rules(inbox, Some(ALICE.password.to_owned())).unwrap();
    assert_eq!(
        (run.words.as_deref(), run.stopped),
        (Some("Rules changed 1 message"), None)
    );
    store.sync(account, ALICE.password).unwrap();
    let mut imap = fixture::Imap::login(&ALICE);
    let mut on_server = |folder: &str| {
        imap.run(&format!("EXAMINE {folder}"), None).unwrap();
        let found = imap.run("SEARCH SUBJECT \"Receipt\"", None).unwrap();
        let answers = found.untagged.iter();
        let ids = answers.filter_map(|answer| answer.line.strip_prefix("* SEARCH"));
        ids.flat_map(str::split_whitespace).count()
    };
    assert_eq!([on_server("Archive"), on_server("INBOX")], [3, 0]);
}

#[test]
fn an_account_changes_servers_once_they_take_its_password_and_keeps_no_old_mail() {
    if !fresh_fixture() {
        return;
    }
    let (_directory, store) = empty();
    let account = store
        .add_account(ALICE.email, ALICE.password, servers(fixture::IMAPS_PORT))
        .unwrap();
    store.sync(account, ALICE.password).unwrap();
    let before = store.folders().unwrap();
    let bobs = Servers {
        username: BOB.email.to_owned(),
        smtp_username: BOB.email.to_owned(),
        ..servers(fixture::IMAPS_PORT)
    };
    let refused = store.change_servers(account, ALICE.password, bobs.clone());
    assert!(
        matches!(refused, Err(MailError::SignInRefused { .. })),
        "{refused:?}"
    );
    let (syncing, _next) = watch(&store, account, ALICE.password);
    let refused = store.change_servers(account, BOB.password, bobs.clone());
    assert!(matches!(refused, Err(MailError::CannotDo { .. })), "{refused:?}");
    syncing.stop();
    let ids = |folders: Vec<mobile_core::Folder>| folders.into_iter().map(|folder| folder.id);
    assert!(ids(store.folders().unwrap()).eq(ids(before)));

    store.change_servers(account, BOB.password, bobs).unwrap();
    assert!(store.folders().unwrap().is_empty());
    store.sync(account, BOB.password).unwrap();
    assert!(rows(&store, folder_of(&store, FolderRole::Inbox)).is_empty());
}

#[test]
fn a_sync_with_a_refused_password_ends_and_asks_to_sign_in() {
    if !fresh_fixture() {
        return;
    }
    let (_directory, store) = empty();
    let account = store
        .add_account(ALICE.email, ALICE.password, servers(fixture::IMAPS_PORT))
        .unwrap();
    let (syncing, next) = watch(&store, account, BOB.password);
    let news = next();
    assert!(matches!(&news, SyncNews::Refused { .. }), "{news:?}");
    syncing.stop();
    store.remove_account(account).unwrap();
    assert!(store.accounts().unwrap().is_empty());
}

#[test]
fn a_formatted_message_with_an_attachment_arrives_on_another_phone_and_one_refused_comes_back() {
    if !fresh_fixture() {
        return;
    }
    let (directory, store) = empty();
    let store = Arc::new(store);
    let account = store
        .add_account(ALICE.email, ALICE.password, servers(fixture::IMAPS_PORT))
        .unwrap();
    store.sync(account, ALICE.password).unwrap();
    let write = |to: &str, subject: &str| {
        let writing = store.clone().write(account).unwrap();
        let mut fields = writing.draft().unwrap().fields;
        fields.to = typed_people(Vec::new(), to, true).people;
        fields.subject = subject.to_owned();
        fields.body = RichText {
            text: "See you Thursday\n• the map".to_owned(),
            marks: vec![Mark {
                start: 8,
                end: 16,
                look: Look::Bold,
            }],
        };
        writing.change(fields).unwrap();
        writing
    };

    // Closed first, so that the server has a copy in Drafts for sending to delete.
    assert!(write(BOB.email, "The plan").put_away().unwrap());
    store.sync(account, ALICE.password).unwrap();
    let saved = || {
        let drafts = folder_of(&store, FolderRole::Drafts);
        let mut rows = rows(&store, drafts).into_iter();
        rows.find(|row| row.subject.as_deref() == Some("The plan"))
    };
    let thread = saved().expect("the closed message is in Drafts").id;
    assert!(store.drafts_here(account).unwrap().is_empty());
    let drafts = folder_of(&store, FolderRole::Drafts);
    let writing = store.clone().edit_draft(drafts, thread, None).unwrap();
    let path = directory.path().join("picked");
    std::fs::write(&path, b"%PDF-1.4\n").unwrap();
    writing.attach("Plan.pdf", &path.to_string_lossy()).unwrap();

    let (syncing, next) = watch(&store, account, ALICE.password);
    store.set_undo_seconds(5).unwrap();
    let id = writing.draft().unwrap().id;
    writing.send(None).unwrap();
    syncing.wake();
    loop {
        match next() {
            SyncNews::Sent { draft } if draft == id => break,
            SyncNews::NotSent { words, .. } => panic!("{words}"),
            _ => {}
        }
    }
    while saved().is_some() {
        next();
    }

    let refused = write("nobody@rust-mail.test", "To nobody");
    let id = refused.draft().unwrap().id;
    refused.send(None).unwrap();
    syncing.wake();
    let words = loop {
        match next() {
            SyncNews::NotSent { draft, words } if draft == id => break words,
            SyncNews::Sent { .. } => panic!("it was sent"),
            _ => {}
        }
    };
    assert!(words.contains("\u{201c}To nobody\u{201d}"), "{words}");
    syncing.stop();
    let back = store.clone().open_draft(id).unwrap().draft().unwrap();
    assert_eq!(back.fields.subject, "To nobody");

    let (_bobs, phone) = bobs_phone();
    let arrived = opened(&phone, BOB.password, "The plan");
    assert_eq!(arrived.attachments[0].name, "Plan.pdf");
    let Body::Html { page } = arrived.body else {
        panic!("{:?}", arrived.body);
    };
    assert!(
        page.contains("<b>Thursday</b>") && page.contains("<li>the map</li>"),
        "{page}"
    );
}

#[test]
fn an_answered_invitation_reaches_the_organiser() {
    if !fresh_fixture() {
        return;
    }
    let invitation = format!(
        "From: Bob <{bob}>\r\nTo: Alice <{alice}>\r\nSubject: Invitation: Rowing\r\n\
         Message-ID: <rowing@rust-mail.test>\r\nMIME-Version: 1.0\r\n\
         Content-Type: text/calendar; charset=UTF-8; method=REQUEST\r\n\r\n\
         BEGIN:VCALENDAR\r\nVERSION:2.0\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:rowing@rust-mail.test\r\n\
         DTSTAMP:20261228T093000Z\r\nDTSTART:20270112T140000Z\r\nDTEND:20270112T150000Z\r\nSEQUENCE:0\r\n\
         SUMMARY:Rowing\r\nORGANIZER:mailto:{bob}\r\nATTENDEE;RSVP=TRUE:mailto:{alice}\r\n\
         END:VEVENT\r\nEND:VCALENDAR\r\n",
        bob = BOB.email,
        alice = ALICE.email,
    );
    fixture::Imap::login(&ALICE)
        .run(
            &format!("APPEND INBOX {{{}}}", invitation.len()),
            Some(invitation.as_bytes()),
        )
        .unwrap();
    let (_directory, store) = empty();
    let account = store
        .add_account(ALICE.email, ALICE.password, servers(fixture::IMAPS_PORT))
        .unwrap();
    store.sync(account, ALICE.password).unwrap();
    let message = opened(&store, ALICE.password, "Invitation: Rowing");
    assert!(message.invitation.unwrap().answers.is_some());

    let (syncing, next) = watch(&store, account, ALICE.password);
    let id = store
        .answer_invitation(message.id, InvitationAnswer::Accepted)
        .unwrap();
    syncing.wake();
    loop {
        match next() {
            SyncNews::Sent { draft } if draft == id => break,
            SyncNews::NotSent { words, .. } => panic!("{words}"),
            _ => {}
        }
    }
    syncing.stop();

    let (directory, phone) = bobs_phone();
    let answer = opened(&phone, BOB.password, "Accepted: Rowing");
    assert_eq!(answer.sender.email, ALICE.email);
    let calendar = answer.attachments.iter();
    let calendar = calendar
        .filter(|file| file.content_type == "text/calendar")
        .collect::<Vec<_>>();
    let path = directory.path().join("reply.ics");
    let saved = phone.save_attachment(
        answer.id,
        calendar[0].id,
        &path.to_string_lossy(),
        Some(BOB.password.to_owned()),
        &FileDownload::new(),
    );
    assert!(saved.unwrap());
    let calendar = std::fs::read_to_string(path).unwrap().replace("\r\n ", "");
    assert!(
        calendar.contains("METHOD:REPLY") && calendar.contains("PARTSTAT=ACCEPTED"),
        "{calendar}"
    );
}

#[test]
fn a_file_too_large_to_come_with_its_email_is_downloaded_when_asked() {
    if !fresh_fixture() {
        return;
    }
    // Three megabytes, over what comes with an email.
    let lines = "All work and no play makes a file large.\r\n".repeat(75_000);
    let letter = format!(
        "From: Bob <{}>\r\nTo: Alice <{}>\r\nSubject: The log\r\nMessage-ID: <log@rust-mail.test>\r\n\
         MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=b\r\n\r\n\
         --b\r\nContent-Type: text/plain\r\n\r\nHere.\r\n--b\r\nContent-Type: text/plain\r\n\
         Content-Disposition: attachment; filename=day.log\r\n\r\n{lines}\r\n--b--\r\n",
        BOB.email, ALICE.email
    );
    fixture::Imap::login(&ALICE)
        .run(
            &format!("APPEND INBOX {{{}}}", letter.len()),
            Some(letter.as_bytes()),
        )
        .unwrap();
    let (directory, store) = empty();
    let account = store
        .add_account(ALICE.email, ALICE.password, servers(fixture::IMAPS_PORT))
        .unwrap();
    store.sync(account, ALICE.password).unwrap();
    let message = opened(&store, ALICE.password, "The log");
    let file = &message.attachments[0];
    assert!(!file.here);
    let path = directory.path().join(&file.name);
    let save = |password: Option<&str>| {
        let (path, password) = (path.to_string_lossy(), password.map(str::to_owned));
        store.save_attachment(message.id, file.id, &path, password, &FileDownload::new())
    };
    assert!(matches!(save(None), Err(MailError::NoPassword { .. })));
    assert!(matches!(
        save(Some(BOB.password)),
        Err(MailError::SignInRefused { .. })
    ));
    assert!(!path.exists());
    assert!(save(Some(ALICE.password)).unwrap());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), lines);
}

#[test]
fn an_encrypted_message_opens_with_a_p384_key_and_with_a_curve25519_one() {
    if !fresh_fixture() {
        return;
    }
    for (kind, key) in [
        ("P-384", TestKey::p384 as fn(&[&str]) -> TestKey),
        ("Curve25519", TestKey::new),
    ] {
        let (alice, bob) = (key(&[ALICE.email]), key(&[BOB.email]));
        let (directory, store) = empty();
        let store = Arc::new(store);
        meet(&directory, &alice, BOB.email, &bob);
        let account = store
            .add_account(ALICE.email, ALICE.password, servers(fixture::IMAPS_PORT))
            .unwrap();
        store.sync(account, ALICE.password).unwrap();
        let writing = written(&store, account, kind);
        assert!(writing.state().encrypted, "{kind}: {:?}", writing.state());
        let id = writing.draft().unwrap().id;
        writing.send(None).unwrap();
        assert_eq!(store.send_undoable_now().unwrap(), 1);
        let (syncing, next) = watch(&store, account, ALICE.password);
        until_sent(&next, id);
        syncing.stop();

        let (bobs, phone) = bobs_phone();
        meet(&bobs, &bob, ALICE.email, &alice);
        let arrived = opened(&phone, BOB.password, kind);
        assert!(arrived.decrypted, "{kind}: {arrived:?}");
        let protection = arrived.protection.unwrap();
        assert!(
            protection.line.starts_with("Encrypted · Signed by ")
                && protection.line.contains(" · Key not verified"),
            "{kind}: {}",
            protection.line
        );
        assert_eq!(
            protection.key.unwrap().fingerprint,
            alice.public_key().fingerprint().0
        );
        let Body::Html { page } = arrived.body else {
            panic!("{kind}: {:?}", arrived.body);
        };
        assert!(page.contains("See you Thursday"), "{kind}: {page}");
    }
}

#[test]
fn a_message_taken_back_never_arrives() {
    if !fresh_fixture() {
        return;
    }
    let (_directory, store) = empty();
    let store = Arc::new(store);
    let account = store
        .add_account(ALICE.email, ALICE.password, servers(fixture::IMAPS_PORT))
        .unwrap();
    store.sync(account, ALICE.password).unwrap();
    store.set_undo_seconds(5).unwrap();
    let (syncing, next) = watch(&store, account, ALICE.password);

    let undone = written(&store, account, "Taken back");
    let id = undone.draft().unwrap().id;
    undone.send(None).unwrap();
    syncing.wake();
    let back = store.clone().open_draft(id).unwrap();
    assert_eq!(back.draft().unwrap().fields.subject, "Taken back");

    // It leaves after the first would have.
    let after = written(&store, account, "Sent after it");
    let id = after.draft().unwrap().id;
    after.send(None).unwrap();
    syncing.wake();
    until_sent(&next, id);
    syncing.stop();

    let (_bobs, phone) = bobs_phone();
    let arrived = rows(&phone, folder_of(&phone, FolderRole::Inbox));
    let arrived: Vec<_> = arrived.into_iter().filter_map(|row| row.subject).collect();
    assert_eq!(arrived, ["Sent after it"]);
}

#[test]
fn a_draft_undone_after_the_server_moved_it_is_saved_as_it_was_written_last() {
    if !fresh_fixture() {
        return;
    }
    let (_directory, store) = empty();
    let store = Arc::new(store);
    let account = store
        .add_account(ALICE.email, ALICE.password, servers(fixture::IMAPS_PORT))
        .unwrap();
    assert!(written(&store, account, "First words").put_away().unwrap());
    store.sync(account, ALICE.password).unwrap();
    let drafts = folder_of(&store, FolderRole::Drafts);
    let mut saved = rows(&store, drafts).into_iter();
    let saved = saved.find(|row| row.subject.as_deref() == Some("First words"));
    let thread = saved.expect("the closed message is in Drafts").id;
    let writing = store.clone().edit_draft(drafts, thread, None).unwrap();
    let mut fields = writing.draft().unwrap().fields;
    fields.subject = "Last words".to_owned();
    writing.change(fields).unwrap();
    assert!(writing.put_away().unwrap());

    let trashed = store.trash(drafts, thread).unwrap();
    store.sync(account, ALICE.password).unwrap();
    assert_eq!(drafts_on_server(), [0, 0]);
    store.undo(&trashed).unwrap();
    let (syncing, _next) = watch(&store, account, ALICE.password);
    let started = Instant::now();
    while drafts_on_server() != [0, 1] {
        let waited = started.elapsed();
        assert!(waited < Duration::from_secs(60), "{:?}", drafts_on_server());
        std::thread::sleep(Duration::from_millis(200));
    }
    syncing.stop();
}

/// The store on the phone in `directory` holds the secret key `own`, and has accepted `key` for `email`.
fn meet(directory: &TempDir, own: &TestKey, email: &str, key: &TestKey) {
    let mut store = Store::open(&directory.path().join("mail.db"), &Key::from_bytes([0x11; 32])).unwrap();
    own.save(&mut Keys(&mut store));
    let key = key.public_key().to_bytes().unwrap();
    store.import_public_key(email, &key).unwrap();
    store.set_acceptance(email, &key, Acceptance::Accepted).unwrap();
}

/// A message to Bob about `subject`.
fn written(store: &Arc<MailStore>, account: u64, subject: &str) -> Arc<Writing> {
    let writing = store.clone().write(account).unwrap();
    let mut fields = writing.draft().unwrap().fields;
    fields.to = typed_people(Vec::new(), BOB.email, true).people;
    fields.subject = subject.to_owned();
    fields.body.text = "See you Thursday".to_owned();
    writing.change(fields).unwrap();
    writing
}

fn until_sent(next: &impl Fn() -> SyncNews, id: u64) {
    loop {
        match next() {
            SyncNews::Sent { draft } if draft == id => return,
            SyncNews::Sent { draft } => panic!("{draft} was sent"),
            SyncNews::NotSent { words, .. } => panic!("{words}"),
            _ => {}
        }
    }
}

/// How many of Alice's drafts on the server are "First words", and how many "Last words".
fn drafts_on_server() -> [usize; 2] {
    let mut imap = fixture::Imap::login(&ALICE);
    imap.run("EXAMINE Drafts", None).unwrap();
    ["First words", "Last words"].map(|subject| {
        let found = imap.run(&format!("SEARCH SUBJECT \"{subject}\""), None).unwrap();
        assert!(found.status.starts_with("OK"), "{}", found.status);
        let lines = found.untagged.iter();
        lines
            .filter_map(|answer| answer.line.strip_prefix("* SEARCH"))
            .flat_map(str::split_whitespace)
            .count()
    })
}

fn rows(store: &MailStore, folder: u64) -> Vec<ThreadSummary> {
    let listed = store.conversations(folder, None).unwrap();
    store
        .threads(folder, listed.into_iter().map(|listed| listed.id).collect())
        .unwrap()
}

/// Bob's account, in step, on a phone of his own.
fn bobs_phone() -> (TempDir, MailStore) {
    let (directory, phone) = empty();
    let bob = Servers {
        username: BOB.email.to_owned(),
        smtp_username: BOB.email.to_owned(),
        ..servers(fixture::IMAPS_PORT)
    };
    let account = phone.add_account(BOB.email, BOB.password, bob).unwrap();
    phone.sync(account, BOB.password).unwrap();
    (directory, phone)
}

/// The first email in the Inbox about `subject`, downloaded and opened.
fn opened(store: &MailStore, password: &str, subject: &str) -> OpenedMessage {
    let inbox = folder_of(store, FolderRole::Inbox);
    let mut rows = rows(store, inbox).into_iter();
    let row = rows.find(|row| row.subject.as_deref() == Some(subject)).unwrap();
    let message = store.conversation(inbox, row.id).unwrap().messages[0].id;
    if store.open_message(message, false).unwrap().body == Body::NotDownloaded {
        store.download(message, Some(password.to_owned())).unwrap();
    }
    store.open_message(message, false).unwrap()
}

fn folder_of(store: &MailStore, role: FolderRole) -> u64 {
    let mut folders = store.folders().unwrap().into_iter();
    folders.find(|folder| folder.role == role).unwrap().id
}
