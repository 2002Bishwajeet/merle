mod common;

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use common::{address, open};
use engine::{AccountId, LocalDraft};
use mail_store::{
    AGENT_SENDS_PER_DAY, AGENT_SENDS_PER_HOUR, AgentSendState, AskedBy, Key, Leave, SEND_WAITS,
    SENDS_WAITING, SendRefused, Store, TokenKey,
};

const ADA: AccountId = AccountId(1);
const DIGEST: [u8; 32] = [7; 32];

fn at(seconds: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_800_000_000 + seconds)
}

fn grant(store: &mut Store, label: &str) -> u64 {
    let key = TokenKey::new(Key::from_bytes([7; 32]));
    let (id, _) = store.create_local_token(label, &["send"], &key, at(0)).unwrap();
    id
}

fn message() -> LocalDraft {
    LocalDraft {
        to: vec![address("bob@example.com")],
        cc: vec![address("carol@example.com")],
        bcc: vec![address("dan@example.com")],
        subject: "Lunch?".into(),
        text: "Noon?".into(),
        plain: true,
        ..LocalDraft::new(0, ADA, address("alice1@example.com"))
    }
}

fn asks(store: &mut Store, grant: u64, now: SystemTime) -> mail_store::Result<Result<u64, SendRefused>> {
    let by = AskedBy {
        grant,
        client: "its own name",
        source: "198.51.100.7",
    };
    store.queue_send(&mut message(), by, &DIGEST, now)
}

fn queue(store: &mut Store, grant: u64, now: SystemTime) -> u64 {
    asks(store, grant, now).unwrap().unwrap()
}

fn state(store: &Store, id: u64, now: SystemTime) -> AgentSendState {
    store.queued_send(id, now).unwrap().unwrap().state
}

#[test]
fn a_queued_send_keeps_who_asked_and_everything_it_sends() {
    let mut store = open().store;
    let notes = grant(&mut store, "notes");
    let id = queue(&mut store, notes, at(5));
    let send = store.queued_send(id, at(6)).unwrap().unwrap();
    assert_eq!(
        (send.grant.id, &*send.grant.label, &*send.source, send.account),
        (notes, "notes", "198.51.100.7", ADA)
    );
    assert_eq!(
        (send.digest, send.asked_at, send.expires_at, send.state),
        (DIGEST, at(5), at(5) + SEND_WAITS, AgentSendState::Pending)
    );
    let kept = store.draft(send.draft).unwrap().unwrap();
    assert_eq!(
        kept,
        LocalDraft {
            id: send.draft,
            ..message()
        }
    );
    assert_eq!(store.waiting_sends(at(6)).unwrap(), [id]);
    assert!(!store.any_draft_due(ADA, at(6)).unwrap());
    assert_eq!(store.may_leave(send.draft).unwrap(), Leave::Refused);
}

#[test]
fn a_send_that_waits_on_a_server_is_not_the_apps_to_decide() {
    let mut store = open().store;
    let notes = grant(&mut store, "notes");
    let id = queue(&mut store, notes, at(0));
    assert_eq!(store.pending_agent_send_id().unwrap(), None);
    assert!(store.pending_agent_send().unwrap().is_none());
    assert!(!store.decide_agent_send(id, true).unwrap());
    assert!(store.drafts_owed().unwrap().is_empty());
}

#[test]
fn a_send_is_approved_once() {
    let mut store = open().store;
    let notes = grant(&mut store, "notes");
    let id = queue(&mut store, notes, at(0));
    assert!(
        !store.approve_send(id, &[8; 32], at(1)).unwrap(),
        "something else"
    );
    assert!(store.approve_send(id, &DIGEST, at(1)).unwrap());
    assert!(!store.approve_send(id, &DIGEST, at(1)).unwrap());
    assert!(!store.reject_send(id, at(1)).unwrap());
    let draft = store.queued_send(id, at(1)).unwrap().unwrap().draft;
    assert_eq!(store.may_leave(draft).unwrap(), Leave::Approved(DIGEST));
    assert_eq!(store.take_drafts_due(ADA, at(1)).unwrap().len(), 1);

    store.send_left(draft, true).unwrap();
    assert_eq!(state(&store, id, at(1)), AgentSendState::Sent);
    assert_eq!(store.may_leave(draft).unwrap(), Leave::Refused);
}

#[test]
fn a_send_that_expired_counts_as_rejected() {
    let mut store = open().store;
    let notes = grant(&mut store, "notes");
    let id = queue(&mut store, notes, at(0));
    let last = at(0) + SEND_WAITS - Duration::from_secs(1);
    let over = at(0) + SEND_WAITS;
    assert_eq!(state(&store, id, last), AgentSendState::Pending);
    assert!(store.expire_sends(last).unwrap().is_empty());

    assert_eq!(state(&store, id, over), AgentSendState::Expired);
    assert!(store.waiting_sends(over).unwrap().is_empty());
    assert!(!store.approve_send(id, &DIGEST, over).unwrap());
    assert!(!store.reject_send(id, over).unwrap());
    let expired = store.expire_sends(over).unwrap();
    assert_eq!(expired.iter().map(|send| send.id).collect::<Vec<_>>(), [id]);
    assert!(store.expire_sends(over).unwrap().is_empty());
    assert_eq!(state(&store, id, last), AgentSendState::Expired);
    assert_eq!(store.draft(expired[0].draft).unwrap(), None);
}

#[test]
fn a_rejected_send_drops_its_message() {
    let mut store = open().store;
    let notes = grant(&mut store, "notes");
    let id = queue(&mut store, notes, at(0));
    let draft = store.queued_send(id, at(1)).unwrap().unwrap().draft;
    assert!(store.reject_send(id, at(1)).unwrap());
    assert!(!store.approve_send(id, &DIGEST, at(1)).unwrap());
    assert_eq!(state(&store, id, at(1)), AgentSendState::Rejected);
    assert_eq!(store.draft(draft).unwrap(), None);
}

#[test]
fn each_grant_has_the_limits_to_itself_and_all_together_have_twice_that() {
    let mut store = open().store;
    let [first, second, third] = ["a", "b", "c"].map(|label| grant(&mut store, label));
    for _ in 0..SENDS_WAITING {
        queue(&mut store, first, at(0));
    }
    assert_eq!(
        asks(&mut store, first, at(1)).unwrap(),
        Err(SendRefused::TooManyWait)
    );
    for _ in 0..SENDS_WAITING {
        queue(&mut store, second, at(0));
    }
    assert_eq!(
        asks(&mut store, third, at(1)).unwrap(),
        Err(SendRefused::TooManyWait)
    );

    for id in store.waiting_sends(at(2)).unwrap() {
        store.approve_send(id, &DIGEST, at(2)).unwrap();
    }
    const { assert!(SENDS_WAITING == AGENT_SENDS_PER_HOUR) };
    assert_eq!(
        asks(&mut store, first, at(3)).unwrap(),
        Err(SendRefused::HourlyLimit)
    );
    let mut now = at(0);
    for _ in SENDS_WAITING..AGENT_SENDS_PER_DAY {
        now += Duration::from_secs(20 * 60);
        let id = queue(&mut store, first, now + Duration::from_secs(3600));
        store
            .approve_send(id, &DIGEST, now + Duration::from_secs(3600))
            .unwrap();
    }
    assert_eq!(
        asks(&mut store, first, at(0) + Duration::from_secs(23 * 3600)).unwrap(),
        Err(SendRefused::DailyLimit)
    );
}
