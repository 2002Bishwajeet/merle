//! Message rules (#163): how they are kept, and what they do to new Inbox mail and to a folder, from
//! the engine's fake server into a real store.

mod common;

use common::{Fixture, account, open};
use engine::testing::{FakeServer, FakeSession};
use engine::{
    AccountId, Action, Condition, Flags, ImapSession, Listed, MailboxId, MailboxRole, Matches, Operator,
    Protocol, Rule, RuleAction, RuleId, RuleRefused, RuleRun, RuleScope, TextField, Uid, UidRange, replay,
    run_rules, sync_account,
};
use mail_store::{Error, Store};

const ACCOUNT: AccountId = AccountId(1);
const FOLDERS: [&str; 5] = ["Bills", "Work", "Archive", "Trash", "INBOX"];

fn text(field: TextField, operator: Operator, value: &str) -> Condition {
    Condition::Text {
        field,
        operator,
        value: value.into(),
    }
}

fn subject(value: &str) -> Condition {
    text(TextField::Subject, Operator::Contains, value)
}

fn rule(condition: Condition, actions: &[RuleAction]) -> Rule {
    Rule {
        account: ACCOUNT,
        name: "Rule".into(),
        enabled: true,
        matches: Matches::All,
        conditions: vec![condition],
        actions: actions.to_vec(),
    }
}

fn to(folder: &str) -> RuleAction {
    RuleAction::Move(folder.into())
}

fn raw(id: &str, subject: &str) -> Vec<u8> {
    format!(
        "From: Ann <ann@shop.example>\r\nTo: <alice1@example.com>\r\nSubject: {subject}\r\n\
         Message-ID: <{id}@example.org>\r\nX-Kind: {subject}\r\n\r\nHello\r\n"
    )
    .into_bytes()
}

fn server() -> FakeServer {
    let server = FakeServer::new("ada", "secret");
    for (name, role) in [
        ("Bills", None),
        ("Work", None),
        ("Archive", Some(MailboxRole::Archive)),
        ("Trash", Some(MailboxRole::Trash)),
    ] {
        server.add_mailbox(name, role);
    }
    server
}

async fn session(server: &FakeServer) -> FakeSession {
    let mut session = server.session();
    session.login("ada", "secret").await.unwrap();
    session
}

async fn sync(server: &FakeServer, store: &mut Store) {
    let mut imap = session(server).await;
    let replayed = replay(&mut imap, store, ACCOUNT).await;
    assert_eq!((replayed.refused, replayed.stopped), (vec![], None));
    sync_account(&mut imap, store, ACCOUNT, |_| {}).await.unwrap();
}

/// An empty account that has synced, with `rules`.
async fn ready(rules: Vec<Rule>) -> (FakeServer, Fixture) {
    let server = server();
    let mut fixture = open();
    sync(&server, &mut fixture.store).await;
    for rule in rules {
        fixture.store.save_rule(None, rule).unwrap();
    }
    (server, fixture)
}

async fn run(server: &FakeServer, store: &mut Store, scope: RuleScope) -> RuleRun {
    let mut run = RuleRun::default();
    let connect = async || Ok(session(server).await);
    run_rules(Some(connect), store, ACCOUNT, scope, &mut run, async |_| {})
        .await
        .unwrap();
    run
}

/// Syncs what was delivered, runs the rules on it and makes on the server what they do.
async fn arrives(server: &FakeServer, store: &mut Store, mail: &[Vec<u8>]) -> RuleRun {
    for raw in mail {
        server.deliver("INBOX", raw).unwrap();
    }
    sync(server, store).await;
    let run = run(server, store, RuleScope::NewMail).await;
    sync(server, store).await;
    run
}

fn mailbox(store: &Store, name: &str) -> MailboxId {
    let mailboxes = store.mailboxes(ACCOUNT).unwrap();
    mailboxes.into_iter().find(|(_, m)| m.name == name).unwrap().0
}

