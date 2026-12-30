//! OpenPGP and S/MIME mail sent as the app sends it, over the local fixture's SMTP and back over
//! IMAP (ADR-0007): what a server changes on the way must not break a signature.

use std::time::{Duration, Instant, SystemTime};

use engine::{
    AccountId, Address, Credential, Delivery, Identities, Identity, ImapSession as _, LocalDraft, Outbox,
    Outgoing, TlsMode,
};
use fixture::{ALICE, HOST, IMAPS_PORT, SMTPS_PORT};
use mail_mime::Draft;
use mail_service::openpgp::{self, Keys};
use mail_service::smime;
use mail_smime::testing::Ca;
use mail_smtp::{Smtp, SmtpServer};
use mail_store::{Key, Store};
use tempfile::TempDir;

/// Lines a mail server may alter: a leading dot, `From ` at the start, trailing spaces, 8-bit text.
const TEXT: &str = "Meet at noon.\n.\n..\nFrom the station it's a short walk.  \n\nGrüße\n";

fn store() -> (TempDir, Store) {
    let directory = TempDir::new().unwrap();
    let store = Store::open_new(&directory.path().join("mail.db"), &Key::from_bytes([0x5a; 32])).unwrap();
    (directory, store)
}

fn alice() -> Address {
    Address {
        name: Some("Alice".into()),
        email: ALICE.email.into(),
    }
}

/// [`TEXT`] from alice to herself, signed, and encrypted if `encrypt`, with the keys in `store`.
fn protected(store: &mut Store, subject: &str, encrypt: bool) -> Outgoing {
    let draft = LocalDraft {
        to: vec![alice()],
        subject: subject.into(),
        text: TEXT.into(),
        plain: true,
        sign: true,
        encrypt,
        ..LocalDraft::new(1, AccountId(1), alice())
    };
    let identities = Identities::new(Identity {
        name: alice().name,
        email: alice().email,
        reply_to: None,
        signature: String::new(),
    });
    let built = Draft::from_local(&draft, &identities, Vec::new());
    Outgoing {
        message: openpgp::outgoing(store, &built, &draft).unwrap(),
        ..mail_smtp::outgoing(&built, &[])
    }
}

/// Sends `outgoing` over the fixture's SMTP and returns the message called `subject` once it is in
/// alice's Inbox, where the server delivers it a moment later.
async fn delivered(outgoing: Outgoing, subject: &str) -> Vec<u8> {
    let mut imap = imap::Session::connect(HOST, IMAPS_PORT, fixture::tls_config())
        .await
        .unwrap();
    imap.login(ALICE.email, ALICE.password).await.unwrap();
    let server = SmtpServer {
        host: HOST.into(),
        port: SMTPS_PORT,
        tls: TlsMode::Implicit,
        username: ALICE.email.into(),
    };
    let password = Credential::Password(ALICE.password.into());
    let mut smtp = Smtp::accepting_any_certificate(&server, &password).unwrap();
    let delivery = Outbox::new(false)
        .send(&mut imap, &mut smtp, outgoing, &mut |_| {})
        .await
        .unwrap();
    assert_eq!(delivery, Delivery::Sent);

    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        imap.select("INBOX").await.unwrap();
        let newest = imap.list_uids().await.unwrap().into_iter().max().unwrap();
        let raw = imap.fetch_body_chunk(newest, 0, u32::MAX).await.unwrap();
        if mail_mime::parse(&raw).envelope.subject.as_deref() == Some(subject) {
            return raw;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("{subject:?} never came");
}

#[tokio::test]
async fn fixture_openpgp_mail_alice_sends_herself_opens_as_she_wrote_it() {
    if !fixture::start() {
        return;
    }
    fixture::reset();
    let (_directory, mut store) = store();
    let key = mail_pgp::generate_key(&alice(), &mut Keys(&mut store)).unwrap();
    for (subject, encrypt) in [("Signed and encrypted", true), ("Only signed", false)] {
        let raw = delivered(protected(&mut store, subject, encrypt), subject).await;
        let opened = mail_pgp::open(&raw, std::slice::from_ref(&key), &Keys(&mut store)).unwrap();
        let by_alice = mail_pgp::SignatureCheck {
            status: mail_pgp::SignatureStatus::Valid,
            signer: Some(key.fingerprint()),
        };
        assert_eq!(
            (opened.encrypted, opened.signature, opened.message.text),
            (encrypt, Some(by_alice), Some(TEXT.replace('\n', "\r\n"))),
            "{subject}"
        );
    }
}

#[tokio::test]
async fn fixture_smime_mail_alice_sends_herself_opens_as_she_wrote_it() {
    if !fixture::start() {
        return;
    }
    fixture::reset();
    let (_directory, mut store) = store();
    let ca = Ca::new("Test CA");
    let identity = ca.issue(ALICE.email);
    let certificate = identity.certificate();
    store
        .save_smime_identity(
            &certificate.fingerprint(),
            identity.key_der(),
            &identity.chain_der().unwrap(),
        )
        .unwrap();
    for (subject, encrypt) in [("Signed and encrypted", true), ("Only signed", false)] {
        let raw = delivered(protected(&mut store, subject, encrypt), subject).await;
        let roots = std::slice::from_ref(&ca.certificate);
        let opened = mail_smime::open(&raw, &smime::own(&store), roots, SystemTime::now()).unwrap();
        let signature = opened.signature.unwrap();
        assert_eq!(
            (
                opened.encrypted,
                signature.status,
                signature.signer.as_ref(),
                opened.message.text
            ),
            (
                encrypt,
                mail_smime::SignatureStatus::Valid,
                Some(certificate),
                Some(TEXT.replace('\n', "\r\n"))
            ),
            "{subject}"
        );
    }
}
