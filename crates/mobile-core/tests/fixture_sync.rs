//! An account added on the phone against the local mail fixture (scripts/fixture/). Each test resets the
//! server, so nextest runs them one at a time (`.config/nextest.toml`).

use fixture::{ALICE, BOB};
use mobile_core::{Body, FolderRole, MailError, MailStore, Servers, SyncNews, SyncWatcher, Syncing};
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
    // Adding it again signs in anew and keeps the one account.
    let again = store.add_account(ALICE.email, ALICE.password, servers(fixture::IMAPS_PORT));
    assert_eq!(again.unwrap(), account);
    assert_eq!(store.accounts().unwrap().len(), 1);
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

struct Heard(std::sync::mpsc::Sender<SyncNews>);

impl SyncWatcher for Heard {
    fn heard(&self, news: SyncNews) {
        self.0.send(news).ok();
    }
}

/// Starts to sync `account` and gives what it says, a minute's silence being a failure.
fn watch(
    store: &MailStore,
    account: u64,
    password: &str,
) -> (std::sync::Arc<Syncing>, impl Fn() -> SyncNews + use<>) {
    let (sender, news) = std::sync::mpsc::channel();
    let syncing = store
        .start_sync(
            account,
            Some(password.to_owned()),
            std::sync::Arc::new(Heard(sender)),
        )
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
