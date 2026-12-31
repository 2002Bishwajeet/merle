//! Importing made-up mail in the files other apps keep it in (#830).

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, UNIX_EPOCH};

use common::{Fixture, database, open};
use engine::{Action, Flags, MailboxId, Messages, Query, StoreMode, UidValidity};
use mail_store::{FoundMail, IMPORTED, ImportReport, Order, Store, StoredMessage, find_mail};
use tempfile::TempDir;

const LINE: &str = "From - Tue Dec 29 03:05:15 2026\n";

/// A made-up message about `subject`, sent on 29 December 2026 at 03:05:15 UTC.
fn mail(subject: &str) -> String {
    format!(
        "From: Ada <ada@example.org>\nTo: bob@example.org\nSubject: {subject}\n\
         Date: Tue, 29 Dec 2026 03:05:15 +0000\nMessage-ID: <{subject}@example.org>\n\n\
         The {subject} is attached to nothing.\n"
    )
}

fn mbox(messages: &[(&str, String)]) -> String {
    let message = |(fields, mail): &(&str, String)| format!("{LINE}{fields}{mail}\n");
    messages.iter().map(message).collect()
}

fn write(path: PathBuf, content: impl AsRef<[u8]>) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

fn found(path: &Path) -> FoundMail {
    find_mail(&[path.to_owned()], &AtomicBool::new(false), |_| ()).unwrap()
}

fn counts(found: &FoundMail) -> Vec<(&str, usize)> {
    let folders = found.folders.iter();
    folders
        .map(|folder| (folder.name.as_str(), folder.messages))
        .collect()
}

fn import(store: &mut Store, path: &Path) -> ImportReport {
    store
        .import(&found(path), &AtomicBool::new(false), |_| ())
        .unwrap()
}

fn folder(store: &Store, name: &str) -> MailboxId {
    let folders = store.mailboxes(IMPORTED).unwrap();
    folders
        .into_iter()
        .find(|(_, folder)| folder.name == name)
        .unwrap()
        .0
}

/// The messages in the imported folder `name`, by subject.
fn messages(store: &Store, name: &str) -> Vec<StoredMessage> {
    let folder = folder(store, name);
    let mut messages: Vec<_> = store
        .uids(folder)
        .unwrap()
        .into_iter()
        .map(|uid| store.message_at(folder, uid).unwrap().unwrap())
        .collect();
    messages.sort_by(|a, b| a.envelope.subject.cmp(&b.envelope.subject));
    messages
}

/// Each message of the folder: its subject, and whether it is read, starred and answered.
fn marks(store: &Store, name: &str) -> Vec<(String, bool, bool, bool)> {
    let marks = |message: StoredMessage| {
        let Flags {
            seen,
            flagged,
            answered,
            ..
        } = message.flags;
        (message.envelope.subject.unwrap(), seen, flagged, answered)
    };
    messages(store, name).into_iter().map(marks).collect()
}

/// A Thunderbird folder with three messages, one of them deleted there, and one in a folder below.
fn thunderbird(directory: &Path) {
    let inbox = mbox(&[
        ("X-Mozilla-Status: 0005\n", mail("anchor")),
        ("X-Mozilla-Status: 0002\n", mail("buoy")),
        ("X-Mozilla-Status: 0009\n", mail("wreck")),
    ]);
    write(directory.join("Inbox"), inbox);
    write(directory.join("Inbox.msf"), "// <!-- <mdb:mork:z v=\"1.4\"/> -->");
    write(directory.join("Drafts"), "");
    let below = mbox(&[("X-Mozilla-Status: 0001\n", mail("cable"))]);
    write(directory.join("Inbox.sbd/Harbour"), below);
}

fn source() -> (TempDir, Fixture) {
    let source = TempDir::new().unwrap();
    thunderbird(source.path());
    (source, open())
}

#[test]
fn looking_lists_each_folder_with_its_messages_and_stores_nothing() {
    let (source, fixture) = source();
    let mut told = Vec::new();
    let found = find_mail(&[source.path().to_owned()], &AtomicBool::new(false), |all| {
        told.push(all);
    });
    assert_eq!(counts(&found.unwrap()), [("Inbox", 2), ("Inbox/Harbour", 1)]);
    assert_eq!(told, [1, 2, 3]);
    assert!(fixture.store.mailboxes(IMPORTED).unwrap().is_empty());
}

#[test]
fn looking_that_was_cancelled_finds_nothing_even_where_there_is_no_mail() {
    let empty = TempDir::new().unwrap();
    for source in [source().0, empty] {
        assert!(find_mail(&[source.path().to_owned()], &AtomicBool::new(true), |_| ()).is_none());
    }
}

