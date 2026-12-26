mod common;

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use common::{address, database, open};
use engine::{AccountId, LocalDraft};
use mail_store::{
    AGENT_CHANGES_PER_DAY, AGENT_CHANGES_PER_MINUTE, Agent, AgentCall, AgentChange, AuthRefused,
    ChangeRefused, GrantName, Key, Store, TokenKey, Undone,
};

const SCOPES: [&str; 2] = ["read", "draft"];

fn key() -> TokenKey {
    TokenKey::new(Key::from_bytes([7; 32]))
}

fn at(seconds: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_800_000_000 + seconds)
}

fn token(store: &mut Store, label: &str) -> (u64, String) {
    let (id, token) = store.create_local_token(label, &SCOPES, &key(), at(0)).unwrap();
    (id, token.expose().to_owned())
}

#[test]
fn a_token_opens_its_own_grant_until_it_is_revoked() {
    let mut store = open().store;
    let (notes, first) = token(&mut store, "notes");
    let (_, second) = token(&mut store, "notes");
    let found = |store: &Store, token: &str| store.grant_of(token, &key()).unwrap().map(|grant| grant.id);
    let opened = store.grant_of(&first, &key()).unwrap().unwrap();
    assert_eq!((opened.id, &*opened.label), (notes, "notes"));
    assert_eq!(opened.scopes, SCOPES);

    assert!(store.revoke_grant(notes, at(9)).unwrap());
    assert!(!store.revoke_grant(notes, at(9)).unwrap());
    assert_eq!(found(&store, &first), None);
    assert!(found(&store, &second).is_some());
    assert_eq!(store.grants(at(9)).unwrap().len(), 1);
}

#[test]
fn only_the_whole_token_with_its_own_key_opens_a_grant() {
    let mut store = open().store;
    let (_, token) = token(&mut store, "notes");
    let secret = token.strip_prefix("merle_local_").unwrap();
    assert_eq!(secret.len(), 43, "256 bits in base64url");
    let refused = [
        String::new(),
        "merle_local_".into(),
        secret.to_owned(),
        format!("merle_access_{secret}"),
        token[..token.len() - 1].to_owned(),
        format!("{token}A"),
        token.to_uppercase(),
    ];
    for wrong in &refused {
        assert_eq!(store.grant_of(wrong, &key()).unwrap(), None, "{wrong}");
    }
    let other = TokenKey::new(Key::from_bytes([8; 32]));
    assert_eq!(store.grant_of(&token, &other).unwrap(), None);
}

#[test]
fn a_token_is_kept_as_its_hmac_only() {
    let mut fixture = open();
    let (_, token) = token(&mut fixture.store, "notes");
    let secret = token.strip_prefix("merle_local_").unwrap();
    let kept: Vec<u8> = database(&fixture)
        .query_row("SELECT token FROM agent_grants", [], |row| row.get(0))
        .unwrap();
    assert_eq!(kept.len(), 32);
    let dump: Vec<String> = database(&fixture)
        .prepare("SELECT id || label || scopes || hex(token) FROM agent_grants")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert!(!fixture::shows(&kept, secret.as_bytes()));
    assert!(!fixture::shows(dump.concat().as_bytes(), secret.as_bytes()));
}

#[test]
fn the_id_of_a_revoked_grant_is_not_given_to_another() {
    let mut store = open().store;
    let (first, _) = token(&mut store, "notes");
    store.revoke_grant(first, at(1)).unwrap();
    assert_eq!(token(&mut store, "notes").0, first + 1);
}

#[test]
fn a_grants_last_use_is_kept() {
    let mut store = open().store;
    let (id, _) = token(&mut store, "notes");
    let last_use = |store: &Store| store.grants(at(60)).unwrap()[0].last_used_at;
    assert_eq!(last_use(&store), None);
    store.grant_used(id, at(60)).unwrap();
    assert_eq!(last_use(&store), Some(at(60)));
}

fn agent(client: &str, grant: Option<u64>) -> Agent {
    Agent {
        client: client.into(),
        grant,
    }
}

type Changed = mail_store::Result<Result<u64, ChangeRefused>>;

fn change(store: &mut Store, agent: &Agent, at: SystemTime) -> Changed {
    let change = AgentChange {
        agent: agent.clone(),
        tool: "mark_read".into(),
        actions: Vec::new(),
        before: "[]".into(),
        after: "[]".into(),
    };
    store.queue_agent_change(&change, at)
}

#[test]
fn a_change_belongs_to_the_grant_that_made_it_and_not_to_its_name() {
    let mut store = open().store;
    let (first, second, nameless) = (
        agent("notes", Some(1)),
        agent("notes", Some(2)),
        agent("notes", None),
    );
    let made = change(&mut store, &first, at(0)).unwrap().unwrap();
    for other in [&second, &nameless] {
        assert_eq!(store.agent_change(made, other).unwrap(), None);
        assert_eq!(
            store.undo_agent_change(made, other, at(1)).unwrap(),
            Undone::NoSuchChange
        );
    }
    let renamed = agent("other", Some(1));
    assert_eq!(
        store.undo_agent_change(made, &renamed, at(1)).unwrap(),
        Undone::Undone
    );
    let without = change(&mut store, &nameless, at(0)).unwrap().unwrap();
    assert_eq!(store.agent_change(without, &first).unwrap(), None);
}

