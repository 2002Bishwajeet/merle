//! What the three-pane window lists (#13): a mailbox's threads, newest first, and unread counts.

mod common;

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use common::{Fixture, mailbox, median_under, message, open};
use engine::{AccountId, Flags, MessageId, MessageSummary, ThreadId, Uid};
use mail_store::ThreadRow;

fn at(uid: u32, subject: &str, seconds: u64) -> MessageSummary {
    let mut m = message(uid, subject);
    m.envelope.date = Some(UNIX_EPOCH + Duration::from_secs(seconds));
    m
}

fn reply(uid: u32, seconds: u64, parent: u32) -> MessageSummary {
    let mut m = at(uid, "Re: Lunch", seconds);
    m.envelope.in_reply_to = Some(format!("{parent}@example.com"));
    m
}

fn add(fixture: &mut Fixture, messages: &[MessageSummary]) -> Vec<MessageId> {
    fixture.store.add_messages(fixture.inbox, messages).unwrap()
}

fn thread_of(fixture: &Fixture, id: MessageId) -> ThreadId {
    fixture.store.message(id).unwrap().unwrap().thread
}

fn rows(fixture: &Fixture) -> Vec<ThreadRow> {
    let threads = fixture.store.threads(fixture.inbox).unwrap();
    fixture.store.thread_rows(fixture.inbox, &threads).unwrap()
}

fn uid(n: u32) -> Uid {
    Uid::new(n).unwrap()
}

#[test]
fn threads_are_listed_newest_first() {
    let mut fixture = open();
    let ids = add(
        &mut fixture,
        &[at(1, "Old", 100), at(2, "New", 300), at(3, "Middle", 200)],
    );
    let expected: Vec<ThreadId> = [ids[1], ids[2], ids[0]]
        .iter()
        .map(|&id| thread_of(&fixture, id))
        .collect();
    assert_eq!(fixture.store.threads(fixture.inbox).unwrap(), expected);
}

#[test]
fn threads_of_several_mailboxes_are_listed_together_newest_first() {
    let mut fixture = open();
    fixture.store.save_account(&common::account(2)).unwrap();
    let other = fixture
        .store
        .save_mailbox(AccountId(2), &mailbox("INBOX"))
        .unwrap();
    let ours = add(&mut fixture, &[at(1, "Old", 100), at(2, "New", 300)]);
    let theirs = fixture
        .store
        .add_messages(other, &[at(1, "Middle", 200)])
        .unwrap();
    let listed = fixture.store.threads_in(&[fixture.inbox, other]).unwrap();
    assert_eq!(
        listed,
        [
            (fixture.inbox, thread_of(&fixture, ours[1])),
            (other, thread_of(&fixture, theirs[0])),
            (fixture.inbox, thread_of(&fixture, ours[0])),
        ]
    );
}

#[test]
fn a_listed_thread_has_the_date_of_its_newest_message() {
    let mut fixture = open();
    let other = fixture
        .store
        .save_mailbox(AccountId(1), &mailbox("Archive"))
        .unwrap();
    let mut undated = message(3, "Undated");
    undated.envelope.date = None;
    add(&mut fixture, &[at(1, "Lunch", 100), reply(2, 300, 1), undated]);
    let listed = |mailboxes: &[_]| -> Vec<Option<SystemTime>> {
        let threads = fixture.store.dated_threads_in(mailboxes).unwrap();
        threads.into_iter().map(|(_, date)| date).collect()
    };
    let dates = [Some(UNIX_EPOCH + Duration::from_secs(300)), None];
    assert_eq!(listed(&[fixture.inbox]), dates);
    assert_eq!(listed(&[fixture.inbox, other]), dates);
}

#[test]
fn a_thread_is_listed_once_by_its_newest_message() {
    let mut fixture = open();
    let ids = add(&mut fixture, &[at(1, "Lunch", 100), reply(2, 200, 1)]);
    let rows = rows(&fixture);
    assert_eq!(
        rows.iter()
            .map(|row| (row.message, row.uid, row.count))
            .collect::<Vec<_>>(),
        [(ids[1], Some(uid(2)), 2)]
    );
}

#[test]
fn a_row_shows_the_newest_messages_sender_subject_and_date() {
    let mut fixture = open();
    let mut answer = reply(2, 200, 1);
    answer.envelope.from[0].email = "carol@example.com".into();
    add(&mut fixture, &[at(1, "Lunch", 100), answer]);
    let row = rows(&fixture).remove(0);
    assert_eq!(
        (row.from[0].email.as_str(), row.subject.as_deref(), row.date),
        (
            "carol@example.com",
            Some("Re: Lunch"),
            Some(UNIX_EPOCH + Duration::from_secs(200))
        )
    );
}

#[test]
fn a_thread_is_unread_and_flagged_when_any_of_its_messages_is() {
    let mut fixture = open();
    let mut first = at(1, "Lunch", 100);
    first.flags.flagged = true;
    let mut second = reply(2, 200, 1);
    second.flags.seen = true;
    add(&mut fixture, &[first, second]);
    let row = rows(&fixture).remove(0);
    assert_eq!((row.unread, row.flagged), (true, true));
}

