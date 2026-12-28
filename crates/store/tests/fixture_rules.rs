//! Message rules (#163) against the local Stalwart fixture (scripts/fixture/), through
//! `imap::Session` into a real store: every condition and every action.

mod common;

use common::open;
use engine::{
    AccountId, Condition, Flags, ImapSession, MailboxRole, Matches, Operator, Rule, RuleAction, RuleRun,
    RuleScope, TextField, Uid, UidRange, replay, run_rules, sync_account,
};
use fixture::ALICE;
use imap::Session;
use mail_store::Store;

const ACCOUNT: AccountId = AccountId(1);
const COPIES: &str = "Archive";

async fn login() -> Session {
    let mut session = Session::connect(fixture::HOST, fixture::IMAPS_PORT, fixture::tls_config())
        .await
        .unwrap();
    session.login(ALICE.email, ALICE.password).await.unwrap();
    session
}

fn fresh_fixture() -> bool {
    if !fixture::start() {
        return false;
    }
    fixture::reset();
    true
}

async fn sync(imap: &mut Session, store: &mut Store) {
    let replayed = replay(imap, store, ACCOUNT).await;
    assert_eq!((replayed.refused, replayed.stopped), (vec![], None));
    sync_account(imap, store, ACCOUNT, |_| {}).await.unwrap();
}

/// The Message-IDs of this test's mail in `mailbox` on the server, with the flags of each.
async fn on_server(mailbox: &str) -> Vec<(String, Flags)> {
    let mut session = login().await;
    session.select(mailbox).await.unwrap();
    let all = UidRange::new(Uid::new(1).unwrap(), Uid::new(u32::MAX).unwrap()).unwrap();
    let mut found: Vec<_> = session
        .fetch_summaries(all)
        .await
        .unwrap()
        .into_iter()
        .filter_map(|m| {
            let id = m.envelope.message_id?;
            let id = id
                .trim_matches(['<', '>'])
                .strip_suffix("@rules.test")?
                .to_owned();
            Some((id, m.flags))
        })
        .collect();
    found.sort_by(|(a, _), (b, _)| a.cmp(b));
    found
}

async fn ids_on_server(mailbox: &str) -> Vec<String> {
    on_server(mailbox).await.into_iter().map(|(id, _)| id).collect()
}

/// Has the rules run on `mail` as it arrives in the Inbox of a synced account, and makes on the server
/// what they do.
async fn arrive(rules: Vec<Rule>, mail: &[Vec<u8>]) -> RuleRun {
    arrive_in(&mut open().store, rules, mail).await
}

async fn arrive_in(store: &mut Store, rules: Vec<Rule>, mail: &[Vec<u8>]) -> RuleRun {
    let mut imap = login().await;
    sync(&mut imap, store).await;
    for rule in rules {
        store.save_rule(None, rule).unwrap();
    }
    for raw in mail {
        imap.append("INBOX", raw, &Flags::default()).await.unwrap();
    }
    sync(&mut imap, store).await;
    let mut run = RuleRun::default();
    let connect = async || Ok(login().await);
    run_rules(
        Some(connect),
        store,
        ACCOUNT,
        RuleScope::NewMail,
        &mut run,
        async |_| {},
    )
    .await
    .unwrap();
    sync(&mut imap, store).await;
    run
}

fn text(field: TextField, operator: Operator, value: &str) -> Condition {
    Condition::Text {
        field,
        operator,
        value: value.into(),
    }
}

fn rule(name: &str, condition: Condition, actions: Vec<RuleAction>) -> Rule {
    Rule {
        account: ACCOUNT,
        name: name.into(),
        enabled: true,
        matches: Matches::All,
        conditions: vec![condition],
        actions,
    }
}

fn plain(id: &str) -> Vec<u8> {
    format!(
        "From: Ann <ann@rules.test>\r\nTo: <{}>\r\nSubject: {id}\r\nMessage-ID: <{id}@rules.test>\r\n\r\nHi\r\n",
        ALICE.email
    )
    .into_bytes()
}

fn with_file(id: &str) -> Vec<u8> {
    format!(
        "From: Bob <bob@rules.test>\r\nTo: <{}>\r\nCc: <team@rules.test>\r\nSubject: Report {id}\r\n\
         Message-ID: <{id}@rules.test>\r\nX-Kind: report\r\nMIME-Version: 1.0\r\n\
         Content-Type: multipart/mixed; boundary=b\r\n\r\n--b\r\nContent-Type: text/plain\r\n\r\nHi\r\n--b\r\n\
         Content-Type: application/pdf; name=a.pdf\r\nContent-Disposition: attachment; filename=a.pdf\r\n\r\n\
         {}\r\n--b--\r\n",
        ALICE.email,
        "x\r\n".repeat(1500)
    )
    .into_bytes()
}