/// The subjects and flags of the mail in `name` on the server.
async fn on_server(server: &FakeServer, name: &str) -> Vec<(String, Flags)> {
    let mut imap = session(server).await;
    imap.select(name).await.unwrap();
    let all = UidRange::new(Uid::new(1).unwrap(), Uid::new(u32::MAX).unwrap()).unwrap();
    let found = imap.fetch_summaries(all).await.unwrap().into_iter();
    found
        .map(|m| (m.envelope.subject.unwrap_or_default(), m.flags))
        .collect()
}

/// The folders with mail of `subject` on the server, then those the store shows it in.
async fn places(server: &FakeServer, store: &Store, subject: &str) -> (Vec<String>, Vec<String>) {
    let (mut there, mut here) = (Vec::new(), Vec::new());
    for name in FOLDERS {
        let found = on_server(server, name).await;
        there.extend(
            found
                .iter()
                .filter(|(s, _)| s == subject)
                .map(|_| name.to_owned()),
        );
        let id = mailbox(store, name);
        for thread in store.threads(id).unwrap() {
            let mail = store.thread_messages(id, thread).unwrap();
            let same = mail
                .iter()
                .filter(|m| m.envelope.subject.as_deref() == Some(subject));
            here.extend(same.map(|_| name.to_owned()));
        }
    }
    (there, here)
}

fn both(places: &[&str]) -> (Vec<String>, Vec<String>) {
    let places: Vec<String> = places.iter().map(|&place| place.to_owned()).collect();
    (places.clone(), places)
}

#[tokio::test(flavor = "current_thread")]
async fn each_condition_picks_the_new_mail_it_names() {
    let big = format!(
        "From: Bob <bob@work.example>\r\nTo: <alice1@example.com>\r\nCc: <team@work.example>\r\n\
         Subject: big\r\nMessage-ID: <big@example.org>\r\nX-Kind: report\r\n\
         Reply-To: =?UTF-8?Q?J=C3=BCrgen?= <j@work.example>\r\nMIME-Version: 1.0\r\n\
         Content-Type: multipart/mixed; boundary=b\r\n\r\n--b\r\n\r\nHi\r\n--b\r\n\
         Content-Type: application/pdf; name=a.pdf\r\nContent-Disposition: attachment; filename=a.pdf\r\n\r\n\
         {}\r\n--b--\r\n",
        "x".repeat(3000)
    );
    let header = TextField::Header("X-Kind".into());
    for (condition, picked) in [
        (text(TextField::From, Operator::Contains, "@work"), "big"),
        (text(TextField::From, Operator::ContainsNot, "bob"), "small"),
        (
            text(TextField::Recipients, Operator::Is, "team@work.example"),
            "big",
        ),
        (text(TextField::Subject, Operator::BeginsWith, "sm"), "small"),
        (text(header, Operator::EndsWith, "port"), "big"),
        (
            text(TextField::Header("Reply-To".into()), Operator::Contains, "Jürgen"),
            "big",
        ),
        (Condition::LargerThan(2000), "big"),
        (Condition::SmallerThan(2000), "small"),
        (Condition::Attachment(true), "big"),
        (Condition::Attachment(false), "small"),
    ] {
        let (server, mut fixture) = ready(vec![rule(condition.clone(), &[to("Bills")])]).await;
        let mail = [big.clone().into_bytes(), raw("small", "small")];
        let run = arrives(&server, &mut fixture.store, &mail).await;
        let moved: Vec<String> = on_server(&server, "Bills")
            .await
            .into_iter()
            .map(|(s, _)| s)
            .collect();
        assert_eq!(
            (run.changed, moved),
            (1, vec![picked.to_owned()]),
            "{condition:?}"
        );
    }
}

#[tokio::test(flavor = "current_thread")]
async fn a_rule_runs_only_on_the_mail_of_its_account() {
    let (server, mut fixture) = ready(vec![]).await;
    fixture.store.save_account(&account(2)).unwrap();
    let others = Rule {
        account: AccountId(2),
        ..rule(subject("bill"), &[RuleAction::Flag])
    };
    fixture.store.save_rule(None, others).unwrap();
    let run = arrives(&server, &mut fixture.store, &[raw("1", "bill")]).await;
    assert_eq!(run, RuleRun::default());
}