#[test]
fn a_read_unflagged_thread_says_so() {
    let mut fixture = open();
    let mut seen = at(1, "Lunch", 100);
    seen.flags.seen = true;
    add(&mut fixture, &[seen]);
    let row = rows(&fixture).remove(0);
    assert_eq!((row.unread, row.flagged), (false, false));
}

#[test]
fn rows_come_back_in_the_order_asked_for() {
    let mut fixture = open();
    let ids = add(&mut fixture, &[at(1, "A", 100), at(2, "B", 200), at(3, "C", 300)]);
    let asked: Vec<ThreadId> = [ids[0], ids[2], ids[1]]
        .iter()
        .map(|&id| thread_of(&fixture, id))
        .collect();
    let rows = fixture.store.thread_rows(fixture.inbox, &asked).unwrap();
    assert_eq!(rows.iter().map(|row| row.thread).collect::<Vec<_>>(), asked);
}

#[test]
fn a_thread_counts_only_its_messages_in_the_mailbox() {
    let mut fixture = open();
    let ids = add(&mut fixture, &[at(1, "Lunch", 100)]);
    let sent = fixture
        .store
        .save_mailbox(AccountId(1), &mailbox("Sent"))
        .unwrap();
    fixture.store.add_messages(sent, &[reply(7, 200, 1)]).unwrap();
    let row = rows(&fixture).remove(0);
    assert_eq!((row.message, row.count), (ids[0], 1));
}

#[test]
fn a_thread_in_another_mailbox_only_is_not_listed() {
    let mut fixture = open();
    let sent = fixture
        .store
        .save_mailbox(AccountId(1), &mailbox("Sent"))
        .unwrap();
    fixture.store.add_messages(sent, &[at(7, "Hello", 100)]).unwrap();
    assert_eq!(fixture.store.threads(fixture.inbox).unwrap(), []);
}

#[test]
fn messages_without_a_date_are_listed_last() {
    let mut fixture = open();
    let ids = add(&mut fixture, &[message(1, "Undated"), at(2, "Dated", 100)]);
    let threads = fixture.store.threads(fixture.inbox).unwrap();
    assert_eq!(threads.last(), Some(&thread_of(&fixture, ids[0])));
}

#[test]
fn a_threads_messages_in_the_mailbox_come_oldest_first_with_their_copy_there() {
    let mut fixture = open();
    let ids = add(
        &mut fixture,
        &[at(1, "Lunch", 100), at(2, "Other", 150), reply(3, 200, 1)],
    );
    let sent = fixture
        .store
        .save_mailbox(AccountId(1), &mailbox("Sent"))
        .unwrap();
    fixture.store.add_messages(sent, &[reply(7, 300, 1)]).unwrap();
    let thread = thread_of(&fixture, ids[0]);
    let found: Vec<_> = fixture
        .store
        .thread_messages(fixture.inbox, thread)
        .unwrap()
        .into_iter()
        .map(|message| (message.id, message.mailbox, message.uid))
        .collect();
    assert_eq!(
        found,
        [
            (ids[0], fixture.inbox, Some(uid(1))),
            (ids[2], fixture.inbox, Some(uid(3)))
        ]
    );
}

#[test]
fn a_mailbox_counts_every_message_it_holds_read_or_not() {
    let mut fixture = open();
    let mut seen = at(2, "Seen", 200);
    seen.flags = Flags {
        seen: true,
        ..Flags::default()
    };
    add(&mut fixture, &[at(1, "Unseen", 100), seen]);
    let empty = fixture
        .store
        .save_mailbox(AccountId(1), &mailbox("Drafts"))
        .unwrap();
    let counts = [fixture.inbox, empty].map(|mailbox| fixture.store.message_count(mailbox).unwrap());
    assert_eq!(counts, [2, 0]);
}

#[test]
fn each_mailbox_comes_with_its_unseen_messages_counted() {
    let mut fixture = open();
    let mut seen = at(2, "Seen", 200);
    seen.flags = Flags {
        seen: true,
        ..Flags::default()
    };
    add(
        &mut fixture,
        &[at(1, "Unseen", 100), seen, at(3, "Also unseen", 300)],
    );
    let sent = fixture
        .store
        .save_mailbox(AccountId(1), &mailbox("Sent"))
        .unwrap();
    let counts: Vec<_> = fixture
        .store
        .mailboxes_with_unread(AccountId(1))
        .unwrap()
        .into_iter()
        .map(|(id, mailbox, unread)| (id, mailbox.name, unread))
        .collect();
    assert_eq!(
        counts,
        [(fixture.inbox, "INBOX".into(), 2), (sent, "Sent".into(), 0)]
    );
}

