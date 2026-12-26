mod common;

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use common::{database, open};
use engine::AccountId;
use mail_store::{Agreement, CodeTrade, Key, Store, TokenKey, Tokens, Traded};
use sha2::{Digest as _, Sha256};

const MINUTE: u64 = 60;
const HOUR: u64 = 60 * MINUTE;
const DAY: u64 = 24 * HOUR;
const RESOURCE: &str = "https://mail.example.com/mcp";
const CLIENT: &str = "https://agent.example/client.json";
const CALLBACK: &str = "https://agent.example/callback";
const VERIFIER: &str = "a-verifier-of-at-least-forty-three-characters";

fn key() -> TokenKey {
    TokenKey::new(Key::from_bytes([7; 32]))
}

fn at(seconds: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_800_000_000 + seconds)
}

fn agreement() -> Agreement {
    Agreement {
        label: "notes".into(),
        scopes: vec!["read".into(), "draft".into()],
        accounts: vec![AccountId(1), AccountId(3)],
        client_id: CLIENT.into(),
        resource: RESOURCE.into(),
        redirect_uri: CALLBACK.into(),
        challenge: BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(VERIFIER)),
    }
}

fn code(store: &mut Store, seconds: u64) -> (u64, String) {
    let (id, code) = store.agree(&agreement(), &key(), at(seconds)).unwrap();
    (id, code.expose().to_owned())
}

fn as_agreed(code: &str) -> CodeTrade<'_> {
    CodeTrade {
        code,
        client_id: CLIENT,
        resource: RESOURCE,
        redirect_uri: CALLBACK,
        verifier: VERIFIER,
    }
}

fn trade(store: &mut Store, code: &str, seconds: u64) -> Traded {
    store.trade_code(&as_agreed(code), &key(), at(seconds)).unwrap()
}

fn refresh(store: &mut Store, token: &str, seconds: u64) -> Traded {
    store
        .refresh(token, CLIENT, RESOURCE, &key(), at(seconds))
        .unwrap()
}

fn tokens(traded: Traded) -> Tokens {
    match traded {
        Traded::Tokens(tokens) => tokens,
        other => panic!("{other:?}"),
    }
}

/// A store with a grant whose code was traded at once.
fn granted() -> (common::Fixture, u64, Tokens) {
    let mut fixture = open();
    let (id, code) = code(&mut fixture.store, 0);
    let tokens = tokens(trade(&mut fixture.store, &code, 0));
    (fixture, id, tokens)
}

fn opens(store: &Store, token: &str, seconds: u64) -> Option<u64> {
    let grant = store.remote_grant_of(token, RESOURCE, &key(), at(seconds));
    grant.unwrap().map(|grant| grant.id)
}

#[test]
fn a_code_is_traded_once_by_its_client_with_the_verifier_and_a_second_use_revokes_the_grant() {
    let mut store = open().store;
    let (id, code) = code(&mut store, 0);
    let agreed = as_agreed(&code);
    let strange = [
        CodeTrade {
            verifier: "another-verifier-of-forty-three-characters!",
            ..agreed
        },
        CodeTrade {
            redirect_uri: "https://agent.example/other",
            ..agreed
        },
        CodeTrade {
            resource: "https://other.example/mcp",
            ..agreed
        },
        CodeTrade {
            client_id: "https://other.example/client.json",
            ..agreed
        },
    ];
    for strange in strange {
        let traded = store.trade_code(&strange, &key(), at(1)).unwrap();
        assert_eq!(traded, Traded::Refused);
    }
    let tokens = tokens(trade(&mut store, &code, 59));
    assert_eq!(opens(&store, tokens.access.expose(), 60), Some(id));

    let Traded::Revoked(grant) = trade(&mut store, &code, 61) else {
        panic!("a second use is noticed");
    };
    assert_eq!((grant.id, &*grant.label), (id, "notes"));
    assert_eq!(opens(&store, tokens.access.expose(), 61), None);
    assert_eq!(refresh(&mut store, tokens.refresh.expose(), 61), Traded::Refused);
    assert!(store.grants(at(61)).unwrap().is_empty());
}

