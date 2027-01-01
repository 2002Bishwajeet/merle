use std::path::Path;

use mobile_core::{
    Body, FactKind, Folder, FolderRole, KeyDecision, KeyState, MailError, MailStore, OpenedMessage,
    RemoteImages, ThreadSummary, TrustTone, UnsubscribeWay,
};
use tempfile::TempDir;

const KEY: [u8; 32] = [0x11; 32];

fn open(directory: &Path) -> MailStore {
    let path = directory.join("mail.db");
    MailStore::open(&path.to_string_lossy(), KEY.to_vec()).unwrap()
}

/// A store of its own with one sample conversation of each kind.
fn samples() -> (TempDir, MailStore) {
    let directory = TempDir::new().unwrap();
    let store = open(directory.path());
    store.add_sample_mail(10).unwrap();
    (directory, store)
}

fn folder(store: &MailStore, role: FolderRole) -> Folder {
    let folders = store.folders().unwrap();
    folders.into_iter().find(|folder| folder.role == role).unwrap()
}

fn ids(store: &MailStore, folder: u64) -> Vec<u64> {
    let listed = store.conversations(folder, None).unwrap();
    listed.into_iter().map(|listed| listed.id).collect()
}

fn rows(store: &MailStore, role: FolderRole) -> Vec<ThreadSummary> {
    let folder = folder(store, role).id;
    store.threads(folder, ids(store, folder)).unwrap()
}

fn row_from(store: &MailStore, role: FolderRole, name: &str) -> ThreadSummary {
    let mut rows = rows(store, role).into_iter();
    rows.find(|row| row.person.name.starts_with(name)).unwrap()
}

/// The newest email of `name`'s conversation, opened.
fn newest_from(store: &MailStore, role: FolderRole, name: &str, load_images: bool) -> OpenedMessage {
    let thread = row_from(store, role, name).id;
    let conversation = store.conversation(folder(store, role).id, thread).unwrap();
    store
        .open_message(conversation.messages.last().unwrap().id, load_images)
        .unwrap()
}

fn page(message: &OpenedMessage) -> &str {
    match &message.body {
        Body::Html { page } => page,
        other => panic!("not a page: {other:?}"),
    }
}

#[test]
fn ten_thousand_conversations_are_paged_newest_first() {
    let directory = TempDir::new().unwrap();
    let store = open(directory.path());
    store.add_sample_mail(10_000).unwrap();
    let inbox = folder(&store, FolderRole::Inbox);
    assert_eq!(inbox.unread, 6);
    assert!(inbox.updated.is_some());

    let listed = store.conversations(inbox.id, None).unwrap();
    assert_eq!(listed.len(), 10_000);
    assert!(listed.is_sorted_by(|a, b| a.date >= b.date));
    let ids: Vec<u64> = listed.iter().map(|listed| listed.id).collect();
    let page = store.threads(inbox.id, ids[5_000..5_050].to_vec()).unwrap();
    let paged: Vec<_> = page.iter().map(|row| (row.id, row.date)).collect();
    let expected: Vec<_> = listed[5_000..5_050].iter().map(|l| (l.id, l.date)).collect();
    assert_eq!(paged, expected);
    let first = &store.threads(inbox.id, ids).unwrap()[0];
    assert!(first.unread);
    assert_eq!(
        (first.person.name.as_str(), first.subject.as_deref()),
        ("Inès Laurent", Some("Keys to the flat on rue Lepic"))
    );
}

#[test]
fn a_page_holds_at_most_two_hundred_rows() {
    let directory = TempDir::new().unwrap();
    let store = open(directory.path());
    store.add_sample_mail(250).unwrap();
    assert_eq!(rows(&store, FolderRole::Inbox).len(), 200);
}

#[test]
fn mail_is_there_after_opening_again_and_sample_mail_is_added_once() {
    let directory = TempDir::new().unwrap();
    open(directory.path()).add_sample_mail(3).unwrap();
    let store = open(directory.path());
    assert_eq!(rows(&store, FolderRole::Inbox).len(), 3);
    store.add_sample_mail(3).unwrap();
    assert_eq!(store.accounts().unwrap().len(), 1);
}

