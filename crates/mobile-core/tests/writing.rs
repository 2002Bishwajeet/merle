use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use mail_store::{Key, Store};
use mobile_core::{
    AnswerKind, Draft, DraftFields, FolderRole, KeyDecision, Leaving, Look, MailError, MailStore, Mark,
    MessageTemplate, Person, RecipientKey, RichText, Writing, put_template, typed_people, undo_choices,
};
use tempfile::TempDir;

fn open(directory: &Path) -> Arc<MailStore> {
    let path = directory.join("mail.db");
    Arc::new(MailStore::open(&path.to_string_lossy(), vec![0x11; 32]).unwrap())
}

fn samples() -> (TempDir, Arc<MailStore>) {
    let directory = TempDir::new().unwrap();
    let store = open(directory.path());
    store.add_sample_mail(9).unwrap();
    (directory, store)
}

/// The store itself, as a sync opens it beside the app.
fn beside(directory: &TempDir) -> Store {
    let path = directory.path().join("mail.db");
    Store::open(&path, &Key::from_bytes([0x11; 32])).unwrap()
}

fn account(store: &MailStore) -> u64 {
    store.accounts().unwrap()[0].id
}

fn folder(store: &MailStore, role: FolderRole) -> u64 {
    let folders = store.folders().unwrap();
    folders.into_iter().find(|folder| folder.role == role).unwrap().id
}

/// The conversation of `folder` whose subject starts with `subject`, and its newest email.
fn conversation(store: &MailStore, role: FolderRole, subject: &str) -> (u64, u64) {
    let folder = folder(store, role);
    let listed = store.conversations(folder, None).unwrap();
    let ids = listed.into_iter().map(|listed| listed.id).collect();
    let row = store.threads(folder, ids).unwrap().into_iter().find(|row| {
        row.subject
            .as_deref()
            .is_some_and(|found| found.starts_with(subject))
    });
    let thread = row.unwrap().id;
    let messages = store.conversation(folder, thread).unwrap().messages;
    (thread, messages.last().unwrap().id)
}

fn answer(store: &Arc<MailStore>, subject: &str, kind: AnswerKind) -> Arc<Writing> {
    let (_, message) = conversation(store, FolderRole::Inbox, subject);
    store.clone().answer(message, kind, None).unwrap()
}

fn people(typed: &str) -> Vec<Person> {
    typed_people(Vec::new(), typed, true).people
}

fn emails(people: &[Person]) -> Vec<&str> {
    people.iter().map(|person| person.email.as_str()).collect()
}

fn text(text: &str) -> RichText {
    RichText {
        text: text.to_owned(),
        marks: Vec::new(),
    }
}

/// `writing` with its fields changed.
fn changed(writing: &Writing, change: impl FnOnce(&mut DraftFields)) -> mobile_core::DraftState {
    let mut fields = writing.draft().unwrap().fields;
    change(&mut fields);
    writing.change(fields).unwrap()
}

#[test]
fn what_was_typed_last_is_there_after_the_app_is_ended() {
    let (directory, store) = samples();
    let writing = store.clone().write(account(&store)).unwrap();
    let body = RichText {
        text: "See you on Thursday".to_owned(),
        marks: vec![Mark {
            start: 11,
            end: 19,
            look: Look::Bold,
        }],
    };
    let state = changed(&writing, |fields| {
        fields.to = people("Ada Moreau <ada@example.org>, nor");
        fields.subject = "Thursday".to_owned();
        fields.body = body.clone();
    });
    assert!(state.saved.is_some());
    let before = writing.draft().unwrap();
    // The app is ended without a word: nothing is closed.
    drop((writing, store));

    let store = open(directory.path());
    let after = store.clone().open_draft(before.id).unwrap().draft().unwrap();
    assert_eq!(after, before);
    assert_eq!(after.fields.body, body);
    assert_eq!(emails(&after.fields.to), ["ada@example.org", "nor"]);
    assert_eq!(after.fields.to[0].name, "Ada Moreau");
    let here = store.drafts_here(account(&store)).unwrap();
    assert_eq!(
        (here[0].id, here[0].snippet.as_str()),
        (before.id, "See you on Thursday")
    );
}

#[test]
fn a_message_nothing_was_written_in_leaves_nothing_behind() {
    let (_directory, store) = samples();
    let account = account(&store);
    let untouched = store.clone().write(account).unwrap();
    let id = untouched.draft().unwrap().id;
    assert!(untouched.state().blank);
    assert!(!untouched.put_away().unwrap());
    assert!(
        matches!(untouched.send(None), Err(MailError::Gone)),
        "it isn't sent"
    );
    assert!(matches!(store.clone().open_draft(id), Err(MailError::Gone)));

    let emptied = store.clone().write(account).unwrap();
    changed(&emptied, |fields| fields.body = text("Hello"));
    assert_eq!(store.drafts_here(account).unwrap().len(), 1);
    changed(&emptied, |fields| fields.body = text(" \n"));
    assert!(!emptied.put_away().unwrap());
    assert!(store.drafts_here(account).unwrap().is_empty());

    // Reopened, a subject alone is still worth asking about.
    let titled = store.clone().write(account).unwrap();
    changed(&titled, |fields| fields.subject = "Lisbon".to_owned());
    titled.put_away().unwrap();
    let titled = store.clone().open_draft(titled.draft().unwrap().id).unwrap();
    assert!(!titled.state().blank);
    titled.discard().unwrap();

    // An answer has recipients and a subject of its own accord.
    let answer = answer(&store, "Minutes", AnswerKind::ReplyAll);
    assert!(answer.state().blank);
    changed(&answer, |fields| fields.body = text("Hello"));
    changed(&answer, |fields| fields.body = text(""));
    assert!(!answer.put_away().unwrap());
    assert!(store.drafts_here(account).unwrap().is_empty());
}

