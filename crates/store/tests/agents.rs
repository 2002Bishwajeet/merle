mod common;

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use common::{address, database, open};
use engine::{AccountId, Action, LocalDraft, MailboxRole, Messages, SavedDraft, SyncState, Uid, UidValidity};
use mail_store::{
    AGENT_CHANGES_PER_DAY, AGENT_CHANGES_PER_MINUTE, AGENT_DRAFTS, AGENT_SENDS_PER_DAY, AGENT_SENDS_PER_HOUR,
    AgentCall, AgentChange, AgentSendState, ChangeRefused, SendRefused, Store,
};

const ADA: AccountId = AccountId(1);

fn call(tool: &str) -> AgentCall {
    AgentCall {
        at: SystemTime::now(),
        client: Some("claude-code".into()),
        grant: None,
        tool: tool.into(),
        arguments: "{}".into(),
        outcome: "ok".into(),
        account: None,
        draft: None,
        message_id: None,
        send: None,
        uid: None,
    }
}

fn message(subject: &str) -> LocalDraft {
    LocalDraft {
        to: vec![address("bob@example.com")],
        subject: subject.into(),
        text: "Noon?".into(),
        plain: true,
        ..LocalDraft::new(0, ADA, address("alice1@example.com"))
    }
}

fn ask(store: &mut Store, at: SystemTime) -> Result<u64, SendRefused> {
    match store.ask_to_send(&mut message("Lunch?"), "claude-code", at) {
        Ok(asked) => asked,
        Err(error) => panic!("the store failed: {error}"),
    }
}

#[test]
fn agent_log_shows_the_newest_calls_first_up_to_the_limit() {
    let mut fixture = open();
    for tool in ["search", "read_message", "create_draft"] {
        fixture.store.log_agent_call(&call(tool)).unwrap();
    }
    let log = |limit| -> Vec<String> {
        let calls = fixture.store.agent_log(limit).unwrap();
        calls.into_iter().map(|call| call.tool).collect()
    };
    assert_eq!(log(10), ["create_draft", "read_message", "search"]);
    assert_eq!(log(2), ["create_draft", "read_message"]);
}

#[test]
fn a_logged_call_cannot_be_changed() {
    let mut fixture = open();
    fixture.store.log_agent_call(&call("send_email")).unwrap();
    let changed = database(&fixture).execute("UPDATE agent_log SET tool = 'search'", []);
    assert_eq!(
        (
            changed.is_err(),
            fixture.store.agent_log(1).unwrap()[0].tool.as_str()
        ),
        (true, "send_email")
    );
}

#[test]
fn only_calls_logged_over_a_year_ago_can_be_deleted() {
    let mut fixture = open();
    let days_ago = |days: u64| SystemTime::now() - Duration::from_secs(days * 24 * 60 * 60);
    for (tool, days) in [("read_message", 366), ("search", 364)] {
        let old = AgentCall {
            at: days_ago(days),
            ..call(tool)
        };
        fixture.store.log_agent_call(&old).unwrap();
    }
    let delete = |tool: &str| database(&fixture).execute("DELETE FROM agent_log WHERE tool = ?1", [tool]);
    assert_eq!(
        (delete("read_message").ok(), delete("search").ok()),
        (Some(1), None)
    );
}

#[test]
fn calls_older_than_a_year_are_forgotten_and_newer_ones_kept() {
    let mut store = open().store;
    let days_ago = |days: u64| SystemTime::now() - Duration::from_secs(days * 24 * 60 * 60);
    for (tool, days) in [("read_message", 366), ("search", 364)] {
        let at = days_ago(days);
        store.log_agent_call(&AgentCall { at, ..call(tool) }).unwrap();
    }
    let forgotten = store.forget_old_agent_calls().unwrap();
    let kept: Vec<_> = store
        .agent_log(9)
        .unwrap()
        .into_iter()
        .map(|call| call.tool)
        .collect();
    assert_eq!((forgotten, kept), (1, vec!["search".to_owned()]));
}