#[test]
fn another_key_does_not_open_the_store() {
    let directory = TempDir::new().unwrap();
    drop(open(directory.path()));
    let path = directory.path().join("mail.db");
    let opened = |key: Vec<u8>| MailStore::open(&path.to_string_lossy(), key).err();
    assert!(matches!(opened(vec![0x22; 32]), Some(MailError::WrongKey)));
    assert!(matches!(
        opened(vec![0x11; 16]),
        Some(MailError::KeyLength { length: 16 })
    ));
}

#[test]
fn the_tabs_share_out_the_inbox() {
    let (_directory, store) = samples();
    let inbox = folder(&store, FolderRole::Inbox).id;
    let tabs = store.tabs().unwrap();
    assert_eq!(
        (tabs[0].id.as_str(), tabs[0].name.as_str()),
        ("primary", "Primary")
    );
    let in_tab = |tab: &str| store.conversations(inbox, Some(tab.to_owned())).unwrap().len();
    let filed: usize = tabs.iter().map(|tab| in_tab(&tab.id)).sum();
    assert!((1..10).contains(&in_tab("primary")), "{}", in_tab("primary"));
    assert_eq!(filed, 10);
    // The other folders have no tabs.
    let sent = folder(&store, FolderRole::Sent).id;
    let of_a_tab = store.conversations(sent, Some("promotions".to_owned())).unwrap();
    assert_eq!(of_a_tab, store.conversations(sent, None).unwrap());
}

#[test]
fn an_email_to_a_p384_key_is_decrypted_and_its_signature_checked() {
    let (_directory, store) = samples();
    let row = row_from(&store, FolderRole::Inbox, "Inès");
    assert!(row.encrypted);
    assert_eq!(row.snippet, "");
    let message = newest_from(&store, FolderRole::Inbox, "Inès", false);
    let Body::Text { paragraphs } = &message.body else {
        panic!("not text: {:?}", message.body)
    };
    assert!(paragraphs.join("\n").contains("The street door code is 4071B"));
    assert_eq!(message.recipients, None);
    assert!(message.decrypted);
    let protection = message.protection.unwrap();
    assert_eq!(
        protection.line,
        "Encrypted · Signed by ines@example.org · Subject not signed"
    );
    assert_eq!(protection.tone, TrustTone::Unchecked);
    let facts: Vec<_> = protection
        .facts
        .iter()
        .map(|fact| (fact.kind, fact.tone, fact.title.as_str()))
        .collect();
    assert_eq!(
        facts,
        [
            (FactKind::Encryption, TrustTone::Good, "Encrypted to your key"),
            (
                FactKind::Signature,
                TrustTone::Unchecked,
                "Signed by ines@example.org"
            ),
        ]
    );
    let encryption = &protection.facts[0].detail;
    assert!(
        encryption.ends_with("It isn't protected against future quantum computers."),
        "{encryption}"
    );
    let key = protection.key.unwrap();
    assert_eq!((key.state, key.groups.len()), (KeyState::Checked, 10));
    assert_eq!(key.groups.concat(), key.fingerprint);
    assert!(key.checked_at.is_some());
}

#[test]
fn a_key_is_checked_only_when_it_is_the_one_shown() {
    let (_directory, store) = samples();
    let protection = || {
        newest_from(&store, FolderRole::Inbox, "Carol", false)
            .protection
            .unwrap()
    };
    let before = protection();
    let key = before.key.unwrap();
    assert!(before.review_key);
    assert_eq!(
        (before.tone, key.state),
        (TrustTone::Unchecked, KeyState::NotChecked)
    );

    let other = key.fingerprint.chars().rev().collect();
    let refused = store.decide_key(&key.email, other, KeyDecision::Checked);
    assert!(matches!(refused, Err(MailError::KeyChanged)));
    assert!(protection().review_key);

    store
        .decide_key(&key.email, key.fingerprint.clone(), KeyDecision::Checked)
        .unwrap();
    let after = protection();
    assert!(!after.review_key);
    assert_eq!(after.key.unwrap().state, KeyState::Checked);

    store
        .decide_key(&key.email, key.fingerprint, KeyDecision::Rejected)
        .unwrap();
    let refused = protection();
    assert_eq!(refused.tone, TrustTone::Failed);
    let kinds: Vec<_> = refused.facts.iter().map(|fact| fact.kind).collect();
    assert_eq!(
        kinds,
        [FactKind::Signature, FactKind::Encryption],
        "what failed comes first"
    );
}

