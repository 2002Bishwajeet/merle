//! Junk marks and the junk filter (#164) against the local Stalwart fixture (scripts/fixture/),
//! through `imap::Session` into a real store.

mod common;

use common::open;
use engine::{
    AccountId, Action, Flags, ImapSession, JUNK, MailboxRole, Messages, NOT_JUNK, UidRange, filter_junk,
    replay, sync_account,
};
use fixture::ALICE;
use imap::Session;
use mail_store::Store;

const ACCOUNT: AccountId = AccountId(1);
const JUNK_MAIL: &str = "Junk Mail";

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

/// The Message-ID and junk marks of what the server holds in `mailbox`, for the mail of this test.
async fn on_server(mailbox: &str) -> Vec<(String, Vec<String>)> {
    let mut session = login().await;
    session.select(mailbox).await.unwrap();
    let all = UidRange::new(engine::Uid::new(1).unwrap(), engine::Uid::new(u32::MAX).unwrap()).unwrap();
    session
        .fetch_summaries(all)
        .await
        .unwrap()
        .into_iter()
        .filter_map(|m| {
            let id = m.envelope.message_id?.trim_matches(['<', '>']).to_owned();
            let mut marks = m.flags.keywords;
            marks.retain(|keyword| [JUNK, NOT_JUNK].contains(&keyword.as_str()));
            Some((id, marks))
        })
        .filter(|(id, _)| id.ends_with("@junk.test"))
        .collect()
}

fn message(id: &str, headers: &str, text: &str) -> Vec<u8> {
    format!(
        "{headers}From: <{id}@junk.test>\r\nTo: <{}>\r\nSubject: Hello\r\nMessage-ID: <{id}@junk.test>\r\n\r\n\
         {text}\r\n",
        ALICE.email
    )
    .into_bytes()
}

fn mark(store: &Store, mailbox: &str, uids: Vec<engine::Uid>, junk: bool) -> Action {
    let mailboxes = store.mailboxes(ACCOUNT).unwrap();
    let (_, stored) = mailboxes.into_iter().find(|(_, m)| m.name == mailbox).unwrap();
    Action::Junk {
        messages: Messages {
            mailbox: mailbox.into(),
            uid_validity: stored.sync.unwrap().uid_validity,
            uids,
        },
        junk,
    }
}

fn newest(store: &Store, role: MailboxRole, count: usize) -> Vec<engine::Uid> {
    let mailboxes = store.mailboxes(ACCOUNT).unwrap();
    let (id, _) = mailboxes.into_iter().find(|(_, m)| m.role == Some(role)).unwrap();
    let uids = store.uids(id).unwrap();
    uids[uids.len() - count..].to_vec()
}

#[tokio::test]
async fn junk_and_not_junk_move_between_the_inbox_and_junk_with_their_keywords() {
    if !fresh_fixture() {
        return;
    }
    let mut store = open().store;
    let mut imap = login().await;
    imap.append("INBOX", &message("one", "", "Hi"), &Flags::default())
        .await
        .unwrap();
    sync(&mut imap, &mut store).await;
    let junk = mark(&store, "INBOX", newest(&store, MailboxRole::Inbox, 1), true);
    store.queue(ACCOUNT, &junk).unwrap();
    sync(&mut imap, &mut store).await;
    let marked = on_server(JUNK_MAIL).await;
    let not_junk = mark(&store, JUNK_MAIL, newest(&store, MailboxRole::Junk, 1), false);
    store.queue(ACCOUNT, &not_junk).unwrap();
    sync(&mut imap, &mut store).await;
    let one = |keyword: &str| vec![("one@junk.test".to_owned(), vec![keyword.to_owned()])];
    assert_eq!(
        (marked, on_server(JUNK_MAIL).await, on_server("INBOX").await),
        (one(JUNK), vec![], one(NOT_JUNK))
    );
}

#[tokio::test]
async fn the_filter_moves_new_junk_on_the_server_once_it_learned_from_marks() {
    if !fresh_fixture() {
        return;
    }
    let mut store = open().store;
    let mut imap = login().await;
    for n in 0..20 {
        let (id, text) = if n < 10 {
            (format!("junk{n}"), "Buy cheap pills now, claim your prize money")
        } else {
            (format!("good{n}"), "Lunch on Friday after the meeting, thanks")
        };
        imap.append("INBOX", &message(&id, "", text), &Flags::default())
            .await
            .unwrap();
    }
    sync(&mut imap, &mut store).await;
    let uids = newest(&store, MailboxRole::Inbox, 20);
    for &uid in &uids {
        let inbox = store.mailboxes(ACCOUNT).unwrap();
        let (inbox, _) = inbox
            .into_iter()
            .find(|(_, m)| m.role == Some(MailboxRole::Inbox))
            .unwrap();
        let id = store.message_at(inbox, uid).unwrap().unwrap().id;
        engine::fetch_body(&mut imap, &mut store, id).await.unwrap();
    }
    let junk = mark(&store, "INBOX", uids[..10].to_vec(), true);
    let good = mark(&store, "INBOX", uids[10..].to_vec(), false);
    store.queue(ACCOUNT, &junk).unwrap();
    store.queue(ACCOUNT, &good).unwrap();
    sync(&mut imap, &mut store).await;
    for (id, text) in [
        ("fresh", "Claim your prize, buy cheap pills now"),
        ("fine", "See you at lunch on Friday, thanks"),
    ] {
        imap.append("INBOX", &message(id, "", text), &Flags::default())
            .await
            .unwrap();
    }
    sync(&mut imap, &mut store).await;
    let mut moved = Vec::new();
    filter_junk(&mut imap, &mut store, ACCOUNT, &mut moved)
        .await
        .unwrap();
    sync(&mut imap, &mut store).await;
    let has = |mail: &[(String, Vec<String>)], id: &str| mail.iter().any(|(found, _)| found == id);
    let (inbox, junk) = (on_server("INBOX").await, on_server(JUNK_MAIL).await);
    assert_eq!(
        (
            moved.len(),
            has(&junk, "fresh@junk.test"),
            has(&inbox, "fresh@junk.test"),
            has(&inbox, "fine@junk.test")
        ),
        (1, true, false, true)
    );
}