#[test]
fn an_mbox_keeps_its_folders_dates_and_marks() {
    let (source, mut fixture) = source();
    let report = import(&mut fixture.store, source.path());
    assert_eq!((report.added, report.there, report.skipped), (3, 0, 0));
    assert_eq!(
        marks(&fixture.store, "Inbox"),
        [
            ("anchor".to_owned(), true, true, false),
            ("buoy".to_owned(), false, false, true)
        ]
    );
    assert_eq!(
        marks(&fixture.store, "Inbox/Harbour"),
        [("cable".to_owned(), true, false, false)]
    );
    let sent = Some(UNIX_EPOCH + Duration::from_secs(1_798_513_515));
    assert!(
        messages(&fixture.store, "Inbox")
            .iter()
            .all(|message| message.envelope.date == sent)
    );
}

#[test]
fn mail_from_a_source_without_marks_is_read() {
    let source = TempDir::new().unwrap();
    write(source.path().join("Old.mbox"), mbox(&[("", mail("anchor"))]));
    write(
        source.path().join("Mutt"),
        mbox(&[("", mail("anchor")), ("Status: RO\n", mail("buoy"))]),
    );
    let mut fixture = open();
    import(&mut fixture.store, source.path());
    assert_eq!(
        marks(&fixture.store, "Old"),
        [("anchor".to_owned(), true, false, false)]
    );
    assert_eq!(
        marks(&fixture.store, "Mutt"),
        [
            ("anchor".to_owned(), false, false, false),
            ("buoy".to_owned(), true, false, false)
        ]
    );
}

#[test]
fn an_apple_mail_export_goes_in_a_folder_of_its_name() {
    let source = TempDir::new().unwrap();
    write(
        source.path().join("Work.mbox/mbox"),
        mbox(&[("", mail("anchor"))]),
    );
    assert_eq!(counts(&found(&source.path().join("Work.mbox"))), [("Work", 1)]);
    assert_eq!(counts(&found(source.path())), [("Work", 1)]);
    assert_eq!(
        counts(&found(&source.path().join("Work.mbox/mbox"))),
        [("mbox", 1)]
    );
}

#[test]
fn a_maildir_keeps_its_folders_and_marks() {
    let source = TempDir::new().unwrap();
    let root = source.path().join("Mail");
    for directory in [
        "cur",
        "new",
        "tmp",
        ".Work.Boats/cur",
        ".Work.Boats/new",
        ".Caf&AOk-/cur",
        ".Caf&AOk-/new",
        // Thunderbird makes no `new`.
        "Harbour/cur",
        "Harbour/tmp",
    ] {
        fs::create_dir_all(root.join(directory)).unwrap();
    }
    // Windows allows no colon in a file name, so apps there put another character.
    let mark = if cfg!(windows) { '!' } else { ':' };
    write(root.join(format!("cur/1.host{mark}2,FS")), mail("anchor"));
    write(root.join(format!("cur/2.host{mark}2,RS")), mail("buoy"));
    write(root.join(format!("cur/3.host{mark}2,ST")), mail("wreck"));
    write(root.join("new/4.host"), mail("cable"));
    write(root.join("tmp/5.host"), "half a mess");
    write(root.join(".Work.Boats/cur/6.host;2,"), mail("dinghy"));
    write(root.join(".Caf&AOk-/new/7.host"), mail("espresso"));
    write(root.join("Harbour/cur/8.eml"), mail("ferry"));
    write(root.join("Harbour/cur/9.host"), mail("gull"));
    write(root.join("Harbour/tmp/10.eml"), mail("half"));

    let mut fixture = open();
    assert_eq!(
        counts(&found(&root)),
        [("Caf\u{e9}", 1), ("Harbour", 2), ("Mail", 3), ("Work/Boats", 1)]
    );
    let report = import(&mut fixture.store, &root);
    assert_eq!((report.added, report.skipped), (7, 0));
    assert_eq!(
        marks(&fixture.store, "Mail"),
        [
            ("anchor".to_owned(), true, true, false),
            ("buoy".to_owned(), true, false, true),
            ("cable".to_owned(), false, false, false)
        ]
    );
    assert_eq!(
        marks(&fixture.store, "Work/Boats"),
        [("dinghy".to_owned(), false, false, false)]
    );
}