#[test]
fn text_changed_after_it_was_signed_is_told_first() {
    let (_directory, store) = samples();
    let message = newest_from(&store, FolderRole::Inbox, "Hugo", false);
    assert!(!message.decrypted, "only signed");
    let protection = message.protection.unwrap();
    assert_eq!(protection.tone, TrustTone::Failed);
    assert_eq!(protection.facts[0].title, "The signature failed");
    assert!(protection.facts[0].detail.contains("Hugo Brandt"));
}

#[test]
fn remote_images_wait_until_they_are_asked_for() {
    let (_directory, store) = samples();
    let opened = |load| newest_from(&store, FolderRole::Inbox, "Atelier", load);
    let blocked = opened(false);
    assert_eq!(blocked.images, RemoteImages::Blocked);
    assert!(!page(&blocked).contains("https://vasseur.example/proof-a.jpg"));
    assert!(page(&blocked).contains("default-src 'none'; img-src data:; style-src 'unsafe-inline'\""));

    let loaded = opened(true);
    assert_eq!(loaded.images, RemoteImages::Loaded);
    assert!(page(&loaded).contains("src=\"https://vasseur.example/proof-a.jpg\""));

    assert_eq!(
        opened(false).images,
        RemoteImages::Blocked,
        "asked for that one time only"
    );
    store.always_load_images(&blocked.sender.email, true).unwrap();
    assert_eq!(opened(false).images, RemoteImages::Loaded);
}

#[test]
fn junk_never_loads_remote_images() {
    let (_directory, store) = samples();
    store.always_load_images("desk@parcels.example", true).unwrap();
    let junk = newest_from(&store, FolderRole::Junk, "Parcel", true);
    assert_eq!(junk.images, RemoteImages::NeverInJunk);
    assert!(!page(&junk).contains("parcels.example"));
}

#[test]
fn a_conversation_has_the_answers_in_sent() {
    let (_directory, store) = samples();
    let row = row_from(&store, FolderRole::Inbox, "Nora");
    let conversation = store
        .conversation(folder(&store, FolderRole::Inbox).id, row.id)
        .unwrap();
    let senders: Vec<_> = conversation
        .messages
        .iter()
        .map(|message| message.sender.name.split(' ').next().unwrap())
        .collect();
    assert_eq!(senders, ["Nora", "Bea", "Nora", "Nora", "Bea", "Nora"]);
    assert_eq!(
        row_from(&store, FolderRole::Sent, "Nora").person.email,
        "nora@example.org"
    );
}

#[test]
fn everyone_an_email_went_to_is_named_with_you_last() {
    let (_directory, store) = samples();
    let minutes = newest_from(&store, FolderRole::Inbox, "Marek", false);
    assert_eq!(
        minutes.recipients.as_deref(),
        Some("To Nora Lindqvist, Carol Jones and you")
    );
    assert_eq!(minutes.correspondents, 3);
    let invoice = newest_from(&store, FolderRole::Inbox, "Paola", false);
    assert_eq!(invoice.attachments[0].name, "Invoice 218.pdf");
}

#[test]
fn archiving_and_deleting_can_be_undone_and_marks_stay() {
    let (_directory, store) = samples();
    let inbox = folder(&store, FolderRole::Inbox).id;
    let thread = row_from(&store, FolderRole::Inbox, "Nora").id;
    for (file, role) in [
        (MailStore::archive as fn(&_, _, _) -> _, FolderRole::Archive),
        (MailStore::trash, FolderRole::Trash),
    ] {
        let change = file(&store, inbox, thread).unwrap();
        assert!(!ids(&store, inbox).contains(&thread));
        assert_eq!(ids(&store, folder(&store, role).id), [thread]);
        store.undo(&change).unwrap();
        assert!(ids(&store, inbox).contains(&thread));
    }

    let trash = folder(&store, FolderRole::Trash).id;
    store.trash(inbox, thread).unwrap();
    let refused = store.trash(trash, thread).err().unwrap().to_string();
    assert!(refused.contains("in Trash already"), "{refused}");
    assert_eq!(ids(&store, trash), [thread]);
    let (_directory, store) = samples();
    let inbox = folder(&store, FolderRole::Inbox).id;
    let thread = row_from(&store, FolderRole::Inbox, "Nora").id;

    store.set_starred(inbox, thread, true).unwrap();
    let newest = store.conversation(inbox, thread).unwrap().messages.pop().unwrap();
    assert!(newest.unread);
    store.mark_read(newest.folder, newest.id, true).unwrap();
    let row = row_from(&store, FolderRole::Inbox, "Nora");
    assert_eq!((row.starred, row.unread), (true, false));
    store.set_starred(inbox, thread, false).unwrap();
    assert!(!row_from(&store, FolderRole::Inbox, "Nora").starred);
}

