//! The endpoint `merle-server serve` opens for agents on its machine, and the tokens for it
//! (docs/SECURITY-SERVER.md). None of these needs the mail fixture.
#![cfg(target_os = "linux")]

mod common;
#[path = "../../mcp/tests/common/mod.rs"]
mod mcp;

use std::io::{Read as _, Write as _};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::os::unix::net::UnixDatagram;
use std::process::Command;
use std::time::Duration;

use common::{Home, Ran, Running, alice, allowed_core_files, random_secret, run, wait_until};
use engine::{Envelope, Flags, Mailbox, MailboxRole, MessageSummary, Uid};
use rmcp::model::CallToolRequestParams;
use serde_json::json;

fn asked(home: &Home, line: &str) -> Ran {
    let words: Vec<&str> = line.split_whitespace().collect();
    run(&mut home.asked(&words), "")
}

/// The id and the token that `token create` printed.
fn created(ran: Ran) -> (String, String) {
    let printed = ran.printed();
    let fields: Vec<&str> = printed.trim_end().split('\t').collect();
    let ["token", id, token] = fields[..] else {
        panic!("no token in {} fields", fields.len());
    };
    (id.to_owned(), token.to_owned())
}

/// Has the server of `home` listen for agents, and says where.
fn configured(home: &Home) -> SocketAddr {
    let free = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = free.local_addr().unwrap();
    let line = format!("mcp-port = {}\n", address.port());
    drop(home.store());
    std::fs::write(home.profile.join("merle.conf"), line).unwrap();
    address
}

fn answers(address: SocketAddr) -> bool {
    TcpStream::connect(address).is_ok()
}

fn wait_until_open(server: &Running, address: SocketAddr) {
    wait_until("open endpoint", || answers(address), || server.log());
}

/// Alice's account with two messages agents may see: one whose text is `line`, and one not downloaded yet.
fn with_mail(home: &Home, line: &str) {
    home.save(&alice(), "secret");
    let mut store = home.store();
    let inbox = Mailbox {
        name: "INBOX".into(),
        delimiter: Some('/'),
        role: Some(MailboxRole::Inbox),
        spare_role: None,
        sync: None,
    };
    let inbox = store.save_mailbox(alice().id, &inbox).unwrap();
    let message = |uid| MessageSummary {
        uid: Uid::new(uid).unwrap(),
        flags: Flags::default(),
        envelope: Envelope {
            subject: Some(line.to_owned()),
            ..Envelope::default()
        },
        modseq: None,
    };
    let ids = store.add_messages(inbox, &[message(1), message(2)]).unwrap();
    let raw = format!("From: bob@example.com\r\nSubject: {line}\r\n\r\n{line}\r\n");
    store.save_body(ids[0], raw.as_bytes()).unwrap();
    asked(home, "agents on").printed();
    asked(home, &format!("agents show {}", alice().id.0)).printed();
}

fn reading(id: u64) -> CallToolRequestParams {
    CallToolRequestParams::new("read_message")
        .with_arguments(serde_json::Map::from_iter([("id".to_owned(), json!(id))]))
}

