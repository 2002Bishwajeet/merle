//! Agents elsewhere, who reach `merle-server serve` through a gateway with a grant the owner gave them
//! (docs/MCP.md). None of these needs the mail fixture.
#![cfg(target_os = "linux")]

mod common;
#[path = "common/gateway.rs"]
mod gateway;
#[path = "../../mcp/tests/common/mod.rs"]
mod mcp;

use std::net::TcpStream;
use std::os::unix::net::UnixDatagram;
use std::process::Command;
use std::time::{Duration, SystemTime};

use common::{Home, Running, STOPS_WITHIN, alice, asked, person, random_secret, run, with_mail};
use engine::{AccountId, LocalDraft};
use gateway::{Gateway, Owner, gateway, link, wait_until_open, web};
use mail_store::{Agreement, AskedBy, ClientAction, SEND_WAITS};
use rmcp::ServiceExt as _;
use rmcp::service::{RoleClient, RunningService};
use rmcp::transport::StreamableHttpClientTransport;
use rmcp::transport::auth::{AuthClient, AuthorizationRequest, OAuthState};
use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;
use serde_json::{Value, json};

/// Signs an MCP client in through `gateway` to a server started on `home`, which holds mail, and has
/// it read a message. The client stays connected.
async fn signed_in_agent(home: &Home, gateway: &Gateway) -> (Running, RunningService<RoleClient, ()>) {
    let link = link(asked(home, "passkey add"));
    let server = home.start();
    wait_until_open(&server, gateway);
    let mut owner = Owner::with(&link).await;

    let endpoint = format!("{}/mcp", gateway.origin());
    let mut agent = OAuthState::new(&endpoint, Some(web())).await.unwrap();
    let wanted = AuthorizationRequest::new("http://localhost:3118/callback")
        .with_scopes(["read", "draft"])
        .with_client_metadata_url(gateway.client());
    agent.start_authorization(wanted).await.unwrap();
    let page = agent.get_authorization_url().await.unwrap();
    let (location, _) = owner.allows(&page).await;
    agent.handle_callback_url(&location).await.unwrap();
    agent.refresh_token().await.unwrap();

    let manager = agent.into_authorization_manager().unwrap();
    let transport = StreamableHttpClientTransport::with_client(
        AuthClient::new(web(), manager),
        StreamableHttpClientTransportConfig::with_uri(endpoint),
    );
    let client = ().serve(transport).await.unwrap();
    let read = mcp::call(&client, "read_message", json!({ "id": 1 })).await;
    assert!(mcp::text(&read).contains("Lunch at noon"));

    (server, client)
}