#[test]
fn the_agent_log_links_drafts_and_sends() {
    let mut fixture = open();
    let store = &mut fixture.store;
    let mut draft = message("Lunch?");
    assert!(
        store
            .put_agent_draft(&mut draft, "claude-code", "m1@example.com")
            .unwrap()
    );
    let saved = SavedDraft {
        uid_validity: UidValidity::new(1).unwrap(),
        uid: Uid::new(7).unwrap(),
    };
    let save = Action::AppendDraft {
        draft: draft.id,
        message: b"Message-ID: <m1@example.com>\r\n\r\nNoon?".to_vec(),
        replaces: Vec::new(),
    };
    store.queue(ADA, &save).unwrap();
    let queued = store.next_action(ADA).unwrap().unwrap();
    store.draft_saved(ADA, queued.id, draft.id, &[saved]).unwrap();
    store
        .log_agent_call(&AgentCall {
            account: Some(ADA),
            draft: Some(draft.id),
            message_id: Some("m1@example.com".into()),
            ..call("create_draft")
        })
        .unwrap();
    let send = ask(store, SystemTime::now()).unwrap();
    store
        .log_agent_call(&AgentCall {
            send: Some(send),
            ..call("send_email")
        })
        .unwrap();
    let log = store.agent_log(10).unwrap();
    assert_eq!(
        (
            log[1].client.as_deref(),
            log[1].account,
            log[1].draft,
            log[1].message_id.as_deref(),
            log[1].uid,
            log[0]
                .send
                .and_then(|send| store.agent_send(send).unwrap())
                .map(|send| send.state),
        ),
        (
            Some("claude-code"),
            Some(ADA),
            Some(draft.id),
            Some("m1@example.com"),
            Uid::new(7),
            Some(AgentSendState::Pending)
        )
    );
}

#[test]
fn calls_and_changes_since_a_time_are_counted() {
    let mut fixture = open();
    let before = SystemTime::now() - Duration::from_secs(1);
    fixture.store.log_agent_call(&call("search")).unwrap();
    fixture
        .store
        .log_agent_call(&AgentCall {
            draft: Some(AGENT_DRAFTS),
            ..call("create_draft")
        })
        .unwrap();
    assert_eq!(fixture.store.agent_calls_since(before).unwrap(), (2, 1));
}

#[test]
fn agent_drafts_are_numbered_above_the_apps() {
    let mut fixture = open();
    let app = fixture.store.next_draft_id();
    let mut draft = message("Lunch?");
    fixture
        .store
        .put_agent_draft(&mut draft, "claude-code", "m1@example.com")
        .unwrap();
    let reopened = Store::open(&fixture.path, &common::key())
        .unwrap()
        .next_draft_id();
    assert_eq!((draft.id, reopened), (AGENT_DRAFTS, app));
}

#[test]
fn an_agent_draft_stays_the_agents_until_the_user_saves_it() {
    let mut fixture = open();
    let store = &mut fixture.store;
    let mut draft = message("Lunch?");
    store
        .put_agent_draft(&mut draft, "claude-code", "m1@example.com")
        .unwrap();
    draft.text = "Shorter.".into();
    let revised = store
        .put_agent_draft(&mut draft, "claude-code", "m2@example.com")
        .unwrap();
    let found = store.agent_draft_with("<m2@example.com>").unwrap();
    store.put_draft(&draft).unwrap();
    let after_user = store
        .put_agent_draft(&mut draft, "claude-code", "m3@example.com")
        .unwrap();
    assert_eq!(
        (revised, found, after_user, store.agent_draft(draft.id).unwrap()),
        (true, Some(draft.id), false, None)
    );
}

#[test]
fn agent_drafts_are_not_offered_to_the_compose_pane() {
    let mut fixture = open();
    let mut draft = message("Lunch?");
    fixture
        .store
        .put_agent_draft(&mut draft, "claude-code", "m1@example.com")
        .unwrap();
    assert_eq!(fixture.store.draft_for(ADA, None).unwrap(), None);
}

#[test]
fn a_send_after_a_trashed_agent_draft_is_forgotten_is_not_the_agents_to_change() {
    let mut fixture = open();
    let store = &mut fixture.store;
    let saved = SavedDraft {
        uid_validity: UidValidity::new(1).unwrap(),
        uid: Uid::new(7).unwrap(),
    };
    let mut drafts = common::mailbox("Drafts");
    drafts.role = Some(MailboxRole::Drafts);
    drafts.sync = Some(SyncState {
        uid_validity: saved.uid_validity,
        uid_next: Uid::new(8).unwrap(),
        message_count: 1,
        highest_modseq: None,
    });
    let drafts = store.save_mailbox(ADA, &drafts).unwrap();
    store.save_mailbox(ADA, &common::mailbox("Trash")).unwrap();
    store
        .add_messages(drafts, &[common::message(7, "Lunch?")])
        .unwrap();
    let mut draft = message("Lunch?");
    store
        .put_agent_draft(&mut draft, "claude-code", "m1@example.com")
        .unwrap();
    store.draft_saved(ADA, 0, draft.id, &[saved]).unwrap();
    let copy = Messages {
        mailbox: "Drafts".into(),
        uid_validity: saved.uid_validity,
        uids: vec![saved.uid],
    };
    store.trash_drafts(ADA, &copy, Some("Trash"), None).unwrap();
    store.forget_trashed_drafts().unwrap();
    ask(store, SystemTime::now()).unwrap();
    let (waiting, _) = store.pending_agent_send().unwrap().unwrap();
    let mut changed = LocalDraft {
        id: waiting.draft,
        ..message("Dinner?")
    };
    assert_eq!(
        (
            waiting.draft > draft.id,
            store.agent_draft(draft.id).unwrap(),
            store.agent_draft(waiting.draft).unwrap(),
            store
                .put_agent_draft(&mut changed, "claude-code", "m2@example.com")
                .unwrap()
        ),
        (true, None, None, false)
    );
}