#[tokio::test(flavor = "current_thread")]
async fn each_action_reaches_the_server() {
    let flags = |seen, flagged, tag: &str| Flags {
        seen,
        flagged,
        keywords: tag.split_whitespace().map(str::to_owned).collect(),
        ..Flags::default()
    };
    for (action, places_after, flags_after) in [
        (to("Bills"), vec!["Bills"], flags(false, false, "")),
        (
            RuleAction::Copy("Work".into()),
            vec!["Work", "INBOX"],
            flags(false, false, ""),
        ),
        (RuleAction::MarkRead, vec!["INBOX"], flags(true, false, "")),
        (RuleAction::Flag, vec!["INBOX"], flags(false, true, "")),
        (
            RuleAction::Tag("todo".into()),
            vec!["INBOX"],
            flags(false, false, "todo"),
        ),
        (RuleAction::Delete, vec!["Trash"], flags(false, false, "")),
    ] {
        let (server, mut fixture) = ready(vec![rule(subject("bill"), std::slice::from_ref(&action))]).await;
        arrives(&server, &mut fixture.store, &[raw("1", "bill")]).await;
        assert_eq!(
            places(&server, &fixture.store, "bill").await,
            both(&places_after),
            "{action:?}"
        );
        let kept = on_server(&server, places_after[0]).await;
        assert_eq!(kept, [("bill".to_owned(), flags_after)], "{action:?}");
    }
}

#[tokio::test(flavor = "current_thread")]
async fn rules_run_in_order_until_one_stops_or_takes_the_message() {
    let (server, mut fixture) = ready(vec![
        rule(subject("stop"), &[RuleAction::Flag, RuleAction::Stop]),
        rule(subject("take"), &[to("Bills"), RuleAction::MarkRead]),
        rule(
            text(TextField::Subject, Operator::ContainsNot, "nowhere"),
            &[RuleAction::Flag],
        ),
    ])
    .await;
    let mail = [raw("1", "stop"), raw("2", "take"), raw("3", "plain")];
    arrives(&server, &mut fixture.store, &mail).await;
    let is = |subject: &str, seen, flagged| {
        let flags = Flags {
            seen,
            flagged,
            ..Flags::default()
        };
        (subject.to_owned(), flags)
    };
    assert_eq!(
        (
            on_server(&server, "INBOX").await,
            on_server(&server, "Bills").await
        ),
        (
            vec![is("stop", false, true), is("plain", false, true)],
            vec![is("take", true, false)]
        )
    );
}

#[tokio::test(flavor = "current_thread")]
async fn new_mail_is_ruled_once_and_history_never() {
    let server = server();
    server.deliver("INBOX", &raw("old", "old bill")).unwrap();
    let mut fixture = open();
    let store = &mut fixture.store;
    sync(&server, store).await;
    let flag = store
        .save_rule(None, rule(subject("bill"), &[RuleAction::Flag]))
        .unwrap();
    let first = arrives(&server, store, &[raw("new", "new bill")]).await;
    assert_eq!(
        on_server(&server, "INBOX")
            .await
            .iter()
            .map(|(_, f)| f.flagged)
            .collect::<Vec<_>>(),
        [false, true]
    );
    store.enable_rule(flag, false).unwrap();
    arrives(&server, store, &[raw("off", "bill while off")]).await;
    store.enable_rule(flag, true).unwrap();
    let again = arrives(&server, store, &[]).await;
    server.change_uid_validity("INBOX").unwrap();
    let renumbered = arrives(&server, store, &[]).await;
    assert_eq!((first.changed, again.changed, renumbered.changed), (1, 0, 0));
}

#[tokio::test(flavor = "current_thread")]
async fn mail_put_back_in_the_inbox_is_not_ruled_again() {
    let (server, mut fixture) = ready(vec![rule(subject("bill"), &[to("Bills")])]).await;
    let store = &mut fixture.store;
    let run = arrives(&server, store, &[raw("1", "bill")]).await;
    for undo in &run.undo {
        store.undo(undo).unwrap();
    }
    let back = arrives(&server, store, &[]).await;
    assert_eq!(
        (back.changed, places(&server, store, "bill").await),
        (0, both(&["INBOX"]))
    );
}

