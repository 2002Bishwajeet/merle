//! Sending, the Sent copy, the offline outbox and drafts against the local fixture (ADR-0007).

use std::time::{Duration, Instant};

use engine::{Address, Delivery, ImapSession, Outbox, TlsMode, save_draft};
use fixture::{ALICE, Account, BOB, HOST, IMAPS_PORT, SMTPS_PORT};
use imap::Session;
use mail_mime::{Draft, NewAttachment, ParsedMessage, build_message, parse};
use mail_smtp::{Smtp, SmtpServer, outgoing};

async fn login(account: Account) -> Session {
    let mut session = Session::connect(HOST, IMAPS_PORT, fixture::tls_config())
        .await
        .expect("connect");
    session
        .login(account.email, account.password)
        .await
        .expect("login");
    session
}

fn address(account: &Account) -> Address {
    Address {
        name: None,
        email: account.email.to_owned(),
    }
}

fn smtp(account: &Account, port: u16) -> Smtp {
    let server = SmtpServer {
        host: HOST.into(),
        port,
        tls: TlsMode::Implicit,
        username: account.email.into(),
    };
    let password = engine::Credential::Password(account.password.into());
    Smtp::accepting_any_certificate(&server, &password).expect("smtp client")
}

fn letter(subject: &str) -> Draft {
    Draft {
        from: address(&ALICE),
        to: vec![address(&BOB)],
        cc: Vec::new(),
        subject: subject.into(),
        text: "The figures are attached.\n".into(),
        signature: String::new(),
        quoted: String::new(),
        in_reply_to: None,
        references: Vec::new(),
        reply_to: None,
        rich: false,
        quoted_html: String::new(),
        written_html: String::new(),
        inline: Vec::new(),
        attachments: vec![NewAttachment {
            name: "figures.csv".into(),
            content_type: "text/csv".into(),
            data: b"month,total\njan,3\n".to_vec(),
        }],
    }
}

async fn messages(imap: &mut Session, mailbox: &str) -> Vec<ParsedMessage> {
    imap.select(mailbox).await.expect("select");
    let mut messages = Vec::new();
    for uid in imap.list_uids().await.expect("uids") {
        let raw = imap.fetch_body_chunk(uid, 0, u32::MAX).await.expect("body");
        messages.push(parse(&raw));
    }
    messages
}

async fn find(imap: &mut Session, mailbox: &str, subject: &str) -> Option<ParsedMessage> {
    messages(imap, mailbox)
        .await
        .into_iter()
        .find(|m| m.envelope.subject.as_deref() == Some(subject))
}

/// Delivery to the recipient's Inbox is asynchronous on the server.
async fn delivered_to_bob(subject: &str) -> Option<ParsedMessage> {
    let mut bob = login(BOB).await;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let found = find(&mut bob, "INBOX", subject).await;
        if found.is_some() || Instant::now() > deadline {
            return found;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn attachment_names(message: &ParsedMessage) -> Vec<String> {
    message
        .attachments
        .iter()
        .filter_map(|a| a.name.clone())
        .collect()
}

#[tokio::test]
async fn fixture_bob_receives_alices_message_with_its_attachment_and_alice_keeps_a_copy() {
    if !fixture::start() {
        return;
    }
    fixture::reset();
    let mut alice = login(ALICE).await;
    let delivery = Outbox::new(false)
        .send(
            &mut alice,
            &mut smtp(&ALICE, SMTPS_PORT),
            outgoing(&letter("Quarterly figures"), &[]),
            &mut |_| {},
        )
        .await
        .expect("send");
    let received = delivered_to_bob("Quarterly figures")
        .await
        .expect("in bob's Inbox");
    assert_eq!(
        (delivery, attachment_names(&received)),
        (Delivery::Sent, vec!["figures.csv".to_owned()])
    );
    let copy = find(&mut alice, "Sent Items", "Quarterly figures")
        .await
        .expect("in alice's Sent");
    assert_eq!(attachment_names(&copy), ["figures.csv"]);
}

#[tokio::test]
async fn fixture_mail_queued_offline_is_sent_on_reconnect() {
    if !fixture::start() {
        return;
    }
    fixture::reset();
    let unreachable = std::net::TcpListener::bind((HOST, 0))
        .and_then(|l| l.local_addr())
        .expect("free port")
        .port();
    let mut alice = login(ALICE).await;
    let mut outbox = Outbox::new(false);
    let delivery = outbox
        .send(
            &mut alice,
            &mut smtp(&ALICE, unreachable),
            outgoing(&letter("Written offline"), &[]),
            &mut |_| {},
        )
        .await
        .expect("queued");
    assert_eq!(delivery, Delivery::Queued);

    outbox
        .flush(&mut alice, &mut smtp(&ALICE, SMTPS_PORT))
        .await
        .expect("flush");
    let rejected = outbox.take_rejected();
    assert!(rejected.is_empty(), "{rejected:?}");
    assert!(delivered_to_bob("Written offline").await.is_some());
}

#[tokio::test]
async fn fixture_draft_round_trips_and_is_replaced_on_update() {
    if !fixture::start() {
        return;
    }
    fixture::reset();
    let mut alice = login(ALICE).await;
    let mut draft = letter("Plans");
    draft.text = "First thoughts.\n".into();
    let first = save_draft(&mut alice, &build_message(&draft), &[])
        .await
        .expect("save");
    draft.text = "Second thoughts.\n".into();
    let second = save_draft(&mut alice, &build_message(&draft), first.saved.as_slice())
        .await
        .expect("update");
    assert_eq!(second.stale, []);

    let drafts = messages(&mut alice, "Drafts").await;
    let texts: Vec<Option<&str>> = drafts.iter().map(|m| m.text.as_deref()).collect();
    assert_eq!(texts, [Some("Second thoughts.\r\n")]);
}