#[test]
fn an_agent_send_waits_until_the_user_decides() {
    let mut fixture = open();
    let store = &mut fixture.store;
    let id = ask(store, SystemTime::now()).unwrap();
    let (pending, waiting) = store.pending_agent_send().unwrap().unwrap();
    assert_eq!(store.pending_agent_send_id().unwrap(), Some(id));
    let decided = store.decide_agent_send(id, true).unwrap();
    let again = store.decide_agent_send(id, false).unwrap();
    assert_eq!(store.pending_agent_send_id().unwrap(), None);
    assert_eq!(
        (
            pending.id,
            pending.client.as_str(),
            waiting.subject.as_str(),
            waiting.to.clone(),
            decided,
            again,
            store.agent_send(id).unwrap().unwrap().state,
            store.pending_agent_send().unwrap(),
        ),
        (
            id,
            "claude-code",
            "Lunch?",
            vec![address("bob@example.com")],
            true,
            false,
            AgentSendState::Approved,
            None
        )
    );
}

#[test]
fn only_one_agent_send_waits_at_a_time() {
    let mut fixture = open();
    let now = SystemTime::now();
    let first = ask(&mut fixture.store, now);
    let second = ask(&mut fixture.store, now);
    fixture.store.decide_agent_send(first.unwrap(), true).unwrap();
    let third = ask(&mut fixture.store, now);
    assert_eq!((second, third.is_ok()), (Err(SendRefused::AnotherWaits), true));
}

#[test]
fn agent_sends_are_limited_to_ten_an_hour_and_fifty_a_day() {
    let mut fixture = open();
    let now = SystemTime::now();
    let asked = |store: &mut Store, at| {
        let id = ask(store, at)?;
        store.decide_agent_send(id, true).unwrap();
        Ok::<_, SendRefused>(id)
    };
    for _ in 0..AGENT_SENDS_PER_HOUR {
        asked(&mut fixture.store, now).unwrap();
    }
    let hourly = asked(&mut fixture.store, now);
    for hour in 1..AGENT_SENDS_PER_DAY / AGENT_SENDS_PER_HOUR {
        let later = now + Duration::from_secs(3601 * u64::try_from(hour).unwrap());
        for _ in 0..AGENT_SENDS_PER_HOUR {
            asked(&mut fixture.store, later).unwrap();
        }
    }
    let daily = asked(&mut fixture.store, now + Duration::from_secs(5 * 3601));
    assert_eq!(
        (hourly, daily),
        (Err(SendRefused::HourlyLimit), Err(SendRefused::DailyLimit))
    );
}

#[test]
fn a_rejected_send_is_given_back() {
    let mut fixture = open();
    let now = SystemTime::now();
    for _ in 0..AGENT_SENDS_PER_HOUR {
        let id = ask(&mut fixture.store, now).unwrap();
        fixture.store.decide_agent_send(id, false).unwrap();
    }
    let draft = fixture.store.agent_send(1).unwrap().unwrap().draft;
    assert_eq!(
        (
            ask(&mut fixture.store, now).is_ok(),
            fixture.store.draft(draft).unwrap()
        ),
        (true, None)
    );
}

fn limited_after_filling_the_hour(store: &mut Store, now: SystemTime) -> Vec<u64> {
    (0..AGENT_SENDS_PER_HOUR)
        .map(|_| {
            let id = ask(store, now).unwrap();
            store.decide_agent_send(id, true).unwrap();
            store.agent_send(id).unwrap().unwrap().draft
        })
        .collect()
}

#[test]
fn an_undone_send_is_given_back() {
    let mut fixture = open();
    let now = SystemTime::now();
    let drafts = limited_after_filling_the_hour(&mut fixture.store, now);
    let full = ask(&mut fixture.store, now);
    fixture.store.hand_over(drafts[0], None).unwrap();
    let undone = fixture.store.unsend(drafts[0]).unwrap();
    assert_eq!(
        (full, undone, ask(&mut fixture.store, now).is_ok()),
        (Err(SendRefused::HourlyLimit), true, true)
    );
}