#[tokio::test(flavor = "current_thread")]
async fn a_message_delivered_again_later_is_ruled_too() {
    let (server, mut fixture) = ready(vec![rule(subject("bill"), &[to("Bills")])]).await;
    let store = &mut fixture.store;
    let first = arrives(&server, store, &[raw("1", "bill")]).await;
    let second = arrives(&server, store, &[raw("1", "bill")]).await;
    assert_eq!(
        (
            first.changed,
            second.changed,
            places(&server, store, "bill").await.0
        ),
        (1, 1, vec!["Bills".to_owned(), "Bills".to_owned()])
    );
}

#[tokio::test(flavor = "current_thread")]
async fn two_copies_of_a_message_put_back_in_the_inbox_are_not_ruled_again() {
    let (server, mut fixture) = ready(vec![rule(subject("bill"), &[to("Bills")])]).await;
    let store = &mut fixture.store;
    let run = arrives(&server, store, &[raw("1", "bill"), raw("1", "bill")]).await;
    for undo in &run.undo {
        store.undo(undo).unwrap();
    }
    let back = arrives(&server, store, &[]).await;
    assert_eq!((back.changed, on_server(&server, "INBOX").await.len()), (0, 2));
}

#[tokio::test(flavor = "current_thread")]
async fn undoing_a_move_leaves_the_copy_filed_before() {
    for synced in [false, true] {
        let (server, mut fixture) = ready(vec![rule(subject("bill"), &[to("Bills")])]).await;
        let store = &mut fixture.store;
        arrives(&server, store, &[raw("1", "bill")]).await;
        server.deliver("INBOX", &raw("1", "bill")).unwrap();
        sync(&server, store).await;
        let second = run(&server, store, RuleScope::NewMail).await;
        if synced {
            sync(&server, store).await;
        } else {
            replay(&mut session(&server).await, store, ACCOUNT).await;
        }
        store.undo(&second.undo[0]).unwrap();
        sync(&server, store).await;
        assert_eq!(
            places(&server, store, "bill").await,
            both(&["Bills", "INBOX"]),
            "synced: {synced}"
        );
    }
}

#[tokio::test(flavor = "current_thread")]
async fn a_copy_and_a_move_to_one_folder_are_both_undone() {
    for synced in [false, true] {
        let copy = rule(subject("bill"), &[RuleAction::Copy("Bills".into())]);
        let (server, mut fixture) = ready(vec![copy, rule(subject("bill"), &[to("Bills")])]).await;
        let store = &mut fixture.store;
        server.deliver("INBOX", &raw("1", "bill")).unwrap();
        sync(&server, store).await;
        let run = run(&server, store, RuleScope::NewMail).await;
        if synced {
            sync(&server, store).await;
        } else {
            replay(&mut session(&server).await, store, ACCOUNT).await;
        }
        for undo in &run.undo {
            store.undo(undo).unwrap();
        }
        sync(&server, store).await;
        assert_eq!(
            places(&server, store, "bill").await,
            both(&["INBOX"]),
            "synced: {synced}"
        );
    }
}

/// Mail with a small image its HTML shows, which has no file name.
fn with_inline_image() -> Vec<u8> {
    b"From: Ann <ann@shop.example>\r\nSubject: news\r\nMessage-ID: <news@example.org>\r\n\
      MIME-Version: 1.0\r\nContent-Type: multipart/related; boundary=b\r\n\r\n--b\r\n\
      Content-Type: text/html\r\n\r\n<img src=\"cid:logo\">\r\n--b\r\nContent-Type: image/png\r\n\
      Content-ID: <logo>\r\nContent-Disposition: inline\r\n\r\nPNG\r\n--b--\r\n"
        .to_vec()
}

#[tokio::test(flavor = "current_thread")]
async fn an_attachment_is_the_same_whether_or_not_the_body_is_stored() {
    for stored in [false, true] {
        let without = rule(Condition::Attachment(false), &[RuleAction::Flag]);
        let with = rule(Condition::Attachment(true), &[to("Bills")]);
        let (server, mut fixture) = ready(vec![without, with]).await;
        let store = &mut fixture.store;
        let uid = server.deliver("INBOX", &with_inline_image()).unwrap();
        sync(&server, store).await;
        if stored {
            let message = store.message_at(mailbox(store, "INBOX"), uid).unwrap().unwrap();
            store.save_body(message.id, &with_inline_image()).unwrap();
        }
        run(&server, store, RuleScope::NewMail).await;
        sync(&server, store).await;
        let flagged = Flags {
            flagged: true,
            ..Flags::default()
        };
        assert_eq!(
            on_server(&server, "INBOX").await,
            [("news".to_owned(), flagged)],
            "stored: {stored}"
        );
    }
}

