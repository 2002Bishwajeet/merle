use std::time::{Duration, UNIX_EPOCH};

use engine::{Acceptance, AccountId, Address, Envelope, Flags, MessageSummary, Uid};
use mail_pgp::generate_key;
use mail_pgp::testing::TestKey;
use mail_smime::testing::{Ca, pkcs12};
use mail_store::Store;

use super::{handed_over, person, synced_with};
use crate::correspondents::correspondents;
use crate::openpgp::Keys;
use crate::smime;

#[test]
fn new_keys_come_first_then_who_wrote_last() {
    let (_directory, _profile, mut store, _server, _message) =
        synced_with(b"Subject: Lunch\r\n\r\nAt one?\r\n");
    let mailboxes = store.mailboxes(AccountId(1)).unwrap();
    let (inbox, _) = mailboxes
        .iter()
        .find(|(_, mailbox)| mailbox.name == "INBOX")
        .unwrap();
    let at = |secs| UNIX_EPOCH + Duration::from_secs(secs);
    let wrote = [("both", 100), ("late", 300), ("changed", 50)];
    let mail: Vec<_> = wrote
        .iter()
        .zip(9_000..)
        .map(|(&(who, secs), uid)| MessageSummary {
            uid: Uid::new(uid).unwrap(),
            flags: Flags::default(),
            envelope: Envelope {
                from: vec![Address {
                    name: Some(who.to_uppercase()),
                    email: format!("{who}@example.org"),
                }],
                date: Some(at(secs)),
                ..Envelope::default()
            },
            modseq: None,
        })
        .collect();
    store.add_messages(*inbox, &mail).unwrap();
    store
        .record_sent("answer", &[person("both@example.org")], at(400))
        .unwrap();
    for who in ["both", "late", "changed", "silent"] {
        let email = format!("{who}@example.org");
        let key = TestKey::new(&[&email]).public_key().to_bytes().unwrap();
        store.collect_autocrypt_key(&email, &key, at(10)).unwrap();
    }
    let changed = store.public_key("changed@example.org").unwrap().unwrap().key;
    store
        .set_acceptance("changed@example.org", &changed, Acceptance::Accepted)
        .unwrap();
    let new = TestKey::new(&["changed@example.org"]).public_key();
    store
        .collect_autocrypt_key("changed@example.org", &new.to_bytes().unwrap(), at(20))
        .unwrap();
    let ca = Ca::new("Test CA");
    for who in ["both", "certified"] {
        let email = format!("{who}@example.org");
        smime::keep(&mut store, &email, ca.issue(&email).certificate()).unwrap();
    }

    let listed: Vec<_> = correspondents(&mut store)
        .unwrap()
        .into_iter()
        .map(|person| {
            (
                person.called().to_owned(),
                person.sent_new_key(),
                person.key.is_some(),
                person.certificate.is_some(),
            )
        })
        .collect();
    let row = |called: &str, new, key, certificate| (called.to_owned(), new, key, certificate);
    assert_eq!(
        listed,
        [
            row("CHANGED", true, true, false),
            row("LATE", false, true, false),
            row("BOTH", false, true, true),
            row("certified@example.org", false, false, true),
            row("silent@example.org", false, true, false),
        ]
    );
}

#[test]
fn mail_encrypts_only_to_those_with_what_the_users_own_addresses_encrypt_with() {
    let (_directory, _profile, mut store, _submission) = handed_over();
    let mine = store.accounts().unwrap()[0]
        .identities
        .default_identity()
        .address();
    let ca = Ca::new("Test CA");
    for who in ["both", "certified"] {
        let email = format!("{who}@example.org");
        smime::keep(&mut store, &email, ca.issue(&email).certificate()).unwrap();
    }
    for who in ["both", "keyed"] {
        let email = format!("{who}@example.org");
        let key = TestKey::new(&[&email]).public_key().to_bytes().unwrap();
        store.collect_autocrypt_key(&email, &key, UNIX_EPOCH).unwrap();
    }
    let encrypts_to = |store: &mut Store| -> Vec<String> {
        let mut listed = correspondents(store).unwrap();
        listed.retain(|person| person.encrypts);
        listed.into_iter().map(|person| person.email).collect()
    };

    assert!(encrypts_to(&mut store).is_empty());
    smime::import_pkcs12(&mut store, &pkcs12(&ca.issue(&mine.email), "pw"), "pw").unwrap();
    assert_eq!(
        encrypts_to(&mut store),
        ["both@example.org", "certified@example.org"]
    );
    generate_key(&mine, &mut Keys(&mut store)).unwrap();
    assert_eq!(encrypts_to(&mut store), ["both@example.org", "keyed@example.org"]);
}
