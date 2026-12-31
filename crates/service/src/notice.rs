//! What a notification of new mail says. The engine's [`Notifier`](engine::Notifier) decides which there
//! are.

use std::fmt;

use engine::{Account, Address, Alert, AlertKind, MailKey, NotifyShows};
use mail_store::Store;

/// How many of a summary's messages, from the newest, are looked up for the senders it names.
const SENDERS_AMONG: usize = 50;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Title {
    /// Who a message is from.
    From(Option<Address>),
    /// A message whose sender isn't to be shown, in this account when there is more than one.
    NewMail(Option<String>),
    /// This many messages, in this account when it is to be named.
    NewMessages(usize, Option<String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Body {
    Nothing,
    Encrypted,
    Subject(Option<String>),
    /// Up to three senders, each once: two to name, and whether there are others.
    Senders(Vec<String>),
}

/// What `alert` says, of mail for `accounts`. Without the `store` that has the mail, a summary names no
/// sender.
pub fn words(alert: &Alert, accounts: &[&Account], store: Option<&Store>) -> (Title, Body) {
    let names_senders = alert.shows != NotifyShows::OnlyThatMailCame;
    let account = |key: &MailKey| {
        let named = names_senders || accounts.len() > 1;
        let mut accounts = accounts.iter().filter(|_| named);
        accounts
            .find(|account| account.id == key.account)
            .map(|account| crate::account::label(account))
    };
    match &alert.kind {
        AlertKind::Message { key, .. } if !names_senders => (Title::NewMail(account(key)), Body::Nothing),
        AlertKind::Message {
            from,
            subject,
            encrypted,
            ..
        } => {
            let body = if alert.shows == NotifyShows::SenderOnly {
                Body::Nothing
            } else if *encrypted {
                Body::Encrypted
            } else {
                Body::Subject(subject.clone())
            };
            (Title::From(from.clone()), body)
        }
        AlertKind::Summary { mail } => {
            let store = store.filter(|_| names_senders);
            let senders = store.map_or_default(|store| senders_of(mail, store));
            let title = Title::NewMessages(mail.len(), mail.first().and_then(account));
            (title, Body::Senders(senders))
        }
    }
}

fn senders_of(mail: &[MailKey], store: &Store) -> Vec<String> {
    let mut senders = Vec::new();
    for key in mail.iter().take(SENDERS_AMONG) {
        let message = store.message_at(key.mailbox, key.uid).ok().flatten();
        let Some(from) = message.and_then(|message| message.envelope.from.into_iter().next()) else {
            continue;
        };
        let sender = name_of(&from).to_owned();
        if !senders.contains(&sender) {
            senders.push(sender);
        }
        if senders.len() == 3 {
            break;
        }
    }
    senders
}

fn name_of(from: &Address) -> &str {
    let name = from.name.as_deref().filter(|name| !name.trim().is_empty());
    name.unwrap_or(&from.email)
}

impl fmt::Display for Title {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let account = match self {
            Self::From(None) => return f.write_str("(no sender)"),
            Self::From(Some(from)) => return f.write_str(name_of(from)),
            Self::NewMail(account) => {
                f.write_str("New mail")?;
                account
            }
            Self::NewMessages(count, account) => {
                let messages = if *count == 1 { "message" } else { "messages" };
                write!(f, "{count} new {messages}")?;
                account
            }
        };
        match account {
            Some(account) => write!(f, " in {account}"),
            None => Ok(()),
        }
    }
}

impl fmt::Display for Body {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Nothing => Ok(()),
            Self::Encrypted => f.write_str("Encrypted message"),
            Self::Subject(subject) => {
                let subject = subject.as_deref().filter(|subject| !subject.trim().is_empty());
                f.write_str(subject.unwrap_or("(no subject)"))
            }
            Self::Senders(senders) => match senders.as_slice() {
                [first, second, _, ..] => write!(f, "{first}, {second} and others"),
                senders => f.write_str(&senders.join(", ")),
            },
        }
    }
}
