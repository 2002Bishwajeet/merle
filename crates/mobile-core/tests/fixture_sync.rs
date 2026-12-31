//! An account added on the phone against the local mail fixture (scripts/fixture/). Each test resets the
//! server, so nextest runs them one at a time (`.config/nextest.toml`).

use std::sync::Arc;

use fixture::{ALICE, BOB};
use mobile_core::{
    Body, FileDownload, FolderRole, InvitationAnswer, Look, MailError, MailStore, Mark, OpenedMessage,
    RichText, Servers, SyncNews, SyncWatcher, Syncing, typed_people,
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
    let next = move || news.recv_timeout(std::time::Duration::from_secs(60)).unwrap();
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
        let ids = store.conversations(drafts, None).unwrap();
        let ids = ids.into_iter().map(|listed| listed.id).collect();
        let mut rows = store.threads(drafts, ids).unwrap().into_iter();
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
    let id = writing.draft().unwrap().id;
    writing.send().unwrap();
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
    refused.send().unwrap();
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
    let ids = store.conversations(inbox, None).unwrap();
    let ids = ids.into_iter().map(|listed| listed.id).collect();
    let mut rows = store.threads(inbox, ids).unwrap().into_iter();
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