#[test]
fn a_change_that_comes_after_the_message_was_discarded_does_not_bring_it_back() {
    let (_directory, store) = samples();
    let writing = store.clone().write(account(&store)).unwrap();
    changed(&writing, |fields| fields.body = text("Hello"));
    writing.discard().unwrap();
    changed(&writing, |fields| fields.body = text("Hello you"));
    assert!(store.drafts_here(account(&store)).unwrap().is_empty());
}

#[test]
fn reply_all_leaves_out_the_user_and_a_second_answer_goes_on_with_the_first() {
    let (_directory, store) = samples();
    let reply = answer(&store, "Minutes", AnswerKind::Reply).draft().unwrap();
    assert_eq!(emails(&reply.fields.to), ["marek@example.org"]);
    assert!(reply.fields.cc.is_empty());

    let all = answer(&store, "Minutes", AnswerKind::ReplyAll);
    let draft = all.draft().unwrap();
    assert_eq!(emails(&draft.fields.to), ["marek@example.org"]);
    assert_eq!(
        emails(&draft.fields.cc),
        ["nora@example.org", "carol@example.net"]
    );
    assert_eq!(draft.fields.subject, "Re: Minutes from Thursday");
    let answered = draft.answers.unwrap();
    assert_eq!(
        (answered.kind, answered.sender.name.as_str()),
        (AnswerKind::ReplyAll, "Marek Dvořák")
    );
    assert!(answered.quoted.contains("> Short this time."), "{answered:?}");

    changed(&all, |fields| fields.body = text("I can bring one."));
    assert!(all.put_away().unwrap());
    let again = answer(&store, "Minutes", AnswerKind::ReplyAll).draft().unwrap();
    assert_eq!(
        (again.id, again.fields.body.text.as_str()),
        (draft.id, "I can bring one.")
    );
}

#[test]
fn a_forward_keeps_the_attachments_and_one_can_be_taken_off() {
    let (_directory, store) = samples();
    let forward = answer(&store, "Invoice 218", AnswerKind::Forward);
    let files = forward.state().files;
    assert_eq!(
        (files[0].name.as_str(), files[0].size, files.len()),
        ("Invoice 218.pdf", 536, 1)
    );
    changed(&forward, |fields| fields.to = people("ada@example.org"));
    let reopened = store.open_draft(forward.draft().unwrap().id).unwrap();
    assert_eq!(reopened.state().files, files);
    reopened.detach(files[0].id).unwrap();
    assert!(reopened.state().files.is_empty());
}

#[test]
fn a_file_is_copied_so_the_app_can_delete_its_own() {
    let (directory, store) = samples();
    let path = directory.path().join("picked");
    std::fs::write(&path, b"notes").unwrap();
    let writing = store.clone().write(account(&store)).unwrap();
    let state = writing.attach("Notes.txt", &path.to_string_lossy()).unwrap();
    let file = state.files[0].clone();
    std::fs::remove_file(&path).unwrap();
    assert_eq!((file.name.as_str(), file.size), ("Notes.txt", 5));
    let gone = writing.attach("Other.txt", &path.to_string_lossy());
    assert!(matches!(gone, Err(MailError::FileUnreadable { name }) if name == "Other.txt"));
    changed(&writing, |fields| fields.to = people("ada@example.org"));
    // Saving to the server reads the copy.
    writing.put_away().unwrap();
    let reopened = store.open_draft(writing.draft().unwrap().id).unwrap();
    assert_eq!(reopened.state().files, [file]);
}

#[test]
fn a_message_goes_encrypted_when_everyone_has_a_key_until_the_user_says_otherwise() {
    let (_directory, store) = samples();
    let writing = store.clone().write(account(&store)).unwrap();
    let state = changed(&writing, |fields| fields.to = people("ines@example.org"));
    assert!(state.encrypted && state.can_encrypt, "{state:?}");
    // Nobody lacks a key while their address is still being typed.
    let state = changed(&writing, |fields| fields.to = people("ines@example.org, no"));
    assert!(state.encrypted && state.notes.is_empty(), "{state:?}");
    let state = changed(&writing, |fields| {
        fields.to = people("ines@example.org, nobody@example.org");
    });
    assert!(!state.encrypted);
    assert!(
        state.notes[0].words.contains("nobody@example.org") && !state.notes[0].stops,
        "{state:?}"
    );

    // Asked for, it stays on, and the message doesn't go to someone without a key.
    assert!(writing.set_encrypted(true).unwrap().encrypted);
    let refused = writing.send(None);
    assert!(matches!(&refused, Err(MailError::CannotSend { why }) if why.contains("nobody@example.org")));
    let state = changed(&writing, |fields| {
        fields.to = people("ines@example.org");
        fields.bcc = people("carol@example.net");
    });
    assert!(state.encrypted && state.problem.unwrap().contains("Bcc"));
    let state = writing.set_encrypted(false).unwrap();
    assert!(!state.encrypted && state.problem.is_none());
    let state = changed(&writing, |fields| fields.bcc.clear());
    assert!(!state.encrypted, "the user turned it off");
}

