//! Snooze (#23): a thread leaves the Inbox until its time, survives restarts, and comes back
//! unread. Every test runs on a clock of its own: the store is told what time it is.

mod common;

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use common::{Fixture, key, mailbox, message, open};
use engine::{
    AccountId, Action, Flags, MailboxId, MessageId, MessageSummary, Messages, SNOOZED, StoreMode, SyncState,
    ThreadId, Uid, UidValidity,
};
use mail_store::Store;

#[path = "../../engine/tests/shared/uid.rs"]
mod shared_uid;
use shared_uid::uid;

const ACCOUNT: AccountId = AccountId(1);
const HOUR: Duration = Duration::from_secs(60 * 60);

/// 10 December 2026, 12:00 UTC.
fn noon() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_796_904_000)
}

fn validity() -> UidValidity {
    UidValidity::new(1).unwrap()
}

/// A store whose INBOX has a UIDVALIDITY, so changes to it can be queued for the server, holding
/// `messages`.
fn inbox_with(messages: &[MessageSummary]) -> Fixture {
    let mut fixture = open();
    let mut inbox = mailbox("INBOX");
    inbox.sync = Some(SyncState {
        uid_validity: validity(),
        uid_next: uid(100),
        message_count: 0,
        highest_modseq: None,
    });
    fixture.store.save_mailbox(ACCOUNT, &inbox).unwrap();
    fixture.store.add_messages(fixture.inbox, messages).unwrap();
    fixture
}

/// Read mail, dated in the order of its UIDs.
fn read(n: u32, subject: &str) -> MessageSummary {
    let mut m = message(n, subject);
    m.flags.seen = true;
    m.envelope.date = Some(UNIX_EPOCH + Duration::from_secs(u64::from(n) * 100));
    m
}

fn reply(n: u32, parent: u32) -> MessageSummary {
    let mut m = read(n, "Re: Lunch");
    m.envelope.in_reply_to = Some(format!("{parent}@example.com"));
    m
}

fn thread_at(fixture: &Fixture, n: u32) -> ThreadId {
    fixture
        .store
        .message_at(fixture.inbox, uid(n))
        .unwrap()
        .unwrap()
        .thread
}

fn snooze(fixture: &mut Fixture, n: u32, until: SystemTime) {
    let thread = thread_at(fixture, n);
    fixture.store.snooze(fixture.inbox, thread, until).unwrap();
}

fn listed(store: &Store, inbox: MailboxId) -> Vec<MessageId> {
    let threads = store.threads(inbox).unwrap();
    let rows = store.thread_rows(inbox, &threads).unwrap();
    rows.into_iter().map(|row| row.message).collect()
}

fn snoozed(store: &Store) -> Vec<(MessageId, usize, SystemTime)> {
    let rows = store.snoozed().unwrap();
    rows.into_iter()
        .map(|(row, until)| (row.message, row.count, until))
        .collect()
}

fn id_at(fixture: &Fixture, n: u32) -> MessageId {
    fixture
        .store
        .message_at(fixture.inbox, uid(n))
        .unwrap()
        .unwrap()
        .id
}

fn flags_at(fixture: &Fixture, n: u32) -> Flags {
    fixture
        .store
        .message_at(fixture.inbox, uid(n))
        .unwrap()
        .unwrap()
        .flags
}

/// Every action queued for the account, oldest first, dropped from the queue as it is read.
fn queued(store: &mut Store) -> Vec<Action> {
    let mut actions = Vec::new();
    while let Some(next) = store.next_action(ACCOUNT).unwrap() {
        store.dequeue(next.id).unwrap();
        actions.push(next.action);
    }
    actions
}

fn flag_change(uids: &[u32], mode: StoreMode, flags: Flags) -> Action {
    Action::Flag {
        messages: Messages {
            mailbox: "INBOX".into(),
            uid_validity: validity(),
            uids: uids.iter().map(|&n| uid(n)).collect(),
        },
        mode,
        flags,
    }
}

