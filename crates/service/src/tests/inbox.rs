use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use engine::{
    Category, CategoryStore as _, Condition, Error, ImapSession, InboxChange, InboxChanges, Listed, Matches,
    Operator, Pop3Session, Rule, RuleAction, SyncEvent, TextField,
};
use tokio::sync::Notify;
use tokio::sync::mpsc::unbounded_channel;

use super::*;
use crate::inbox::{file_due, filter_inbox, run_rules_in, run_rules_now};
use crate::{Report, Worker};

/// What [`filter_inbox`] reports of a good message and one the trusted server calls junk that
/// arrive after the first sync: the subjects announced, how often it reported mail filtered, and
/// whether it woke the replay, with what Junk then holds.
fn filtered(online: bool) -> (Vec<String>, usize, bool, usize) {
    let (_directory, profile, mut store, submission) = handed_over();
    let account = submission.account.id;
    let mut settings = store.settings().unwrap();
    settings.junk.trust_server(account, true);
    store.save_settings(&settings).unwrap();
    let server = FakeServer::new("demo1@example.org", "secret");
    server.add_mailbox("Junk", Some(MailboxRole::Junk));
    let connect = async || -> engine::Result<FakeSession> {
        let mut imap = server.session();
        imap.login("demo1@example.org", "secret").await?;
        Ok(imap)
    };
    let (changes, changed) = unbounded_channel();
    let (reports, mut reported) = unbounded_channel();
    let wake = Notify::new();
    let woken = runtime().block_on(async {
        let mut imap = connect().await.unwrap();
        let mut store = InboxChanges::new(store, |change| drop(changes.send(change)));
        engine::sync_account(&mut imap, &mut store, account, |_| {})
            .await
            .unwrap();
        for (subject, spam) in [("Lunch", "NO"), ("Won", "YES")] {
            let raw = format!(
                "X-Spam-Flag: {spam}\r\nFrom: <erin@example.net>\r\nSubject: {subject}\r\n\
                 Message-ID: <{subject}@example.net>\r\n\r\nHello\r\n"
            );
            server.deliver("INBOX", raw.as_bytes()).unwrap();
        }
        engine::sync_account(&mut imap, &mut store, account, |_| {})
            .await
            .unwrap();
        drop(store);
        drop(changes);
        filter_inbox(
            account,
            Some(async || match online {
                true => connect().await,
                false => Err(Error::Network("offline".into())),
            }),
            (&profile.database, &profile.key),
            changed,
            &wake,
            &reports,
        )
        .await;
        tokio::time::timeout(Duration::ZERO, wake.notified())
            .await
            .is_ok()
    });
    drop(reports);
    let (mut announced, mut filtered) = (Vec::new(), 0);
    while let Some(report) = reported.blocking_recv() {
        match report {
            Report::Inbox(InboxChange::Arrived(mail)) => {
                announced.extend(mail.into_iter().filter_map(|mail| mail.subject));
            }
            Report::Filtered => filtered += 1,
            _ => {}
        }
    }
    let store = Store::open(&profile.database, &profile.key).unwrap();
    let junk = store
        .mailboxes(account)
        .unwrap()
        .into_iter()
        .find(|(_, mailbox)| mailbox.role == Some(MailboxRole::Junk))
        .map(|(id, _)| store.threads(id).unwrap().len());
    (announced, filtered, woken, junk.unwrap())
}

#[test]
fn filter_inbox_moves_junk_wakes_the_replay_and_reports_only_good_mail() {
    assert_eq!(filtered(true), (vec!["Lunch".to_owned()], 1, true, 1));
}

#[test]
fn filter_inbox_passes_mail_on_when_it_cannot_connect() {
    assert_eq!(
        filtered(false),
        (vec!["Lunch".to_owned(), "Won".to_owned()], 0, false, 0)
    );
}

