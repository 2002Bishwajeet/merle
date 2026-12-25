//! Adding an account against the local mail fixture (`scripts/fixture/`): the login is checked
//! on the server, and only a login it accepts is saved, synced and kept in the keyring.

use app::Profile;
use app::mail::{AccountError, AccountField, Mail, MailEvent, NewAccount, Status};
use gpui_kit::{Entity, TestAppContext};
use tempfile::TempDir;

const REFUSED: &str = "The server refused the login. Check the username and app password.";

fn alice(password: &str) -> NewAccount {
    NewAccount {
        email: fixture::ALICE.email.into(),
        password: password.into(),
        host: fixture::HOST.into(),
        protocol: engine::Protocol::Imap,
        port: fixture::IMAPS_PORT,
        tls: engine::TlsMode::Implicit,
        username: fixture::ALICE.email.into(),
        smtp: None,
        oauth: None,
    }
}

/// A profile that trusts the fixture, with an empty keyring, and the keyring it writes to.
fn open(cx: &mut TestAppContext) -> (TempDir, Entity<Mail>, app::profile::Passwords) {
    cx.executor().allow_parking();
    let directory = tempfile::tempdir().unwrap();
    let mut profile = Profile::scratch(directory.path());
    profile.tls = fixture::tls_config();
    profile.smtp = |server, credential| {
        let server = mail_smtp::SmtpServer {
            port: fixture::SMTPS_PORT,
            ..server.clone()
        };
        mail_smtp::Smtp::accepting_any_certificate(&server, credential)
    };
    let passwords = profile.passwords.clone();
    let mail = cx.update(|cx| Mail::open(profile, cx)).unwrap();
    (directory, mail, passwords)
}

fn alice_password(passwords: &app::profile::Passwords) -> Option<String> {
    let password = passwords.get(fixture::HOST, fixture::ALICE.email).unwrap();
    password.map(|password| password.expose().to_owned())
}

#[gpui_kit::test]
async fn fixture_an_account_the_server_accepts_is_saved_kept_in_the_keyring_and_synced(
    cx: &mut TestAppContext,
) {
    if !fixture::start() {
        return;
    }
    fixture::reset();
    let (_directory, mail, passwords) = open(cx);
    let (statuses, changes) = async_channel::unbounded();
    cx.update(|cx| {
        cx.subscribe(&mail, move |mail, event: &MailEvent, cx| {
            if *event == MailEvent::Changed
                && let Some(state) = mail.read(cx).accounts().first()
            {
                statuses.try_send(state.status.clone()).ok();
            }
        })
        .detach();
    });
    let added = mail
        .update(cx, |mail, cx| {
            mail.add_account(alice(fixture::ALICE.password), cx)
        })
        .await;
    let mut status = Status::Syncing;
    while status == Status::Syncing {
        status = changes.recv().await.unwrap();
    }
    let saved = cx.update(|cx| {
        let accounts = mail.read(cx).store().accounts().unwrap();
        accounts
            .iter()
            .map(|account| account.username.clone())
            .collect::<Vec<_>>()
    });
    assert_eq!(
        (added, alice_password(&passwords), saved, status),
        (
            Ok(()),
            Some(fixture::ALICE.password.to_owned()),
            vec![fixture::ALICE.email.to_owned()],
            Status::UpToDate
        )
    );
}

#[gpui_kit::test]
async fn fixture_an_added_pop3_account_downloads_its_mail_into_its_inbox(cx: &mut TestAppContext) {
    if !fixture::start() {
        return;
    }
    fixture::reset();
    let (_directory, mail, _passwords) = open(cx);
    let (statuses, changes) = async_channel::unbounded();
    cx.update(|cx| {
        cx.subscribe(&mail, move |mail, event: &MailEvent, cx| {
            if *event == MailEvent::Changed
                && let Some(state) = mail.read(cx).accounts().first()
            {
                statuses.try_send(state.status.clone()).ok();
            }
        })
        .detach();
    });
    let pop3 = |password: &str| NewAccount {
        protocol: engine::Protocol::Pop3 {
            delete_after_days: None,
        },
        port: fixture::POP3S_PORT,
        ..alice(password)
    };
    let refused = mail
        .update(cx, |mail, cx| mail.add_account(pop3("not-alice-fixture-pw"), cx))
        .await
        .map_err(|error| error.field);
    let added = mail
        .update(cx, |mail, cx| mail.add_account(pop3(fixture::ALICE.password), cx))
        .await;
    let mut status = Status::Syncing;
    while status == Status::Syncing {
        status = changes.recv().await.unwrap();
    }
    let inbox = cx.update(|cx| {
        let mail = mail.read(cx);
        let mailboxes = mail.store().mailboxes(mail.accounts()[0].account.id).unwrap();
        let (inbox, _) = mailboxes
            .into_iter()
            .find(|(_, mailbox)| mailbox.role == Some(engine::MailboxRole::Inbox))
            .unwrap();
        mail.store().uids(inbox).unwrap().len()
    });
    assert_eq!(
        (refused, added, status, inbox),
        (
            Err(AccountField::Password),
            Ok(()),
            Status::UpToDate,
            fixture::seeded("INBOX")
        )
    );
}

#[gpui_kit::test]
async fn fixture_a_refused_login_sits_under_the_password(cx: &mut TestAppContext) {
    if !fixture::start() {
        return;
    }
    let (_directory, mail, passwords) = open(cx);
    let added = mail
        .update(cx, |mail, cx| mail.add_account(alice("not-alice-fixture-pw"), cx))
        .await;
    let accounts = cx.update(|cx| {
        (
            mail.read(cx).accounts().len(),
            mail.read(cx).store().accounts().unwrap().len(),
        )
    });
    assert_eq!(
        (added, alice_password(&passwords), accounts),
        (
            Err(AccountError::new(AccountField::Password, REFUSED)),
            None,
            (0, 0)
        )
    );
}

#[gpui_kit::test]
async fn fixture_an_unreachable_server_sits_under_the_server_with_details(cx: &mut TestAppContext) {
    if !fixture::start() {
        return;
    }
    let (_directory, mail, passwords) = open(cx);
    let closed = std::net::TcpListener::bind((fixture::HOST, 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let unreachable = NewAccount {
        port: closed,
        ..alice(fixture::ALICE.password)
    };
    let error = mail
        .update(cx, |mail, cx| mail.add_account(unreachable, cx))
        .await
        .unwrap_err();
    assert_eq!(
        (
            error.field,
            error.message,
            error.detail.is_some(),
            alice_password(&passwords)
        ),
        (
            AccountField::ImapHost,
            format!(
                "Can't reach {}:{closed}. Check the server and port.",
                fixture::HOST
            ),
            true,
            None
        )
    );
}