#[test]
fn grants_have_their_own_change_limits_and_one_for_all_of_them() {
    let mut store = open().store;
    let fill = |store: &mut Store, grant: u64| {
        (0..=AGENT_CHANGES_PER_MINUTE)
            .take_while(|_| {
                change(store, &agent("notes", Some(grant)), at(0))
                    .unwrap()
                    .is_ok()
            })
            .count()
    };
    assert_eq!(
        [1, 2, 3].map(|grant| fill(&mut store, grant)),
        [AGENT_CHANGES_PER_MINUTE, AGENT_CHANGES_PER_MINUTE, 0]
    );
    assert!(change(&mut store, &agent("notes", None), at(0)).unwrap().is_ok());
    assert!(
        change(&mut store, &agent("notes", Some(3)), at(61))
            .unwrap()
            .is_ok()
    );
    const { assert!(AGENT_CHANGES_PER_DAY > 2 * AGENT_CHANGES_PER_MINUTE) }
}

#[test]
fn a_draft_belongs_to_its_grant() {
    let mut store = open().store;
    let mut draft = LocalDraft::new(0, AccountId(1), address("alice1@example.com"));
    let writer = agent("notes", Some(4));
    store
        .put_agent_draft(&mut draft, &writer, "m1@example.com")
        .unwrap();
    let (kept, _) = store.agent_draft(draft.id).unwrap().unwrap();
    assert!(kept.agent.is(&agent("renamed", Some(4))));
    assert!(!kept.agent.is(&agent("notes", Some(5))));
    assert!(!kept.agent.is(&agent("notes", None)));
    assert!(agent("notes", None).is(&"notes".into()));
    assert!(!agent("notes", None).is(&"other".into()));
}

#[test]
fn the_log_names_the_grant_even_after_it_is_revoked() {
    let mut store = open().store;
    let (id, _) = token(&mut store, "notes");
    let call = |grant: Option<GrantName>| AgentCall {
        at: at(0),
        client: Some("agent".into()),
        grant,
        tool: "search".into(),
        arguments: "{}".into(),
        outcome: "ok".into(),
        account: None,
        draft: None,
        message_id: None,
        send: None,
        uid: None,
    };
    let named = GrantName {
        id,
        label: "notes".into(),
    };
    store.log_agent_call(&call(Some(named.clone()))).unwrap();
    store.log_agent_call(&call(None)).unwrap();
    store.revoke_grant(id, at(1)).unwrap();
    let log = store.agent_log(9).unwrap();
    assert_eq!((&log[0].grant, &log[1].grant), (&None, &Some(named)));
    assert_eq!(store.grant_calls_since(at(0)).unwrap(), [(id, (1, 0))].into());
    assert_eq!(store.agent_calls_since(at(0)).unwrap(), (2, 0));
}

const MINUTE: Duration = Duration::from_secs(60);
const HOUR: Duration = Duration::from_secs(60 * 60);

#[test]
fn failures_from_one_source_are_limited_and_survive_a_restart() {
    let mut fixture = open();
    let fail = |store: &mut Store, source: &str, when| store.count_failed_auth(source, when).unwrap();
    for second in 0..10 {
        assert_eq!(fail(&mut fixture.store, "192.0.2.1", at(second)), None);
    }
    let slowed = AuthRefused {
        retry_after: Duration::from_secs(50),
        locked_now: false,
    };
    assert_eq!(
        fail(&mut fixture.store, "192.0.2.1", at(10)),
        Some(slowed),
        "the eleventh"
    );
    assert_eq!(fail(&mut fixture.store, "192.0.2.2", at(10)), None);

    let mut store = Store::open(&fixture.path, &common::key()).unwrap();
    for second in 80..88 {
        assert_eq!(fail(&mut store, "192.0.2.1", at(second)), None);
    }
    let locked = AuthRefused {
        retry_after: HOUR,
        locked_now: true,
    };
    assert_eq!(
        fail(&mut store, "192.0.2.1", at(90)),
        Some(locked),
        "the twentieth"
    );
    let mut store = Store::open(&fixture.path, &common::key()).unwrap();
    let still = AuthRefused {
        retry_after: HOUR - MINUTE,
        locked_now: false,
    };
    assert_eq!(fail(&mut store, "192.0.2.1", at(90) + MINUTE), Some(still));
    assert_eq!(fail(&mut store, "192.0.2.1", at(90) + HOUR), None);
}

#[test]
fn failures_over_ten_minutes_ago_do_not_count() {
    let mut store = open().store;
    for minute in 0..40 {
        let refused = store
            .count_failed_auth("192.0.2.1", at(0) + minute * MINUTE)
            .unwrap();
        assert_eq!(refused, None, "minute {minute}");
    }
}

#[test]
fn at_most_ten_thousand_sources_are_remembered() {
    let mut fixture = open();
    let database = database(&fixture);
    database
        .execute(
            "WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i + 1 FROM n WHERE i < 9999)
             INSERT INTO auth_failures (source, recent, last_at) SELECT 'source ' || i, '', i FROM n",
            [],
        )
        .unwrap();
    fixture.store.count_failed_auth("192.0.2.1", at(0)).unwrap();
    let kept: (u64, String) = database
        .query_row(
            "SELECT COUNT(*), MIN(source) FROM auth_failures WHERE source IN ('source 0', 'source 1')
             OR last_at > 0",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(kept.0, 10_000);
    let oldest: bool = database
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM auth_failures WHERE source = 'source 0')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(!oldest);
}
