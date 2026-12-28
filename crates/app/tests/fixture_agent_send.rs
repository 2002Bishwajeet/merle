//! An agent's send end to end against the local mail fixture (`scripts/fixture/`, #27): an MCP
//! client asks to send, the approval appears in the app, the app approves it through its action
//! API, and the fixture delivers it to bob.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use app::Profile;
use app::mail::{Mail, NewAccount};
use engine::{Account, Connect};
use gpui_kit::{Entity, TestAppContext};
use mail_mcp::MailServer;
use mail_store::Store;
use rmcp::ServiceExt as _;
use rmcp::model::CallToolRequestParams;
use serde_json::{Value, json};

const WAIT: Duration = Duration::from_secs(60);

/// The MCP server here reads only stored mail, so it never signs in.
#[derive(Clone)]
struct NoImap;

impl Connect for NoImap {
    type Session = imap::Session;

    async fn connect(&self, _: &Account) -> engine::Result<imap::Session> {
        Err(engine::Error::Network("not needed".into()))
    }
}

fn alice() -> NewAccount {
    NewAccount {
        email: fixture::ALICE.email.into(),
        password: fixture::ALICE.password.into(),
        host: fixture::HOST.into(),
        protocol: engine::Protocol::Imap,
        port: fixture::IMAPS_PORT,
        tls: engine::TlsMode::Implicit,
        username: fixture::ALICE.email.into(),
        smtp: None,
        oauth: None,
    }
}

/// Asks to send `subject` to bob over MCP, as `rust-mail-mcp` would, and returns the answer.
fn ask_over_mcp(store: Store, subject: String) -> std::thread::JoinHandle<Value> {
    std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async move {
                let server = MailServer::new(store, NoImap);
                let (client_io, server_io) = tokio::io::duplex(1 << 20);
                tokio::spawn(async move {
                    let running = server.serve(server_io).await.unwrap();
                    running.waiting().await.unwrap();
                });
                let client = ().serve(client_io).await.unwrap();
                let Value::Object(arguments) = json!({
                    "to": [fixture::BOB.email],
                    "subject": subject,
                    "body": "Sent by an agent, approved in the app.",
                }) else {
                    unreachable!()
                };
                let result = client
                    .call_tool(CallToolRequestParams::new("send_email").with_arguments(arguments))
                    .await
                    .unwrap();
                let text = &result.content[0].as_text().unwrap().text;
                serde_json::from_str(text).unwrap_or_else(|_| json!({ "error": text }))
            })
    })
}

fn waits_for_approval(cx: &mut TestAppContext, mail: &Entity<Mail>) -> Option<u64> {
    let started = Instant::now();
    while started.elapsed() < WAIT {
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        let pending = cx.update(|cx| mail.read(cx).pending_agent_send().map(|(send, _)| send.id));
        if pending.is_some() {
            return pending;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    None
}

fn in_bobs_inbox(subject: &str) -> bool {
    let mut imap = fixture::Imap::login(&fixture::BOB);
    let select = imap.run("SELECT INBOX", None).unwrap();
    assert!(select.status.starts_with("OK"), "{}", select.status);
    let found = imap
        .run(&format!("UID SEARCH SUBJECT \"{subject}\""), None)
        .unwrap();
    found
        .untagged
        .iter()
        .filter_map(|u| u.line.strip_prefix("* SEARCH"))
        .any(|uids| !uids.trim().is_empty())
}

#[gpui_kit::test]
async fn fixture_an_agent_send_approved_in_the_app_reaches_the_fixture(cx: &mut TestAppContext) {
    if !fixture::start() {
        return;
    }
    fixture::reset();
    cx.executor().allow_parking();
    let directory = tempfile::tempdir().unwrap();
    let mut profile = Profile::scratch(directory.path());
    profile.tls = fixture::tls_config();
    profile.smtp = |server, password| {
        let server = mail_smtp::SmtpServer {
            port: fixture::SMTPS_PORT,
            ..server.clone()
        };
        mail_smtp::Smtp::accepting_any_certificate(&server, password)
    };
    let (database, key) = (profile.database.clone(), profile.key.clone());
    let mail = cx.update(|cx| Mail::open(profile, cx)).unwrap();
    let added = mail.update(cx, |mail, cx| mail.add_account(alice(), cx)).await;
    assert_eq!(added, Ok(()));
    mail.update(cx, |mail, cx| {
        let account = mail.accounts()[0].account.id;
        mail.set_undo_send(mail_store::UNDO_SEND_MIN).unwrap();
        mail.change_settings(
            |settings| {
                settings.agents.enabled = true;
                settings.agents.set_access(account, engine::AgentAccess::Send);
                settings.agents.allow_recipient(fixture::BOB.email, true);
            },
            cx,
        )
    })
    .unwrap();

    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let subject = format!("Agent send {nanos}");
    let asked = ask_over_mcp(Store::open(&database, &key).unwrap(), subject.clone());
    let send = waits_for_approval(cx, &mail).expect("the approval card appears");
    let (draft, window) = mail
        .update(cx, |mail, cx| mail.approve_agent_send(send, cx))
        .unwrap();
    let answer = asked.join().unwrap();

    let started = Instant::now();
    let mut delivered = false;
    while !delivered && started.elapsed() < WAIT + window {
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(500));
        delivered = in_bobs_inbox(&subject);
    }
    assert_eq!(
        (answer["approved"].as_bool(), answer["send"].as_u64(), delivered),
        (Some(true), Some(send), true),
        "draft {draft}: {answer}"
    );
}