#[test]
fn a_code_lasts_a_minute_and_so_does_a_grant_nobody_picks_up() {
    let mut store = open().store;
    let (_, code) = code(&mut store, 0);
    assert_eq!(store.grants(at(59)).unwrap().len(), 1);
    assert_eq!(trade(&mut store, &code, MINUTE), Traded::Refused);
    assert!(store.grants(at(MINUTE)).unwrap().is_empty());
}

#[test]
fn an_access_token_lasts_an_hour_and_a_grant_at_most_90_days() {
    let (mut fixture, id, first) = granted();
    let store = &mut fixture.store;
    assert_eq!(first.lasts, Duration::from_secs(HOUR));
    let grant = store
        .remote_grant_of(first.access.expose(), RESOURCE, &key(), at(HOUR - 1))
        .unwrap()
        .unwrap();
    assert_eq!((grant.id, &*grant.label), (id, "notes"));
    assert_eq!(grant.scopes, ["read", "draft"]);
    assert_eq!(grant.accounts, Some(vec![AccountId(1), AccountId(3)]));
    assert_eq!(grant.client.as_deref(), Some(CLIENT));
    assert_eq!(opens(store, first.access.expose(), HOUR), None);

    assert_eq!(store.grants(at(30 * DAY - 1)).unwrap().len(), 1);
    assert!(store.grants(at(30 * DAY)).unwrap().is_empty(), "idle for 30 days");
    assert_eq!(refresh(store, first.refresh.expose(), 30 * DAY), Traded::Refused);

    let mut last = tokens(refresh(store, first.refresh.expose(), 29 * DAY));
    for day in [58, 87, 89] {
        last = tokens(refresh(store, last.refresh.expose(), day * DAY));
    }
    let last = tokens(refresh(store, last.refresh.expose(), 90 * DAY - MINUTE));
    assert_eq!(last.lasts, Duration::from_secs(MINUTE), "not past its grant");
    assert_eq!(opens(store, last.access.expose(), 90 * DAY), None);
    assert_eq!(refresh(store, last.refresh.expose(), 90 * DAY), Traded::Refused);
}

#[test]
fn a_refresh_token_is_replaced_at_each_use_and_an_old_one_revokes_its_grant() {
    let (mut fixture, id, first) = granted();
    let store = &mut fixture.store;
    let second = tokens(refresh(store, first.refresh.expose(), 100));
    assert_ne!(first.refresh, second.refresh);
    let retried = refresh(store, first.refresh.expose(), 100 + MINUTE);
    assert_eq!(retried, Traded::Refused, "an answer was lost on the way");
    assert_eq!(opens(store, second.access.expose(), 200), Some(id));

    let third = tokens(refresh(store, second.refresh.expose(), 110));
    let old = refresh(store, first.refresh.expose(), 111);
    assert!(
        matches!(old, Traded::Revoked(grant) if grant.id == id),
        "not the one just replaced"
    );
    assert_eq!(opens(store, third.access.expose(), 111), None);

    let (mut fixture, id, first) = granted();
    let store = &mut fixture.store;
    tokens(refresh(store, first.refresh.expose(), 100));
    let late = refresh(store, first.refresh.expose(), 101 + MINUTE);
    assert!(matches!(late, Traded::Revoked(grant) if grant.id == id));
}