#[tokio::test(flavor = "current_thread")]
async fn a_rule_waits_for_what_the_server_turns_away_for_now() {
    let kind = text(TextField::Header("X-Kind".into()), Operator::Is, "bill");
    for (condition, command) in [
        (kind, "fetch_sections"),
        (Condition::LargerThan(1), "fetch_structures"),
    ] {
        let (server, mut fixture) = ready(vec![rule(condition, &[to("Bills")])]).await;
        let store = &mut fixture.store;
        server.deliver("INBOX", &raw("1", "bill")).unwrap();
        sync(&server, store).await;
        let refusal = engine::Error::Deferred("[LIMIT] NO later".into());
        server.fail_next(command, refusal.clone());
        let mut refused = RuleRun::default();
        let connect = async || Ok(session(&server).await);
        let scope = RuleScope::NewMail;
        let ended = run_rules(Some(connect), store, ACCOUNT, scope, &mut refused, async |_| {}).await;
        let again = run(&server, store, scope).await;
        assert_eq!(
            (ended, refused.changed, again.changed),
            (Err(refusal), 0, 1),
            "{command}"
        );
    }
}

#[tokio::test(flavor = "current_thread")]
async fn a_message_the_server_cannot_send_leaves_the_others_to_the_rules() {
    let kind = text(TextField::Header("X-Kind".into()), Operator::Is, "bill");
    for condition in [kind, Condition::LargerThan(1)] {
        let (server, mut fixture) = ready(vec![rule(condition.clone(), &[to("Bills")])]).await;
        let mail = ["1", "2", "3"].map(|id| raw(id, "bill"));
        server.break_message("INBOX", Uid::new(2).unwrap());
        let run = arrives(&server, &mut fixture.store, &mail).await;
        assert_eq!(run.changed, 2, "{condition:?}");
    }
}

#[tokio::test(flavor = "current_thread")]
async fn mail_that_comes_in_while_the_inbox_syncs_is_ruled_with_the_rest() {
    let (server, mut fixture) = ready(vec![rule(subject("bill"), &[to("Bills")])]).await;
    server.without_condstore();
    let store = &mut fixture.store;
    server.deliver("INBOX", &raw("1", "bill")).unwrap();
    let late = server.clone();
    server.after_next("select", move || {
        late.deliver("INBOX", &raw("2", "bill")).unwrap();
    });
    sync(&server, store).await;
    let run = run(&server, store, RuleScope::NewMail).await;
    assert_eq!(run.changed, 2);
}

/// An account whose rule has queued a copy of new mail to Work. When `filed`, the server holds that mail
/// there already, which the store doesn't know yet.
async fn copied_to_work(filed: bool) -> (FakeServer, Fixture, RuleRun) {
    let copy = RuleAction::Copy("Work".into());
    let (server, mut fixture) = ready(vec![rule(subject("bill"), &[copy])]).await;
    let store = &mut fixture.store;
    server.deliver("INBOX", &raw("1", "bill")).unwrap();
    sync(&server, store).await;
    if filed {
        server.deliver("Work", &raw("1", "bill")).unwrap();
    }
    let run = run(&server, store, RuleScope::NewMail).await;
    (server, fixture, run)
}

#[tokio::test(flavor = "current_thread")]
async fn undoing_a_copy_leaves_the_one_the_server_had_before() {
    for synced in [false, true] {
        let (server, mut fixture, run) = copied_to_work(true).await;
        let store = &mut fixture.store;
        if synced {
            sync(&server, store).await;
        } else {
            let mut imap = session(&server).await;
            replay(&mut imap, store, ACCOUNT).await;
        }
        store.undo(&run.undo[0]).unwrap();
        sync(&server, store).await;
        assert_eq!(
            places(&server, store, "bill").await,
            both(&["Work", "INBOX"]),
            "synced: {synced}"
        );
    }
}