#[test]
fn eml_files_go_in_the_folder_they_were_in() {
    let source = TempDir::new().unwrap();
    let root = source.path().join("Saved");
    write(root.join("anchor.eml"), mail("anchor"));
    write(root.join("Boats/buoy.EML"), mail("buoy"));
    write(root.join("Boats/notes.txt"), "From here on it is easy.");
    write(root.join("Boats/photo.jpg"), [0xff, 0xd8]);

    let mut fixture = open();
    assert_eq!(counts(&found(&root)), [("Boats", 1), ("Saved", 1)]);
    assert_eq!(counts(&found(&root.join("anchor.eml"))), [("Messages", 1)]);
    import(&mut fixture.store, &root);
    assert_eq!(
        marks(&fixture.store, "Boats"),
        [("buoy".to_owned(), true, false, false)]
    );
}

#[test]
fn imported_mail_belongs_to_no_account_and_queues_nothing() {
    let (source, mut fixture) = source();
    let accounts = fixture.store.accounts().unwrap();
    import(&mut fixture.store, source.path());
    let store = &mut fixture.store;
    assert_eq!(store.accounts().unwrap(), accounts);

    let inbox = folder(store, "Inbox");
    let anchor = messages(store, "Inbox").remove(0);
    let messages = Messages {
        mailbox: "Inbox".into(),
        uid_validity: UidValidity::new(1).unwrap(),
        uids: anchor.uid.into_iter().collect(),
    };
    let unread = Action::Flag {
        messages: messages.clone(),
        mode: StoreMode::Remove,
        flags: Flags {
            seen: true,
            ..Flags::default()
        },
    };
    store.queue(IMPORTED, &unread).unwrap();
    let junk = Action::Junk {
        messages: messages.clone(),
        junk: true,
    };
    let marked = store.queue(IMPORTED, &junk).unwrap();
    assert!(!self::messages(store, "Junk").is_empty());
    store.undo(&marked).unwrap();
    let messages = Messages {
        uids: self::messages(store, "Inbox").remove(0).uid.into_iter().collect(),
        ..messages
    };
    let trashed = store.queue(IMPORTED, &Action::Trash { messages }).unwrap();
    assert_eq!(store.next_action(IMPORTED).unwrap(), None);
    assert_eq!(store.message_count(folder(store, "Trash")).unwrap(), 1);
    store.undo(&trashed).unwrap();
    assert_eq!(store.message_count(inbox).unwrap(), 2);
    assert_eq!(store.next_action(IMPORTED).unwrap(), None);
}

#[test]
fn nobody_is_to_check_who_imported_mail_is_from() {
    let (source, mut fixture) = source();
    import(&mut fixture.store, source.path());
    let due = "SELECT count(*), sum(due) FROM auth_results";
    let due = database(&fixture).query_row(due, [], |row| Ok((row.get(0)?, row.get(1)?)));
    assert_eq!(due.unwrap(), (3, 0));
}

#[test]
fn imported_mail_is_found_by_its_text_and_encrypted_on_disk() {
    let (source, mut fixture) = source();
    import(&mut fixture.store, source.path());
    let found = fixture
        .store
        .search(&Query::parse("cable attached"), Order::Relevance, 10)
        .unwrap();
    let subjects: Vec<_> = found
        .messages
        .iter()
        .map(|m| m.envelope.subject.as_deref())
        .collect();
    assert_eq!(subjects, [Some("cable")]);
    let whole = fixture.store.source(found.messages[0].id).unwrap().unwrap();
    assert_eq!(whole, mail("cable").replace('\n', "\r\n").into_bytes());

    for entry in fs::read_dir(fixture.dir.path()).unwrap() {
        let file = fs::read(entry.unwrap().path()).unwrap();
        for word in ["cable", "ada@example.org", "Harbour"] {
            let clear = file.windows(word.len()).any(|bytes| bytes == word.as_bytes());
            assert!(!clear, "{word} is on disk as it is");
        }
    }
}

#[test]
fn the_same_source_again_adds_nothing() {
    let (source, mut fixture) = source();
    import(&mut fixture.store, source.path());
    let marked = fs::read_to_string(source.path().join("Inbox"))
        .unwrap()
        .replace("X-Mozilla-Status: 0002", "X-Mozilla-Status: 0003");
    write(source.path().join("Inbox"), marked);
    let again = import(&mut fixture.store, source.path());
    assert_eq!((again.added, again.there), (0, 3));
    assert_eq!(messages(&fixture.store, "Inbox").len(), 2);
}

#[test]
fn what_was_deleted_for_good_comes_back_with_another_import() {
    let (source, mut fixture) = source();
    import(&mut fixture.store, source.path());
    let name = "Inbox/Harbour".to_owned();
    fixture
        .store
        .queue(IMPORTED, &Action::DeleteMailbox { name })
        .unwrap();
    let again = import(&mut fixture.store, source.path());
    assert_eq!((again.added, again.there), (1, 2));
    assert_eq!(messages(&fixture.store, "Inbox/Harbour").len(), 1);
}

