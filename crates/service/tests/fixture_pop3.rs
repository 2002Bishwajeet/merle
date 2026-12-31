//! The worker of a POP3 account against the local mail fixture (scripts/fixture/): it polls, checks
//! when asked, and sends with the copy filed in the local Sent. Each test resets the server, so
//! nextest runs them one at a time (`.config/nextest.toml`).

use std::path::PathBuf;
use std::time::Duration;

use engine::trust::{AccountTrust, AuthStatus};
use engine::{
    Account, AccountId, Address, Credential, Error, Flags, Identities, Identity, ImapSession as _,
    InboxChange, LocalDraft, MailboxRole, Pop3Session as _, Protocol, SyncEvent, TlsMode, Wake,
};
use fixture::ALICE;
use mail_service::{Login, Report, Sending, Worker, runtime};
use mail_smtp::{Smtp, SmtpServer};
use mail_store::{Key, Store};
use tempfile::TempDir;
use tokio::runtime::Runtime;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

const ACCOUNT: AccountId = AccountId(1);
const PATIENCE: Duration = Duration::from_secs(60);

fn fresh_fixture() -> bool {
    if !fixture::start() {
        return false;
    }
    fixture::reset();
    true
}

fn pop3_account(port: u16, tls: TlsMode) -> Account {
    Account {
        id: ACCOUNT,
        name: None,
        protocol: Protocol::Pop3 {
            delete_after_days: None,
        },
        host: fixture::HOST.into(),
        port,
        tls,
        username: ALICE.email.into(),
        smtp: SmtpServer {
            port: fixture::SMTPS_PORT,
            ..SmtpServer::named_like(fixture::HOST, ALICE.email)
        },
        identities: Identities::new(Identity {
            name: None,
            email: ALICE.email.into(),
            reply_to: None,
            signature: String::new(),
        }),
        oauth: None,
    }
}

fn login(account: &Account, password: &str) -> Login {
    Login::new(
        account,
        Credential::Password(password.into()),
        fixture::tls_config(),
    )
}

struct Running {
    _directory: TempDir,
    database: PathBuf,
    runtime: Runtime,
    worker: Worker,
    reports: UnboundedReceiver<Report>,
}

impl Running {
    /// The worker of alice's POP3 account, whose store is empty.
    fn start(password: &str) -> Self {
        let directory = TempDir::new().unwrap();
        let database = directory.path().join("mail.db");
        let account = pop3_account(fixture::POP3S_PORT, TlsMode::Implicit);
        Self::open(&database).unwrap().save_account(&account).unwrap();
        let runtime = runtime();
        let (sender, reports) = unbounded_channel();
        let worker = Worker::start(
            &runtime,
            login(&account, password),
            Smtp::accepting_any_certificate,
            (database.clone(), key()),
            sender,
        );
        Self {
            _directory: directory,
            database,
            runtime,
            worker,
            reports,
        }
    }

    fn open(database: &std::path::Path) -> mail_store::Result<Store> {
        Store::open(database, &key())
    }

    /// What `found` makes of the first report it knows, waiting for it.
    fn wait_for<T>(&mut self, mut found: impl FnMut(Report) -> Option<T>) -> T {
        let Self { runtime, reports, .. } = self;
        let waiting = async {
            loop {
                let report = reports.recv().await.expect("the worker runs");
                if let Some(found) = found(report) {
                    return found;
                }
            }
        };
        let answered = runtime.block_on(async { tokio::time::timeout(PATIENCE, waiting).await });
        answered.expect("the report came in time")
    }

    /// Waits for the end of a poll that brings no news.
    fn wait_until_up_to_date(&mut self) {
        self.wait_for(|report| {
            assert!(!matches!(report, Report::Inbox(_)), "{report:?}");
            matches!(report, Report::Sync(_, SyncEvent::Watching)).then_some(())
        });
    }

    fn subjects(&self, role: MailboxRole) -> Vec<Option<String>> {
        let store = Self::open(&self.database).unwrap();
        let mailboxes = store.mailboxes(ACCOUNT).unwrap();
        let (mailbox, _) = mailboxes.into_iter().find(|(_, m)| m.role == Some(role)).unwrap();
        let uids = store.uids(mailbox).unwrap();
        uids.into_iter()
            .map(|uid| store.message_at(mailbox, uid).unwrap().unwrap().envelope.subject)
            .collect()
    }
}

