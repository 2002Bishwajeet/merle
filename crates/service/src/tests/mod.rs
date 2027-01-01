//! The service on a store in a directory of its own, the engine's fake server and an SMTP server
//! that answers as told.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use engine::testing::{FakeServer, FakeSession};
use engine::{
    Account, AccountId, Address, Credential, Identities, Identity, ImapSession as _, LocalDraft, MailboxRole,
    MessageId, TlsMode,
};
use mail_mime::Attachment;
use mail_smtp::{Smtp, SmtpServer};
use mail_store::{Key, Store};
use rustls::ClientConfig;
use tempfile::TempDir;

use crate::outbox::Submission;
use crate::{Login, runtime};

mod account;
mod correspondents;
mod download;
mod encryption;
mod fetch;
mod inbox;
mod keyring;
mod meeting;
mod notice;
mod outbox;
mod senders;
mod worker;

/// The store a worker opens and the certificates it trusts.
struct Profile {
    database: PathBuf,
    key: Key,
    tls: Arc<ClientConfig>,
}

fn person(email: &str) -> Address {
    Address {
        name: None,
        email: email.into(),
    }
}

/// A store with a draft to tess@ and Bcc bea@ handed over to be sent, and how to submit it.
fn handed_over() -> (TempDir, Profile, Store, Submission) {
    let directory = TempDir::new().unwrap();
    let profile = Profile {
        database: directory.path().join("mail.db"),
        key: Key::from_bytes([0x5a; 32]),
        tls: imap::web_tls(),
    };
    let mut store = Store::open_new(&profile.database, &profile.key).unwrap();
    let email = "demo1@example.org";
    let account = Account {
        id: AccountId(1),
        name: None,
        protocol: engine::Protocol::Imap,
        host: "imap.example.org".into(),
        port: 993,
        tls: TlsMode::Implicit,
        username: email.into(),
        smtp: SmtpServer::named_like("imap.example.org", email),
        identities: Identities::new(Identity {
            name: Some("Ada Lovelace".into()),
            email: email.into(),
            reply_to: None,
            signature: String::new(),
        }),
        oauth: None,
    };
    store.save_account(&account).unwrap();
    let draft = LocalDraft {
        to: vec![person("tess@example.net")],
        bcc: vec![person("bea@example.net")],
        subject: "Notes".into(),
        text: "Here they are.".into(),
        plain: true,
        sending: true,
        ..LocalDraft::new(41, account.id, person(email))
    };
    store.put_draft(&draft).unwrap();
    let submission = Submission {
        account,
        connect: Smtp::new,
    };
    (directory, profile, store, submission)
}

fn login(account: &Account, profile: &Profile) -> Login {
    Login::new(
        account,
        Credential::Password("secret".into()),
        profile.tls.clone(),
    )
}

/// `account` on a port of this computer where nothing listens.
fn out_of_reach(account: Account) -> Account {
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    Account {
        host: "127.0.0.1".into(),
        port: closed.local_addr().unwrap().port(),
        ..account
    }
}

/// A profile's store synced with a server whose Inbox holds only `raw`, and its message id.
fn synced_with(raw: &[u8]) -> (TempDir, Profile, Store, FakeServer, MessageId) {
    let (directory, profile, mut store, submission) = handed_over();
    let server = FakeServer::new("demo1@example.org", "secret");
    server.deliver("INBOX", raw).unwrap();
    let message = first_synced(&server, &mut store, submission.account.id);
    (directory, profile, store, server, message)
}

/// Syncs `account` with `server`; the message at UID 1 of its Inbox.
fn first_synced(server: &FakeServer, store: &mut Store, account: AccountId) -> MessageId {
    on_server(server, async |imap| {
        engine::sync_account(imap, store, account, |_| {}).await
    })
    .unwrap();
    let (inbox, _) = store
        .mailboxes(account)
        .unwrap()
        .into_iter()
        .find(|(_, mailbox)| mailbox.name == "INBOX")
        .unwrap();
    store
        .message_at(inbox, engine::Uid::new(1).unwrap())
        .unwrap()
        .unwrap()
        .id
}

fn on_server<T>(server: &FakeServer, work: impl AsyncFnOnce(&mut FakeSession) -> T) -> T {
    runtime().block_on(async {
        let mut imap = server.session();
        imap.login("demo1@example.org", "secret").await.unwrap();
        work(&mut imap).await
    })
}

/// An attachment too large to have come with the body.
fn agenda() -> Attachment {
    let raw = b"Content-Type: text/csv; name=\"agenda.csv\"\r\n\r\ntime,topic\r\n";
    let mut attachment = mail_mime::parse(raw).attachments.remove(0);
    attachment.stored = false;
    attachment
}