#[tokio::test(flavor = "current_thread")]
async fn undoing_a_copy_the_server_refused_deletes_nothing() {
    let (server, mut fixture, run) = copied_to_work(false).await;
    let store = &mut fixture.store;
    let full = engine::Error::Protocol("[OVERQUOTA] NO full".into());
    server.fail_next("copy_messages", full);
    let mut imap = session(&server).await;
    let refused = replay(&mut imap, store, ACCOUNT).await.refused.len();
    server.deliver("Work", &raw("1", "bill")).unwrap();
    store.undo(&run.undo[0]).unwrap();
    replay(&mut imap, store, ACCOUNT).await;
    sync(&server, store).await;
    assert_eq!(
        (refused, places(&server, store, "bill").await),
        (1, both(&["Work", "INBOX"]))
    );
}

#[tokio::test(flavor = "current_thread")]
async fn a_copy_undone_while_the_server_makes_it_is_taken_back() {
    let (server, mut fixture, run) = copied_to_work(false).await;
    let store = &mut fixture.store;
    store.claim(run.undo[0].queued).unwrap();
    store.undo(&run.undo[0]).unwrap();
    sync(&server, store).await;
    assert_eq!(places(&server, store, "bill").await, both(&["INBOX"]));
}

/// What a run does with every action that can go together, then its undo: before the server made it, or
/// after.
async fn undone(made: bool) {
    let all = [
        RuleAction::MarkRead,
        RuleAction::Flag,
        RuleAction::Tag("todo".into()),
        RuleAction::Copy("Work".into()),
        to("Bills"),
    ];
    let (server, mut fixture) = ready(vec![rule(subject("bill"), &all)]).await;
    let store = &mut fixture.store;
    server.deliver("INBOX", &raw("1", "bill")).unwrap();
    sync(&server, store).await;
    let run = run(&server, store, RuleScope::NewMail).await;
    if made {
        sync(&server, store).await;
        assert_eq!(places(&server, store, "bill").await, both(&["Bills", "Work"]));
    }
    for undo in &run.undo {
        store.undo(undo).unwrap();
    }
    sync(&server, store).await;
    let untouched = vec![("bill".to_owned(), Flags::default())];
    assert_eq!(
        (
            places(&server, store, "bill").await,
            on_server(&server, "INBOX").await
        ),
        (both(&["INBOX"]), untouched)
    );
}

#[tokio::test(flavor = "current_thread")]
async fn a_run_is_undone_before_the_server_made_it() {
    undone(false).await;
}

#[tokio::test(flavor = "current_thread")]
async fn a_run_is_undone_after_the_server_made_it() {
    undone(true).await;
}

#[tokio::test(flavor = "current_thread")]
async fn run_now_goes_through_a_chosen_folder_only() {
    let server = server();
    server.deliver("INBOX", &raw("1", "bill")).unwrap();
    server.deliver("Archive", &raw("2", "bill")).unwrap();
    let mut fixture = open();
    let store = &mut fixture.store;
    sync(&server, store).await;
    store
        .save_rule(None, rule(subject("bill"), &[to("Bills")]))
        .unwrap();
    let archive = RuleScope::Mailbox(mailbox(store, "Archive"));
    let changed = run(&server, store, archive).await.changed;
    sync(&server, store).await;
    let after_archive = places(&server, store, "bill").await;
    let inbox = RuleScope::Mailbox(mailbox(store, "INBOX"));
    run(&server, store, inbox).await;
    sync(&server, store).await;
    assert_eq!(
        (changed, after_archive, places(&server, store, "bill").await),
        (1, both(&["Bills", "INBOX"]), both(&["Bills", "Bills"]))
    );
}

#[tokio::test(flavor = "current_thread")]
async fn run_now_twice_makes_one_copy() {
    let actions = [RuleAction::Flag, RuleAction::Copy("Work".into())];
    let (server, mut fixture) = ready(vec![rule(subject("bill"), &actions)]).await;
    let store = &mut fixture.store;
    arrives(&server, store, &[raw("1", "bill")]).await;
    let inbox = RuleScope::Mailbox(mailbox(store, "INBOX"));
    let again = run(&server, store, inbox).await;
    sync(&server, store).await;
    assert_eq!(
        (again, places(&server, store, "bill").await),
        (RuleRun::default(), both(&["Work", "INBOX"]))
    );
}

