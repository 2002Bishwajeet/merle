//! The `merle-mcp` binary  against a temporary store.

use std::path::Path;
use std::process::Stdio;

use engine::{
    Account, AccountId, Address, AgentTool, Envelope, Flags, Identities, Identity, Mailbox, MailboxRole,
    MessageSummary, SyncState, TlsMode, Uid, UidValidity,
};
use mail_mime::{Draft, NewAttachment, build_message};
use mail_pgp::{Fingerprint, Protection, SecretKeyStore, generate_key, protect};
use mail_store::{Holder, KeySource, Store, SyncLock, TestKey};
use rmcp::ServiceExt;
use rmcp::model::CallToolRequestParams;
use tempfile::TempDir;
use tokio::process::{Child, Command};

fn spawn(data_home: &Path) -> Child {
    Command::new(env!("CARGO_BIN_EXE_merle-mcp"))
        .env("RUST_MAIL_HOME", data_home)
        .env("RUST_MAIL_TEST_KEY", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap()
}

fn store_in(data_home: &Path) {
    let dir = data_home.to_path_buf();
    std::fs::create_dir_all(&dir).unwrap();
    Store::open(&dir.join("mail.db"), &TestKey.key().unwrap()).unwrap();
}

#[tokio::test]
async fn answers_tools_list_and_exits_cleanly_when_stdin_closes() {
    let data_home = TempDir::new().unwrap();
    store_in(data_home.path());
    let mut child = spawn(data_home.path());
    let io = (child.stdout.take().unwrap(), child.stdin.take().unwrap());
    let client = ().serve(io).await.unwrap();

    let mut tools: Vec<String> = client
        .list_all_tools()
        .await
        .unwrap()
        .into_iter()
        .map(|tool| tool.name.to_string())
        .collect();
    tools.sort();
    client.cancel().await.unwrap();

    let status = child.wait().await.unwrap();
    assert_eq!(
        (tools, status.success()),
        (
            [
                "create_draft",
                "discard_draft",
                "list_mailboxes",
                "read_attachment",
                "read_message",
                "read_thread",
                "revise_draft",
                "search"
            ]
            .map(String::from)
            .to_vec(),
            true
        )
    );
}

#[tokio::test]
async fn refuses_to_start_without_a_store() {
    let data_home = TempDir::new().unwrap();
    let output = spawn(data_home.path()).wait_with_output().await.unwrap();
    assert_eq!(
        (
            output.status.success(),
            String::from_utf8_lossy(&output.stderr).contains("no mail store")
        ),
        (false, true)
    );
}

#[tokio::test]
async fn works_on_a_store_the_app_is_syncing() {
    let data_home = TempDir::new().unwrap();
    store_with_encrypted_message(data_home.path(), true);
    let database = data_home.path().join("mail.db");
    let mut store = Store::open(&database, &TestKey.key().unwrap()).unwrap();
    store
        .change_settings(|settings| {
            settings
                .agents
                .allow_tool(AccountId(1), AgentTool::MarkRead, true);
        })
        .unwrap();
    let _app = SyncLock::take(&database, Holder::App).unwrap();
    let text = read_encrypted_message(data_home.path()).await;
    let marked = call_tool(data_home.path(), "mark_read", serde_json::json!({"ids": [1]})).await;
    let switched = merle_mcp(data_home.path(), &["tools", "on", "1", "trash"]).await;
    let agents = store.settings().unwrap().agents;
    assert_eq!(
        (
            text.contains(SECRET),
            store.agent_changes(1).unwrap().len(),
            switched.status.success(),
            agents.allows_tool(AccountId(1), AgentTool::Trash)
        ),
        (true, 1, false, false),
        "{text} {marked} {switched:?}"
    );
}

const SECRET: &str = "The launch code is 1234.";

#[derive(Default)]
struct Keys(Vec<(String, Vec<u8>)>);

impl SecretKeyStore for Keys {
    fn save_secret_key(&mut self, fingerprint: &Fingerprint, key: Vec<u8>) -> mail_pgp::Result<()> {
        self.0.push((fingerprint.0.clone(), key));
        Ok(())
    }

    fn secret_keys(&self) -> mail_pgp::Result<Vec<Vec<u8>>> {
        Ok(self.0.iter().map(|(_, key)| key.clone()).collect())
    }
}

fn ada() -> Address {
    Address {
        name: None,
        email: "ada@example.com".into(),
    }
}

/// A store with one encrypted message and its secret key; decryption is on when `allowed`.
fn store_with_encrypted_message(data_home: &Path, allowed: bool) {
    let dir = data_home.to_path_buf();
    std::fs::create_dir_all(&dir).unwrap();
    let mut store = Store::open(&dir.join("mail.db"), &TestKey.key().unwrap()).unwrap();
    let identity = Identity {
        name: None,
        email: "ada@example.com".into(),
        reply_to: None,
        signature: String::new(),
    };
    let account = Account {
        id: AccountId(1),
        name: None,
        protocol: engine::Protocol::Imap,
        host: "imap.example.com".into(),
        port: 993,
        tls: TlsMode::Implicit,
        username: "ada".into(),
        smtp: engine::SmtpServer::named_like("imap.example.com", "ada"),
        identities: Identities::new(identity.clone()),
        oauth: None,
    };
    store.save_account(&account).unwrap();
    let inbox = Mailbox {
        name: "INBOX".into(),
        delimiter: Some('/'),
        role: Some(MailboxRole::Inbox),
        spare_role: None,
        sync: Some(SyncState {
            uid_validity: UidValidity::new(1).unwrap(),
            uid_next: Uid::new(2).unwrap(),
            message_count: 1,
            highest_modseq: None,
        }),
    };
    let inbox = store.save_mailbox(account.id, &inbox).unwrap();
    let summary = MessageSummary {
        uid: Uid::new(1).unwrap(),
        flags: Flags::default(),
        envelope: Envelope {
            from: vec![ada()],
            to: vec![ada()],
            subject: Some("Secret plans".into()),
            message_id: Some("s1@example.com".into()),
            ..Envelope::default()
        },
        modseq: None,
    };
    let id = store.add_messages(inbox, &[summary]).unwrap()[0];

    let mut keys = Keys::default();
    generate_key(&ada(), &mut keys).unwrap();
    let draft = Draft {
        to: vec![ada()],
        subject: "Secret plans".into(),
        text: SECRET.into(),
        ..Draft::new(&identity)
    };
    store
        .set_body(id, &protect(&draft, Protection::Encrypt, &[], &keys).unwrap(), "")
        .unwrap();
    for (fingerprint, key) in &keys.0 {
        store.save_secret_key(fingerprint, key).unwrap();
    }
    let mut settings = store.settings().unwrap();
    settings.agents.enabled = true;
    settings.agents.allow_decryption(AccountId(1), allowed);
    store.save_settings(&settings).unwrap();
}

async fn read_encrypted_message(data_home: &Path) -> String {
    call_tool(data_home, "read_message", serde_json::json!({"id": 1})).await
}

async fn call_tool(data_home: &Path, tool: &'static str, arguments: serde_json::Value) -> String {
    let mut child = spawn(data_home);
    let io = (child.stdout.take().unwrap(), child.stdin.take().unwrap());
    let client = ().serve(io).await.unwrap();
    let result = client
        .call_tool(CallToolRequestParams::new(tool).with_arguments(arguments.as_object().unwrap().clone()))
        .await
        .unwrap();
    client.cancel().await.unwrap();
    result.content[0].as_text().unwrap().text.clone()
}

#[tokio::test]
async fn decrypts_messages_of_accounts_in_the_decryption_setting() {
    let data_home = TempDir::new().unwrap();
    store_with_encrypted_message(data_home.path(), true);
    assert!(read_encrypted_message(data_home.path()).await.contains(SECRET));
}

#[tokio::test]
async fn shows_a_placeholder_when_the_decryption_setting_is_unset() {
    let data_home = TempDir::new().unwrap();
    store_with_encrypted_message(data_home.path(), false);
    let text = read_encrypted_message(data_home.path()).await;
    assert!(!text.contains(SECRET) && text.contains("encrypted"), "{text}");
}

async fn merle_mcp(data_home: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_merle-mcp"))
        .args(args)
        .env("RUST_MAIL_HOME", data_home)
        .env("RUST_MAIL_TEST_KEY", "1")
        .output()
        .await
        .unwrap()
}

#[tokio::test]
async fn the_binary_agents_run_switches_no_tool() {
    let data_home = TempDir::new().unwrap();
    store_with_encrypted_message(data_home.path(), false);
    let output = merle_mcp(data_home.path(), &["tools", "on", "1", "mark_read"]).await;
    let agents = Store::open(&data_home.path().join("mail.db"), &TestKey.key().unwrap())
        .unwrap()
        .settings()
        .unwrap()
        .agents;
    let why = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        (
            output.status.success(),
            why.contains("takes no arguments"),
            agents.tools
        ),
        (false, true, Vec::new()),
        "{why}"
    );
}

