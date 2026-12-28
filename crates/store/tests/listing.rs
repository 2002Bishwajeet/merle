//! What the three-pane window lists (#13): a mailbox's threads, newest first, and unread counts.

mod common;

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use common::{Fixture, address, mailbox, median_under, message, open};
use engine::{AccountId, MessageId, MessageSummary, ThreadId, Uid};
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
    let mut answer = reply(2, 200, 1);
    answer.envelope.from = vec![address("carol@example.com")];
    answer.envelope.to = vec![address("dave@example.com")];
    answer.envelope.cc = vec![address("erin@example.com")];
    let ids = add(&mut fixture, &[at(1, "Lunch", 100), answer]);
    let rows = rows(&fixture);
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!((row.message, row.uid, row.count), (ids[1], Some(uid(2)), 2));
    assert_eq!(row.from, [address("carol@example.com")]);
    assert_eq!(row.to, [address("dave@example.com"), address("erin@example.com")]);
    assert_eq!(row.subject.as_deref(), Some("Re: Lunch"));
    assert_eq!(row.date, Some(UNIX_EPOCH + Duration::from_secs(200)));
}

#[test]
fn a_thread_is_unread_and_flagged_when_any_of_its_messages_is() {
    let mut fixture = open();
    let mut first = at(1, "Lunch", 100);
    first.flags.flagged = true;
    let mut second = reply(2, 200, 1);
    second.flags.seen = true;
    let mut read = at(3, "Notes", 300);
    read.flags.seen = true;
    add(&mut fixture, &[first, second, read]);
    let marks: Vec<_> = rows(&fixture)
        .iter()
        .map(|row| (row.unread, row.flagged))
        .collect();
    assert_eq!(marks, [(false, false), (true, true)]);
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
fn a_mailbox_counts_its_messages_and_those_unseen() {
    let mut fixture = open();
    let mut seen = at(2, "Seen", 200);
    seen.flags.seen = true;
    add(
        &mut fixture,
        &[at(1, "Unseen", 100), seen, at(3, "Also unseen", 300)],
    );
    let sent = fixture
        .store
        .save_mailbox(AccountId(1), &mailbox("Sent"))
        .unwrap();
    let store = &fixture.store;
    assert_eq!(store.unread_uids(fixture.inbox).unwrap(), [uid(1), uid(3)]);
    let counts: Vec<_> = store
        .mailboxes_with_unread(AccountId(1))
        .unwrap()
        .into_iter()
        .map(|(id, mailbox, unread)| (id, mailbox.name, store.message_count(id).unwrap(), unread))
        .collect();
    assert_eq!(
        counts,
        [(fixture.inbox, "INBOX".into(), 3, 2), (sent, "Sent".into(), 0, 0)]
    );
}

#[test]
// guard: passes before #796 too; it holds the rows a page had while the query reading them changes
fn a_row_is_the_same_across_mailboxes_snoozed_mail_and_undated_messages() {
    let mut fixture = open();
    let undated = |uid, parent: Option<u32>| {
        let mut m = message(uid, "Lunch");
        m.envelope.in_reply_to = parent.map(|parent| format!("{parent}@example.com"));
        m
    };
    // The higher UID is stored first: of messages as new, the lowest UID is the row's.
    let ids = add(&mut fixture, &[undated(5, None), undated(2, Some(5))]);
    let tied = add(&mut fixture, &[at(9, "Tied", 100), reply(8, 100, 9)]);
    let sent = fixture
        .store
        .save_mailbox(AccountId(1), &mailbox("Sent"))
        .unwrap();
    fixture.store.add_messages(sent, &[reply(7, 300, 9)]).unwrap();
    let dozing = add(&mut fixture, &[at(3, "Later", 200)]);
    let dozing = thread_of(&fixture, dozing[0]);
    fixture
        .store
        .snooze(fixture.inbox, dozing, UNIX_EPOCH + Duration::from_secs(1_000))
        .unwrap();
    let woken = add(&mut fixture, &[reply(4, 400, 3)]);

    let brief = |row: &ThreadRow| (row.message, row.uid, row.count);
    let threads = [ids[0], tied[0], woken[0]].map(|id| thread_of(&fixture, id));
    let listed = fixture.store.thread_rows(fixture.inbox, &threads).unwrap();
    assert_eq!(
        listed.iter().map(brief).collect::<Vec<_>>(),
        [
            (ids[1], Some(uid(2)), 2),
            (tied[1], Some(uid(8)), 2),
            (woken[0], Some(uid(4)), 1),
        ]
    );
    assert_eq!(listed[0].date, None);
    let snoozed = fixture.store.snoozed().unwrap();
    assert_eq!(
        snoozed
            .iter()
            .map(|(row, _)| (row.uid, row.count))
            .collect::<Vec<_>>(),
        [(Some(uid(3)), 1)]
    );
}

/// `listing_reads_only_the_thread_tables_index` in `src/listing.rs` pins the query plan, so that a larger
/// mailbox takes only as much longer as it has more threads.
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
    let listed = median_under("listing", Duration::from_millis(10), || {
        fixture.store.threads(fixture.inbox).unwrap()
    });
    let paged = median_under("page", Duration::from_millis(25), || {
        fixture.store.thread_rows(fixture.inbox, page).unwrap()
    });
    eprintln!("median listing {listed:?}, page {paged:?}");
}

#[test]
fn a_snippet_is_one_line_without_quotes_or_markup() {
    let mut fixture = open();
    let id = add(&mut fixture, &[at(1, "Lunch", 100)])[0];
    let snippet = |fixture: &Fixture| rows(fixture)[0].snippet.clone();
    assert_eq!(snippet(&fixture), "", "no body yet");
    for (text, expected) in [
        ("Yes,\r\n  see you   there.", "Yes, see you there."),
        ("> Noon?\n>> Or one?\n\nNoon works.\n", "Noon works."),
        (
            "[[Example News]]\n## This week in mail\n[Story one]\nStory #1: [IDLE] explained.\n",
            "This week in mail Story #1: [IDLE] explained.",
        ),
    ] {
        fixture.store.set_body(id, b"raw", text).unwrap();
        assert_eq!(snippet(&fixture), expected);
    }
    fixture.store.set_body(id, b"raw", &"word ".repeat(200)).unwrap();
    assert!(snippet(&fixture).chars().count() <= mail_store::SNIPPET_CHARS);
}
