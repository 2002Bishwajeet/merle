use std::path::Path;
use std::sync::Arc;

use mobile_core::{FolderRole, MailError, MailSearch, MailStore};
use tempfile::TempDir;

fn open(directory: &Path) -> Arc<MailStore> {
    let path = directory.join("mail.db");
    Arc::new(MailStore::open(&path.to_string_lossy(), vec![0x11; 32]).unwrap())
}

fn samples(count: u32) -> (TempDir, Arc<MailStore>) {
    let directory = TempDir::new().unwrap();
    let store = open(directory.path());
    store.add_sample_mail(count).unwrap();
    (directory, store)
}

fn folder(store: &MailStore, role: FolderRole) -> u64 {
    let folders = store.folders().unwrap();
    folders.into_iter().find(|folder| folder.role == role).unwrap().id
}

fn search(store: &Arc<MailStore>, text: &str) -> Arc<MailSearch> {
    store.clone().search(text, None).unwrap().unwrap()
}

fn subjects(search: &MailSearch) -> Vec<String> {
    let rows = search.rows(search.results().ids).unwrap();
    rows.into_iter().filter_map(|row| row.subject).collect()
}

#[test]
fn every_match_on_the_phone_is_listed_and_paged_in_the_order_asked_for() {
    let (_directory, store) = samples(3_000);
    let search = search(&store, "saturday");
    let ids = search.results().ids;
    assert!(ids.len() > 400, "{}", ids.len());
    assert_eq!(search.rows(ids.clone()).unwrap().len(), 200);
    let page: Vec<u64> = ids[300..340].iter().rev().copied().collect();
    let rows = search.rows(page.clone()).unwrap();
    assert_eq!(rows.iter().map(|row| row.id).collect::<Vec<_>>(), page);
    assert!(rows.iter().all(|row| {
        row.subject
            .as_deref()
            .is_some_and(|subject| subject.starts_with("Dinner on Saturday?"))
    }));
}

#[test]
fn a_row_shows_who_wrote_and_opens_the_email_found() {
    let (_directory, store) = samples(9);
    let found = search(&store, "berths until");
    assert!(!found.results().any_word);
    let row = found.rows(vec![0]).unwrap().remove(0);
    assert_eq!(row.sender.name, "Nora Lindqvist");
    assert_eq!(row.folder, folder(&store, FolderRole::Inbox));
    assert!(row.unread && row.snippet.starts_with("The night train is back"));
    let opens = row.opens.unwrap();
    let conversation = store.conversation(row.folder, opens.thread).unwrap();
    assert_eq!(conversation.messages.last().unwrap().id, opens.message);

    let sealed = search(&store, "rue Lepic").rows(vec![0]).unwrap().remove(0);
    assert!(sealed.encrypted && sealed.snippet.is_empty());
}

#[test]
fn a_row_shows_an_email_as_it_is_now_and_one_that_left_the_folder_searched_is_left_out() {
    let (_directory, store) = samples(9);
    let inbox = folder(&store, FolderRole::Inbox);
    let unread = store.clone().search("is:unread", Some(inbox)).unwrap().unwrap();
    let ids = unread.results().ids;
    let rows = unread.rows(ids.clone()).unwrap();
    let opens = rows[0].opens.clone().unwrap();
    store.mark_read(inbox, opens.message, true).unwrap();
    let now = unread.rows(ids.clone()).unwrap();
    assert_eq!((now.len(), now[0].unread), (rows.len(), false));
    store.archive(inbox, opens.thread).unwrap();
    let left: Vec<u64> = unread
        .rows(ids.clone())
        .unwrap()
        .iter()
        .map(|row| row.id)
        .collect();
    assert_eq!(left, ids[1..]);
}

#[test]
fn one_folder_is_searched_alone_and_every_folder_when_none_is_named() {
    let (_directory, store) = samples(9);
    let sent = folder(&store, FolderRole::Sent);
    let in_sent = store.clone().search("lisbon", Some(sent)).unwrap().unwrap();
    let rows = in_sent.rows(in_sent.results().ids).unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|row| row.folder == sent));
    assert_eq!(search(&store, "lisbon").results().ids.len(), 6);
    let nowhere = store.clone().search("berths", Some(sent)).unwrap().unwrap();
    assert!(nowhere.results().ids.is_empty());
    let gone = store.search("lisbon", Some(9_999));
    assert!(matches!(gone, Err(MailError::Gone)));
}

#[test]
fn words_no_email_has_together_are_searched_for_one_by_one_and_nothing_typed_is_no_search() {
    let (_directory, store) = samples(9);
    let either = search(&store, "lease rehearsal");
    assert!(either.results().any_word);
    assert_eq!(subjects(&either).len(), 2);
    for nothing in ["", "  ", "\"\""] {
        assert!(store.clone().search(nothing, None).unwrap().is_none());
    }
}

#[test]
fn without_a_password_the_server_is_not_asked_and_the_phones_results_stay() {
    let (_directory, store) = samples(9);
    let found = search(&store, "lisbon");
    let before = found.results();
    let refused = found.ask_server(before.unfinished[0], None);
    assert!(
        matches!(&refused, Err(MailError::NoPassword { email }) if email == "bea@example.org"),
        "{refused:?}"
    );
    assert_eq!(found.results(), before);
    assert_eq!(subjects(&found).len(), 6);
}

#[test]
fn the_last_five_searches_are_kept_and_one_or_all_are_forgotten() {
    let (directory, store) = samples(9);
    assert!(store.recent_searches().unwrap().is_empty());
    // Typing alone keeps nothing.
    search(&store, "lis");
    assert!(store.recent_searches().unwrap().is_empty());
    for text in ["one", "two", "three", "four", "five", " six\n seven ", "three"] {
        search(&store, text).remember().unwrap();
    }
    let kept = ["three", "six seven", "five", "four", "two"];
    assert_eq!(store.recent_searches().unwrap(), kept);
    drop(store);
    let store = open(directory.path());
    assert_eq!(store.recent_searches().unwrap(), kept);
    store.forget_search("five").unwrap();
    store.forget_search("never searched").unwrap();
    assert_eq!(
        store.recent_searches().unwrap(),
        ["three", "six seven", "four", "two"]
    );
    store.forget_searches().unwrap();
    assert!(store.recent_searches().unwrap().is_empty());
}

#[test]
fn a_recent_search_is_in_no_file_that_can_be_read_without_the_key() {
    let (directory, store) = samples(3);
    search(&store, "quetzalcoatl").remember().unwrap();
    let mut files = 0;
    for file in std::fs::read_dir(directory.path()).unwrap() {
        let held = std::fs::read(file.unwrap().path()).unwrap();
        assert!(!held.windows(12).any(|part| part == b"quetzalcoatl"));
        files += 1;
    }
    assert!(files > 0);
}