#[tokio::test]
async fn the_binary_prints_its_version() {
    let data_home = TempDir::new().unwrap();
    let output = merle_mcp(data_home.path(), &["--version"]).await;
    assert_eq!(
        (output.status.success(), String::from_utf8_lossy(&output.stdout)),
        (
            true,
            concat!("merle-mcp ", env!("CARGO_PKG_VERSION"), "\n").into()
        )
    );
}

#[tokio::test]
async fn a_crash_of_the_binary_is_logged_and_kept_without_the_mail_it_quotes() {
    const SUBJECT: &str = "Secret plans";
    let data_home = TempDir::new().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_merle-mcp"))
        .env("RUST_MAIL_HOME", data_home.path())
        .env("RUST_MAIL_TEST_CRASH", format!("Subject: {SUBJECT}\n\n{SECRET}"))
        .env("RUST_LOG", "trace")
        .output()
        .await
        .unwrap();
    let shows = |text: &str| [SUBJECT, SECRET].map(|mail| fixture::shows(text.as_bytes(), mail.as_bytes()));
    assert_eq!(shows(&String::from_utf8_lossy(&output.stderr)), [true; 2]);

    let reports: Vec<_> = std::fs::read_dir(data_home.path().join("crashes"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    let [report] = &reports[..] else {
        panic!("one report, not {reports:?}");
    };
    assert_eq!(report.extension(), Some("txt".as_ref()));
    let report = std::fs::read_to_string(report).unwrap();
    for expected in [
        concat!("merle-mcp ", env!("CARGO_PKG_VERSION"), "\n"),
        std::env::consts::OS,
        "panicked at crates/mcp/src/run.rs",
        "mail_mcp::run::run_default",
    ] {
        assert!(report.contains(expected), "no {expected:?} in {report}");
    }
    let log = std::fs::read_to_string(data_home.path().join("logs/merle.log")).unwrap();
    assert!(log.contains("merle-mcp ERROR"), "{log}");
    assert_eq!(
        (shows(&report), shows(&log)),
        ([false; 2], [false; 2]),
        "{report}{log}"
    );
}

/// The most the server's peak resident memory may reach for one send of 20 MB of attachments:
/// the request's base64 as read and as parsed, and one attachment decoded.
#[cfg(target_os = "linux")]
const TWENTY_MB_SEND_PEAK: u64 = 160 << 20;

/// The peak resident set of process `pid`, from `/proc`.
#[cfg(target_os = "linux")]
fn peak_rss(pid: u32) -> u64 {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
    let kib: u64 = status
        .lines()
        .find_map(|line| line.strip_prefix("VmHWM:"))
        .and_then(|value| value.trim().trim_end_matches("kB").trim().parse().ok())
        .unwrap();
    kib << 10
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_twenty_mb_send_keeps_the_servers_memory_bounded() {
    use base64::Engine as _;
    let data_home = TempDir::new().unwrap();
    store_with_encrypted_message(data_home.path(), false);
    let database = data_home.path().join("mail.db");
    let mut store = Store::open(&database, &TestKey.key().unwrap()).unwrap();
    let mut settings = store.settings().unwrap();
    settings.agents.send_with_approval = true;
    settings.agents.allow_recipient("bob@example.com", true);
    store.save_settings(&settings).unwrap();
    let mut child = spawn(data_home.path());
    let pid = child.id().unwrap();
    let io = (child.stdout.take().unwrap(), child.stdin.take().unwrap());
    let client = ().serve(io).await.unwrap();
    let pdf: Vec<u8> = b"%PDF-1.7\n"
        .iter()
        .copied()
        .chain(std::iter::repeat_n(b'x', 19_999_000))
        .collect();
    let arguments = serde_json::json!({
        "to": ["bob@example.com"],
        "subject": "Scans",
        "body": "Attached.",
        "attachments": [{
            "filename": "scans.pdf",
            "content_type": "application/pdf",
            "data_base64": base64::engine::general_purpose::STANDARD.encode(&pdf),
        }],
    });
    drop(pdf);
    let request =
        CallToolRequestParams::new("send_email").with_arguments(arguments.as_object().unwrap().clone());
    drop(arguments);
    let approve = async {
        loop {
            if let Some((send, _)) = store.pending_agent_send().unwrap() {
                store.decide_agent_send(send.id, true).unwrap();
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    };
    let asked = async { tokio::join!(client.call_tool(request), approve) };
    let (sent, ()) = tokio::time::timeout(std::time::Duration::from_secs(120), asked)
        .await
        .expect("the send was answered");
    let peak = peak_rss(pid);
    client.cancel().await.unwrap();
    println!("peak RSS of merle-mcp for a 20 MB send: {} MiB", peak >> 20);
    assert!(
        sent.unwrap().is_error != Some(true) && peak < TWENTY_MB_SEND_PEAK,
        "peak {} MiB",
        peak >> 20
    );
}

/// The most the server's peak resident memory may reach for a draft forwarding ten attachments
/// of 1.9 MB out of one 51 MB message of twenty: one attachment at a time, never the
/// source message whole. It peaked at 47 MiB.
#[cfg(target_os = "linux")]
const FORWARDING_DRAFT_PEAK: u64 = 60 << 20;

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_draft_forwarding_twenty_mb_keeps_the_servers_memory_bounded() {
    let data_home = TempDir::new().unwrap();
    store_with_encrypted_message(data_home.path(), false);
    let database = data_home.path().join("mail.db");
    let mut store = Store::open(&database, &TestKey.key().unwrap()).unwrap();
    let inbox = store.mailboxes(AccountId(1)).unwrap()[0].0;
    let summary = MessageSummary {
        uid: Uid::new(2).unwrap(),
        flags: Flags::default(),
        envelope: Envelope {
            from: vec![ada()],
            subject: Some("Scans".into()),
            message_id: Some("scans@example.com".into()),
            ..Envelope::default()
        },
        modseq: None,
    };
    let scans = store.add_messages(inbox, &[summary]).unwrap()[0];
    let identity = Identity {
        name: None,
        email: "ada@example.com".into(),
        reply_to: None,
        signature: String::new(),
    };
    let raw = build_message(&Draft {
        to: vec![ada()],
        subject: "Scans".into(),
        text: "Attached.".into(),
        attachments: (0..20)
            .map(|n| NewAttachment {
                name: format!("scan{n}.pdf"),
                content_type: "application/pdf".into(),
                data: b"%PDF-1.7\n"
                    .iter()
                    .copied()
                    .chain(std::iter::repeat_n(b'x', 1_900_000))
                    .collect(),
            })
            .collect(),
        ..Draft::new(&identity)
    });
    store.save_body(scans, &raw).unwrap();
    drop(raw);
    let mut settings = store.settings().unwrap();
    settings.agents.allow_recipient("bob@example.com", true);
    store.save_settings(&settings).unwrap();
    let mut child = spawn(data_home.path());
    let pid = child.id().unwrap();
    let io = (child.stdout.take().unwrap(), child.stdin.take().unwrap());
    let client = ().serve(io).await.unwrap();
    let attachments: Vec<_> = (0..20)
        .step_by(2)
        .map(|index| serde_json::json!({"from_message": scans.0, "index": index}))
        .collect();
    let arguments = serde_json::json!({
        "to": ["bob@example.com"],
        "subject": "Scans",
        "body": "All ten.",
        "attachments": attachments,
    });
    let request =
        CallToolRequestParams::new("create_draft").with_arguments(arguments.as_object().unwrap().clone());
    let saved = tokio::time::timeout(std::time::Duration::from_secs(120), client.call_tool(request))
        .await
        .expect("the draft was saved")
        .unwrap();
    let peak = peak_rss(pid);
    client.cancel().await.unwrap();
    println!(
        "peak RSS of merle-mcp for a draft forwarding 19 MB: {} MiB",
        peak >> 20
    );
    let queued = match store.next_action(AccountId(1)).unwrap().map(|next| next.action) {
        Some(engine::Action::AppendDraft { message, .. }) => mail_mime::parse(&message).attachments.len(),
        _ => 0,
    };
    assert!(
        saved.is_error != Some(true) && queued == 10 && peak < FORWARDING_DRAFT_PEAK,
        "peak {} MiB, {queued} attachments queued, {saved:?}",
        peak >> 20
    );
}