#[test]
fn a_message_the_screen_calls_encrypted_is_not_sent_in_the_clear_unasked() {
    let (_directory, store) = samples();
    let writing = store.clone().write(account(&store)).unwrap();
    let state = changed(&writing, |fields| {
        fields.to = people("ines@example.org");
        fields.subject = "The keys".to_owned();
    });
    assert_eq!(writing.question(state.encrypted, false), None);

    changed(&writing, |fields| {
        fields.cc = people("Nora Lindqvist <nora@example.org>");
    });
    let why = "It won't be encrypted. Everyone needs a key before Merle can encrypt. Nora has none that Merle knows.";
    for as_it_is in [false, true] {
        assert_eq!(
            writing.question(state.encrypted, as_it_is).as_deref(),
            Some(why),
            "said to send it as it is: {as_it_is}"
        );
    }
    assert_eq!(writing.question(false, false), None, "the screen says so already");

    changed(&writing, |fields| {
        fields.bcc = std::mem::take(&mut fields.to);
        fields.cc = people("carol@example.net");
        fields.subject.clear();
    });
    assert_eq!(
        writing.question(true, false).unwrap(),
        "It won't be encrypted. Bcc recipients can't read encrypted mail. It has no subject."
    );
    writing.set_encrypted(false).unwrap();
    assert_eq!(writing.question(true, true), None, "the user turned it off");
}

#[test]
fn the_answer_to_an_encrypted_email_is_encrypted_and_stays_on_the_phone() {
    let (_directory, store) = samples();
    let reply = answer(&store, "Keys to the flat", AnswerKind::Reply);
    assert!(reply.state().encrypted);
    changed(&reply, |fields| fields.body = text("Thank you"));
    reply.put_away().unwrap();
    let here = store.drafts_here(account(&store)).unwrap();
    assert!(here[0].encrypted && here[0].person.name == "Inès Laurent");
}

#[test]
fn a_message_that_cannot_go_says_why_and_one_handed_over_can_be_taken_back() {
    let (_directory, store) = samples();
    let account = account(&store);
    let writing = store.clone().write(account).unwrap();
    changed(&writing, |fields| fields.body = text("I attached the plan."));
    let refused = writing.send(None).unwrap_err().to_string();
    assert_eq!(refused, "Add a recipient to send the message.");
    let state = changed(&writing, |fields| fields.to = people("nobody@example"));
    assert!(state.problem.unwrap().contains("nobody@example"));
    let state = changed(&writing, |fields| fields.to = people("nobody@example.org"));
    assert_eq!(state.problem, None);
    assert_eq!(
        writing.question(state.encrypted, false).unwrap(),
        "It has no subject. It mentions an attachment, and no file is attached."
    );

    assert_eq!(writing.question(state.encrypted, true), None);
    writing.send(None).unwrap();
    assert!(store.drafts_here(account).unwrap().is_empty(), "it is being sent");
    assert!(matches!(writing.send(None), Err(MailError::Gone)));
    changed(&writing, |fields| fields.body = text("too late"));
    writing.put_away().unwrap();
    let Draft { id, .. } = writing.draft().unwrap();
    let back = store.clone().open_draft(id).unwrap().draft().unwrap();
    assert_eq!(back.fields.body.text, "I attached the plan.");
    assert_eq!(store.drafts_here(account).unwrap().len(), 1);
}

#[test]
fn a_message_begun_elsewhere_goes_on_here_and_stays_one_message() {
    let (_directory, store) = samples();
    let drafts = folder(&store, FolderRole::Drafts);
    let (thread, _) = conversation(&store, FolderRole::Drafts, "Questions about the lease");
    let begun = store.clone().edit_draft(drafts, thread, None).unwrap();
    let draft = begun.draft().unwrap();
    assert_eq!(emails(&draft.fields.to), ["carol@example.net"]);
    assert!(draft.fields.body.text.starts_with("Hello Carol,"));
    let again = store.clone().edit_draft(drafts, thread, None).unwrap();
    assert_eq!(again.draft().unwrap().id, draft.id);
    let inbox = folder(&store, FolderRole::Inbox);
    let (thread, _) = conversation(&store, FolderRole::Inbox, "Minutes");
    assert!(matches!(
        store.edit_draft(inbox, thread, None),
        Err(MailError::Gone)
    ));
}