fn key() -> Key {
    Key::from_bytes([0x5a; 32])
}

async fn deliver(subject: &str) {
    deliver_with(subject, "").await;
}

/// As [`deliver`], with the header lines `headers` before the others.
async fn deliver_with(subject: &str, headers: &str) {
    let mut imap = imap::Session::connect(fixture::HOST, fixture::IMAPS_PORT, fixture::tls_config())
        .await
        .unwrap();
    imap.login(ALICE.email, ALICE.password).await.unwrap();
    let id = subject.replace(' ', "-");
    let message = format!(
        "{headers}From: Bob <bob@rust-mail.test>\r\nTo: Alice <alice@rust-mail.test>\r\nSubject: {subject}\r\n\
         Message-ID: <{id}@rust-mail.test>\r\n\r\nHello\r\n"
    );
    imap.append("INBOX", message.as_bytes(), &Flags::default())
        .await
        .unwrap();
}

#[test]
fn the_worker_downloads_the_maildrop_and_polls_again_when_asked() {
    if !fresh_fixture() {
        return;
    }
    let mut running = Running::start(ALICE.password);
    running.wait_until_up_to_date();
    let first = running.subjects(MailboxRole::Inbox).len();
    running.runtime.block_on(deliver("Asked for"));
    running.worker.ask(Wake::Everything);
    running.wait_for(|report| matches!(report, Report::Checking(ACCOUNT)).then_some(()));
    // The poll and the junk filter report on their own, in either order.
    let (mut arrived, mut up_to_date) = (Vec::new(), false);
    running.wait_for(|report| {
        match report {
            Report::Inbox(InboxChange::Arrived(mail)) => {
                arrived.extend(mail.into_iter().map(|mail| mail.subject));
            }
            Report::Inbox(change) => panic!("{change:?}"),
            Report::Sync(_, SyncEvent::Watching) => up_to_date = true,
            _ => {}
        }
        (up_to_date && !arrived.is_empty()).then_some(())
    });
    let newest = running.subjects(MailboxRole::Inbox).pop().flatten();
    assert_eq!(
        (first, newest.as_deref(), arrived),
        (
            fixture::seeded("INBOX"),
            Some("Asked for"),
            vec![Some("Asked for".to_owned())]
        )
    );
}

#[test]
fn the_worker_moves_new_junk_and_announces_only_the_good_mail() {
    if !fresh_fixture() {
        return;
    }
    let mut running = Running::start(ALICE.password);
    running.wait_until_up_to_date();
    let mut store = Running::open(&running.database).unwrap();
    let mut settings = store.settings().unwrap();
    settings.junk.trust_server(ACCOUNT, true);
    store.save_settings(&settings).unwrap();
    running.runtime.block_on(async {
        deliver_with("Spam", "X-Spam-Flag: YES\r\n").await;
        deliver("Good").await;
    });
    running.worker.ask(Wake::Everything);
    let arrived: Vec<_> = running.wait_for(|report| match report {
        Report::Inbox(InboxChange::Arrived(mail)) => {
            Some(mail.into_iter().map(|mail| mail.subject).collect())
        }
        _ => None,
    });
    assert_eq!(
        (arrived, running.subjects(MailboxRole::Junk)),
        (vec![Some("Good".to_owned())], vec![Some("Spam".to_owned())])
    );
}

