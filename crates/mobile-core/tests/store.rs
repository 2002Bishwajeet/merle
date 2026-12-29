use std::path::Path;

use mobile_core::{FolderRole, MailError, MailStore};
use tempfile::TempDir;

const KEY: [u8; 32] = [0x11; 32];

fn open(directory: &Path) -> MailStore {
    let path = directory.join("mail.db").to_string_lossy().into_owned();
    MailStore::open(path, KEY.to_vec()).unwrap()
}

#[test]
fn ten_thousand_conversations_are_paged_newest_first() {
    let directory = TempDir::new().unwrap();
    let store = open(directory.path());
    store.add_sample_mail(10_000).unwrap();
    let folders = store.folders().unwrap();
    let [inbox] = folders.as_slice() else {
        panic!("one folder, not {folders:?}")
    };
    assert_eq!((inbox.role, inbox.unread), (FolderRole::Inbox, 4));

    let ids = store.thread_ids(inbox.id).unwrap();
    assert_eq!(ids.len(), 10_000);
    let page = store.threads(inbox.id, ids[5_000..5_050].to_vec()).unwrap();
    assert_eq!(
        page.iter().map(|row| row.id).collect::<Vec<_>>(),
        ids[5_000..5_050]
    );
    assert!(page.is_sorted_by(|a, b| a.date >= b.date));
    let first = &store.threads(inbox.id, ids).unwrap()[0];
    assert!(first.unread);
    assert_eq!(
        (first.sender.as_str(), first.subject.as_deref()),
        ("Print shop", Some("Your proof is ready to check (10000)"))
    );
}

#[test]
fn a_page_holds_at_most_two_hundred_rows() {
    let directory = TempDir::new().unwrap();
    let store = open(directory.path());
    store.add_sample_mail(250).unwrap();
    let inbox = store.folders().unwrap()[0].id;
    let ids = store.thread_ids(inbox).unwrap();
    assert_eq!(store.threads(inbox, ids).unwrap().len(), 200);
}

#[test]
fn mail_is_there_after_opening_again_and_sample_mail_is_added_once() {
    let directory = TempDir::new().unwrap();
    open(directory.path()).add_sample_mail(3).unwrap();
    let store = open(directory.path());
    store.add_sample_mail(3).unwrap();
    let inbox = store.folders().unwrap()[0].id;
    assert_eq!(store.thread_ids(inbox).unwrap().len(), 3);
}

#[test]
fn another_key_does_not_open_the_store() {
    let directory = TempDir::new().unwrap();
    drop(open(directory.path()));
    let path = directory.path().join("mail.db").to_string_lossy().into_owned();
    let opened = |key: Vec<u8>| MailStore::open(path.clone(), key).err();
    assert!(matches!(opened(vec![0x22; 32]), Some(MailError::WrongKey)));
    assert!(matches!(
        opened(vec![0x11; 16]),
        Some(MailError::KeyLength { length: 16 })
    ));
}