#[test]
fn a_changed_draft_that_goes_to_trash_is_not_saved_to_drafts_after() {
    let (directory, store) = samples();
    let drafts = folder(&store, FolderRole::Drafts);
    let (thread, _) = conversation(&store, FolderRole::Drafts, "Questions about the lease");
    let waiting = || {
        let beside = beside(&directory);
        let next = beside.next_action(engine::AccountId(account(&store))).unwrap();
        next.map(|queued| queued.action)
    };
    for to_the_folder in [false, true] {
        let writing = store.clone().edit_draft(drafts, thread, None).unwrap();
        changed(&writing, |fields| {
            fields.subject = format!("Lease {to_the_folder}");
        });
        assert!(writing.put_away().unwrap());
        assert!(matches!(waiting(), Some(engine::Action::AppendDraft { .. })));

        let trash = folder(&store, FolderRole::Trash);
        let trashed = match to_the_folder {
            true => store.move_to(drafts, thread, trash),
            false => store.trash(drafts, thread),
        };
        assert!(matches!(waiting(), Some(engine::Action::Move { .. })));
        store.undo(&trashed.unwrap()).unwrap();
        assert!(
            matches!(waiting(), Some(engine::Action::AppendDraft { .. })),
            "the server gets what was written last"
        );
        let back = store.clone().edit_draft(drafts, thread, None).unwrap();
        assert_eq!(
            back.draft().unwrap().fields.subject,
            format!("Lease {to_the_folder}")
        );
        back.put_away().unwrap();
    }
}

#[test]
fn a_draft_left_in_trash_is_gone_once_the_app_starts_again() {
    let (directory, store) = samples();
    let drafts = folder(&store, FolderRole::Drafts);
    let (thread, _) = conversation(&store, FolderRole::Drafts, "Questions about the lease");
    let writing = store.clone().edit_draft(drafts, thread, None).unwrap();
    changed(&writing, |fields| fields.subject = "Lease".into());
    assert!(writing.put_away().unwrap());
    let trashed = store.trash(drafts, thread).unwrap();
    drop((writing, store));
    let store = open(directory.path());
    store.undo(&trashed).unwrap();
    let begun = store.edit_draft(drafts, thread, None).unwrap();
    let subject = begun.draft().unwrap().fields.subject;
    assert_eq!(
        subject, "Questions about the lease",
        "only the server's copy is left"
    );
}

#[test]
fn of_two_drafts_in_one_conversation_the_one_asked_for_opens() {
    let (_directory, store) = samples();
    let drafts = folder(&store, FolderRole::Drafts);
    let (thread, newest) = conversation(&store, FolderRole::Drafts, "Questions about the lease");
    let messages = store.conversation(drafts, thread).unwrap().messages;
    assert_eq!(messages.len(), 2);
    let subject = |message: Option<u64>| {
        let writing = store.clone().edit_draft(drafts, thread, message).unwrap();
        writing.draft().unwrap().fields.subject
    };
    assert_eq!(subject(Some(messages[0].id)), "The list of furniture");
    assert_eq!(subject(Some(newest)), "Questions about the lease");
    assert_eq!(subject(None), "Questions about the lease");
    let (_, elsewhere) = conversation(&store, FolderRole::Inbox, "Minutes");
    let refused = store.clone().edit_draft(drafts, thread, Some(elsewhere));
    assert!(matches!(refused, Err(MailError::Gone)));
}

#[test]
fn people_are_suggested_with_whether_they_have_a_key_and_not_twice() {
    let (_directory, store) = samples();
    let writing = store.clone().write(account(&store)).unwrap();
    let suggested = |typed: &str| {
        let found = writing.suggest(typed).unwrap();
        let found = found.into_iter().map(|found| (found.person.email, found.has_key));
        found.collect::<Vec<_>>()
    };
    assert_eq!(suggested("Inè"), [("ines@example.org".to_owned(), true)]);
    assert_eq!(suggested("marek"), [("marek@example.org".to_owned(), false)]);
    changed(&writing, |fields| fields.to = people("Ines@example.org"));
    assert!(suggested("Inè").is_empty());
}

#[test]
fn commas_end_an_address_and_leaving_the_field_ends_the_last() {
    let typed = "\"Moreau, Ada\" <ada@example.org>, nora@exam";
    let going_on = typed_people(Vec::new(), typed, false);
    assert_eq!(going_on.people[0].name, "Moreau, Ada");
    assert_eq!((going_on.people.len(), going_on.rest.as_str()), (1, "nora@exam"));
    assert!(!going_on.whole);
    let more = typed_people(going_on.people, "ADA@example.org, nora@example.org", false);
    assert_eq!(emails(&more.people), ["ada@example.org"], "nobody twice");
    assert!(more.whole);
    let left = typed_people(Vec::new(), typed, true);
    assert_eq!(emails(&left.people), ["ada@example.org", "nora@exam"]);
    assert_eq!(left.rest, "");
}

#[test]
fn files_no_server_would_take_are_refused_before_they_are_copied() {
    let (directory, store) = samples();
    let path = directory.path().join("film");
    std::fs::File::create(&path)
        .unwrap()
        .set_len(100_000_001)
        .unwrap();
    let writing = store.clone().write(account(&store)).unwrap();
    let refused = writing.attach("Film.mov", &path.to_string_lossy());
    assert!(matches!(
        refused,
        Err(MailError::FilesTooLarge { megabytes: 100 })
    ));
    assert!(writing.state().blank);
}

/// A message to Nora, handed over to go `at`. Gives its id.
fn handed_over(store: &Arc<MailStore>, subject: &str, at: Option<SystemTime>) -> u64 {
    let writing = store.clone().write(account(store)).unwrap();
    changed(&writing, |fields| {
        fields.to = people("nora@example.org");
        fields.subject = subject.to_owned();
    });
    writing.send(at).unwrap();
    writing.draft().unwrap().id
}