#[test]
fn new_mail_is_filed_in_the_background_and_reported() {
    let list = b"List-Id: <users.lists.example>\r\nFrom: <ann@lists.example>\r\nSubject: Hi\r\n\r\nHi";
    let (_directory, profile, mut store, _server, message) = synced_with(list);
    let account = store.accounts().unwrap().remove(0);
    let login = login(&account, &profile);
    let (reports, mut reported) = unbounded_channel();
    runtime()
        .block_on(file_due(
            account.id,
            || login.connect(),
            &mut store,
            &Notify::new(),
            &reports,
        ))
        .unwrap();
    assert_eq!(
        (
            store.category(message).unwrap(),
            matches!(reported.try_recv(), Ok(Report::Filtered))
        ),
        (Some(Category::Forums), true)
    );
}

#[test]
fn mail_filed_before_the_connection_failed_is_reported_and_its_keyword_sent() {
    let (_directory, mut store, message, login) = offline_with_one_message_to_fetch();
    let round = filing_round(&mut store, || login.connect());
    assert_eq!(
        (round, store.category(message).unwrap()),
        (
            Round {
                failed: true,
                reported: true,
                woken: true
            },
            Some(Category::Forums)
        )
    );
}

#[test]
fn a_round_that_files_nothing_wakes_no_sync_though_an_action_is_queued() {
    let (_directory, mut store, _, login) = offline_with_one_message_to_fetch();
    filing_round(&mut store, || login.connect());
    let account = store.accounts().unwrap().remove(0).id;
    assert!(store.next_action(account).unwrap().is_some());
    assert_eq!(
        filing_round(&mut store, || login.connect()),
        Round {
            failed: true,
            reported: false,
            woken: false
        }
    );
}

#[test]
fn mail_filed_before_the_connection_was_lost_is_reported() {
    let (_directory, _, mut store, server, _) = synced_with(b"Subject: Old\r\n\r\nOld");
    let account = store.accounts().unwrap().remove(0).id;
    assert_eq!(store.file_due(account, 10).unwrap().filed, 1);
    for subject in ["Lunch", "Dinner"] {
        let raw = format!("From: <bob@example.org>\r\nSubject: {subject}\r\n\r\n{subject}?");
        server.deliver("INBOX", raw.as_bytes()).unwrap();
    }
    first_synced(&server, &mut store, account);
    let lost = server.clone();
    server.after_next("fetch_structures", move || {
        lost.fail_next("select", Error::Network("lost".into()));
    });
    let round = filing_round(&mut store, async || {
        let mut imap = server.session();
        imap.login("demo1@example.org", "secret").await?;
        Ok(imap)
    });
    assert_eq!(
        (round, store.file_due(account, 10).unwrap().lacking.len()),
        (
            Round {
                failed: true,
                reported: true,
                woken: false
            },
            1
        )
    );
}

#[test]
fn filing_leaves_alone_a_server_that_sync_failed_to_reach() {
    let (directory, mut store, _, mut login) = offline_with_one_message_to_fetch();
    store.remove_draft(41).unwrap();
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    login.account.port = server.local_addr().unwrap().port();
    let connections = Arc::new(AtomicUsize::new(0));
    let counted = connections.clone();
    std::thread::spawn(move || {
        for connection in server.incoming() {
            counted.fetch_add(1, Ordering::SeqCst);
            drop(connection);
        }
    });
    let (reports, mut reported) = unbounded_channel();
    let database = directory.path().join("mail.db");
    let runtime = runtime();
    let worker = Worker::start(
        &runtime,
        login,
        Smtp::new,
        (database, Key::from_bytes([0x5a; 32])),
        reports,
    );
    let mut failed = 0;
    while failed < 10 {
        let report = reported.blocking_recv().expect("the worker still runs");
        if matches!(report, Report::Sync(_, SyncEvent::Retrying { .. })) {
            failed += 1;
            worker.wake();
        }
    }
    let connections = connections.load(Ordering::SeqCst);
    assert!(
        connections <= failed + 2,
        "{connections} connections, of which sync's are {failed}, the one under way and filing's first"
    );
}

#[derive(Debug, PartialEq)]
struct Round {
    failed: bool,
    reported: bool,
    woken: bool,
}

fn filing_round<S: ImapSession, C: Future<Output = engine::Result<S>>>(
    store: &mut Store,
    connect: impl Fn() -> C,
) -> Round {
    let account = store.accounts().unwrap().remove(0).id;
    let (reports, mut reported) = unbounded_channel();
    let wake = Notify::new();
    runtime().block_on(async {
        Round {
            failed: file_due(account, connect, store, &wake, &reports).await.is_err(),
            reported: matches!(reported.try_recv(), Ok(Report::Filtered)),
            woken: tokio::time::timeout(Duration::ZERO, wake.notified())
                .await
                .is_ok(),
        }
    })
}