#[test]
fn a_token_opens_only_what_it_is_for() {
    let (mut fixture, id, tokens) = granted();
    let store = &mut fixture.store;
    let (access, renewed) = (tokens.access.expose(), tokens.refresh.expose());
    assert_eq!(opens(store, renewed, 1), None);
    assert_eq!(refresh(store, access, 1), Traded::Refused);
    assert_eq!(trade(store, access, 1), Traded::Refused);
    let elsewhere = "https://other.example/mcp";
    let grant = store.remote_grant_of(access, elsewhere, &key(), at(1)).unwrap();
    assert_eq!(grant, None);
    for (client_id, resource) in [("https://other.example/c", RESOURCE), (CLIENT, elsewhere)] {
        let traded = store
            .refresh(renewed, client_id, resource, &key(), at(1))
            .unwrap();
        assert_eq!(traded, Traded::Refused);
    }
    assert_eq!(store.grant_of(access, &key()).unwrap(), None);
    let (_, local) = store
        .create_local_token("notes", &["read"], &key(), at(0))
        .unwrap();
    assert_eq!(opens(store, local.expose(), 1), None);
    assert_eq!(opens(store, access, 1), Some(id));
    store.revoke_grant(id, at(2)).unwrap();
    assert_eq!(opens(store, access, 2), None);
    assert_eq!(refresh(store, renewed, 2), Traded::Refused);
}

#[test]
fn a_client_ends_its_own_grant_with_either_token() {
    for with_refresh in [false, true] {
        let (mut fixture, id, tokens) = granted();
        let store = &mut fixture.store;
        let token = if with_refresh {
            &tokens.refresh
        } else {
            &tokens.access
        };
        let mut end = |client_id: &str| {
            store
                .end_grant_of(token.expose(), client_id, &key(), at(1))
                .unwrap()
        };
        assert_eq!(end("https://other.example/client.json"), None);
        assert_eq!(end(CLIENT).map(|grant| grant.id), Some(id));
        assert_eq!(end(CLIENT), None);
        assert!(store.grants(at(1)).unwrap().is_empty());
    }
}

#[test]
fn what_is_kept_of_a_grant_shows_no_secret_and_goes_with_it() {
    let mut fixture = open();
    let (first, code) = code(&mut fixture.store, 0);
    let tokens = tokens(trade(&mut fixture.store, &code, 0));
    let passkey_code = fixture.store.new_passkey_code(&key(), at(0)).unwrap();
    let kept = database(&fixture).serialize("main").unwrap().to_vec();
    assert!(
        fixture::shows(&kept, CLIENT.as_bytes()),
        "the file is read decrypted"
    );
    for secret in [
        &*code,
        tokens.access.expose(),
        tokens.refresh.expose(),
        passkey_code.expose(),
    ] {
        let (kind, random) = secret.split_at(secret.len() - 43);
        assert!(kind.ends_with('_'), "{secret} has 256 bits in base64url");
        assert!(!fixture::shows(&kept, random.as_bytes()), "{secret}");
    }

    let rows = |fixture: &common::Fixture| -> Vec<u64> {
        let database = database(fixture);
        let mut grants = database
            .prepare("SELECT DISTINCT grant_id FROM agent_tokens")
            .unwrap();
        let grants = grants.query_map([], |row| row.get(0)).unwrap();
        grants.collect::<Result<_, _>>().unwrap()
    };
    assert_eq!(rows(&fixture), [first]);
    fixture.store.revoke_grant(first, at(1)).unwrap();
    let (second, _) = self::code(&mut fixture.store, 2);
    assert_eq!(rows(&fixture), [second]);
}

#[test]
fn a_client_that_never_stops_refreshing_does_not_fill_the_store() {
    let (mut fixture, id, first) = granted();
    let grown = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 5000)
         INSERT INTO agent_tokens (hash, grant_id, kind, replaced_at)
         SELECT CAST('hash ' || i AS BLOB), ?1, 'refresh', 0 FROM n";
    database(&fixture).execute(grown, [id]).unwrap();
    // The newest one, as a refresh leaves it.
    let current = "UPDATE agent_tokens SET id = 100000 WHERE replaced_at IS NULL AND kind = 'refresh'";
    database(&fixture).execute(current, []).unwrap();
    let last = tokens(refresh(&mut fixture.store, first.refresh.expose(), 1));
    let kept: u64 = database(&fixture)
        .query_row("SELECT count(*) FROM agent_tokens", [], |row| row.get(0))
        .unwrap();
    assert_eq!(kept, 4000);
    tokens(refresh(&mut fixture.store, last.refresh.expose(), 2));
}