fn scheduled(store: &MailStore) -> Vec<(u64, Leaving)> {
    let groups = store.scheduled().unwrap().into_iter();
    groups
        .flat_map(|group| {
            group
                .messages
                .into_iter()
                .map(move |message| (message.id, group.leaving))
        })
        .collect()
}

/// In whole seconds, as the store keeps it.
fn tomorrow() -> SystemTime {
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap();
    SystemTime::UNIX_EPOCH + Duration::from_secs(now.as_secs() + 86_400)
}

#[test]
fn a_sent_message_waits_for_undo_and_leaving_the_app_ends_the_wait() {
    let (directory, store) = samples();
    assert_eq!(store.undo_seconds().unwrap(), 10);
    store.set_undo_seconds(30).unwrap();
    assert_eq!(store.undo_seconds().unwrap(), 30);

    let sent_at = SystemTime::now();
    let undone = handed_over(&store, "Undone", None);
    let leaves = beside(&directory).next_send_at(engine::AccountId(account(&store)));
    let wait = leaves.unwrap().unwrap().duration_since(sent_at).unwrap();
    assert!((30..=32).contains(&wait.as_secs()), "{wait:?}");
    assert_eq!(scheduled(&store), [], "it can still be undone");
    let back = store.clone().open_draft(undone).unwrap();
    assert_eq!(back.draft().unwrap().fields.subject, "Undone");
    assert!(back.taken_back(), "it may have been opened from Drafts");
    assert!(!store.clone().open_draft(undone).unwrap().taken_back());
    assert_eq!(store.send_undoable_now().unwrap(), 0, "it isn't being sent");

    let sent = handed_over(&store, "Sent", None);
    let later = tomorrow();
    let kept = handed_over(&store, "Later", Some(later));
    assert_eq!(store.send_undoable_now().unwrap(), 1);
    assert_eq!(
        scheduled(&store),
        [(sent, Leaving::WhenOnline), (kept, Leaving::At { at: later })]
    );
}

#[test]
fn a_message_that_is_due_counts_as_being_sent_until_it_is_gone() {
    let (directory, store) = samples();
    // Whether it is being sent while the server can be reached, and while it can't.
    let sending = || [true, false].map(|online| store.is_sending(online).unwrap());
    handed_over(&store, "Tomorrow", Some(tomorrow()));
    let draft = handed_over(&store, "Now", None);
    assert_eq!(sending(), [false, false], "one can be undone, one has its time");
    store.send_undoable_now().unwrap();
    assert_eq!(sending(), [true, false]);

    let account = engine::AccountId(account(&store));
    let mut sync = beside(&directory);
    let taken = sync.take_drafts_due(account, SystemTime::now()).unwrap();
    assert_eq!(taken.iter().map(|taken| taken.id).collect::<Vec<_>>(), [draft]);
    assert_eq!(sending(), [true, true]);
    sync.set_uncertain(draft, true).unwrap();
    assert_eq!(sending(), [true, true], "the server is being given it");
    sync.set_uncertain(draft, false).unwrap();
    sync.leave_waiting(account).unwrap();
    assert_eq!(sending(), [true, false], "it is tried again");
    sync.remove_draft(draft).unwrap();
    assert_eq!(sending(), [false, false]);
}

#[test]
fn a_scheduled_message_can_be_changed_moved_or_sent_now() {
    let (_directory, store) = samples();
    let at = tomorrow();
    let draft = handed_over(&store, "Lisbon in March", Some(at));
    let row = store.scheduled().unwrap().remove(0).messages.remove(0);
    assert_eq!(
        (row.id, row.subject.as_deref(), row.person.email.as_str()),
        (draft, Some("Lisbon in March"), "nora@example.org")
    );

    let later = at + Duration::from_secs(3_600);
    store.send_at(draft, Some(later)).unwrap();
    assert_eq!(scheduled(&store), [(draft, Leaving::At { at: later })]);

    let writing = store.clone().open_draft(draft).unwrap();
    assert_eq!(scheduled(&store), [], "it is being written again");
    assert!(writing.taken_back());
    assert!(matches!(store.send_at(draft, None), Err(MailError::Gone)));
    writing.send(Some(at)).unwrap();

    store.send_at(draft, None).unwrap();
    assert_eq!(scheduled(&store), [(draft, Leaving::WhenOnline)]);
    assert!(matches!(store.send_at(draft + 1, None), Err(MailError::Gone)));
}

#[test]
fn a_time_that_has_passed_while_it_was_picked_sends_nothing() {
    let (_directory, store) = samples();
    let passed = SystemTime::now() - Duration::from_secs(60);
    let writing = store.clone().write(account(&store)).unwrap();
    changed(&writing, |fields| fields.to = people("nora@example.org"));
    assert!(matches!(
        writing.send(Some(passed)),
        Err(MailError::CannotDo { .. })
    ));
    assert_eq!(scheduled(&store), []);
    let at = tomorrow();
    assert_eq!(writing.send(Some(at)).unwrap(), at, "it can still be sent");

    let draft = writing.draft().unwrap().id;
    assert!(matches!(
        store.send_at(draft, Some(passed)),
        Err(MailError::CannotDo { .. })
    ));
    assert_eq!(scheduled(&store), [(draft, Leaving::At { at })]);
}

