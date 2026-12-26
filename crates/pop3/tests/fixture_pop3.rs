//! The POP3 client against the local Stalwart fixture (scripts/fixture/). Each test resets the
//! server, so nextest runs them one at a time (`.config/nextest.toml`).

use engine::{AccountId, Error, Identities, Identity, Listed, Pop3Session, Protocol, Result, TlsMode};
use fixture::{ALICE, Account};
use mail_pop3::{Session, open};

fn fresh_fixture() -> bool {
    if !fixture::start() {
        return false;
    }
    fixture::reset();
    true
}

fn pop3_account(port: u16, tls: TlsMode) -> engine::Account {
    engine::Account {
        id: AccountId(1),
        name: None,
        protocol: Protocol::Pop3 {
            delete_after_days: None,
        },
        host: fixture::HOST.into(),
        port,
        tls,
        username: ALICE.email.into(),
        smtp: engine::SmtpServer::named_like(fixture::HOST, ALICE.email),
        identities: Identities::new(Identity {
            name: None,
            email: ALICE.email.into(),
            reply_to: None,
            signature: String::new(),
        }),
        oauth: None,
    }
}

async fn login(account: Account) -> Result<Session> {
    let pop3s = engine::Account {
        username: account.email.into(),
        ..pop3_account(fixture::POP3S_PORT, TlsMode::Implicit)
    };
    open(&pop3s, account.password, fixture::tls_config()).await
}

#[tokio::test]
async fn the_inbox_reads_the_same_over_implicit_tls_and_after_stls() {
    if !fresh_fixture() {
        return;
    }
    let mut session = login(ALICE).await.unwrap();
    let listed = session.list().await.unwrap();
    assert_eq!(listed.len(), fixture::seeded("INBOX"));
    let raw = session.retrieve(listed[0].number).await.unwrap();
    assert_eq!(raw.len() as u64, listed[0].size);
    session.quit().await.unwrap();

    let account = pop3_account(fixture::POP3_PORT, TlsMode::StartTls);
    let mut session = open(&account, ALICE.password, fixture::tls_config())
        .await
        .unwrap();
    let again = session.list().await.unwrap();
    let uidls = |listed: &[Listed]| listed.iter().map(|l| l.uidl.clone()).collect::<Vec<_>>();
    assert_eq!(uidls(&listed), uidls(&again), "the unique ids");
}

#[tokio::test]
async fn a_wrong_password_is_an_auth_error() {
    if !fresh_fixture() {
        return;
    }
    let wrong = Account {
        password: "wrong",
        ..ALICE
    };
    assert!(matches!(login(wrong).await, Err(Error::Auth(_))));
}

#[tokio::test]
async fn a_deletion_takes_effect_at_quit_and_not_when_the_session_is_dropped() {
    if !fresh_fixture() {
        return;
    }
    let left = async || login(ALICE).await.unwrap().list().await.unwrap().len();
    let seeded = fixture::seeded("INBOX");
    let mut session = login(ALICE).await.unwrap();
    session.delete(1).await.unwrap();
    drop(session);
    assert_eq!(left().await, seeded, "dropped");

    let mut session = login(ALICE).await.unwrap();
    session.delete(1).await.unwrap();
    session.quit().await.unwrap();
    assert_eq!(left().await, seeded - 1, "quit");
}