#[tokio::test]
async fn each_condition_picks_its_mail_on_the_server() {
    if !fresh_fixture() {
        return;
    }
    let header = || TextField::Header("X-Kind".into());
    // The mail each condition is for: `file`, the one with an attachment, or `plain`.
    let conditions = [
        (text(TextField::From, Operator::Contains, "bob@"), "file"),
        (text(TextField::From, Operator::ContainsNot, "bob@"), "plain"),
        (
            text(TextField::Recipients, Operator::Is, "team@rules.test"),
            "file",
        ),
        (text(TextField::Subject, Operator::BeginsWith, "report"), "file"),
        (text(TextField::Subject, Operator::EndsWith, "plain"), "plain"),
        (text(header(), Operator::Is, "report"), "file"),
        (text(header(), Operator::ContainsNot, "report"), "plain"),
        (Condition::LargerThan(3000), "file"),
        (Condition::SmallerThan(3000), "plain"),
        (Condition::Attachment(true), "file"),
        (Condition::Attachment(false), "plain"),
    ];
    let tag = |n: usize| format!("met{n}");
    let rules = conditions.iter().enumerate().map(|(n, (condition, _))| {
        let actions = vec![RuleAction::Tag(tag(n))];
        rule("Tag", condition.clone(), actions)
    });
    arrive(rules.collect(), &[plain("plain"), with_file("file")]).await;
    let tagged = on_server("INBOX").await;
    for (n, (condition, id)) in conditions.iter().enumerate() {
        let met = tagged
            .iter()
            .filter(|(_, flags)| flags.keywords.contains(&tag(n)));
        let met: Vec<&str> = met.map(|(id, _)| id.as_str()).collect();
        assert_eq!(met, [*id], "{condition:?}");
    }
}

#[tokio::test]
async fn each_action_is_made_on_the_server() {
    if !fresh_fixture() {
        return;
    }
    let trash = {
        let mailboxes = login().await.list_mailboxes().await.unwrap();
        let trash = mailboxes.into_iter().find(|m| m.role == Some(MailboxRole::Trash));
        trash.unwrap().name
    };
    let on = |id: &str| text(TextField::Subject, Operator::Is, id);
    let rules = vec![
        rule("Move", on("move"), vec![RuleAction::Move(COPIES.into())]),
        rule("Copy", on("copy"), vec![RuleAction::Copy(COPIES.into())]),
        rule("Read", on("read"), vec![RuleAction::MarkRead]),
        rule("Flag", on("flag"), vec![RuleAction::Flag, RuleAction::Stop]),
        rule("Tag", on("tag"), vec![RuleAction::Tag("todo".into())]),
        rule("Delete", on("delete"), vec![RuleAction::Delete]),
        rule("After stop", on("flag"), vec![RuleAction::MarkRead]),
    ];
    let mail = ["move", "copy", "read", "flag", "tag", "delete"].map(plain);
    let run = arrive(rules, &mail).await;
    let marks = |seen, flagged, tag: Option<&str>| (seen, flagged, tag.map(str::to_owned));
    let inbox: Vec<_> = on_server("INBOX")
        .await
        .into_iter()
        .map(|(id, flags)| {
            let tag = flags.keywords.into_iter().find(|keyword| keyword == "todo");
            (id, (flags.seen, flags.flagged, tag))
        })
        .collect();
    assert_eq!(
        (
            run.changed,
            ids_on_server(COPIES).await,
            ids_on_server(&trash).await,
            inbox
        ),
        (
            6,
            vec!["copy".to_owned(), "move".to_owned()],
            vec!["delete".to_owned()],
            vec![
                ("copy".to_owned(), marks(false, false, None)),
                ("flag".to_owned(), marks(false, true, None)),
                ("read".to_owned(), marks(true, false, None)),
                ("tag".to_owned(), marks(false, false, Some("todo"))),
            ]
        )
    );
}

#[tokio::test]
async fn undoing_a_copy_takes_only_that_copy_off_the_server() {
    if !fresh_fixture() {
        return;
    }
    let mut store = open().store;
    let copy = vec![RuleAction::Copy(COPIES.into())];
    let any = text(TextField::From, Operator::Contains, "ann@");
    let run = arrive_in(
        &mut store,
        vec![rule("Copy", any, copy)],
        &[plain("a"), plain("b")],
    )
    .await;
    let mut imap = login().await;
    imap.append(COPIES, &plain("a"), &Flags::default()).await.unwrap();
    for undo in &run.undo {
        store.undo(undo).unwrap();
    }
    sync(&mut imap, &mut store).await;
    assert_eq!(
        (run.changed, ids_on_server(COPIES).await),
        (2, vec!["a".to_owned()])
    );
}
