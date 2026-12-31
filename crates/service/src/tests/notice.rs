use engine::{Account, AccountId, Address, Alert, AlertId, AlertKind, MailKey, MailboxId, NotifyShows, Uid};

use super::{handed_over, person, synced_with};
use crate::notice::words;

const LUNCH: &[u8] = b"From: Grace Hopper <grace@example.org>\r\nSubject: Lunch\r\n\r\nAt one?\r\n";

fn key(mailbox: MailboxId) -> MailKey {
    MailKey {
        account: AccountId(1),
        mailbox,
        uid: Uid::new(1).unwrap(),
    }
}

fn message(from: Option<Address>, subject: Option<&str>, encrypted: bool) -> AlertKind {
    AlertKind::Message {
        key: key(MailboxId(1)),
        from,
        subject: subject.map(Into::into),
        encrypted,
    }
}

fn alert(kind: AlertKind, shows: NotifyShows) -> Alert {
    Alert {
        id: AlertId(1),
        kind,
        shows,
        sound: false,
    }
}

fn accounts() -> [Account; 2] {
    let (_directory, _profile, store, _submission) = handed_over();
    let first = store.accounts().unwrap().remove(0);
    let second = Account {
        id: AccountId(2),
        ..first.clone()
    };
    [first, second]
}

#[test]
fn a_message_says_no_more_than_the_settings_and_its_encryption_allow() {
    let [first, second] = accounts();
    let grace = || Address {
        name: Some("Grace Hopper".into()),
        email: "grace@example.org".into(),
    };
    let said = |kind: AlertKind, shows, accounts: &[&Account]| {
        let (title, body) = words(&alert(kind, shows), accounts, None);
        (title.to_string(), body.to_string())
    };
    let lunch = || message(Some(grace()), Some("Lunch"), false);
    let expected = |title: &str, body: &str| (title.to_owned(), body.to_owned());
    assert_eq!(
        [
            said(lunch(), NotifyShows::SenderAndSubject, &[&first]),
            said(lunch(), NotifyShows::SenderOnly, &[&first]),
            said(lunch(), NotifyShows::OnlyThatMailCame, &[&first]),
            said(lunch(), NotifyShows::OnlyThatMailCame, &[&first, &second]),
            said(
                message(Some(grace()), None, true),
                NotifyShows::SenderAndSubject,
                &[&first]
            ),
            said(
                message(Some(person("bob@example.org")), Some(" "), false),
                NotifyShows::SenderAndSubject,
                &[&first]
            ),
            said(message(None, None, false), NotifyShows::SenderAndSubject, &[]),
        ],
        [
            expected("Grace Hopper", "Lunch"),
            expected("Grace Hopper", ""),
            expected("New mail", ""),
            expected("New mail in demo1@example.org", ""),
            expected("Grace Hopper", "Encrypted message"),
            expected("bob@example.org", "(no subject)"),
            expected("(no sender)", "(no subject)"),
        ]
    );
}

#[test]
fn a_summary_names_its_account_and_senders_only_when_they_may_be_shown() {
    let (_directory, _profile, store, _server, message) = synced_with(LUNCH);
    let inbox = store.message(message).unwrap().unwrap().mailbox;
    let accounts = store.accounts().unwrap();
    let said = |count: usize, shows| {
        let kind = AlertKind::Summary {
            mail: vec![key(inbox); count],
        };
        let (title, body) = words(&alert(kind, shows), &[&accounts[0]], Some(&store));
        (title.to_string(), body.to_string())
    };
    assert_eq!(
        [
            said(1, NotifyShows::SenderAndSubject),
            said(5, NotifyShows::SenderOnly),
            said(5, NotifyShows::OnlyThatMailCame),
        ],
        [
            ("1 new message in demo1@example.org".into(), "Grace Hopper".into()),
            (
                "5 new messages in demo1@example.org".into(),
                "Grace Hopper".into()
            ),
            ("5 new messages".into(), String::new()),
        ]
    );
}

#[test]
fn a_summary_names_two_senders_and_that_there_are_others() {
    let senders = |names: &[&str]| {
        let names = names.iter().map(|&name| name.to_owned()).collect();
        crate::notice::Body::Senders(names).to_string()
    };
    assert_eq!(
        [
            senders(&[]),
            senders(&["Ada", "Bob"]),
            senders(&["Ada", "Bob", "Eve"])
        ],
        ["", "Ada, Bob", "Ada, Bob and others"]
    );
}