fn keyword_change(uids: &[u32], mode: StoreMode) -> Action {
    let snoozed = Flags {
        keywords: vec![SNOOZED.into()],
        ..Flags::default()
    };
    flag_change(uids, mode, snoozed)
}

fn unread_change(uids: &[u32]) -> Action {
    let seen = Flags {
        seen: true,
        ..Flags::default()
    };
    flag_change(uids, StoreMode::Remove, seen)
}

#[test]
fn a_snoozed_thread_leaves_the_inbox_for_the_snoozed_list_with_its_time() {
    let mut fixture = inbox_with(&[read(1, "Lunch"), reply(2, 1), read(3, "Invoice")]);
    snooze(&mut fixture, 1, noon() + HOUR);
    assert_eq!(
        (listed(&fixture.store, fixture.inbox), snoozed(&fixture.store)),
        (
            vec![id_at(&fixture, 3)],
            vec![(id_at(&fixture, 2), 2, noon() + HOUR)]
        )
    );
}

#[test]
fn a_snoozed_thread_leaves_mailboxes_listed_together() {
    let mut fixture = inbox_with(&[read(1, "Lunch"), read(2, "Invoice")]);
    fixture.store.save_account(&common::account(2)).unwrap();
    let other = fixture
        .store
        .save_mailbox(AccountId(2), &mailbox("INBOX"))
        .unwrap();
    fixture.store.add_messages(other, &[read(3, "Rota")]).unwrap();
    let rota = fixture.store.threads(other).unwrap()[0];
    snooze(&mut fixture, 1, noon() + HOUR);
    fixture.store.snooze(other, rota, noon() + HOUR).unwrap();
    assert_eq!(
        fixture.store.threads_in(&[fixture.inbox, other]).unwrap(),
        [(fixture.inbox, thread_at(&fixture, 2))]
    );
}

#[test]
fn snoozed_threads_are_listed_soonest_first() {
    let mut fixture = inbox_with(&[read(1, "Lunch"), read(2, "Invoice")]);
    snooze(&mut fixture, 1, noon() + HOUR * 2);
    snooze(&mut fixture, 2, noon() + HOUR);
    let order: Vec<MessageId> = snoozed(&fixture.store).into_iter().map(|(id, ..)| id).collect();
    assert_eq!(order, [id_at(&fixture, 2), id_at(&fixture, 1)]);
}

#[test]
fn snoozed_mail_is_not_counted_as_unread_in_the_inbox() {
    let mut fixture = inbox_with(&[message(1, "Lunch"), message(2, "Invoice")]);
    snooze(&mut fixture, 1, noon() + HOUR);
    let mailboxes = fixture.store.mailboxes_with_unread(ACCOUNT).unwrap();
    let unread: Vec<usize> = mailboxes.into_iter().map(|(.., unread)| unread).collect();
    assert_eq!(unread, [1]);
}

#[test]
fn snoozing_marks_the_messages_for_the_server_in_the_same_change() {
    let mut fixture = inbox_with(&[read(1, "Lunch"), reply(2, 1)]);
    snooze(&mut fixture, 1, noon() + HOUR);
    assert_eq!(
        (queued(&mut fixture.store), flags_at(&fixture, 2).keywords),
        (
            vec![keyword_change(&[1, 2], StoreMode::Add)],
            vec![SNOOZED.to_owned()]
        )
    );
}

#[test]
fn nothing_wakes_before_its_time() {
    let mut fixture = inbox_with(&[read(1, "Lunch")]);
    snooze(&mut fixture, 1, noon() + HOUR);
    let woken = fixture.store.wake_snoozed(noon()).unwrap();
    assert_eq!((woken, snoozed(&fixture.store).len()), (vec![], 1));
}