#[test]
fn sending_says_when_the_time_to_undo_is_over() {
    let (directory, store) = samples();
    let writing = store.clone().write(account(&store)).unwrap();
    changed(&writing, |fields| fields.to = people("nora@example.org"));
    let leaves = writing.send(None).unwrap();
    let kept = beside(&directory).next_send_at(engine::AccountId(account(&store)));
    assert_eq!(kept.unwrap(), Some(leaves));
}

#[test]
fn what_goes_out_in_the_same_minute_or_waits_for_the_server_is_one_group() {
    let (_directory, store) = samples();
    let minute = tomorrow()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        / 60;
    let at = |seconds| SystemTime::UNIX_EPOCH + Duration::from_secs(minute * 60 + seconds);
    let first = handed_over(&store, "First", Some(at(1)));
    let next_minute = handed_over(&store, "Next minute", Some(at(60)));
    let second = handed_over(&store, "Second", Some(at(59)));
    let waiting = [
        handed_over(&store, "Waiting", None),
        handed_over(&store, "Waiting too", None),
    ];
    store.send_undoable_now().unwrap();
    let groups = store.scheduled().unwrap().into_iter();
    let ids = groups.map(|group| {
        group
            .messages
            .iter()
            .map(|message| message.id)
            .collect::<Vec<_>>()
    });
    assert_eq!(
        ids.collect::<Vec<_>>(),
        [waiting.to_vec(), vec![first, second], vec![next_minute]]
    );
}

#[test]
fn a_scheduled_message_is_deleted_and_one_being_written_is_not() {
    let (_directory, store) = samples();
    let draft = handed_over(&store, "Never mind", Some(tomorrow()));
    store.delete_scheduled(draft).unwrap();
    assert_eq!(scheduled(&store), []);
    assert!(
        store.clone().open_draft(draft).is_err(),
        "it isn't left in Drafts"
    );
    let writing = store.clone().write(account(&store)).unwrap();
    changed(&writing, |fields| fields.subject = "Kept".to_owned());
    let kept = writing.draft().unwrap().id;
    assert!(matches!(store.delete_scheduled(kept), Err(MailError::Gone)));
    assert!(store.open_draft(kept).is_ok());
}

#[test]
fn why_a_message_is_encrypted_or_not_is_said() {
    let (_directory, store) = samples();
    let writing = store.clone().write(account(&store)).unwrap();
    let to = |typed: &str| {
        changed(&writing, |fields| fields.to = people(typed));
        writing.state().encryption
    };
    let rule = "Everyone needs a key before Merle can encrypt.";
    assert_eq!(writing.state().encryption, rule);
    let nora = "Nora Lindqvist <nora@example.org>";
    assert_eq!(to(nora), format!("{rule} Nora has none that Merle knows."));
    assert_eq!(
        to(&format!(
            "{nora}, pim@example.org, \"Conti, Paola\" <paola@example.net>, ines@example.org"
        )),
        format!("{rule} Nora, pim@example.org and Conti, Paola have none that Merle knows.")
    );
    store.find_key("paola@example.net").unwrap();
    writing.check_keys().unwrap();
    assert_eq!(to("paola@example.net"), rule, "hers was found and isn't in use");
    assert_eq!(to("ines@example.org"), "Only the people it goes to can read it.");
    let off = writing.set_encrypted(false).unwrap();
    assert_eq!(off.encryption, "Everyone has a key, so Merle can encrypt it.");
}

#[test]
fn someone_in_two_fields_is_named_once_by_their_first_name() {
    let (_directory, store) = samples();
    let writing = store.clone().write(account(&store)).unwrap();
    changed(&writing, |fields| {
        fields.to = people("Nora Lindqvist <nora@example.org>");
        fields.cc = people("NORA@example.org, pim@example.org");
    });
    let given: Vec<_> = writing.recipients().into_iter().map(|to| to.given).collect();
    assert_eq!(given, ["Nora", "pim@example.org"]);
}

#[test]
fn everyone_a_message_goes_to_is_named_with_their_key() {
    let (_directory, store) = samples();
    let writing = store.clone().write(account(&store)).unwrap();
    changed(&writing, |fields| {
        fields.to = people("ines@example.org");
        fields.cc = people("nora@example.org, carol@exam");
    });
    let keys = || {
        let recipients = writing.recipients().into_iter();
        let keys = recipients.map(|to| (to.person.email, to.key));
        keys.collect::<Vec<_>>()
    };
    assert_eq!(
        keys(),
        [
            ("ines@example.org".to_owned(), RecipientKey::Ready),
            (
                "nora@example.org".to_owned(),
                RecipientKey::Missing {
                    domain: "example.org".to_owned()
                }
            )
        ]
    );

    // A rejected key counts as none, and one taken back into use counts at once.
    let (_, message) = conversation(&store, FolderRole::Inbox, "Keys to the flat");
    let key = store
        .open_message(message, false)
        .unwrap()
        .protection
        .unwrap()
        .key
        .unwrap();
    let decide = |decision| {
        store
            .decide_key("ines@example.org", key.fingerprint.clone(), decision)
            .unwrap();
        writing.check_keys().unwrap()
    };
    decide(KeyDecision::Rejected);
    assert!(matches!(keys()[0].1, RecipientKey::Missing { .. }));
    changed(&writing, |fields| fields.cc.clear());
    assert!(
        decide(KeyDecision::Accepted).encrypted,
        "everyone has a key again"
    );
    assert_eq!(keys()[0].1, RecipientKey::Ready);
}

