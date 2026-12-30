//! An account added on the phone against the local mail fixture (scripts/fixture/). Each test resets the
//! server, so nextest runs them one at a time (`.config/nextest.toml`).

use fixture::{ALICE, BOB};
use mobile_core::{Body, FolderRole, MailError, MailStore, Servers};
use tempfile::TempDir;

fn servers(port: u16) -> Servers {
    Servers {
        imap_host: fixture::HOST.to_owned(),
        imap_port: port,
        imap_starttls: false,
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
                store.download(message.id, ALICE.password).unwrap();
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
    assert!(matches!(refused, Err(MailError::SignInRefused)), "{refused:?}");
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
    assert!(store.accounts().unwrap().is_empty());

    let account = store
        .add_account(ALICE.email, ALICE.password, servers(fixture::IMAPS_PORT))
        .unwrap();
    // Adding it again signs in anew and keeps the one account.
    let again = store.add_account(ALICE.email, ALICE.password, servers(fixture::IMAPS_PORT));
    assert_eq!(again.unwrap(), account);
    assert_eq!(store.accounts().unwrap().len(), 1);
    let refused = store.sync(account, BOB.password);
    assert!(matches!(refused, Err(MailError::SignInRefused)), "{refused:?}");
}