#[test]
fn the_worker_checks_who_mail_is_from_as_it_arrives_and_when_it_is_opened() {
    if !fresh_fixture() {
        return;
    }
    let mut running = Running::start(ALICE.password);
    running.wait_until_up_to_date();
    let mut store = Running::open(&running.database).unwrap();
    let trust = AccountTrust {
        authserv_ids: vec!["mx.rust-mail.test".into()],
        lookups: false,
    };
    store.set_account_trust(ACCOUNT, &trust).unwrap();
    let checked = "Authentication-Results: mx.rust-mail.test; dkim=none\r\n\
                   Received: from out.example.org by mx.rust-mail.test with ESMTPS id 1\r\n";
    running.runtime.block_on(deliver_with("Checked", checked));
    running.worker.ask(Wake::Everything);
    let message = running.wait_for(|report| match report {
        Report::Inbox(InboxChange::Arrived(mail)) => {
            let key = &mail[0].key;
            Some(store.message_at(key.mailbox, key.uid).unwrap().unwrap().id)
        }
        _ => None,
    });
    let checking = async {
        loop {
            match store.trust(message).unwrap().authentication.status {
                AuthStatus::Unchecked => tokio::time::sleep(Duration::from_millis(20)).await,
                found => return found,
            }
        }
    };
    let found = running
        .runtime
        .block_on(async { tokio::time::timeout(PATIENCE, checking).await });
    assert_eq!(found, Ok(AuthStatus::Unverified));

    running.worker.check_sender(message);
    running.wait_for(|report| matches!(report, Report::Checked(id) if id == message).then_some(()));
}

#[test]
fn mail_is_sent_over_smtp_and_its_copy_filed_in_the_local_sent() {
    if !fresh_fixture() {
        return;
    }
    let mut running = Running::start(ALICE.password);
    running.wait_until_up_to_date();
    let person = |email: &str| Address {
        name: None,
        email: email.into(),
    };
    let draft = LocalDraft {
        to: vec![person(fixture::BOB.email)],
        subject: "From a POP3 account".into(),
        text: "Hello".into(),
        plain: true,
        sending: true,
        ..LocalDraft::new(41, ACCOUNT, person(ALICE.email))
    };
    let mut store = Running::open(&running.database).unwrap();
    store.put_draft(&draft).unwrap();
    running.worker.send_due();
    let sent = running.wait_for(|report| match report {
        Report::Sending(_, outcomes) => Some(outcomes),
        _ => None,
    });
    assert_eq!(
        (sent, running.subjects(MailboxRole::Sent)),
        (
            vec![(41, Sending::Sent)],
            vec![Some("From a POP3 account".to_owned())]
        )
    );
}

/// Stalwart refuses a login without a response code, which may also mean the mailbox is in use.
#[test]
fn a_first_refusal_without_a_code_is_put_off_rather_than_taken_for_a_wrong_password() {
    if !fresh_fixture() {
        return;
    }
    let mut running = Running::start("not-alice-fixture-pw");
    let error = running.wait_for(|report| match report {
        Report::Stopped(_, status) => Some(Err(status)),
        Report::Sync(_, SyncEvent::Retrying { error, .. }) => Some(Ok(error)),
        _ => None,
    });
    assert!(matches!(error, Ok(Error::Busy { .. })), "{error:?}");
}

#[test]
fn a_sign_in_check_waits_for_the_session_that_holds_the_maildrop() {
    if !fresh_fixture() {
        return;
    }
    runtime().block_on(async {
        let polling = login(
            &pop3_account(fixture::POP3S_PORT, TlsMode::Implicit),
            ALICE.password,
        );
        let mut session = polling.connect_pop3().await.unwrap();
        let on_another_port = login(
            &pop3_account(fixture::POP3_PORT, TlsMode::StartTls),
            ALICE.password,
        );
        let check = tokio::spawn(async move { on_another_port.check().await });
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert!(!check.is_finished(), "{:?}", check.await);
        session.quit().await.unwrap();
        drop(session);
        check.await.unwrap().unwrap();
    });
}

#[test]
fn a_sign_in_is_checked_over_tls_and_stls() {
    if !fresh_fixture() {
        return;
    }
    let runtime = runtime();
    let check = |port, tls, password| {
        let login = login(&pop3_account(port, tls), password);
        runtime.block_on(login.check())
    };
    let implicit = check(fixture::POP3S_PORT, TlsMode::Implicit, ALICE.password);
    let stls = check(fixture::POP3_PORT, TlsMode::StartTls, ALICE.password);
    let refused = check(fixture::POP3S_PORT, TlsMode::Implicit, "not-alice-fixture-pw");
    assert!(
        matches!(
            (&implicit, &stls, &refused),
            (Ok(()), Ok(()), Err(Error::Auth(_)))
        ),
        "{implicit:?}, {stls:?}, {refused:?}"
    );
}