#[test]
fn the_mailboxes_come_in_the_desktops_order_with_what_can_be_done_in_them() {
    let (_directory, store) = samples();
    let folders = store.folders().unwrap();
    let rules: Vec<_> = folders
        .iter()
        .map(|folder| (folder.role, folder.can_archive, folder.can_trash))
        .collect();
    assert_eq!(
        rules,
        [
            (FolderRole::Inbox, true, true),
            (FolderRole::Sent, true, true),
            (FolderRole::Drafts, false, true),
            (FolderRole::Archive, false, true),
            (FolderRole::Junk, false, true),
            (FolderRole::Trash, false, false),
        ]
    );
}

#[test]
fn a_conversation_opens_with_its_newest_email_and_the_unread_ones_before() {
    let (_directory, store) = samples();
    let inbox = folder(&store, FolderRole::Inbox).id;
    let thread = row_from(&store, FolderRole::Inbox, "Nora").id;
    let conversation = || store.conversation(inbox, thread).unwrap();
    let messages = conversation().messages;
    let received: Vec<_> = messages
        .iter()
        .filter(|message| message.folder == inbox)
        .collect();
    for (message, read) in received.iter().zip([false, true, false, true]) {
        store.mark_read(inbox, message.id, read).unwrap();
    }
    let expected = [received[0].id, received[2].id, received[3].id];
    assert_eq!(conversation().opens, expected);
}

#[test]
fn an_account_taken_off_the_phone_takes_its_mail_along() {
    let (_directory, store) = samples();
    let account = store.accounts().unwrap()[0].id;
    store.remove_account(account).unwrap();
    assert!(store.accounts().unwrap().is_empty());
    assert!(store.folders().unwrap().is_empty());
}

#[test]
fn the_account_is_named_by_who_it_sends_as() {
    let directory = TempDir::new().unwrap();
    let store = open(directory.path());
    store.add_sample_mail(1).unwrap();
    let accounts = store.accounts().unwrap();
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0].person.email, "bea@example.org");
}

#[test]
fn an_email_whose_body_is_not_here_says_so() {
    let directory = TempDir::new().unwrap();
    let store = open(directory.path());
    store.add_sample_mail(12).unwrap();
    let older = newest_from(&store, FolderRole::Inbox, "Jonas", false);
    assert_eq!(older.body, Body::NotDownloaded);
    let refused = store.download(older.id, None).unwrap_err();
    assert_eq!(
        refused.to_string(),
        "This phone no longer has the password of bea@example.org."
    );
}

#[test]
fn the_samples_have_an_invitation_a_list_to_leave_and_a_file_that_opens() {
    let (_directory, store) = samples();
    let inbox = folder(&store, FolderRole::Inbox).id;
    let open = |subject: &str| {
        let mut rows = rows(&store, FolderRole::Inbox).into_iter();
        let thread = rows
            .find(|row| row.subject.as_deref() == Some(subject))
            .unwrap()
            .id;
        let conversation = store.conversation(inbox, thread).unwrap();
        store.open_message(conversation.messages[0].id, false).unwrap()
    };

    assert_eq!(
        open("Two proofs of the winter poster").unsubscribe.unwrap().way,
        UnsubscribeWay::Mail {
            to: "leave@vasseur.example".to_owned()
        }
    );
    let sketch = open("Sketch of the programme");
    let invitation = sketch.invitation.unwrap();
    assert_eq!(invitation.title, "The programme");
    assert!(invitation.answers.is_some());
    assert_eq!(sketch.attachments[0].name, "Programme.pdf");
    assert!(open("Invoice 218").attachments[0].opens);
}
