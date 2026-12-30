use std::path::Path;
use std::sync::Arc;

use mobile_core::{
    AnswerKind, Draft, DraftFields, FolderRole, Look, MailError, MailStore, Mark, Person, RichText, Writing,
    typed_people,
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
    assert!(matches!(untouched.send(), Err(MailError::Gone)), "it isn't sent");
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
    let refused = writing.send();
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
    let refused = writing.send().unwrap_err().to_string();
    assert_eq!(refused, "Add a recipient to send the message.");
    let state = changed(&writing, |fields| fields.to = people("nobody@example"));
    assert!(state.problem.unwrap().contains("nobody@example"));
    let state = changed(&writing, |fields| fields.to = people("nobody@example.org"));
    assert_eq!(state.problem, None);
    assert_eq!(
        state.question.unwrap(),
        "It has no subject. It mentions an attachment, and no file is attached."
    );

    writing.send().unwrap();
    assert!(store.drafts_here(account).unwrap().is_empty(), "it is being sent");
    assert!(matches!(writing.send(), Err(MailError::Gone)));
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