#[test]
fn a_key_found_online_is_used_once_it_is_accepted() {
    let (_directory, store) = samples();
    let writing = store.clone().write(account(&store)).unwrap();
    changed(&writing, |fields| fields.to = people("paola@example.net"));
    let key = || writing.recipients().remove(0).key;
    let missing = RecipientKey::Missing {
        domain: "example.net".to_owned(),
    };
    assert_eq!(key(), missing);

    assert_eq!(store.find_key("Paola@example.net").unwrap(), None);
    assert!(!writing.check_keys().unwrap().encrypted, "nobody accepted it");
    let RecipientKey::NotInUse { key: found } = key() else {
        panic!("it isn't kept: {:?}", key());
    };
    assert_eq!(found.email, "paola@example.net");
    store
        .decide_key("paola@example.net", found.fingerprint, KeyDecision::Accepted)
        .unwrap();
    assert!(writing.check_keys().unwrap().encrypted);
    assert_eq!(key(), RecipientKey::Ready);

    let kept = store.find_key("paola@example.net").unwrap().unwrap();
    assert!(
        kept.ends_with("but kept the one you already decided on."),
        "{kept}"
    );
    let nothing = store.find_key("nora@example.org").unwrap();
    assert_eq!(nothing.as_deref(), Some("No key found for nora@example.org."));
    let failed = store.find_key("offline@example.net").unwrap_err().to_string();
    assert_eq!(
        failed,
        "Merle couldn't look for the key of offline@example.net. Try again once this phone is online."
    );
}

#[test]
fn keys_are_looked_for_by_themselves_only_when_that_is_on() {
    let (_directory, store) = samples();
    let writing = store.clone().write(account(&store)).unwrap();
    changed(&writing, |fields| fields.to = people("paola@example.net"));
    let look = || {
        writing.look_for_keys().unwrap();
        writing.recipients().remove(0).key
    };
    store.set_find_keys(false).unwrap();
    assert!(matches!(look(), RecipientKey::Missing { .. }));
    store.set_find_keys(true).unwrap();
    assert!(matches!(look(), RecipientKey::NotInUse { .. }));
}

const STUDIO: &str = "studio@example.net";

#[test]
fn the_signature_goes_with_the_identity_a_message_is_sent_from() {
    let (directory, store) = samples();
    let account = account(&store);
    store
        .save_identity(
            account,
            Some("bea@example.org".to_owned()),
            "Bea Moreau",
            "bea@example.org",
            "Bea\n",
        )
        .unwrap();
    let writing = store.clone().write(account).unwrap();
    let shown = |draft: Draft| (draft.from.email, draft.from.name, draft.signature);
    let bea = || {
        (
            "bea@example.org".to_owned(),
            "Bea Moreau".to_owned(),
            "Bea".to_owned(),
        )
    };
    assert_eq!(shown(writing.draft().unwrap()), bea());
    changed(&writing, |fields| {
        fields.to = people("ines@example.org");
        fields.body = text("See you there.");
    });
    assert!(writing.state().encrypted);

    let studio = writing.send_from(STUDIO).unwrap();
    let id = studio.id;
    assert_eq!(studio.fields.body, text("See you there."));
    let as_studio = (
        STUDIO.to_owned(),
        "Bea Moreau, studio".to_owned(),
        "Studio Moreau, Paris".to_owned(),
    );
    assert_eq!(shown(studio), as_studio);
    assert!(!writing.state().encrypted, "the studio has no key of its own");
    drop(writing);
    let draft = beside(&directory).draft(id).unwrap().unwrap();
    assert_eq!(draft.from.email, STUDIO, "it is kept at once");

    let writing = store.open_draft(id).unwrap();
    assert_eq!(shown(writing.draft().unwrap()), as_studio);
    assert_eq!(writing.identities().len(), 2);
    let refused = writing.send_from("nobody@example.org").unwrap_err().to_string();
    assert_eq!(refused, "The account no longer sends from nobody@example.org.");
    assert_eq!(shown(writing.send_from("bea@example.org").unwrap()), bea());
}

