//! An agent's send, from the call to the mailbox of whom it is for, against the local mail fixture
//! (scripts/fixture/): it leaves once the owner approves it on Merle's page, and not before.
#![cfg(target_os = "linux")]

mod common;
#[path = "common/gateway.rs"]
mod gateway;
#[path = "../../mcp/tests/common/mod.rs"]
mod mcp;

use std::net::{Ipv4Addr, TcpListener};

use common::{Home, alice, asked, wait_until};
use fixture::{ALICE, BOB, Imap};
use gateway::{Owner, gateway, link, wait_until_open};
use serde_json::{Value, json};

/// Whether bob has mail with `subject` at the fixture.
fn received(subject: &str) -> bool {
    let mut imap = Imap::login(&BOB);
    imap.run("SELECT INBOX", None).unwrap();
    let found = imap.run(&format!("SEARCH SUBJECT \"{subject}\""), None).unwrap();
    found.untagged.iter().any(|answer| {
        let ids = answer.line.trim_start_matches("* SEARCH").trim();
        answer.line.starts_with("* SEARCH") && !ids.is_empty()
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_send_leaves_once_the_owner_approved_it_and_not_before() {
    if !fixture::start() {
        return;
    }
    fixture::reset();
    let home = Home::new();
    home.save(&alice(), ALICE.password);
    let gateway = gateway(&home);
    let free = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let here = free.local_addr().unwrap();
    drop(free);
    let settings = format!("{}mcp-port = {}\n", gateway.settings(), here.port());
    std::fs::write(home.profile.join("merle.conf"), settings).unwrap();
    for line in [
        "agents on".to_owned(),
        "agents allow 1 send".to_owned(),
        format!("agents recipient add {}", BOB.email),
    ] {
        asked(&home, &line).printed();
    }
    let token = asked(&home, "token create notes --scopes send").printed();
    let token = token.trim_end().rsplit('\t').next().unwrap().to_owned();
    let link = link(asked(&home, "passkey add"));
    let server = home.start();
    server.wait_for_log("account 1 is up to date");
    wait_until_open(&server, &gateway);
    let mut owner = Owner::with(&link).await;

    let agent = mcp::join(here, &token, ()).await;
    let email = json!({ "to": [BOB.email], "subject": "From the agent", "body": "Lunch?" });
    let queued = mcp::call(&agent, "send_email", email).await;
    let queued: Value = serde_json::from_str(mcp::text(&queued)).unwrap();
    assert_eq!(queued["state"], "waiting", "{queued}");
    let send = queued["send"].as_u64().unwrap();

    let session = owner.signs_in_to_approve().await;
    let mail = owner.reads(&session, send).await;
    assert_eq!(
        (&mail["subject"], &mail["to"]),
        (&json!("From the agent"), &json!([BOB.email]))
    );
    home.send(7, &alice(), "From the owner");
    // The server looks for mail to send after anything the owner did.
    asked(&home, "agents on").printed();
    let owners = || received("From the owner");
    wait_until("the owner's own mail", owners, || server.log());
    assert!(!received("From the agent"), "nobody approved it yet");

    owner.approves(&session, &mail).await;
    let agents = || received("From the agent");
    wait_until("the approved mail", agents, || server.log());
    server.wait_for_log(&format!("send {send} of the grant 1: ok"));
    let status = mcp::call(&agent, "send_status", json!({ "send": send })).await;
    assert!(mcp::text(&status).contains("\"sent\""), "{}", mcp::text(&status));
    server.stop("TERM").cleanly();
    let logged = home.store().client_log(1).unwrap().remove(0);
    assert_eq!(
        (&*logged.action, logged.outcome, logged.grant),
        ("send", format!("ok, send {send}"), Some(1))
    );
}
