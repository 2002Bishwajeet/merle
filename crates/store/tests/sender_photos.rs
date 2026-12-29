//! Whom gravatar.com may be asked about, how often, and what is kept of its answers (#699).

mod common;

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use common::{Fixture, account, address, database, key, mailbox, message, open};
use engine::{AccountId, Flags, JUNK, JunkStore as _, MailboxId, MailboxRole, MessageId, NOT_JUNK, SenderPhotos};
use mail_store::Store;

const BOB: &str = "bob@example.com";
const EVE: &str = "eve@example.com";
const DAY: Duration = Duration::from_secs(24 * 60 * 60);
const MINUTE: Duration = Duration::from_secs(60);

fn now() -> SystemTime {
    UNIX_EPOCH + 20_000 * DAY
}

fn choose(store: &mut Store, choice: SenderPhotos) {
    store
        .change_settings(|settings| settings.sender_photos = choice)
        .unwrap();
}

fn mail(store: &mut Store, mailbox: MailboxId, uid: u32, from: &str, keywords: &[&str]) -> MessageId {
    let mut mail = message(uid, "Hello");
    mail.envelope.from = vec![address(from)];
    mail.flags = Flags {
        keywords: keywords.iter().map(|&keyword| keyword.to_owned()).collect(),
        ..Flags::default()
    };
    let id = store.add_messages(mailbox, &[mail]).unwrap()[0];
    // The filter has learned nothing yet, so it lets new mail through.
    store.junk_wanted(AccountId(1)).unwrap();
    id
}

/// A store where Bob, whom the user wrote to, and Eve, whom they didn't, have mail in the Inbox.
fn with_two_senders(choice: SenderPhotos) -> (Fixture, MessageId, MessageId) {
    let mut fixture = open();
    let store = &mut fixture.store;
    let bob = mail(store, fixture.inbox, 1, "Bob@Example.com", &[]);
    let eve = mail(store, fixture.inbox, 2, EVE, &[]);
    store
        .record_sent("sent-1@example.com", &[address(BOB)], now())
        .unwrap();
    choose(store, choice);
    (fixture, bob, eve)
}

fn answered(store: &mut Store, message: MessageId, address: &str, photo: Option<&[u8]>, at: SystemTime) {
    assert!(store.claim_sender_photo(message, address, at).unwrap());
    store.keep_sender_photo(address, photo, at).unwrap();
}

#[test]
fn nobody_is_asked_about_while_photos_come_only_from_keys() {
    let (mut fixture, bob, eve) = with_two_senders(SenderPhotos::default());
    let asked = [(bob, BOB), (eve, EVE)].map(|(message, address)| {
        (
            fixture.store.may_ask_for_photo(message, address, now()).unwrap(),
            fixture.store.claim_sender_photo(message, address, now()).unwrap(),
        )
    });
    assert_eq!(asked, [(false, false); 2]);
}

#[test]
fn only_people_written_to_are_asked_about_when_so_chosen() {
    let asked = [SenderPhotos::WrittenTo, SenderPhotos::Everyone].map(|choice| {
        let (mut fixture, bob, eve) = with_two_senders(choice);
        let mut ask = |message, address| fixture.store.claim_sender_photo(message, address, now()).unwrap();
        // Eve's mail says nothing of the last address: nobody by it wrote it, and the user never wrote there.
        [ask(bob, BOB), ask(eve, EVE), ask(eve, "draft@example.com")]
    });
    assert_eq!(asked, [[true, false, false], [true, true, false]]);
}

#[test]
fn junk_and_the_users_own_addresses_are_never_asked_about() {
    let (mut fixture, _, eve) = with_two_senders(SenderPhotos::Everyone);
    let junk = mailbox("Junk");
    let spam = engine::Mailbox {
        role: Some(MailboxRole::Junk),
        ..mailbox("Spam")
    };
    let store = &mut fixture.store;
    let [junk, spam] = [junk, spam].map(|mailbox| store.save_mailbox(AccountId(1), &mailbox).unwrap());
    store.save_account(&account(2)).unwrap();
    let own = mail(store, fixture.inbox, 10, "Alice2@example.com", &[]);
    let in_junk = mail(store, junk, 11, "one@example.org", &[]);
    let in_spam = mail(store, spam, 12, BOB, &[]);
    let called_junk = mail(store, fixture.inbox, 13, "three@example.org", &[JUNK]);
    let cleared = mail(store, fixture.inbox, 14, "four@example.org", &[JUNK, NOT_JUNK]);
    let marked = mail(store, fixture.inbox, 15, "five@example.org", &[]);
    let unjudged = mail(store, fixture.inbox, 16, "six@example.org", &[]);
    let other = database(&fixture);
    other
        .execute(
            "INSERT INTO junk_marks (message_id, marked) VALUES (?1, 1)",
            [marked.0],
        )
        .unwrap();
    other
        .execute("UPDATE messages SET junk_due = 16 WHERE id = ?1", [unjudged.0])
        .unwrap();
    let asked = [
        (own, "alice2@example.com"),
        (in_junk, "one@example.org"),
        (in_spam, BOB),
        (called_junk, "three@example.org"),
        (marked, "five@example.org"),
        (unjudged, "six@example.org"),
        (cleared, "four@example.org"),
        (eve, EVE),
    ]
    .map(|(message, address)| {
        fixture
            .store
            .claim_sender_photo(message, address, now())
            .unwrap()
    });
    assert_eq!(asked, [false, false, false, false, false, false, true, true]);
}