#[test]
fn identities_are_added_changed_made_the_default_and_removed() {
    let (directory, store) = samples();
    let account = account(&store);
    let listed = || {
        let identities = store.identities(account).unwrap().into_iter();
        let listed = identities.map(|of| (of.email, of.name, of.signature, of.is_default));
        listed.collect::<Vec<_>>()
    };
    let identity = |email: &str, name: &str, signature: &str, is_default| {
        (
            email.to_owned(),
            name.to_owned(),
            signature.to_owned(),
            is_default,
        )
    };
    let bea = |is_default| identity("bea@example.org", "Bea Moreau", "", is_default);
    let save = |replacing: Option<&str>, name: &str, email: &str| {
        store.save_identity(
            account,
            replacing.map(str::to_owned),
            name,
            email,
            "Bea, for the choir\n\n",
        )
    };
    save(None, " ", " choir@example.org ").unwrap();
    store.remove_identity(account, STUDIO).unwrap();
    let choir = |is_default| identity("choir@example.org", "", "Bea, for the choir", is_default);
    assert_eq!(listed(), [bea(true), choir(false)]);

    // Another app set where answers go, which stays.
    let mut kept = beside(&directory).accounts().unwrap().remove(0);
    let answers = Some(engine::Address {
        name: None,
        email: "all@choir.example".to_owned(),
    });
    let mut with_answers = kept.identities.with_email("choir@example.org").unwrap().clone();
    with_answers.reply_to.clone_from(&answers);
    kept.identities.replace("choir@example.org", with_answers);
    beside(&directory).save_account(&kept).unwrap();
    save(Some("choir@example.org"), "Bea", "singers@example.org").unwrap();
    let kept = beside(&directory).accounts().unwrap().remove(0);
    let saved = kept.identities.with_email("singers@example.org").unwrap();
    assert_eq!(saved.reply_to, answers);

    store
        .set_default_identity(account, "singers@example.org")
        .unwrap();
    let singers = identity("singers@example.org", "Bea", "Bea, for the choir", true);
    assert_eq!(listed(), [bea(false), singers]);
    let draft = store.clone().write(account).unwrap().draft().unwrap();
    assert_eq!(draft.from.email, "singers@example.org");

    let refused = |result: Result<(), MailError>| result.unwrap_err().to_string();
    assert_eq!(
        refused(save(None, "", "bea")),
        "Enter an email address, such as name@example.org."
    );
    assert_eq!(
        refused(save(None, "", "BEA@example.org")),
        "The account already sends from BEA@example.org."
    );
    assert_eq!(
        refused(save(Some("choir@example.org"), "", "choir@example.org")),
        "The account no longer sends from choir@example.org."
    );
    store.remove_identity(account, "singers@example.org").unwrap();
    assert_eq!(
        refused(store.remove_identity(account, "bea@example.org")),
        "An account needs an address to send from."
    );
    assert_eq!(listed(), [bea(true)]);
}

#[test]
fn a_new_message_starts_without_formatting_when_the_user_wants_plain_text() {
    let (_directory, store) = samples();
    let plain = || {
        let writing = store.clone().write(account(&store)).unwrap();
        (store.plain_text().unwrap(), writing.draft().unwrap().plain)
    };
    assert_eq!(plain(), (false, false));
    store.set_plain_text(true).unwrap();
    assert_eq!(plain(), (true, true));
    assert_eq!(undo_choices(), [5, 10, 15, 20, 25, 30]);
    for seconds in undo_choices() {
        store.set_undo_seconds(seconds).unwrap();
        assert_eq!(store.undo_seconds().unwrap(), seconds);
    }
}

#[test]
fn a_template_goes_in_at_the_cursor_and_gives_only_a_message_without_a_subject_its_own() {
    let (directory, store) = samples();
    let template = store.templates().unwrap().remove(0);
    assert_eq!(template.name, "Studio address and opening hours");
    assert_eq!(template.body.marks.len(), 1);
    let writing = store.clone().write(account(&store)).unwrap();
    changed(&writing, |fields| fields.body = text("🥐 Hello,\n\nBea"));
    let put = |at| {
        let fields = writing.draft().unwrap().fields;
        writing
            .change(put_template(template.clone(), fields, at))
            .unwrap();
        writing.draft().unwrap().fields
    };
    let first = put(10);
    assert_eq!(first.subject, "Visiting the studio");
    assert_eq!(first.body.text, format!("🥐 Hello,\n{}\nBea", template.body.text));
    let bold = |mark: &Mark, by| Mark {
        start: mark.start + by,
        end: mark.end + by,
        look: Look::Bold,
    };
    assert_eq!(first.body.marks, [bold(&template.body.marks[0], 10)]);

    changed(&writing, |fields| {
        fields.subject = "Saturday".to_owned();
        fields.body = text("");
    });
    let second = put(0);
    assert_eq!(second.subject, "Saturday");
    assert_eq!(second.body, template.body);

    let changed = MessageTemplate {
        name: " Hours ".to_owned(),
        subject: String::new(),
        ..template.clone()
    };
    store.save_template(changed).unwrap();
    drop((writing, store));
    let store = open(directory.path());
    let kept = store.templates().unwrap();
    assert_eq!(
        kept,
        [MessageTemplate {
            name: "Hours".to_owned(),
            subject: String::new(),
            ..template.clone()
        }]
    );
    store.delete_template(kept[0].id.unwrap()).unwrap();
    assert!(store.templates().unwrap().is_empty());
    let refused = |template| store.save_template(template).unwrap_err().to_string();
    let new = MessageTemplate { id: None, ..template };
    assert_eq!(refused(kept[0].clone()), "That template was deleted.");
    let nameless = MessageTemplate {
        name: " ".to_owned(),
        ..new.clone()
    };
    assert_eq!(refused(nameless), "A template needs a name.");
    let empty = MessageTemplate {
        body: text("\n"),
        ..new
    };
    assert_eq!(refused(empty), "Write what the template puts in a message.");
}