#[test]
fn a_cancelled_import_goes_on_where_it_stopped() {
    let (source, mut fixture) = source();
    let found = found(source.path());
    let cancelled = AtomicBool::new(false);
    let report = fixture
        .store
        .import(&found, &cancelled, |done| {
            cancelled.store(done == 2, Ordering::Relaxed);
        })
        .unwrap();
    assert_eq!((report.added, report.cancelled), (2, true));
    let rest = import(&mut fixture.store, source.path());
    assert_eq!((rest.added, rest.there, rest.cancelled), (1, 2, false));
}

#[test]
fn a_message_cut_short_leaves_nothing_of_itself() {
    let (source, mut fixture) = source();
    database(&fixture)
        .execute_batch(
            "CREATE TRIGGER fails BEFORE INSERT ON imported WHEN (SELECT count(*) FROM imported) = 1
             BEGIN SELECT raise(ABORT, 'cut short'); END",
        )
        .unwrap();
    let cut = fixture
        .store
        .import(&found(source.path()), &AtomicBool::new(false), |_| ());
    assert!(cut.is_err());
    let stored = |table: &str| -> usize {
        let count = format!("SELECT count(*) FROM {table}");
        database(&fixture)
            .query_row(&count, [], |row| row.get(0))
            .unwrap()
    };
    let left = ["messages", "mailbox_messages", "bodies", "search", "imported"].map(stored);
    assert_eq!(left, [1; 5]);

    database(&fixture).execute_batch("DROP TRIGGER fails").unwrap();
    let rest = import(&mut fixture.store, source.path());
    assert_eq!((rest.added, rest.there), (2, 1));
    assert!(fixture.store.damage().unwrap().is_empty());
}

#[test]
fn thunderbirds_deleted_messages_are_left_out() {
    let (source, mut fixture) = source();
    let report = import(&mut fixture.store, source.path());
    assert_eq!((report.added, report.skipped), (3, 0));
    let found = fixture
        .store
        .search(&Query::parse("wreck"), Order::Newest, 10)
        .unwrap();
    assert!(found.messages.is_empty());
}

#[test]
fn a_damaged_message_is_counted_and_named_and_the_rest_imported() {
    let source = TempDir::new().unwrap();
    let damaged = mbox(&[
        ("", mail("anchor")),
        ("", "\0\0\0\0\0\0\0\0\n".to_owned()),
        ("", mail("buoy")),
    ]);
    write(source.path().join("Inbox"), damaged);
    write(source.path().join("Saved/broken.eml"), "PK\u{3}\u{4}");
    write(source.path().join("Saved/cable.eml"), mail("cable"));
    let mut fixture = open();
    let report = import(&mut fixture.store, source.path());
    assert_eq!((report.added, report.skipped), (3, 2));
    let named: Vec<_> = report.named.iter().map(ToString::to_string).collect();
    assert_eq!(
        named,
        [
            "Inbox, message 2: damaged, it has no mail header",
            "Saved, broken.eml: damaged, it has no mail header"
        ]
    );
}

#[cfg(unix)]
#[test]
fn a_source_that_is_only_readable_is_left_as_it_was() {
    use std::os::unix::fs::PermissionsExt as _;

    let (source, mut fixture) = source();
    let state = || {
        let mut files = Vec::new();
        for directory in [source.path().to_owned(), source.path().join("Inbox.sbd")] {
            for entry in fs::read_dir(directory).unwrap() {
                let path = entry.unwrap().path();
                let content = path.is_file().then(|| fs::read(&path).unwrap());
                let modified = fs::metadata(&path).unwrap().modified().unwrap();
                files.push((path, content, modified));
            }
        }
        files.sort();
        files
    };
    let allow = |mode: u32| {
        for directory in [source.path().to_owned(), source.path().join("Inbox.sbd")] {
            fs::set_permissions(directory, fs::Permissions::from_mode(mode)).unwrap();
        }
    };
    let before = state();
    allow(0o500);
    let report = import(&mut fixture.store, source.path());
    allow(0o700);
    assert_eq!(report.added, 3);
    assert_eq!(state(), before);
}

#[cfg(unix)]
#[test]
fn links_that_lead_round_in_a_circle_are_not_followed() {
    let (source, _) = source();
    std::os::unix::fs::symlink(source.path(), source.path().join("again")).unwrap();
    assert_eq!(
        counts(&found(source.path())),
        [("Inbox", 2), ("Inbox/Harbour", 1)]
    );
}
