mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, UNIX_EPOCH};

use common::{Fixture, account, mailbox, message, open};
use engine::{AccountId, MessageId, MessageSummary, ThreadId};
use proptest::prelude::*;

fn add(fixture: &mut Fixture, messages: &[MessageSummary]) -> Vec<MessageId> {
    fixture.store.add_messages(fixture.inbox, messages).unwrap()
}

fn thread_of(fixture: &Fixture, id: MessageId) -> ThreadId {
    fixture.store.message(id).unwrap().unwrap().thread
}

fn reply(uid: u32, subject: &str, parent: &str) -> MessageSummary {
    let mut m = message(uid, subject);
    m.envelope.in_reply_to = Some(parent.into());
    m.envelope.references = vec![parent.into()];
    m
}

#[test]
fn reply_joins_its_thread_by_in_reply_to_or_references() {
    let mut fixture = open();
    let mut answer = message(2, "Something else entirely");
    answer.envelope.in_reply_to = Some("1@example.com".into());
    let mut later = message(3, "Another subject");
    later.envelope.references = vec!["1@example.com".into(), "missing@example.com".into()];
    let ids = add(&mut fixture, &[message(1, "Lunch?"), answer, later]);
    let threads: Vec<ThreadId> = ids.iter().map(|&id| thread_of(&fixture, id)).collect();
    assert_eq!(threads, [threads[0]; 3]);
}

#[test]
fn parent_arriving_after_its_reply_joins_the_reply() {
    let mut fixture = open();
    let ids = add(
        &mut fixture,
        &[reply(2, "Totally new", "1@example.com"), message(1, "Original")],
    );
    assert_eq!(thread_of(&fixture, ids[1]), thread_of(&fixture, ids[0]));
}

#[test]
fn message_linking_two_threads_merges_them() {
    let mut fixture = open();
    let mut bridge = message(3, "Both");
    bridge.envelope.references = vec!["1@example.com".into(), "2@example.com".into()];
    let ids = add(&mut fixture, &[message(1, "One"), message(2, "Two"), bridge]);
    let threads: Vec<ThreadId> = ids.iter().map(|&id| thread_of(&fixture, id)).collect();
    assert_eq!(threads, [threads[0]; 3]);
}

#[test]
fn reply_without_stored_parent_falls_back_to_the_subject() {
    let mut fixture = open();
    let ids = add(
        &mut fixture,
        &[message(1, "Lunch plans"), message(2, "RE:  lunch  Plans")],
    );
    assert_eq!(thread_of(&fixture, ids[1]), thread_of(&fixture, ids[0]));
}

#[test]
fn same_subject_without_reply_marker_starts_a_new_thread() {
    let mut fixture = open();
    let ids = add(
        &mut fixture,
        &[message(1, "Weekly report"), message(2, "Weekly report")],
    );
    assert_ne!(thread_of(&fixture, ids[1]), thread_of(&fixture, ids[0]));
}

#[test]
fn replies_with_an_empty_subject_are_not_grouped_by_subject() {
    let mut fixture = open();
    let ids = add(&mut fixture, &[message(1, "Re:"), message(2, "Re:")]);
    assert_ne!(thread_of(&fixture, ids[1]), thread_of(&fixture, ids[0]));
}

#[test]
fn copy_in_another_mailbox_is_one_thread_entry() {
    let mut fixture = open();
    let original = add(&mut fixture, &[message(1, "Hello")])[0];
    let archive = fixture
        .store
        .save_mailbox(AccountId(1), &mailbox("Archive"))
        .unwrap();
    let copy = fixture
        .store
        .add_messages(archive, &[message(1, "Hello")])
        .unwrap()[0];
    let listed: Vec<MessageId> = fixture
        .store
        .thread(thread_of(&fixture, original))
        .unwrap()
        .into_iter()
        .map(|m| m.id)
        .collect();
    assert_eq!((copy, listed), (original, vec![original]));
}

#[test]
fn threads_do_not_cross_accounts() {
    let mut fixture = open();
    let first = add(&mut fixture, &[message(1, "Hello")])[0];
    fixture.store.save_account(&account(2)).unwrap();
    let other_inbox = fixture
        .store
        .save_mailbox(AccountId(2), &mailbox("INBOX"))
        .unwrap();
    let other = fixture
        .store
        .add_messages(other_inbox, &[reply(2, "Re: Hello", "1@example.com")])
        .unwrap()[0];
    assert_ne!(thread_of(&fixture, other), thread_of(&fixture, first));
}

#[test]
fn thread_lists_its_messages_oldest_first() {
    let mut fixture = open();
    let mut later = reply(2, "Re: Lunch", "1@example.com");
    later.envelope.date = Some(UNIX_EPOCH + Duration::from_secs(200));
    let mut earlier = message(1, "Lunch");
    earlier.envelope.date = Some(UNIX_EPOCH + Duration::from_secs(100));
    let ids = add(&mut fixture, &[later, earlier, message(3, "Unrelated")]);
    let thread = thread_of(&fixture, ids[0]);
    let listed: Vec<MessageId> = fixture
        .store
        .thread(thread)
        .unwrap()
        .into_iter()
        .map(|m| m.id)
        .collect();
    assert_eq!(listed, [ids[1], ids[0]]);
}

/// Two to six messages that name each other and two that never arrive, or share a subject, with
/// dates that are often the same or missing.
fn related() -> impl Strategy<Value = Vec<MessageSummary>> {
    let parent = || prop::option::weighted(0.4, 1..=8u32);
    let subject = prop::sample::select(&["Lunch", "Re: Lunch", "Fwd: Plans", "Plans", "Re:"][..]);
    let one = (subject, prop::option::of(0..6u64), parent(), parent());
    prop::collection::vec(one, 2..=6).prop_map(|messages| {
        (1..)
            .zip(messages)
            .map(|(uid, (subject, date, in_reply_to, reference))| {
                let mut m = message(uid, subject);
                let id = |uid: u32| format!("{uid}@example.com");
                m.envelope.date = date.map(|day| UNIX_EPOCH + Duration::from_secs(day * 86_400));
                m.envelope.in_reply_to = in_reply_to.map(id);
                m.envelope.references = reference.map(id).into_iter().collect();
                m
            })
            .collect()
    })
}

/// The UIDs of `messages`, by thread, once they arrived in that order.
fn grouping(messages: &[MessageSummary]) -> BTreeSet<Vec<u32>> {
    let mut fixture = open();
    let mut threads: BTreeMap<ThreadId, Vec<u32>> = BTreeMap::new();
    let ids = add(&mut fixture, messages);
    for (id, m) in ids.into_iter().zip(messages) {
        threads
            .entry(thread_of(&fixture, id))
            .or_default()
            .push(m.uid.get());
    }
    threads
        .into_values()
        .map(|mut uids| {
            uids.sort_unstable();
            uids
        })
        .collect()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn prop_grouping_does_not_depend_on_arrival_order(
        (sent, arrived) in related().prop_flat_map(|sent| (Just(sent.clone()), Just(sent).prop_shuffle()))
    ) {
        prop_assert_eq!(grouping(&arrived), grouping(&sent));
    }
}