#[test]
fn at_its_time_a_snoozed_thread_is_back_in_the_inbox_unread() {
    let mut fixture = inbox_with(&[read(1, "Lunch")]);
    snooze(&mut fixture, 1, noon() + HOUR);
    queued(&mut fixture.store);
    let woken = fixture.store.wake_snoozed(noon() + HOUR).unwrap();
    assert_eq!(
        (
            woken,
            listed(&fixture.store, fixture.inbox),
            flags_at(&fixture, 1),
            queued(&mut fixture.store)
        ),
        (
            vec![ACCOUNT],
            vec![id_at(&fixture, 1)],
            Flags::default(),
            vec![unread_change(&[1]), keyword_change(&[1], StoreMode::Remove)]
        )
    );
}

#[test]
fn a_snooze_survives_a_restart_and_wakes_once_overdue() {
    let mut fixture = inbox_with(&[read(1, "Lunch")]);
    snooze(&mut fixture, 1, noon() + HOUR);
    let Fixture { dir, path, store, .. } = fixture;
    drop(store);
    let mut store = Store::open(&path, &key()).unwrap();
    let next = store.next_wake().unwrap();
    store.wake_snoozed(noon() + HOUR * 24).unwrap();
    assert_eq!((next, store.next_wake().unwrap()), (Some(noon() + HOUR), None));
    drop(dir);
}

#[test]
fn unsnoozing_brings_the_thread_back_as_it_was() {
    let mut fixture = inbox_with(&[read(1, "Lunch")]);
    snooze(&mut fixture, 1, noon() + HOUR);
    queued(&mut fixture.store);
    let thread = thread_at(&fixture, 1);
    fixture.store.unsnooze(fixture.inbox, thread).unwrap();
    assert_eq!(
        (
            listed(&fixture.store, fixture.inbox),
            flags_at(&fixture, 1).seen,
            queued(&mut fixture.store)
        ),
        (
            vec![id_at(&fixture, 1)],
            true,
            vec![keyword_change(&[1], StoreMode::Remove)]
        )
    );
}

#[test]
fn moving_a_snoozed_thread_out_of_the_inbox_and_back_lists_it_in_the_inbox_again() {
    let mut fixture = inbox_with(&[read(1, "Lunch")]);
    let mut archive_box = mailbox("Archive");
    archive_box.sync = Some(SyncState {
        uid_validity: validity(),
        uid_next: uid(100),
        message_count: 0,
        highest_modseq: None,
    });
    let archive = fixture.store.save_mailbox(ACCOUNT, &archive_box).unwrap();
    snooze(&mut fixture, 1, noon() + HOUR);
    let id = id_at(&fixture, 1);
    let mov = |from: &str, n: u32, to: &str| Action::Move {
        messages: Messages {
            mailbox: from.into(),
            uid_validity: validity(),
            uids: vec![uid(n)],
        },
        to: to.into(),
    };
    fixture.store.queue(ACCOUNT, &mov("INBOX", 1, "Archive")).unwrap();
    assert_eq!(
        (snoozed(&fixture.store), listed(&fixture.store, archive)),
        (vec![], vec![id])
    );
    fixture.store.add_messages(archive, &[read(1, "Lunch")]).unwrap();
    fixture.store.queue(ACCOUNT, &mov("Archive", 1, "INBOX")).unwrap();
    assert_eq!(
        (snoozed(&fixture.store), listed(&fixture.store, fixture.inbox)),
        (vec![], vec![id])
    );
}

#[test]
fn a_snoozed_copy_another_client_moves_away_and_back_is_listed_again() {
    let mut fixture = inbox_with(&[read(1, "Lunch")]);
    let archive = fixture.store.save_mailbox(ACCOUNT, &mailbox("Archive")).unwrap();
    fixture.store.add_messages(archive, &[read(1, "Lunch")]).unwrap();
    snooze(&mut fixture, 1, noon() + HOUR);
    let id = id_at(&fixture, 1);
    fixture.store.remove_messages(fixture.inbox, &[uid(1)]).unwrap();
    let mut back = read(2, "Lunch");
    back.envelope.message_id = Some("1@example.com".into());
    fixture.store.add_messages(fixture.inbox, &[back]).unwrap();
    assert_eq!(
        (snoozed(&fixture.store), listed(&fixture.store, fixture.inbox)),
        (vec![], vec![id])
    );
}