/// A store that writes categories to the server, whose Inbox holds the returned message, ready
/// to file, and one that needs its body fetched first, with a login no server answers.
fn offline_with_one_message_to_fetch() -> (TempDir, Store, MessageId, Login) {
    let list = b"List-Id: <users.lists.example>\r\nFrom: <ann@lists.example>\r\nSubject: Hi\r\n\r\nHi";
    let (directory, profile, mut store, server, message) = synced_with(list);
    let mut settings = store.settings().unwrap();
    settings.categories.on_server = true;
    store.save_settings(&settings).unwrap();
    let account = store.accounts().unwrap().remove(0);
    server
        .deliver(
            "INBOX",
            b"From: <bob@example.org>\r\nSubject: Lunch\r\n\r\nLunch?",
        )
        .unwrap();
    first_synced(&server, &mut store, account.id);
    let login = login(&out_of_reach(account), &profile);
    (directory, store, message, login)
}

/// A maildrop holding `mail`, oldest first.
struct Maildrop(Vec<Vec<u8>>);

impl Pop3Session for Maildrop {
    async fn list(&mut self) -> engine::Result<Vec<Listed>> {
        Ok((1..)
            .zip(&self.0)
            .map(|(number, raw)| Listed {
                number,
                uidl: format!("uidl-{number}"),
                size: raw.len() as u64,
            })
            .collect())
    }

    async fn retrieve(&mut self, number: u32) -> engine::Result<Vec<u8>> {
        Ok(self.0[number as usize - 1].clone())
    }

    async fn delete(&mut self, _number: u32) -> engine::Result<()> {
        Ok(())
    }

    async fn quit(&mut self) -> engine::Result<()> {
        Ok(())
    }

    fn login_delay(&self) -> Option<Duration> {
        None
    }
}

#[test]
fn filter_inbox_judges_new_pop3_mail_after_a_poll() {
    let (_directory, profile, mut store, submission) = handed_over();
    let mut account = submission.account;
    account.protocol = engine::Protocol::Pop3 {
        delete_after_days: None,
    };
    store.save_account(&account).unwrap();
    let mut settings = store.settings().unwrap();
    settings.junk.trust_server(account.id, true);
    store.save_settings(&settings).unwrap();
    let mail = |subject: &str, spam: &str| {
        format!(
            "X-Spam-Flag: {spam}\r\nFrom: <erin@example.net>\r\nSubject: {subject}\r\n\
             Message-ID: <{subject}@example.net>\r\n\r\nHello\r\n"
        )
        .into_bytes()
    };
    let mut maildrop = Maildrop(vec![mail("Old", "YES")]);
    let (changes, changed) = unbounded_channel();
    let (reports, mut reported) = unbounded_channel();
    runtime().block_on(async {
        let mut store = InboxChanges::new(store, |change| drop(changes.send(change)));
        engine::poll_pop3(&mut maildrop, &mut store, account.id, None, |_| {})
            .await
            .unwrap();
        maildrop.0.extend([mail("Lunch", "NO"), mail("Won", "YES")]);
        engine::poll_pop3(&mut maildrop, &mut store, account.id, None, |_| {})
            .await
            .unwrap();
        drop(store);
        drop(changes);
        filter_inbox(
            account.id,
            None::<fn() -> std::future::Ready<engine::Result<FakeSession>>>,
            (&profile.database, &profile.key),
            changed,
            &Notify::new(),
            &reports,
        )
        .await;
    });
    drop(reports);
    let mut announced = Vec::new();
    while let Some(report) = reported.blocking_recv() {
        if let Report::Inbox(InboxChange::Arrived(mail)) = report {
            announced.extend(mail.into_iter().filter_map(|mail| mail.subject));
        }
    }
    let store = Store::open(&profile.database, &profile.key).unwrap();
    let held = |role| {
        let mailboxes = store.mailboxes(account.id).unwrap();
        let (id, _) = mailboxes.into_iter().find(|(_, m)| m.role == Some(role)).unwrap();
        store.threads(id).unwrap().len()
    };
    assert_eq!(
        (announced, held(MailboxRole::Inbox), held(MailboxRole::Junk)),
        (vec!["Lunch".to_owned()], 2, 1)
    );
}