#[test]
fn perf_lists_and_pages_ten_thousand_messages_quickly() {
    let mut fixture = open();
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    let messages: Vec<MessageSummary> = (1..=10_000)
        .map(|n| at(n, &format!("Subject {n}"), now - u64::from(n) * 60))
        .collect();
    add(&mut fixture, &messages);
    let threads = fixture.store.threads(fixture.inbox).unwrap();
    let page = &threads[5_000..5_064];
    assert_eq!(
        (
            threads.len(),
            fixture.store.thread_rows(fixture.inbox, page).unwrap().len()
        ),
        (10_000, 64)
    );
    let listed = median_under("listing", Duration::from_millis(50), || {
        fixture.store.threads(fixture.inbox).unwrap()
    });
    let paged = median_under("page", Duration::from_millis(25), || {
        fixture.store.thread_rows(fixture.inbox, page).unwrap()
    });
    eprintln!("median listing {listed:?}, page {paged:?}");
}

/// `listing_reads_only_the_thread_tables_index` in `src/listing.rs` pins the query plan behind this
/// without a clock: the per-thread table's index, no temp B-tree, no scan of messages.
#[test]
fn perf_lists_a_60000_message_inbox_quickly() {
    let mut fixture = open();
    let archive = fixture
        .store
        .save_mailbox(AccountId(1), &mailbox("Archive"))
        .unwrap();
    for first in (1..=100_000).step_by(5_000) {
        let messages: Vec<MessageSummary> = (first..first + 5_000)
            .map(|n| match n % 3 {
                0 => reply(n, u64::from(n) * 60, n - 1),
                _ => at(n, &format!("Subject {n}"), u64::from(n) * 60),
            })
            .collect();
        let to = if first <= 60_000 { fixture.inbox } else { archive };
        fixture.store.add_messages(to, &messages).unwrap();
    }
    let threads = fixture.store.threads_in(&[fixture.inbox]).unwrap();
    assert_eq!(threads.len(), 40_000);
    let listed = median_under("listing", Duration::from_millis(25), || {
        fixture.store.threads_in(&[fixture.inbox]).unwrap()
    });
    eprintln!("median listing {listed:?}");
}

#[test]
fn the_unread_uids_of_a_mailbox_leave_out_the_read_ones() {
    let mut fixture = open();
    let mut seen = at(2, "Read", 200);
    seen.flags.seen = true;
    add(
        &mut fixture,
        &[at(1, "Unread", 100), seen, at(3, "Unread too", 300)],
    );
    assert_eq!(
        fixture.store.unread_uids(fixture.inbox).unwrap(),
        [uid(1), uid(3)]
    );
}

#[test]
fn a_thread_row_carries_its_newest_messages_snippet() {
    let mut fixture = open();
    let ids = add(&mut fixture, &[at(1, "Lunch", 100), reply(2, 200, 1)]);
    fixture
        .store
        .set_body(ids[0], b"raw", "Noon at the usual place?")
        .unwrap();
    fixture
        .store
        .set_body(ids[1], b"raw", "Yes,\r\n  see you   there.")
        .unwrap();
    assert_eq!(rows(&fixture)[0].snippet, "Yes, see you there.");
}

#[test]
fn a_snippet_is_one_line_without_quotes() {
    let mut fixture = open();
    let ids = add(&mut fixture, &[at(1, "Lunch", 100), at(2, "Notes", 200)]);
    fixture
        .store
        .set_body(ids[0], b"raw", "> Noon?\n>> Or one?\n\nNoon works.\n")
        .unwrap();
    fixture
        .store
        .set_body(ids[1], b"raw", &"word ".repeat(200))
        .unwrap();
    let rows = rows(&fixture);
    assert_eq!(rows[1].snippet, "Noon works.");
    assert!(
        rows[0].snippet.chars().count() <= mail_store::SNIPPET_CHARS,
        "{}",
        rows[0].snippet
    );
}

#[test]
fn a_snippet_leaves_out_image_link_and_heading_markup() {
    let mut fixture = open();
    let ids = add(&mut fixture, &[at(1, "Weekly digest", 100)]);
    fixture
        .store
        .set_body(
            ids[0],
            b"raw",
            "[[Example News]]\n## This week in mail\n[Story one]\nStory #1: [IDLE] explained.\n",
        )
        .unwrap();
    assert_eq!(
        rows(&fixture)[0].snippet,
        "This week in mail Story #1: [IDLE] explained."
    );
}

#[test]
fn a_message_without_a_body_has_no_snippet() {
    let mut fixture = open();
    add(&mut fixture, &[at(1, "Lunch", 100)]);
    assert_eq!(rows(&fixture)[0].snippet, "");
}

#[test]
fn a_row_names_who_its_newest_message_went_to_and_was_copied_to() {
    let mut fixture = open();
    let mut answer = reply(2, 200, 1);
    answer.envelope.to = vec![common::address("carol@example.com")];
    answer.envelope.cc = vec![common::address("dave@example.com")];
    add(&mut fixture, &[at(1, "Lunch", 100), answer]);
    let to: Vec<_> = rows(&fixture).into_iter().map(|row| row.to).collect();
    assert_eq!(
        to,
        [[
            common::address("carol@example.com"),
            common::address("dave@example.com")
        ]]
    );
}
