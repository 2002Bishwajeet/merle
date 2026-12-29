//! Made-up mail, so the apps have something to show before they can sign in to an account.

use std::time::{Duration, SystemTime};

use engine::{
    Account, AccountId, Address, Envelope, Flags, Identities, Identity, Mailbox, MailboxRole, MessageSummary,
    Protocol, SmtpServer, TlsMode, Uid,
};

use crate::{MailError, MailStore};

/// Sender, address and subject.
const LETTERS: [(&str, &str, &str); 6] = [
    ("Ada Moreau", "ada@example.org", "Notes from Tuesday"),
    (
        "Jonas Lind",
        "jonas@example.net",
        "The train is at 9:40, not 9:14",
    ),
    (
        "Harbour Library",
        "loans@library.example",
        "Two books are due on Friday",
    ),
    ("Mira Okafor", "mira@example.org", "Photos from the lake"),
    (
        "Print shop",
        "orders@print.example",
        "Your proof is ready to check",
    ),
    ("Tomas Reyes", "tomas@example.net", "Dinner on Saturday?"),
];
/// How far apart two sample messages were sent.
const APART: Duration = Duration::from_secs(47 * 60);

#[uniffi::export]
impl MailStore {
    /// Fills an empty store with an account and an Inbox of `count` made-up conversations. A store that has
    /// an account already is left as it is.
    pub fn add_sample_mail(&self, count: u32) -> Result<(), MailError> {
        let mut store = self.lock();
        if !store.accounts()?.is_empty() {
            return Ok(());
        }
        let account = store.add_account(&sample_account())?;
        let inbox = store.save_mailbox(account, &sample_inbox())?;
        let now = SystemTime::now();
        let messages: Vec<MessageSummary> = (1..=count)
            .filter_map(|n| {
                let age = count - n;
                Some(MessageSummary {
                    uid: Uid::new(n)?,
                    flags: Flags {
                        seen: age >= 4,
                        ..Flags::default()
                    },
                    envelope: sample_envelope(n, now - APART * age),
                    modseq: None,
                })
            })
            .collect();
        store.add_messages(inbox, &messages)?;
        Ok(())
    }
}

fn sample_account() -> Account {
    let username = "sample@merle.example";
    Account {
        id: AccountId(0),
        name: Some("Sample".to_owned()),
        protocol: Protocol::Imap,
        host: "imap.merle.example".to_owned(),
        port: 993,
        tls: TlsMode::Implicit,
        username: username.to_owned(),
        smtp: SmtpServer::named_like("imap.merle.example", username),
        identities: Identities::new(Identity {
            name: Some("Sample".to_owned()),
            email: username.to_owned(),
            reply_to: None,
            signature: String::new(),
        }),
        oauth: None,
    }
}

fn sample_inbox() -> Mailbox {
    Mailbox {
        name: "INBOX".to_owned(),
        delimiter: Some('/'),
        role: Some(MailboxRole::Inbox),
        spare_role: None,
        sync: None,
    }
}

fn sample_envelope(n: u32, date: SystemTime) -> Envelope {
    let letter = usize::try_from(n).unwrap_or(0) % LETTERS.len();
    let (name, email, subject) = LETTERS[letter];
    Envelope {
        from: vec![Address {
            name: Some(name.to_owned()),
            email: email.to_owned(),
        }],
        // Numbered, so that no two of them are one conversation.
        subject: Some(format!("{subject} ({n})")),
        date: Some(date),
        message_id: Some(format!("sample-{n}@merle.example")),
        ..Envelope::default()
    }
}