#[tokio::test(flavor = "current_thread")]
async fn more_mail_than_a_batch_is_gone_through_to_the_end() {
    let (server, mut fixture) = ready(vec![rule(subject("bill"), &[RuleAction::Flag])]).await;
    let mail: Vec<_> = (0..120).map(|n| raw(&n.to_string(), "bill")).collect();
    let run = arrives(&server, &mut fixture.store, &mail).await;
    assert_eq!(run.changed, 120);
}

#[tokio::test(flavor = "current_thread")]
async fn a_tag_is_left_out_where_the_server_keeps_none() {
    let server = server();
    server.without_keywords();
    let mut fixture = open();
    sync(&server, &mut fixture.store).await;
    let tag = rule(subject("bill"), &[RuleAction::Tag("todo".into())]);
    fixture.store.save_rule(None, tag).unwrap();
    let run = arrives(&server, &mut fixture.store, &[raw("1", "bill")]).await;
    assert_eq!(run, RuleRun::default());
}

#[tokio::test(flavor = "current_thread")]
async fn a_rule_follows_its_folder_and_rests_once_that_is_deleted() {
    let (server, mut fixture) = renamed_here().await;
    let store = &mut fixture.store;
    assert_eq!(store.rules(ACCOUNT).unwrap()[0].1.actions, [to("Invoices")]);
    let delete = Action::DeleteMailbox {
        name: "Invoices".into(),
    };
    store.queue(ACCOUNT, &delete).unwrap();
    let run = arrives(&server, store, &[raw("1", "bill")]).await;
    assert_eq!(run, RuleRun::default());
}

/// A rule into Bills, which is renamed here to Invoices.
async fn renamed_here() -> (FakeServer, Fixture) {
    let (server, mut fixture) = ready(vec![rule(subject("bill"), &[to("Bills")])]).await;
    let rename = Action::RenameMailbox {
        from: "Bills".into(),
        to: "Invoices".into(),
    };
    fixture.store.queue(ACCOUNT, &rename).unwrap();
    (server, fixture)
}

#[tokio::test(flavor = "current_thread")]
async fn a_rule_goes_back_to_its_folder_when_the_server_refuses_the_rename() {
    let (server, mut fixture) = renamed_here().await;
    let store = &mut fixture.store;
    server.fail_next("rename_mailbox", engine::Error::Protocol("[NOPERM] NO".into()));
    let refused = replay(&mut session(&server).await, store, ACCOUNT).await.refused;
    let names: Vec<_> = store
        .mailboxes(ACCOUNT)
        .unwrap()
        .into_iter()
        .map(|(_, m)| m.name)
        .collect();
    assert_eq!(
        (
            refused.len(),
            names,
            &store.rules(ACCOUNT).unwrap()[0].1.actions[..]
        ),
        (
            1,
            ["Archive", "Bills", "INBOX", "Trash", "Work"]
                .map(String::from)
                .to_vec(),
            &[to("Bills")][..]
        )
    );
    arrives(&server, store, &[raw("1", "bill")]).await;
    assert_eq!(places(&server, store, "bill").await, both(&["Bills"]));
}

#[tokio::test(flavor = "current_thread")]
async fn a_rule_keeps_the_new_name_when_the_answer_to_the_rename_was_lost() {
    let (server, mut fixture) = renamed_here().await;
    let store = &mut fixture.store;
    let mut imap = session(&server).await;
    imap.rename_mailbox("Bills", "Invoices").await.unwrap();
    arrives(&server, store, &[raw("1", "bill")]).await;
    assert_eq!(
        (
            &store.rules(ACCOUNT).unwrap()[0].1.actions[..],
            on_server(&server, "Invoices").await.len()
        ),
        (&[to("Invoices")][..], 1)
    );
}