#[test]
fn a_send_that_cannot_be_given_back_is_not_undone() {
    let mut fixture = open();
    let id = ask(&mut fixture.store, SystemTime::now()).unwrap();
    fixture.store.decide_agent_send(id, true).unwrap();
    let draft = fixture.store.agent_send(id).unwrap().unwrap().draft;
    let tomorrow = SystemTime::now() + Duration::from_secs(24 * 3600);
    fixture.store.schedule(draft, tomorrow).unwrap();
    let full = "CREATE TRIGGER full BEFORE UPDATE ON agent_sends BEGIN SELECT RAISE(ABORT, 'full'); END";
    database(&fixture).execute_batch(full).unwrap();
    fixture.store.unsend(draft).unwrap_err();
    assert_eq!(fixture.store.scheduled_drafts().unwrap().len(), 1);
}

#[test]
fn a_failed_send_is_given_back() {
    let mut fixture = open();
    let now = SystemTime::now();
    let drafts = limited_after_filling_the_hour(&mut fixture.store, now);
    let mut draft = fixture.store.draft(drafts[0]).unwrap().unwrap();
    fixture.store.back_in_drafts(&mut draft, false).unwrap();
    let state = fixture.store.agent_send(1).unwrap().unwrap().state;
    assert_eq!(
        (state, ask(&mut fixture.store, now).is_ok()),
        (AgentSendState::Returned, true)
    );
}

fn change(store: &mut Store, client: &str, at: SystemTime) -> Result<u64, ChangeRefused> {
    let change = AgentChange {
        agent: client.into(),
        tool: "mark_read".into(),
        actions: Vec::new(),
        before: "[]".into(),
        after: "[]".into(),
    };
    match store.queue_agent_change(&change, at) {
        Ok(queued) => queued,
        Err(error) => panic!("the store failed: {error}"),
    }
}

#[test]
fn agent_changes_over_the_daily_limit_are_refused_with_when_to_retry() {
    let mut fixture = open();
    let now = UNIX_EPOCH + Duration::from_secs(1_800_000_000);
    let first = now - Duration::from_secs(23 * 60 * 60);
    for n in 0..AGENT_CHANGES_PER_DAY {
        let at = first + Duration::from_secs(120) * u32::try_from(n).unwrap();
        change(&mut fixture.store, "claude-code", at).unwrap();
    }
    assert_eq!(
        change(&mut fixture.store, "claude-code", now),
        Err(ChangeRefused::DayLimit {
            retry_at: first + Duration::from_secs(24 * 60 * 60)
        })
    );
}

#[test]
fn agent_change_limits_count_each_agent_apart() {
    let mut fixture = open();
    let now = UNIX_EPOCH + Duration::from_secs(1_800_000_000);
    for _ in 0..AGENT_CHANGES_PER_MINUTE {
        change(&mut fixture.store, "claude-code", now).unwrap();
    }
    assert_eq!(
        (
            change(&mut fixture.store, "claude-code", now),
            change(&mut fixture.store, "codex", now).is_ok()
        ),
        (
            Err(ChangeRefused::MinuteLimit {
                retry_at: now + Duration::from_secs(60)
            }),
            true
        )
    );
}

#[test]
fn the_agent_log_is_read_a_page_at_a_time_from_the_newest() {
    let mut fixture = open();
    for tool in ["one", "two", "three", "four", "five"] {
        fixture.store.log_agent_call(&call(tool)).unwrap();
    }
    let mut before = None;
    let mut pages = Vec::new();
    loop {
        let page = fixture.store.agent_log_before(before, 2).unwrap();
        let Some((oldest, _)) = page.last() else {
            break;
        };
        before = Some(*oldest);
        pages.push(page.into_iter().map(|(_, call)| call.tool).collect::<Vec<_>>());
    }
    assert_eq!(pages, [vec!["five", "four"], vec!["three", "two"], vec!["one"]]);
}

#[test]
fn the_sends_waiting_in_the_app_are_counted() {
    let mut fixture = open();
    let none = fixture.store.agent_sends_waiting().unwrap();
    ask(&mut fixture.store, SystemTime::now()).unwrap();
    fixture
        .store
        .keep_waiting_send(&mut message("Dinner?"), "other")
        .unwrap();
    assert_eq!((none, fixture.store.agent_sends_waiting().unwrap()), (0, 2));
}