#[test]
fn an_address_is_asked_about_once_in_30_days_and_an_hour_after_a_failure() {
    let (fixture, bob, eve) = with_two_senders(SenderPhotos::Everyone);
    let mut store = fixture.store;
    answered(&mut store, bob, BOB, Some(b"photo"), now());
    answered(&mut store, eve, EVE, None, now());
    let mut asked = |after: Duration| {
        // Over a restart each time.
        store = Store::open(&fixture.path, &key()).unwrap();
        [(bob, "BOB@example.com"), (eve, EVE)].map(|(message, address)| {
            store
                .claim_sender_photo(message, address, now() + after)
                .unwrap()
        })
    };
    assert_eq!(asked(30 * DAY - MINUTE), [false, false]);
    // Neither of these requests is answered.
    assert_eq!(asked(30 * DAY), [true, true]);
    assert_eq!(asked(30 * DAY + 59 * MINUTE), [false, false]);
    assert_eq!(asked(30 * DAY + 60 * MINUTE), [true, true]);
}

#[test]
fn a_photo_stays_while_it_is_asked_for_again_and_a_wrong_clock_holds_nothing_up() {
    let (mut fixture, bob, _) = with_two_senders(SenderPhotos::Everyone);
    let store = &mut fixture.store;
    answered(store, bob, BOB, Some(b"photo"), now() + 9000 * DAY);
    assert!(store.claim_sender_photo(bob, BOB, now()).unwrap());
    assert_eq!(store.sender_photo(BOB, now()).unwrap(), Some(b"photo".to_vec()));
}

#[test]
fn narrowing_the_choice_deletes_the_photos_it_no_longer_allows() {
    let (mut fixture, bob, eve) = with_two_senders(SenderPhotos::Everyone);
    let store = &mut fixture.store;
    answered(store, bob, BOB, Some(b"bob"), now());
    answered(store, eve, EVE, Some(b"eve"), now());
    let kept = [
        SenderPhotos::Everyone,
        SenderPhotos::WrittenTo,
        SenderPhotos::KeysOnly,
        SenderPhotos::Everyone,
    ]
    .map(|choice| {
        choose(store, choice);
        [BOB, EVE].map(|address| store.sender_photo(address, now()).unwrap().is_some())
    });
    assert_eq!(kept, [[true, true], [true, false], [false, false], [false, false]]);
    assert!(!store.may_ask_for_photo(bob, BOB, now() + DAY).unwrap());
}

#[test]
fn an_answer_after_the_choice_narrowed_is_not_kept() {
    let (mut fixture, bob, eve) = with_two_senders(SenderPhotos::Everyone);
    let store = &mut fixture.store;
    for (message, address) in [(bob, BOB), (eve, EVE)] {
        assert!(store.claim_sender_photo(message, address, now()).unwrap());
    }
    choose(store, SenderPhotos::WrittenTo);
    let kept = [BOB, EVE].map(|address| {
        store
            .keep_sender_photo(address, Some(b"photo"), now())
            .unwrap();
        store.sender_photo(address, now()).unwrap().is_some()
    });
    assert_eq!(kept, [true, false]);
}

#[test]
fn past_20_mb_the_photos_used_least_go_first() {
    let mut fixture = open();
    let store = &mut fixture.store;
    choose(store, SenderPhotos::Everyone);
    let photo = vec![7; 1 << 20];
    let sender = |uid: u32| format!("sender{uid}@example.com");
    for uid in 1..=20 {
        let message = mail(store, fixture.inbox, uid, &sender(uid), &[]);
        answered(store, message, &sender(uid), Some(&photo), now() + uid * MINUTE);
    }
    // The first is used again, so the second is the one used least.
    assert!(store.sender_photo(&sender(1), now() + 2 * DAY).unwrap().is_some());
    let message = mail(store, fixture.inbox, 21, &sender(21), &[]);
    answered(store, message, &sender(21), Some(&photo), now() + 3 * DAY);
    let gone: Vec<u32> = (1..=21)
        .filter(|&uid| store.sender_photo(&sender(uid), now()).unwrap().is_none())
        .collect();
    assert_eq!(gone, [2]);
    assert!(!store.may_ask_for_photo(message, &sender(2), now() + 3 * DAY).unwrap());
}