#[test]
fn rules_run_and_are_undone_on_a_pop3_account() {
    let mut store = open().store;
    let account = engine::Account {
        protocol: Protocol::Pop3 {
            delete_after_days: None,
        },
        ..account(2)
    };
    store.save_account(&account).unwrap();
    let header = text(TextField::Header("X-Kind".into()), Operator::Is, "bill");
    let actions = [RuleAction::Flag, RuleAction::Copy("Archive".into()), to("Trash")];
    let pop3 = Rule {
        account: account.id,
        ..rule(header, &actions)
    };
    store.save_rule(None, pop3).unwrap();
    let listed = Listed {
        number: 1,
        uidl: "a".into(),
        size: 100,
    };
    store
        .save_download(account.id, &listed, &raw("1", "bill"))
        .unwrap();
    let flags_in = |store: &Store| {
        ["INBOX", "Archive", "Trash"].map(|name| {
            let mailboxes = store.mailboxes(account.id).unwrap();
            let (id, _) = mailboxes.into_iter().find(|(_, m)| m.name == name).unwrap();
            let uids = store.uids(id).unwrap();
            uids.into_iter()
                .map(|uid| store.message_at(id, uid).unwrap().unwrap().flags.flagged)
                .collect::<Vec<_>>()
        })
    };
    let ruled = |store: &mut Store| {
        let mut run = RuleRun::default();
        let offline = None::<fn() -> std::future::Ready<engine::Result<FakeSession>>>;
        let running = run_rules(
            offline,
            store,
            account.id,
            RuleScope::NewMail,
            &mut run,
            async |_| {},
        );
        let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
        runtime.block_on(running).unwrap();
        run
    };
    let run = ruled(&mut store);
    let after = flags_in(&store);
    for undo in &run.undo {
        store.undo(undo).unwrap();
    }
    assert_eq!(
        (after, flags_in(&store), ruled(&mut store).changed),
        ([vec![], vec![true], vec![true]], [vec![false], vec![], vec![]], 0)
    );
}

#[test]
fn rules_are_kept_in_order_per_account() {
    let mut store = open().store;
    store.save_account(&account(2)).unwrap();
    let named = |name: &str, account| Rule {
        account: AccountId(account),
        name: name.into(),
        ..rule(subject("bill"), &[RuleAction::Flag])
    };
    let full = Rule {
        matches: Matches::Any,
        enabled: false,
        conditions: vec![
            text(TextField::From, Operator::Is, "a"),
            text(TextField::Recipients, Operator::ContainsNot, "b"),
            text(TextField::Subject, Operator::BeginsWith, "c"),
            text(TextField::Header("X-D".into()), Operator::EndsWith, "d"),
            Condition::LargerThan(5),
            Condition::SmallerThan(6),
            Condition::Attachment(true),
            Condition::Attachment(false),
        ],
        actions: vec![
            RuleAction::Copy("Bills".into()),
            RuleAction::MarkRead,
            RuleAction::Flag,
            RuleAction::Tag("todo".into()),
            RuleAction::Delete,
            RuleAction::Stop,
        ],
        ..named("full", 1)
    };
    let [a, b, c] = ["a", "b", "c"].map(|name| store.save_rule(None, named(name, 1)).unwrap());
    let other = store.save_rule(None, named("other", 2)).unwrap();
    store.save_rule(Some(b), full.clone()).unwrap();
    let kept = |store: &Store, account| -> Vec<RuleId> {
        let rules = store.rules(AccountId(account)).unwrap();
        rules.into_iter().map(|(id, _)| id).collect()
    };
    assert_eq!(store.rules(ACCOUNT).unwrap()[1], (b, full));
    store.move_rule(c, 0).unwrap();
    assert_eq!(kept(&store, 1), [c, a, b]);
    store.move_rule(c, 9).unwrap();
    store.save_rule(Some(a), named("a", 2)).unwrap();
    assert_eq!((kept(&store, 1), kept(&store, 2)), (vec![b, c], vec![other, a]));
    store.delete_rule(b).unwrap();
    let gone = store.save_rule(Some(b), named("b", 1)).unwrap_err();
    assert!(matches!(gone, Error::Rule(RuleRefused::Deleted)));
    assert_eq!(kept(&store, 1), [c]);
}