/// The answer to `body` posted with `headers`, each ending in a line break.
fn post(address: SocketAddr, headers: &str, body: &str) -> String {
    let mut stream = TcpStream::connect(address).unwrap();
    let request = format!(
        "POST /mcp HTTP/1.1\r\nHost: {address}\r\nContent-Type: application/json\r\n\
         Accept: application/json, text/event-stream\r\n{headers}Content-Length: {}\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    answer
}

#[tokio::test]
async fn the_endpoint_runs_while_it_is_configured_and_a_token_exists() {
    let home = Home::new();
    with_mail(&home, "Lunch at noon");
    let address = configured(&home);
    let (id, token) = created(asked(&home, "token create notes"));
    let server = home.start();
    wait_until_open(&server, address);
    let client = mcp::join(address, &token, ()).await;
    let read = mcp::call(&client, "read_message", json!({"id": 1})).await;
    assert!(mcp::text(&read).contains("Lunch at noon"));

    asked(&home, &format!("token revoke {id}")).printed();
    let bearer = format!("Authorization: Bearer {token}\r\n");
    assert!(post(address, &bearer, "").starts_with("HTTP/1.1 401 "));
    wait_until("closed endpoint", || !answers(address), || server.log());
    server.stop("TERM").cleanly();
}

#[test]
fn without_a_token_no_endpoint_starts() {
    let home = Home::new();
    let address = configured(&home);
    let server = home.start();
    server.wait_for_log("runs, accounts: 0");
    std::thread::sleep(Duration::from_secs(1));
    assert!(!answers(address));
    created(asked(&home, "token create notes"));
    wait_until_open(&server, address);
    server.stop("TERM").cleanly();
}

#[test]
fn no_command_or_setting_names_another_address() {
    let home = Home::new();
    configured(&home);
    for option in ["--address", "--bind", "--host", "--listen", "--mcp-port"] {
        let line = format!("serve {option} 0.0.0.0");
        asked(&home, &line).failed(2);
    }
    for setting in [
        "mcp-port = 0.0.0.0:8080",
        "mcp-port = 0",
        "mcp-address = 0.0.0.0",
        "mcp-port = 8080\nmcp-host = ::",
    ] {
        std::fs::write(home.profile.join("merle.conf"), setting).unwrap();
        let log = run(&mut home.command(), "").failed(1);
        assert!(log.contains("merle.conf"), "{setting}: {log}");
    }
}

#[test]
fn a_token_is_created_listed_and_revoked_from_the_command_line() {
    let home = Home::new();
    drop(home.store());
    let socket = home.directory().join("journal");
    let journal = UnixDatagram::bind(&socket).unwrap();
    let journaled = |words: &[&str]| {
        let ran = run(home.asked(words).env("MERLE_TEST_JOURNAL", &socket), "");
        let mut line = [0; 1024];
        let read = journal.recv(&mut line).unwrap();
        (ran, String::from_utf8(line[..read].to_vec()).unwrap())
    };
    let (first, said) = journaled(&["token", "create", "my notes"]);
    let (id, token) = created(first);
    assert!(
        said.ends_with(&format!("MESSAGE=the token {id} was created\n")),
        "{said}"
    );
    assert!(token.starts_with("merle_local_") && token.len() >= "merle_local_".len() + 43);
    let (other, _) = created(asked(&home, "token create mover --scopes read,move,read"));

    let listed = asked(&home, "token list").printed();
    let lines: Vec<Vec<&str>> = listed.lines().map(|line| line.split('\t').collect()).collect();
    assert_eq!(
        lines
            .iter()
            .map(|line| [line[0], line[1], line[2], line[4]])
            .collect::<Vec<_>>(),
        [
            [&*id, "my notes", "read", "-"],
            [&*other, "mover", "move,read", "-"]
        ]
    );
    assert!(!listed.contains(&token) && lines[0][3].ends_with('Z'), "{listed}");

    let (revoked, said) = journaled(&["token", "revoke", &id]);
    assert_eq!(revoked.printed(), "");
    assert!(
        said.ends_with(&format!("MESSAGE=the token {id} was revoked\n")),
        "{said}"
    );
    let again = asked(&home, &format!("token revoke {id}")).failed(1);
    assert!(again.contains(&format!("there is no token {id}")), "{again}");
    asked(&home, "token revoke all").printed();
    assert_eq!(asked(&home, "token list").printed(), "");

    let mut log = home.store().client_log(9).unwrap();
    log.reverse();
    let actions: Vec<_> = log
        .iter()
        .map(|line| (&*line.action, line.grant.is_some()))
        .collect();
    assert_eq!(
        actions,
        [
            ("token.created", true),
            ("token.created", true),
            ("token.revoked", true),
            ("token.revoked", true)
        ]
    );
}

#[test]
fn a_token_cannot_be_given_the_send_scope() {
    let home = Home::new();
    drop(home.store());
    for (scopes, why) in [
        ("send", "send"),
        ("read,send_email", "send"),
        ("everything", "everything"),
        ("read,", "scope"),
        ("Read", "Read"),
    ] {
        let refused = asked(&home, &format!("token create notes --scopes {scopes}")).failed(1);
        assert!(refused.contains(why), "{refused}");
    }
    assert_eq!(asked(&home, "token list").printed(), "");
}

#[tokio::test]
async fn a_panic_in_one_call_leaves_the_server_running() {
    let home = Home::new();
    with_mail(&home, "Lunch at noon");
    let address = configured(&home);
    let (_, token) = created(asked(&home, "token create notes"));
    let server = Running::new(home.command().env("MERLE_TEST_CRASH_CALL", "1"));
    wait_until_open(&server, address);
    let client = mcp::join(address, &token, ()).await;
    let crashed = client.call_tool(reading(2)).await;
    assert!(crashed.is_err(), "{crashed:?}");
    server.wait_for_log("ERROR mail_server::logger: crashed at ");
    let read = mcp::call(&client, "read_message", json!({"id": 1})).await;
    assert!(mcp::text(&read).contains("Lunch at noon"));
    let log = server.stop("TERM").cleanly();
    assert!(!log.contains("signing in"), "{log}");
}

/// The steps of docs/SECURITY-SERVER.md, "The test for "no secret in logs"".
#[tokio::test]
async fn no_token_or_mail_is_in_the_log_at_trace_level() {
    let (line, wrong) = (random_secret(), format!("merle_local_{}", random_secret()));
    let home = Home::new();
    with_mail(&home, &line);
    let address = configured(&home);
    let traced = |mut command: Command| {
        command.env("RUST_LOG", "trace").env("RUST_BACKTRACE", "full");
        command
    };
    let creating = || traced(home.asked(&["token", "create", "notes"]));
    let made = run(&mut creating(), "");
    let mut captures = vec![made.log.clone()];
    let (_, token) = created(made);
    let mut crashing = allowed_core_files(&creating(), home.directory());
    let crashed = run(crashing.env("MERLE_TEST_CRASH", "1"), "");
    assert_eq!((crashed.code, &*crashed.printed), (None, ""), "{}", crashed.log);
    captures.push(crashed.log);

    let server = Running::new(traced(home.command()).env("MERLE_TEST_CRASH_CALL", "1"));
    wait_until_open(&server, address);
    assert!(post(address, &format!("Authorization: Bearer {wrong}\r\n"), "").contains(" 401 "));
    let client = mcp::join(address, &token, ()).await;
    for (id, readable) in [(1, true), (2, false)] {
        assert_eq!(client.call_tool(reading(id)).await.is_ok(), readable);
    }
    let hello = json!({
        "jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "old", "version": "1"},
        },
    });
    let bearer = format!("Authorization: Bearer {token}\r\n");
    let opened = post(address, &bearer, &hello.to_string()).to_lowercase();
    let session = opened
        .lines()
        .find_map(|line| line.strip_prefix("mcp-session-id: "));
    let session = session.expect("an older protocol gets a session").to_owned();
    let in_session = format!("{bearer}Mcp-Session-Id: {session}\r\n");
    post(address, &in_session, "{");
    let log = server.stop("TERM").cleanly();
    for marker in ["agents with a token reach their mail", "logger: crashed at "] {
        assert!(log.contains(marker), "no {marker:?} in {log}");
    }
    captures.push(log);

    let store = home.store();
    let logged = store.agent_log(9).unwrap();
    captures.push(format!("{logged:?} {:?}", store.client_log(9).unwrap()));
    assert_eq!(logged.len(), 2);
    for (number, capture) in captures.iter().enumerate() {
        for (name, secret) in [
            ("token", &token),
            ("wrong token", &wrong),
            ("session", &session),
            ("mail", &line),
        ] {
            let shown = fixture::shows(capture.as_bytes(), secret.as_bytes());
            assert!(!shown, "the {name} is in capture {number}");
        }
    }
}
