//! The `merle-mcp` binary  against a temporary store.

use std::path::Path;
use std::process::Stdio;

use engine::{
    Account, AccountId, Address, AgentTool, Envelope, Flags, Identities, Identity, Mailbox, MailboxRole,
    MessageSummary, TlsMode, Uid,
};
use mail_mime::Draft;
use mail_pgp::{Fingerprint, Protection, SecretKeyStore, generate_key, protect};
use mail_store::{KeySource, Store, TestKey};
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
        sync: None,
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
    let mut child = spawn(data_home);
    let io = (child.stdout.take().unwrap(), child.stdin.take().unwrap());
    let client = ().serve(io).await.unwrap();
    let result = client
        .call_tool(
            CallToolRequestParams::new("read_message")
                .with_arguments(serde_json::json!({"id": 1}).as_object().unwrap().clone()),
        )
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
async fn agent_tools_are_switched_per_account_from_the_command_line() {
    let data_home = TempDir::new().unwrap();
    store_with_encrypted_message(data_home.path(), false);
    let on = merle_mcp(data_home.path(), &["tools", "on", "1", "mark_read", "move"]).await;
    let off = merle_mcp(data_home.path(), &["tools", "off", "1", "move"]).await;
    let unknown = merle_mcp(data_home.path(), &["tools", "on", "1", "delete"]).await;
    let agents = Store::open(&data_home.path().join("mail.db"), &TestKey.key().unwrap())
        .unwrap()
        .settings()
        .unwrap()
        .agents;
    assert_eq!(
        (
            String::from_utf8_lossy(&on.stdout).into_owned(),
            String::from_utf8_lossy(&off.stdout).into_owned(),
            unknown.status.success(),
            agents.allows_tool(AccountId(1), AgentTool::MarkRead),
            agents.allows_tool(AccountId(1), AgentTool::Move)
        ),
        (
            "1\tada@example.com\tmark_read move\n".to_owned(),
            "1\tada@example.com\tmark_read\n".to_owned(),
            false,
            true,
            false
        )
    );
}