/// Does `action` to mail with an X-List header field of `list`.
fn list_rule(account: AccountId, list: &str, action: RuleAction) -> Rule {
    Rule {
        account,
        name: list.into(),
        enabled: true,
        matches: Matches::All,
        conditions: vec![Condition::Text {
            field: TextField::Header("X-List".into()),
            operator: Operator::Is,
            value: list.into(),
        }],
        actions: vec![action],
    }
}

fn listed(list: &str) -> Vec<u8> {
    format!("X-List: {list}\r\nFrom: <erin@example.net>\r\nSubject: {list}\r\nMessage-ID: <{list}@example.net>\r\n\r\nHi")
        .into_bytes()
}

#[test]
fn rules_run_on_new_mail_after_sync_before_it_is_announced() {
    let (_directory, profile, mut store, submission) = handed_over();
    let account = submission.account.id;
    let server = FakeServer::new("demo1@example.org", "secret");
    server.add_mailbox("Lists", None);
    let connect = async || -> engine::Result<FakeSession> {
        let mut imap = server.session();
        imap.login("demo1@example.org", "secret").await?;
        Ok(imap)
    };
    let (changes, changed) = unbounded_channel();
    let (reports, mut reported) = unbounded_channel();
    let wake = Notify::new();
    let woken = runtime().block_on(async {
        let mut imap = connect().await.unwrap();
        engine::sync_account(&mut imap, &mut store, account, |_| {})
            .await
            .unwrap();
        for (list, action) in [
            ("moved", RuleAction::Move("Lists".into())),
            ("read", RuleAction::MarkRead),
        ] {
            store.save_rule(None, list_rule(account, list, action)).unwrap();
        }
        let mut store = InboxChanges::new(store, |change| drop(changes.send(change)));
        for list in ["moved", "read", "none"] {
            server.deliver("INBOX", &listed(list)).unwrap();
        }
        engine::sync_account(&mut imap, &mut store, account, |_| {})
            .await
            .unwrap();
        drop(store);
        drop(changes);
        let place = (&*profile.database, &profile.key);
        filter_inbox(account, Some(connect), place, changed, &wake, &reports).await;
        tokio::time::timeout(Duration::ZERO, wake.notified())
            .await
            .is_ok()
    });
    drop(reports);
    let (mut announced, mut filtered) = (Vec::new(), 0);
    while let Some(report) = reported.blocking_recv() {
        match report {
            Report::Inbox(InboxChange::Arrived(mail)) => {
                announced.extend(mail.into_iter().map(|mail| (mail.subject.unwrap(), mail.seen)));
            }
            Report::Filtered => filtered += 1,
            _ => {}
        }
    }
    let left = [("read".to_owned(), true), ("none".to_owned(), false)];
    assert_eq!((announced, filtered, woken), (left.to_vec(), 1, true));
}

#[test]
fn run_now_applies_the_rules_to_a_chosen_folder() {
    let (_directory, profile, mut store, server, _) = synced_with(&listed("old"));
    let account = store.accounts().unwrap().remove(0).id;
    let rule = list_rule(account, "old", RuleAction::Flag);
    store.save_rule(None, rule).unwrap();
    let inbox = store.mailboxes(account).unwrap().remove(0).0;
    let place = (&*profile.database, &profile.key);
    let (offline, online) = runtime().block_on(async {
        let offline = run_rules_now(None, place, account, inbox).await;
        let connect = async || -> engine::Result<FakeSession> {
            let mut imap = server.session();
            imap.login("demo1@example.org", "secret").await?;
            Ok(imap)
        };
        (offline, run_rules_in(Some(connect), place, account, inbox).await)
    });
    let message = store
        .message_at(inbox, engine::Uid::new(1).unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(
        (
            offline.0.changed,
            online.0.changed,
            online.1,
            message.flags.flagged
        ),
        (0, 1, Ok(()), true)
    );
}