#[tokio::test(flavor = "multi_thread")]
async fn an_mcp_client_signs_in_through_a_gateway_and_calls_a_tool() {
    let home = Home::new();
    with_mail(&home, "Lunch at noon");
    let gateway = gateway(&home);
    let (server, client) = signed_in_agent(&home, &gateway).await;

    let grants = asked(&home, "grant list").printed();
    let grant: Vec<&str> = grants.trim_end().split('\t').collect();
    assert_eq!(grant[1..5], ["Notes", "read,draft", "1", &*gateway.client()]);
    asked(&home, &format!("grant revoke {}", grant[0])).printed();
    assert!(client.list_all_tools().await.is_err());
    let log = server.stop("TERM").cleanly();
    assert!(
        log.contains(&format!("the owner gave an agent the grant {}", grant[0])),
        "{log}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn perf_a_server_with_an_agent_connected_stops_in_time() {
    let home = Home::new();
    with_mail(&home, "Lunch at noon");
    let gateway = gateway(&home);
    let (server, _client) = signed_in_agent(&home, &gateway).await;
    let stopped = server.stop("TERM");
    assert!(
        stopped.took < STOPS_WITHIN,
        "it took {:?}:\n{}",
        stopped.took,
        stopped.log
    );
    stopped.cleanly();
}

#[test]
fn the_public_endpoint_runs_only_with_a_gateway_and_a_way_to_sign_in() {
    let home = Home::new();
    let gateway = gateway(&home);
    let server = home.start();
    server.wait_for_log("runs, accounts: 0");
    std::thread::sleep(Duration::from_millis(500));
    assert!(
        TcpStream::connect(gateway.server).is_err(),
        "nobody could sign in"
    );
    asked(&home, "passkey add").printed();
    wait_until_open(&server, &gateway);
    server.stop("TERM").cleanly();

    let whole = gateway.settings();
    for line in whole.lines() {
        std::fs::write(home.profile.join("merle.conf"), whole.replace(line, "")).unwrap();
        let log = run(&mut home.command(), "").failed(1);
        assert!(
            log.contains("public-port, public-host and gateway go together"),
            "{log}"
        );
    }
    std::fs::write(home.profile.join("merle.conf"), "").unwrap();
    assert!(asked(&home, "passkey add").failed(1).contains("merle.conf"));
}

#[test]
fn an_expired_send_is_logged_and_told_to_the_journal() {
    let home = Home::new();
    with_mail(&home, "Lunch at noon");
    let (mut store, passwords) = home.open();
    let key = passwords.token_key().unwrap();
    let then = SystemTime::now() - SEND_WAITS;
    let (grant, _) = store.create_local_token("notes", &["send"], &key, then).unwrap();
    let mut draft = LocalDraft {
        to: vec![person("grace@example.org")],
        subject: "Lunch".into(),
        ..LocalDraft::new(0, alice().id, person("ada@example.org"))
    };
    let by = AskedBy {
        grant,
        client: "test",
        source: "192.0.2.1",
    };
    let send = store.queue_send(&mut draft, by, &[1; 32], then).unwrap().unwrap();
    let server = home.start();
    // What the unit writes to standard error is the journal.
    server.wait_for_log(&format!("send {send} of the grant {grant} expired unanswered"));
    server.stop("TERM").cleanly();
    let logged = store.client_log(1).unwrap().remove(0);
    let ClientAction {
        action,
        account,
        outcome,
        source,
        ..
    } = &logged;
    assert_eq!(
        (&**action, *account, logged.grant),
        ("send.expire", Some(alice().id), Some(grant))
    );
    assert_eq!((&**outcome, &**source), (&*format!("ok, send {send}"), "server"));
    assert!(store.draft(draft.id).unwrap().is_none());
}

#[test]
fn grants_and_passkeys_are_listed_and_ended_from_the_command_line() {
    let home = Home::new();
    let gateway = gateway(&home);
    let (mut store, passwords) = home.open();
    let key = passwords.token_key().unwrap();
    let now = SystemTime::now();
    let link = link(asked(&home, "passkey add"));
    let (page, code) = link.split_once('#').unwrap();
    assert_eq!(page, format!("{}/passkey", gateway.origin()));
    let passkey = store
        .add_passkey(code, b"one", &[4; 65], 0, &key, now)
        .unwrap()
        .unwrap();
    let agreement = Agreement {
        passkey,
        label: "Notes".into(),
        scopes: vec!["read".into()],
        accounts: vec![AccountId(1), AccountId(2)],
        client_id: gateway.client(),
        resource: format!("{}/mcp", gateway.origin()),
        redirect_uri: "http://localhost/callback".into(),
        challenge: "challenge".into(),
    };
    let grants = [(); 3].map(|()| store.agree(&agreement, &key, now).unwrap().unwrap().0);
    asked(&home, "token create local").printed();

    let listed = asked(&home, "grant list").printed();
    let first: Vec<&str> = listed.lines().next().unwrap().split('\t').collect();
    let id = grants[0].to_string();
    assert_eq!(first[..5], [&*id, "Notes", "read", "1,2", &*gateway.client()]);
    assert_eq!((first.len(), first[6]), (8, "-"), "never used");
    assert!(first[5] < first[7], "it ends after it is given: {listed}");
    assert_eq!(
        (
            listed.lines().count(),
            asked(&home, "token list").printed().lines().count()
        ),
        (3, 1)
    );

    let socket = home.directory().join("journal");
    let journal = UnixDatagram::bind(&socket).unwrap();
    let journaled = |line: &str, said: &str| {
        let words: Vec<&str> = line.split_whitespace().collect();
        let ran = run(home.asked(&words).env("MERLE_TEST_JOURNAL", &socket), "");
        assert_eq!(ran.printed(), "");
        let mut told = [0; 1024];
        let read = journal.recv(&mut told).unwrap();
        let told = String::from_utf8(told[..read].to_vec()).unwrap();
        assert!(told.ends_with(&format!("MESSAGE={said}\n")), "{told}");
    };
    journaled(
        &format!("grant revoke {id}"),
        &format!("the grant {id} was revoked"),
    );
    asked(&home, &format!("grant revoke {id}")).failed(1);
    asked(&home, &format!("token revoke {}", grants[1])).failed(1);
    asked(&home, "grant revoke all").printed();
    assert_eq!(asked(&home, "grant list").printed(), "");
    assert_eq!(
        asked(&home, "token list").printed().lines().count(),
        1,
        "a local token stays"
    );

    let listed = asked(&home, "passkey list").printed();
    assert!(
        listed.starts_with(&format!("{passkey}\t")) && listed.ends_with("\t-\n"),
        "{listed}"
    );
    journaled(
        &format!("passkey remove {passkey}"),
        &format!("the passkey {passkey} was removed"),
    );
    asked(&home, &format!("passkey remove {passkey}")).failed(1);
    assert_eq!(asked(&home, "passkey list").printed(), "");

    let logged: Vec<ClientAction> = store.client_log(9).unwrap();
    for (action, count) in [("grant.revoked", 3), ("passkey.link", 1), ("passkey.remove", 1)] {
        let rows = logged
            .iter()
            .filter(|row| row.action == action && row.source == "cli");
        assert_eq!(rows.count(), count, "{action}");
    }
}

/// The value of `name` in the query of `address`.
fn field(address: &str, name: &str) -> String {
    let query = address.split_once('?').unwrap().1;
    let mut fields = form_urlencoded::parse(query.as_bytes());
    fields.find(|(field, _)| field == name).unwrap().1.into_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn no_secret_of_a_grant_is_in_the_log_at_trace_level() {
    let line = random_secret();
    let home = Home::new();
    with_mail(&home, &line);
    let gateway = gateway(&home);
    let traced = |mut command: Command| {
        command.env("RUST_LOG", "trace").env("RUST_BACKTRACE", "full");
        command
    };
    let mut crashing = common::allowed_core_files(&traced(home.asked(&["passkey", "add"])), home.directory());
    let crashed = run(crashing.env("MERLE_TEST_CRASH", "1"), "");
    assert_eq!((crashed.code, &*crashed.printed), (None, ""), "{}", crashed.log);
    let added = run(&mut traced(home.asked(&["passkey", "add"])), "");
    let mut captures = vec![crashed.log, added.log.clone()];
    let link = link(added);
    let server = Running::new(&mut traced(home.command()));
    wait_until_open(&server, &gateway);
    let mut owner = Owner::with(&link).await;

    let resource = format!("{}/mcp", gateway.origin());
    let (client_id, callback) = (gateway.client(), "http://localhost:3118/callback");
    let (verifier, state) = (random_secret(), random_secret());
    let challenge = mail_mcp::testing::challenge(&verifier);
    let mut page = form_urlencoded::Serializer::new(format!("{}/authorize?", gateway.origin()));
    page.extend_pairs([
        ("response_type", "code"),
        ("client_id", &*client_id),
        ("redirect_uri", callback),
        ("code_challenge", &*challenge),
        ("code_challenge_method", "S256"),
        ("resource", &*resource),
        ("scope", "read draft"),
        ("state", &*state),
    ]);
    let (location, ticket) = owner.allows(&page.finish()).await;
    let code = field(&location, "code");
    let token = async |fields: &[(&str, &str)]| -> Value {
        let mut form = form_urlencoded::Serializer::new(String::new());
        form.extend_pairs([
            ("client_id", &*client_id),
            ("resource", &resource),
            ("redirect_uri", callback),
        ]);
        let body = form.extend_pairs(fields).finish();
        let request = owner.web.post(format!("{}/token", gateway.origin()));
        request.body(body).send().await.unwrap().json().await.unwrap()
    };
    let secret = |answer: &Value, name: &str| answer[name].as_str().unwrap().to_owned();
    let trade = ["grant_type", "code", "code_verifier"];
    let wrong = random_secret();
    let refused = token(&[
        (trade[0], "authorization_code"),
        (trade[1], &code),
        (trade[2], &wrong),
    ])
    .await;
    assert_eq!(refused["error"], "invalid_grant");
    let first = token(&[
        (trade[0], "authorization_code"),
        (trade[1], &code),
        (trade[2], &verifier),
    ])
    .await;
    let refresh = secret(&first, "refresh_token");
    let second = token(&[("grant_type", "refresh_token"), ("refresh_token", &refresh)]).await;
    let access = secret(&second, "access_token");
    let client = {
        let config = StreamableHttpClientTransportConfig::with_uri(resource.clone()).auth_header(&access);
        ().serve(StreamableHttpClientTransport::with_client(web(), config))
            .await
            .unwrap()
    };
    assert!(mcp::text(&mcp::call(&client, "read_message", json!({ "id": 1 })).await).contains(&line));
    let again = token(&[
        (trade[0], "authorization_code"),
        (trade[1], &code),
        (trade[2], &verifier),
    ])
    .await;
    assert_eq!(again["error"], "invalid_grant", "a second use");
    for (path, body) in [("/authorize/sign-in", "{"), ("/token", "%"), ("/mcp", "{")] {
        let request = owner.web.post(format!("{}{path}", gateway.origin()));
        let request = request.header("origin", gateway.origin()).bearer_auth(&access);
        let request = request.header("content-type", "application/json");
        assert!(
            request
                .body(body)
                .send()
                .await
                .unwrap()
                .status()
                .is_client_error(),
            "{path}"
        );
    }

    let session = owner.signs_in_to_approve().await;

    let log = server.stop("TERM").cleanly();
    for marker in ["the owner signed in with passkey 1", "is revoked, as a code"] {
        assert!(log.contains(marker), "no {marker:?} in {log}");
    }
    captures.push(log);
    let store = home.store();
    captures.push(format!(
        "{:?} {:?}",
        store.agent_log(99).unwrap(),
        store.client_log(99).unwrap()
    ));
    for (number, capture) in captures.iter().enumerate() {
        for (name, secret) in [
            ("passkey code", link.split_once('#').unwrap().1),
            ("ticket", &ticket),
            ("code", &code),
            ("verifier", &verifier),
            ("wrong verifier", &wrong),
            ("state", &state),
            ("first access token", &secret(&first, "access_token")),
            ("access token", &access),
            ("first refresh token", &refresh),
            ("refresh token", &secret(&second, "refresh_token")),
            ("session", &session.cookie),
            ("token of the session", &session.token),
            ("mail", &line),
            ("address", fixture::ALICE.email),
        ] {
            let shown = fixture::shows(capture.as_bytes(), secret.as_bytes());
            assert!(!shown, "the {name} is in capture {number}");
        }
    }
}