#[test]
fn a_passkey_is_added_with_the_newest_code_and_only_once() {
    let mut store = open().store;
    let first = store.new_passkey_code(&key(), at(0)).unwrap();
    let second = store.new_passkey_code(&key(), at(1)).unwrap();
    let valid =
        |store: &Store, code: &str, seconds| store.is_passkey_code(code, &key(), at(seconds)).unwrap();
    assert!(
        !valid(&store, first.expose(), 1),
        "a new code replaces the one before"
    );
    assert!(valid(&store, second.expose(), 10 * MINUTE));
    assert!(!valid(&store, second.expose(), 10 * MINUTE + 1));
    assert!(!valid(&store, "", 1));

    let add = |store: &mut Store, code: &str, credential: &[u8], seconds| {
        store
            .add_passkey(code, credential, &[4; 65], 7, &key(), at(seconds))
            .unwrap()
    };
    assert_eq!(add(&mut store, first.expose(), b"one", 2), None);
    assert_eq!(add(&mut store, second.expose(), b"one", 11 * MINUTE), None);
    let one = add(&mut store, second.expose(), b"one", 2).unwrap();
    assert_eq!(add(&mut store, second.expose(), b"two", 3), None, "used");

    let kept = store.passkey(b"one").unwrap().unwrap();
    assert_eq!(
        (kept.id, &*kept.public_key, kept.created_at),
        (one, &[4; 65][..], at(2))
    );
    assert_eq!(store.passkey(b"two").unwrap(), None);
    assert_eq!(store.passkeys().unwrap(), [kept]);
}

#[test]
fn a_passkeys_counter_only_goes_up_and_its_id_is_not_reused() {
    let mut store = open().store;
    let mut add = |credential: &[u8], count| {
        let code = store.new_passkey_code(&key(), at(0)).unwrap();
        let added = store.add_passkey(code.expose(), credential, &[4; 65], count, &key(), at(0));
        added.unwrap().unwrap()
    };
    let (counts, never_counts) = (add(b"counts", 7), add(b"never counts", 0));
    for (id, count, accepted) in [
        (counts, 7, false),
        (counts, 0, false),
        (counts, 9, true),
        (counts, 8, false),
        (never_counts, 0, true),
        (never_counts, 0, true),
    ] {
        assert_eq!(
            store.passkey_used(id, count, at(5)).unwrap(),
            accepted,
            "{id} {count}"
        );
    }
    let kept = store.passkey(b"counts").unwrap().unwrap();
    assert_eq!(kept.last_used_at, Some(at(5)));

    assert!(store.remove_passkey(never_counts).unwrap());
    assert!(!store.remove_passkey(never_counts).unwrap());
    assert!(!store.passkey_used(never_counts, 0, at(6)).unwrap());
    let code = store.new_passkey_code(&key(), at(0)).unwrap();
    let next = store.add_passkey(code.expose(), b"next", &[4; 65], 0, &key(), at(0));
    assert_eq!(next.unwrap(), Some(never_counts + 1));
}

#[test]
fn a_locked_out_source_is_known_without_counting_another_failure() {
    let mut store = open().store;
    assert_eq!(store.locked_out("192.0.2.1", at(0)).unwrap(), None);
    for second in 0..20 {
        store.count_failed_auth("192.0.2.1", at(second)).unwrap();
    }
    let left = store.locked_out("192.0.2.1", at(19 + MINUTE)).unwrap();
    assert_eq!(left, Some(Duration::from_secs(HOUR - MINUTE)));
    assert_eq!(store.locked_out("192.0.2.1", at(19 + HOUR)).unwrap(), None);
    assert_eq!(store.locked_out("192.0.2.2", at(20)).unwrap(), None);
}
