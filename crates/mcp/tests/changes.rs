//! The tools agents change mail with, against a temporary store and a fake IMAP server.

mod common;

use std::path::PathBuf;

use common::{Client, call, connect, connect_over_http, failed, text};
use engine::testing::{FakeServer, FakeSession};
use engine::{
    Account, AccountId, AgentAccess, AgentTool, Agents, Connect, Flags, Identities, Identity, ImapSession,
    MailboxRole, MessageSummary, Protocol, TlsMode,
};
use mail_mcp::MailServer;
use mail_store::{AGENT_CHANGES_PER_MINUTE, Key, Store};
use rmcp::model::CallToolResult;
use serde_json::{Value, json};
use tempfile::TempDir;

const ADA: AccountId = AccountId(1);
const POP: AccountId = AccountId(2);
const KEY: [u8; 32] = [0x42; 32];

#[derive(Clone)]
struct Fake(FakeServer);

impl Connect for Fake {
    type Session = FakeSession;

    async fn connect(&self, _: &Account) -> engine::Result<FakeSession> {
        let mut session = self.0.session();
        session.login("ada", "secret").await?;
        Ok(session)
    }
}

/// A mail server that can't be reached.
#[derive(Clone)]
struct Offline;

impl Connect for Offline {
    type Session = FakeSession;

    async fn connect(&self, _: &Account) -> engine::Result<FakeSession> {
        Err(engine::Error::Network("offline".into()))
    }
}

fn account(id: AccountId, protocol: Protocol) -> Account {
    Account {
        id,
        name: None,
        protocol,
        host: "imap.example.com".into(),
        port: 993,
        tls: TlsMode::Implicit,
        username: "ada".into(),
        smtp: engine::SmtpServer::named_like("imap.example.com", "ada"),
        identities: Identities::new(Identity {
            name: Some("Ada".into()),
            email: "ada@example.com".into(),
            reply_to: None,
            signature: String::new(),
        }),
        oauth: None,
    }
}

fn raw(subject: &str, message_id: Option<&str>) -> Vec<u8> {
    let id = message_id.map_or_else(String::new, |id| format!("Message-ID: <{id}>\r\n"));
    format!("From: bob@example.com\r\nTo: ada@example.com\r\nSubject: {subject}\r\n{id}\r\nHello.\r\n")
        .into_bytes()
}

struct Setup {
    _dir: TempDir,
    path: PathBuf,
    imap: FakeServer,
}

/// Ada's IMAP account, synced: three messages in INBOX, and an Archive, Projects, Private, Junk
/// and Trash mailbox.
async fn setup() -> Setup {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("mail.db");
    let imap = FakeServer::new("ada", "secret");
    for (name, role) in [
        ("Archived", Some(MailboxRole::Archive)),
        ("Projects", None),
        ("Private", None),
        ("Junk", Some(MailboxRole::Junk)),
        ("Trash", Some(MailboxRole::Trash)),
    ] {
        imap.add_mailbox(name, role);
    }
    for n in 1..=3 {
        imap.deliver(
            "INBOX",
            &raw(&format!("Message {n}"), Some(&format!("m{n}@example.com"))),
        )
        .unwrap();
    }
    let setup = Setup {
        _dir: dir,
        path,
        imap,
    };
    setup.store().save_account(&account(ADA, Protocol::Imap)).unwrap();
    setup.sync().await;
    setup
}

fn reason(result: &CallToolResult) -> String {
    assert!(failed(result), "{}", text(result));
    let refused: Value = serde_json::from_str(text(result)).unwrap();
    refused["refused"].as_str().unwrap().to_owned()
}

fn change(result: &CallToolResult) -> u64 {
    assert!(!failed(result), "{}", text(result));
    serde_json::from_str::<Value>(text(result)).unwrap()["change"]
        .as_u64()
        .unwrap()
}

impl Setup {
    fn store(&self) -> Store {
        Store::open(&self.path, &Key::from_bytes(KEY)).unwrap()
    }

    async fn session(&self) -> FakeSession {
        Fake(self.imap.clone())
            .connect(&account(ADA, Protocol::Imap))
            .await
            .unwrap()
    }

    async fn sync(&self) {
        let mut session = self.session().await;
        engine::sync_account(&mut session, &mut self.store(), ADA, |_| {})
            .await
            .unwrap();
    }

    /// Makes `change` to what agents may do, as the app's Settings do while a server runs.
    fn change_agents(&self, change: impl FnOnce(&mut Agents)) {
        self.store()
            .change_settings(|settings| change(&mut settings.agents))
            .unwrap();
    }

    /// A server following the settings, with agents on, every account open to read and `change` made to what
    /// they may do.
    fn server_with(&self, change: impl FnOnce(&mut Agents)) -> MailServer<Fake> {
        let accounts = self.store().accounts().unwrap();
        self.change_agents(|agents| {
            agents.enabled = true;
            for account in accounts {
                agents.set_access(account.id, AgentAccess::Read);
            }
            change(agents);
        });
        MailServer::new(self.store(), Fake(self.imap.clone()))
    }

    /// A server that lets agents use `tools` on Ada's account.
    fn allowing(&self, tools: &[AgentTool]) -> MailServer<Fake> {
        self.server_with(|agents| {
            for &tool in tools {
                agents.allow_tool(ADA, tool, true);
            }
        })
    }

    /// Makes the queued actions on the server, as the app's worker does.
    async fn replay(&self) {
        let mut session = self.session().await;
        let replay = engine::replay(&mut session, &mut self.store(), ADA).await;
        assert!(
            replay.refused.is_empty() && replay.stopped.is_none(),
            "{replay:?}"
        );
    }

    /// The stored ids of the messages in `mailbox` of `account`, by UID.
    fn ids_in(&self, account: AccountId, mailbox: &str) -> Vec<u64> {
        let store = self.store();
        let (id, _) = store
            .mailboxes(account)
            .unwrap()
            .into_iter()
            .find(|(_, m)| m.name == mailbox)
            .unwrap();
        store
            .uids(id)
            .unwrap()
            .into_iter()
            .map(|uid| store.message_at(id, uid).unwrap().unwrap().id.0)
            .collect()
    }

    fn ids(&self) -> Vec<u64> {
        self.ids_in(ADA, "INBOX")
    }

    /// The mailbox message `id` is in, as the store shows it.
    fn mailbox_of(&self, id: u64) -> String {
        let store = self.store();
        let message = store.message(engine::MessageId(id)).unwrap().unwrap();
        store
            .mailboxes(ADA)
            .unwrap()
            .into_iter()
            .find(|(mailbox, _)| *mailbox == message.mailbox)
            .unwrap()
            .1
            .name
    }

    fn flags_of(&self, id: u64) -> Flags {
        self.store()
            .message(engine::MessageId(id))
            .unwrap()
            .unwrap()
            .flags
    }

    /// What `mailbox` holds on the server.
    async fn on_server(&self, mailbox: &str) -> Vec<MessageSummary> {
        let mut session = self.session().await;
        session.select(mailbox).await.unwrap();
        let uids = session.list_uids().await.unwrap();
        if uids.is_empty() {
            return Vec::new();
        }
        session.fetch_summaries_of(&uids).await.unwrap()
    }

    async fn subjects_on_server(&self, mailbox: &str) -> Vec<String> {
        self.on_server(mailbox)
            .await
            .into_iter()
            .map(|m| m.envelope.subject.unwrap_or_default())
            .collect()
    }

    fn queued(&self) -> bool {
        self.store().next_action(ADA).unwrap().is_some()
    }
}

#[tokio::test]
async fn mark_read_and_mark_unread_reach_the_server_on_replay() {
    let setup = setup().await;
    let client = connect(setup.allowing(&[AgentTool::MarkRead, AgentTool::MarkUnread])).await;
    let ids = setup.ids();
    change(&call(&client, "mark_read", json!({"ids": [ids[0], ids[1]]})).await);
    setup.replay().await;
    let read: Vec<bool> = setup
        .on_server("INBOX")
        .await
        .iter()
        .map(|m| m.flags.seen)
        .collect();
    change(&call(&client, "mark_unread", json!({"ids": [ids[0]]})).await);
    setup.replay().await;
    let unread: Vec<bool> = setup
        .on_server("INBOX")
        .await
        .iter()
        .map(|m| m.flags.seen)
        .collect();
    assert_eq!(
        (read, unread),
        (vec![true, true, false], vec![false, true, false])
    );
}

#[tokio::test]
async fn flag_and_unflag_reach_the_server_on_replay() {
    let setup = setup().await;
    let client = connect(setup.allowing(&[AgentTool::Flag, AgentTool::Unflag])).await;
    let ids = setup.ids();
    change(&call(&client, "flag", json!({"ids": [ids[1], ids[2]]})).await);
    setup.replay().await;
    let flagged: Vec<bool> = setup
        .on_server("INBOX")
        .await
        .iter()
        .map(|m| m.flags.flagged)
        .collect();
    change(&call(&client, "unflag", json!({"ids": [ids[2]]})).await);
    setup.replay().await;
    let unflagged: Vec<bool> = setup
        .on_server("INBOX")
        .await
        .iter()
        .map(|m| m.flags.flagged)
        .collect();
    assert_eq!(
        (flagged, unflagged),
        (vec![false, true, true], vec![false, true, false])
    );
}

#[tokio::test]
async fn add_and_remove_keyword_reach_the_server_on_replay() {
    let setup = setup().await;
    let client = connect(setup.allowing(&[AgentTool::AddKeyword, AgentTool::RemoveKeyword])).await;
    let ids = setup.ids();
    let tag = |ids: Vec<u64>| json!({"ids": ids, "keyword": "Receipts"});
    change(&call(&client, "add_keyword", tag(vec![ids[0], ids[1]])).await);
    setup.replay().await;
    let added: Vec<Vec<String>> = setup
        .on_server("INBOX")
        .await
        .into_iter()
        .map(|m| m.flags.keywords)
        .collect();
    change(&call(&client, "remove_keyword", tag(vec![ids[0]])).await);
    setup.replay().await;
    let removed: Vec<Vec<String>> = setup
        .on_server("INBOX")
        .await
        .into_iter()
        .map(|m| m.flags.keywords)
        .collect();
    let receipts = || vec!["Receipts".to_owned()];
    assert_eq!(
        (added, removed),
        (
            vec![receipts(), receipts(), Vec::new()],
            vec![Vec::new(), receipts(), Vec::new()]
        )
    );
}

#[tokio::test]
async fn move_files_messages_in_another_mailbox_on_the_server() {
    let setup = setup().await;
    let client = connect(setup.allowing(&[AgentTool::Move])).await;
    let ids = setup.ids();
    change(&call(&client, "move", json!({"ids": [ids[0]], "to": "Projects"})).await);
    setup.replay().await;
    assert_eq!(
        (
            setup.subjects_on_server("Projects").await,
            setup.subjects_on_server("INBOX").await
        ),
        (
            vec!["Message 1".to_owned()],
            vec!["Message 2".to_owned(), "Message 3".to_owned()]
        )
    );
}

#[tokio::test]
async fn move_to_archive_files_messages_in_the_accounts_archive_mailbox() {
    let setup = setup().await;
    let client = connect(setup.allowing(&[AgentTool::Move])).await;
    let ids = setup.ids();
    change(&call(&client, "move", json!({"ids": [ids[1], ids[2]], "to": "archive"})).await);
    setup.replay().await;
    assert_eq!(
        setup.subjects_on_server("Archived").await,
        ["Message 2", "Message 3"]
    );
}

#[tokio::test]
async fn more_than_50_ids_are_refused() {
    let setup = setup().await;
    let client = connect(setup.allowing(&[AgentTool::MarkRead])).await;
    let mut ids: Vec<u64> = (1000..1050).collect();
    ids.push(setup.ids()[0]);
    let refused = call(&client, "mark_read", json!({ "ids": ids })).await;
    assert_eq!(
        (reason(&refused), setup.queued()),
        ("too_many_messages".to_owned(), false)
    );
}

#[tokio::test]
async fn changes_are_queued_and_shown_locally_while_offline() {
    let setup = setup().await;
    setup.allowing(&[AgentTool::MarkRead, AgentTool::Move]);
    let client = connect(MailServer::new(setup.store(), Offline)).await;
    let ids = setup.ids();
    change(&call(&client, "mark_read", json!({"ids": [ids[0]]})).await);
    change(&call(&client, "move", json!({"ids": [ids[1]], "to": "Projects"})).await);
    assert_eq!(
        (
            setup.flags_of(ids[0]).seen,
            setup.mailbox_of(ids[1]),
            setup.queued(),
            setup.on_server("INBOX").await.iter().any(|m| m.flags.seen)
        ),
        (true, "Projects".to_owned(), true, false)
    );
}

/// A POP3 account with one message in its local Inbox, and its id.
fn pop3_message(setup: &Setup) -> u64 {
    let mut store = setup.store();
    store
        .save_account(&account(
            POP,
            Protocol::Pop3 {
                delete_after_days: None,
            },
        ))
        .unwrap();
    store
        .append_local(
            POP,
            MailboxRole::Inbox,
            &raw("Local", Some("l1@example.com")),
            Flags::default(),
        )
        .unwrap();
    setup.ids_in(POP, "INBOX")[0]
}

#[tokio::test]
async fn changes_of_a_pop3_account_change_only_the_local_copy() {
    let setup = setup().await;
    let id = pop3_message(&setup);
    let client = connect(setup.server_with(|agents| {
        agents.allow_tool(POP, AgentTool::MarkRead, true);
        agents.allow_tool(POP, AgentTool::Move, true);
    }))
    .await;
    change(&call(&client, "mark_read", json!({"ids": [id]})).await);
    change(&call(&client, "move", json!({"ids": [id], "to": "archive"})).await);
    assert_eq!(
        (
            setup.flags_of(id).seen,
            setup.ids_in(POP, "Archive"),
            setup.store().next_action(POP).unwrap()
        ),
        (true, vec![id], None)
    );
}

const CHANGE_TOOLS: [&str; 8] = [
    "mark_read",
    "mark_unread",
    "flag",
    "unflag",
    "move",
    "add_keyword",
    "remove_keyword",
    "trash",
];

#[tokio::test]
async fn change_tools_are_off_by_default_and_refused_with_a_typed_reason() {
    let setup = setup().await;
    let server = setup.server_with(|_| {});
    let client = connect(server).await;
    let listed: Vec<String> = client
        .list_all_tools()
        .await
        .unwrap()
        .into_iter()
        .map(|tool| tool.name.into_owned())
        .collect();
    let id = setup.ids()[0];
    let mut reasons = Vec::new();
    for tool in CHANGE_TOOLS {
        let args = match tool {
            "add_keyword" | "remove_keyword" => json!({"ids": [id], "keyword": "Receipts"}),
            "move" => json!({"ids": [id], "to": "Projects"}),
            _ => json!({ "ids": [id] }),
        };
        reasons.push(reason(&call(&client, tool, args).await));
    }
    assert_eq!(
        (
            listed
                .iter()
                .any(|tool| CHANGE_TOOLS.contains(&tool.as_str()) || tool == "undo_action"),
            reasons,
            setup.queued()
        ),
        (false, vec!["tool_off".to_owned(); 8], false)
    );
}

/// Which of the tools a level opens `account` allows: reading its message `id`, a draft to an
/// address on the allowlist and one to nobody, revising and discarding its draft `draft`, asking to
/// send, and marking the message read.
async fn accepted(setup: &Setup, client: &Client, account: AccountId, id: u64, draft: u64) -> [bool; 7] {
    let message = |to: &[&str]| json!({"account": account.0, "to": to, "subject": "Hi", "body": "Hi"});
    let sending = async {
        let asked = call(client, "send_email", message(&["bob@example.com"]));
        tokio::pin!(asked);
        loop {
            tokio::select! {
                answer = &mut asked => return !failed(&answer),
                () = tokio::time::sleep(std::time::Duration::from_millis(10)) => {
                    let mut store = setup.store();
                    if let Some((pending, _)) = store.pending_agent_send().unwrap() {
                        store.decide_agent_send(pending.id, true).unwrap();
                    }
                }
            }
        }
    };
    [
        !failed(&call(client, "read_message", json!({ "id": id })).await),
        !failed(&call(client, "create_draft", message(&["bob@example.com"])).await),
        !failed(&call(client, "create_draft", message(&[])).await),
        !failed(
            &call(
                client,
                "revise_draft",
                json!({"draft": draft, "subject": "Hello"}),
            )
            .await,
        ),
        !failed(&call(client, "discard_draft", json!({ "draft": draft })).await),
        sending.await,
        !failed(&call(client, "mark_read", json!({ "ids": [id] })).await),
    ]
}

/// The agent's draft in `account`, made through `client`.
async fn drafted(client: &Client, account: AccountId) -> u64 {
    let args = json!({"account": account.0, "to": ["bob@example.com"], "subject": "Hi", "body": "Hi"});
    let made = call(client, "create_draft", args).await;
    assert!(!failed(&made), "{}", text(&made));
    serde_json::from_str::<Value>(text(&made)).unwrap()["draft"]
        .as_u64()
        .unwrap()
}

/// Over the pipe on both accounts, and over HTTP, where sending is not offered (#664), on one.
#[tokio::test]
async fn each_level_allows_its_tools_on_its_own_account_only() {
    let expected = |access: AgentAccess, sends: bool| {
        let (read, draft) = (access >= AgentAccess::Read, access >= AgentAccess::Draft);
        let send = access == AgentAccess::Send && sends;
        [read, draft, false, draft, draft, send, read]
    };
    let neighbours = [AgentAccess::Nothing, AgentAccess::Send];
    let levels = AgentAccess::ALL.iter();
    let pairs = levels.flat_map(|&probed| neighbours.map(|other| (probed, other)));
    for (probed, other) in pairs {
        for (account, neighbour, http) in [(ADA, POP, false), (POP, ADA, false), (ADA, POP, true)] {
            let setup = setup().await;
            let local = pop3_message(&setup);
            let id = if account == ADA { setup.ids()[0] } else { local };
            let server = setup.server_with(|agents| {
                agents.allow_recipient("bob@example.com", true);
                agents.set_access(account, AgentAccess::Draft);
            });
            let client = match http {
                true => connect_over_http(server).await,
                false => connect(server).await,
            };
            let draft = drafted(&client, account).await;
            setup.change_agents(|agents| {
                for (account, access) in [(account, probed), (neighbour, other)] {
                    agents.set_access(account, access);
                    agents.allow_tool(account, AgentTool::MarkRead, true);
                }
            });
            assert_eq!(
                accepted(&setup, &client, account, id, draft).await,
                expected(probed, !http),
                "account {account:?} at {probed:?}, the other at {other:?}, over HTTP: {http}"
            );
        }
    }
}

async fn listed(client: &Client) -> Vec<String> {
    let tools = client.list_all_tools().await.unwrap();
    tools.into_iter().map(|tool| tool.name.into_owned()).collect()
}

#[tokio::test]
async fn only_tools_an_account_allows_are_listed() {
    const READING: [&str; 5] = [
        "list_mailboxes",
        "read_attachment",
        "read_message",
        "read_thread",
        "search",
    ];
    const DRAFTING: [&str; 3] = ["create_draft", "discard_draft", "revise_draft"];
    let setup = setup().await;
    pop3_message(&setup);
    let client = connect(setup.server_with(|_| {})).await;
    let mut tools = Vec::new();
    for (ada, pop) in [
        (AgentAccess::Nothing, AgentAccess::Nothing),
        (AgentAccess::Nothing, AgentAccess::Read),
        (AgentAccess::Draft, AgentAccess::Read),
        (AgentAccess::Draft, AgentAccess::Send),
    ] {
        setup.change_agents(|agents| {
            agents.set_access(ADA, ada);
            agents.set_access(POP, pop);
        });
        let mut names = listed(&client).await;
        names.sort();
        tools.push(names);
    }
    setup.change_agents(|agents| agents.enabled = false);
    tools.push(listed(&client).await);
    let expected = |parts: &[&[&str]]| {
        let mut names: Vec<String> = parts.concat().into_iter().map(str::to_owned).collect();
        names.sort();
        names
    };
    assert_eq!(
        tools,
        [
            expected(&[]),
            expected(&[&READING]),
            expected(&[&READING, &DRAFTING]),
            expected(&[&READING, &DRAFTING, &["send_email"]]),
            expected(&[])
        ]
    );
}

#[tokio::test]
async fn a_lowered_level_applies_to_the_next_call() {
    let setup = setup().await;
    let client = connect(setup.server_with(|agents| {
        agents.allow_recipient("bob@example.com", true);
        agents.set_access(ADA, AgentAccess::Draft);
        agents.allow_tool(ADA, AgentTool::MarkRead, true);
    }))
    .await;
    let id = setup.ids()[0];
    let mut answers = Vec::new();
    for access in [AgentAccess::Draft, AgentAccess::Read, AgentAccess::Nothing] {
        setup.change_agents(|agents| agents.set_access(ADA, access));
        let draft = json!({"to": ["bob@example.com"], "subject": "Hi", "body": "Hi"});
        answers.push([
            !failed(&call(&client, "read_message", json!({ "id": id })).await),
            !failed(&call(&client, "create_draft", draft).await),
            !failed(&call(&client, "mark_read", json!({ "ids": [id] })).await),
        ]);
    }
    assert_eq!(
        answers,
        [[true, true, true], [true, false, false], [false, false, false]]
    );
}

#[tokio::test]
async fn the_server_threat_model_names_the_boundary_of_every_tool() {
    let setup = setup().await;
    let server = setup.server_with(|agents| {
        agents.set_access(ADA, AgentAccess::Send);
        for &tool in AgentTool::ALL {
            agents.allow_tool(ADA, tool, true);
        }
    });
    let mut named: Vec<&str> = include_str!("../../../docs/SECURITY-SERVER.md")
        .lines()
        .filter(|line| line.starts_with("| `"))
        .filter_map(|line| line.split('|').nth(1))
        .flat_map(|tools| tools.split('`').skip(1).step_by(2))
        .collect();
    let offered = connect(server).await.list_all_tools().await.unwrap();
    let mut offered: Vec<&str> = offered.iter().map(|tool| tool.name.as_ref()).collect();
    named.sort_unstable();
    offered.sort_unstable();
    // Only a server with a page to approve on has it: remote/approval.rs.
    named.retain(|tool| *tool != "send_status");
    assert_eq!(named, offered);
}

#[tokio::test]
async fn a_tool_switched_on_for_one_account_is_refused_for_another() {
    let setup = setup().await;
    let local = pop3_message(&setup);
    let client = connect(setup.allowing(&[AgentTool::MarkRead])).await;
    let ada = setup.ids()[0];
    let refused = call(&client, "mark_read", json!({"ids": [ada, local]})).await;
    let listed = client.list_all_tools().await.unwrap();
    assert_eq!(
        (
            reason(&refused),
            setup.flags_of(ada).seen,
            setup.flags_of(local).seen,
            listed.iter().any(|tool| tool.name == "mark_read"),
            listed.iter().any(|tool| tool.name == "flag")
        ),
        ("tool_off".to_owned(), false, false, true, false)
    );
}

#[tokio::test]
async fn changes_over_the_per_minute_limit_are_refused_with_when_to_retry() {
    let setup = setup().await;
    let client = connect(setup.allowing(&[AgentTool::MarkRead])).await;
    let id = setup.ids()[0];
    for _ in 0..AGENT_CHANGES_PER_MINUTE {
        change(&call(&client, "mark_read", json!({"ids": [id]})).await);
    }
    let refused = call(&client, "mark_read", json!({"ids": [id]})).await;
    let why: Value = serde_json::from_str(text(&refused)).unwrap();
    let wait = why["retry_after_seconds"].as_u64().unwrap();
    assert_eq!(
        (
            reason(&refused),
            (1..=60).contains(&wait),
            why["retry_at"].is_string()
        ),
        ("rate_limited".to_owned(), true, true)
    );
}

#[tokio::test]
async fn every_change_is_logged_with_its_state_before_and_after() {
    let setup = setup().await;
    let client = connect(setup.allowing(&[AgentTool::AddKeyword, AgentTool::Move])).await;
    let ids = setup.ids();
    change(
        &call(
            &client,
            "add_keyword",
            json!({"ids": [ids[0]], "keyword": "Receipts"}),
        )
        .await,
    );
    change(&call(&client, "move", json!({"ids": [ids[1]], "to": "Projects"})).await);
    let log = setup.store().agent_changes(10).unwrap();
    let parse = |text: &str| serde_json::from_str::<Value>(text).unwrap();
    let (moved, tagged) = (&log[0], &log[1]);
    assert_eq!(
        (
            tagged.tool.as_str(),
            parse(&tagged.before)[0]["keywords"].clone(),
            parse(&tagged.after)[0]["keywords"].clone(),
            moved.tool.as_str(),
            parse(&moved.before)[0]["mailbox"].clone(),
            parse(&moved.after)[0]["mailbox"].clone()
        ),
        (
            "add_keyword",
            json!([]),
            json!(["Receipts"]),
            "move",
            json!("INBOX"),
            json!("Projects")
        )
    );
}

#[tokio::test]
async fn undo_action_takes_back_flags_on_the_server() {
    let setup = setup().await;
    let client = connect(setup.allowing(&[AgentTool::MarkRead])).await;
    let ids = setup.ids();
    let made = change(&call(&client, "mark_read", json!({"ids": [ids[0]]})).await);
    setup.replay().await;
    let undone = call(&client, "undo_action", json!({ "change": made })).await;
    setup.replay().await;
    let waiting = change(&call(&client, "mark_read", json!({"ids": [ids[1]]})).await);
    call(&client, "undo_action", json!({ "change": waiting })).await;
    assert_eq!(
        (
            failed(&undone),
            setup.on_server("INBOX").await.iter().any(|m| m.flags.seen),
            setup.flags_of(ids[0]).seen,
            setup.flags_of(ids[1]).seen,
            setup.queued()
        ),
        (false, false, false, false, false)
    );
}

#[tokio::test]
async fn undo_action_takes_back_keywords() {
    let setup = setup().await;
    let client = connect(setup.allowing(&[AgentTool::AddKeyword])).await;
    let ids = setup.ids();
    let made = change(
        &call(
            &client,
            "add_keyword",
            json!({"ids": [ids[0]], "keyword": "Receipts"}),
        )
        .await,
    );
    setup.replay().await;
    let undone = call(&client, "undo_action", json!({ "change": made })).await;
    setup.replay().await;
    assert_eq!(
        (
            failed(&undone),
            setup.on_server("INBOX").await[0].flags.keywords.clone(),
            setup.flags_of(ids[0]).keywords
        ),
        (false, Vec::<String>::new(), Vec::<String>::new())
    );
}

#[tokio::test]
async fn undo_action_moves_messages_back_after_the_server_moved_them() {
    let setup = setup().await;
    let client = connect(setup.allowing(&[AgentTool::Move])).await;
    let ids = setup.ids();
    let made = change(&call(&client, "move", json!({"ids": [ids[0]], "to": "Projects"})).await);
    setup.replay().await;
    let undone = call(&client, "undo_action", json!({ "change": made })).await;
    setup.replay().await;
    assert_eq!(
        (
            failed(&undone),
            setup.subjects_on_server("INBOX").await.len(),
            setup.subjects_on_server("Projects").await.len()
        ),
        (false, 3, 0)
    );
}

#[tokio::test]
async fn undo_action_says_when_a_move_cannot_be_undone() {
    let setup = setup().await;
    setup.imap.deliver("INBOX", &raw("No Message-ID", None)).unwrap();
    setup.sync().await;
    let client = connect(setup.allowing(&[AgentTool::Move])).await;
    let anonymous = setup.ids()[3];
    let made = change(&call(&client, "move", json!({"ids": [anonymous], "to": "Projects"})).await);
    setup.replay().await;
    let refused = call(&client, "undo_action", json!({ "change": made })).await;
    assert_eq!(
        (
            reason(&refused),
            setup.store().agent_changes(1).unwrap()[0].undone_at,
            setup.queued()
        ),
        ("cannot_undo".to_owned(), None, false)
    );
}

#[tokio::test]
async fn undo_action_is_refused_once_the_user_switched_the_tool_off_or_hid_the_mail() {
    let revoked: [fn(&mut Agents); 5] = [
        |agents| agents.allow_tool(ADA, AgentTool::Move, false),
        |agents| agents.enabled = false,
        |agents| agents.set_access(ADA, AgentAccess::Nothing),
        |agents| agents.show_mailbox(ADA, "INBOX", false),
        |agents| agents.show_mailbox(ADA, "Projects", false),
    ];
    let mut refusals = Vec::new();
    for revoke in revoked {
        let setup = setup().await;
        let client = connect(setup.allowing(&[AgentTool::Move])).await;
        let made = change(
            &call(
                &client,
                "move",
                json!({"ids": [setup.ids()[0]], "to": "Projects"}),
            )
            .await,
        );
        setup.replay().await;
        setup.change_agents(revoke);
        let undone = call(&client, "undo_action", json!({ "change": made })).await;
        refusals.push((
            reason(&undone),
            setup.store().agent_changes(1).unwrap()[0].undone_at,
            setup.queued(),
        ));
    }
    let refused = |reason: &str| (reason.to_owned(), None, false);
    assert_eq!(
        refusals,
        [
            refused("tool_off"),
            refused("agents_off"),
            refused("tool_off"),
            refused("tool_off"),
            refused("tool_off")
        ]
    );
}

#[tokio::test]
async fn undo_action_needs_only_the_tool_that_made_the_change() {
    let setup = setup().await;
    let client = connect(setup.allowing(&[AgentTool::Flag, AgentTool::Move])).await;
    let ids = setup.ids();
    let flagged = change(&call(&client, "flag", json!({"ids": [ids[0]]})).await);
    let moved = change(&call(&client, "move", json!({"ids": [ids[1]], "to": "Projects"})).await);
    setup.replay().await;
    setup.change_agents(|agents| agents.allow_tool(ADA, AgentTool::Move, false));
    let unflagged = call(&client, "undo_action", json!({ "change": flagged })).await;
    let moved_back = call(&client, "undo_action", json!({ "change": moved })).await;
    assert_eq!(
        (
            failed(&unflagged),
            setup.flags_of(ids[0]).flagged,
            reason(&moved_back)
        ),
        (false, false, "tool_off".to_owned())
    );
}

#[tokio::test]
async fn undo_action_takes_back_a_change_only_once() {
    let setup = setup().await;
    let client = connect(setup.allowing(&[AgentTool::Flag])).await;
    let made = change(&call(&client, "flag", json!({"ids": [setup.ids()[0]]})).await);
    let first = call(&client, "undo_action", json!({ "change": made })).await;
    let again = call(&client, "undo_action", json!({ "change": made })).await;
    let unknown = call(&client, "undo_action", json!({ "change": made + 1 })).await;
    assert_eq!(
        (failed(&first), reason(&again), reason(&unknown)),
        (false, "already_undone".to_owned(), "no_such_change".to_owned())
    );
}

#[tokio::test]
async fn trash_moves_to_trash_and_undo_action_brings_messages_back() {
    let setup = setup().await;
    let client = connect(setup.allowing(&[AgentTool::Trash])).await;
    let ids = setup.ids();
    let made = change(&call(&client, "trash", json!({"ids": [ids[0]]})).await);
    setup.replay().await;
    let trashed = setup.subjects_on_server("Trash").await;
    let undone = call(&client, "undo_action", json!({ "change": made })).await;
    setup.replay().await;
    assert_eq!(
        (
            trashed,
            failed(&undone),
            setup.subjects_on_server("Trash").await.len(),
            setup.subjects_on_server("INBOX").await.len()
        ),
        (vec!["Message 1".to_owned()], false, 0, 3)
    );
}

#[tokio::test]
async fn trash_files_mail_where_agents_do_not_see_it_and_move_never_does() {
    let setup = setup().await;
    let tools = [AgentTool::Move, AgentTool::Trash];
    let client = connect(setup.allowing(&tools)).await;
    let ids = setup.ids();
    let trashed = call(&client, "trash", json!({"ids": [ids[0]]})).await;
    let read = call(&client, "read_message", json!({"id": ids[0]})).await;
    let found = call(&client, "search", json!({"query": ""})).await;
    let to_trash = json!({"ids": [ids[1]], "to": "Trash"});
    let hidden = call(&client, "move", to_trash.clone()).await;
    let shown = setup.server_with(|agents| agents.show_mailbox(ADA, "Trash", true));
    let visible = call(&connect(shown).await, "move", to_trash).await;
    assert_eq!(
        (failed(&trashed), setup.mailbox_of(ids[0]), failed(&read)),
        (false, "Trash".to_owned(), true)
    );
    assert_eq!(
        ["Message 1", "Message 2"].map(|subject| text(&found).contains(subject)),
        [false, true]
    );
    assert_eq!(
        (reason(&hidden), reason(&visible), setup.mailbox_of(ids[1])),
        (
            "no_visible_mailbox".to_owned(),
            "use_trash".to_owned(),
            "INBOX".to_owned()
        )
    );
}

#[tokio::test]
async fn trash_never_deletes_a_message_already_in_trash() {
    let setup = setup().await;
    setup
        .imap
        .deliver("Trash", &raw("Old", Some("t1@example.com")))
        .unwrap();
    setup.sync().await;
    let client = connect(setup.server_with(|agents| {
        agents.show_mailbox(ADA, "Trash", true);
        agents.allow_tool(ADA, AgentTool::Trash, true);
    }))
    .await;
    let old = setup.ids_in(ADA, "Trash")[0];
    let trashed = call(&client, "trash", json!({ "ids": [old] })).await;
    setup.replay().await;
    let on_server = setup.on_server("Trash").await;
    assert_eq!(
        (
            failed(&trashed),
            on_server.len(),
            on_server.iter().any(|m| m.flags.deleted),
            setup.ids_in(ADA, "Trash")
        ),
        (false, 1, false, vec![old])
    );
}

#[tokio::test]
async fn moves_into_junk_are_refused() {
    let setup = setup().await;
    let id = setup.ids()[0];
    let to_junk = json!({"ids": [id], "to": "Junk"});
    let hidden = call(
        &connect(setup.allowing(&[AgentTool::Move])).await,
        "move",
        to_junk.clone(),
    )
    .await;
    let shown = setup.server_with(|agents| {
        agents.show_mailbox(ADA, "Junk", true);
        agents.allow_tool(ADA, AgentTool::Move, true);
    });
    let visible = call(&connect(shown).await, "move", to_junk).await;
    assert_eq!(
        (reason(&hidden), reason(&visible), setup.queued()),
        ("no_visible_mailbox".to_owned(), "junk".to_owned(), false)
    );
}

#[tokio::test]
async fn moves_into_a_junk_mailbox_without_a_role_are_refused() {
    let setup = setup().await;
    setup.imap.add_mailbox("junk", None);
    setup.sync().await;
    let to_junk = json!({"ids": [setup.ids()[0]], "to": "junk"});
    let hidden = call(
        &connect(setup.allowing(&[AgentTool::Move])).await,
        "move",
        to_junk.clone(),
    )
    .await;
    let shown = setup.server_with(|agents| {
        agents.show_mailbox(ADA, "junk", true);
        agents.allow_tool(ADA, AgentTool::Move, true);
    });
    let visible = call(&connect(shown).await, "move", to_junk).await;
    assert_eq!(
        (reason(&hidden), reason(&visible), setup.queued()),
        ("no_visible_mailbox".to_owned(), "junk".to_owned(), false)
    );
}

#[tokio::test]
async fn second_junk_and_trash_folders_are_hidden_and_take_no_moves() {
    let setup = setup().await;
    setup.imap.add_mailbox("Spam", Some(MailboxRole::Junk));
    setup.imap.add_mailbox("Deleted Items", Some(MailboxRole::Trash));
    for (folder, id) in [("Spam", "s@example.com"), ("Deleted Items", "d@example.com")] {
        setup.imap.deliver(folder, &raw("Pills", Some(id))).unwrap();
    }
    setup.sync().await;
    let stored = setup.store().mailboxes(ADA).unwrap();
    let roles = ["Junk", "Spam", "Trash", "Deleted Items"].map(|name| {
        let (_, mailbox) = stored.iter().find(|(_, m)| m.name == name).unwrap();
        mailbox.role
    });
    let agent = connect(setup.allowing(&[AgentTool::Move])).await;
    let listed = text(&call(&agent, "list_mailboxes", json!({})).await).to_owned();
    let listed = ["Junk", "Spam", "Trash", "Deleted Items"].map(|name| listed.contains(name));
    let found = text(&call(&agent, "search", json!({"query": "pills"})).await).contains("Pills");
    let spam = setup.ids_in(ADA, "Spam")[0];
    let read = failed(&call(&agent, "read_message", json!({"id": spam})).await);
    let shown = connect(setup.server_with(|agents| {
        agents.show_mailbox(ADA, "Spam", true);
        agents.show_mailbox(ADA, "Deleted Items", true);
    }))
    .await;
    let id = setup.ids()[0];
    let to_spam = call(&shown, "move", json!({"ids": [id], "to": "Spam"})).await;
    let to_deleted = call(&shown, "move", json!({"ids": [id], "to": "Deleted Items"})).await;
    assert_eq!(
        roles,
        [Some(MailboxRole::Junk), None, Some(MailboxRole::Trash), None]
    );
    assert_eq!((listed, found, read), ([false; 4], false, true));
    assert_eq!(
        (reason(&to_spam), reason(&to_deleted), setup.queued()),
        ("junk".to_owned(), "use_trash".to_owned(), false)
    );
}

#[tokio::test]
async fn nothing_is_moved_into_sent_where_it_would_count_as_the_users_own() {
    let setup = setup().await;
    for name in ["Sent", "Sent Messages"] {
        setup.imap.add_mailbox(name, Some(MailboxRole::Sent));
    }
    setup.sync().await;
    let client = connect(setup.allowing(&[AgentTool::Move])).await;
    let ids = setup.ids();
    for name in ["Sent", "Sent Messages"] {
        let moved = call(&client, "move", json!({"ids": [ids[0]], "to": name})).await;
        assert_eq!(
            (reason(&moved), setup.queued()),
            ("sent".to_owned(), false),
            "{name}"
        );
    }
}

#[tokio::test]
async fn system_flags_are_refused_as_keywords() {
    let setup = setup().await;
    let client = connect(setup.allowing(&[AgentTool::AddKeyword, AgentTool::RemoveKeyword])).await;
    let id = setup.ids()[0];
    let mut reasons = Vec::new();
    for (tool, keyword) in [
        ("add_keyword", "\\Deleted"),
        ("add_keyword", "\\Seen"),
        ("remove_keyword", "\\Flagged"),
        ("add_keyword", "$Junk"),
        ("remove_keyword", "$rm-promotions"),
        ("add_keyword", "two words"),
    ] {
        reasons.push(reason(
            &call(&client, tool, json!({"ids": [id], "keyword": keyword})).await,
        ));
    }
    assert_eq!(
        (reasons, setup.queued()),
        (
            vec![
                "system_flag".to_owned(),
                "system_flag".to_owned(),
                "system_flag".to_owned(),
                "reserved_keyword".to_owned(),
                "reserved_keyword".to_owned(),
                "bad_keyword".to_owned()
            ],
            false
        )
    );
}

#[tokio::test]
async fn a_move_to_a_hidden_mailbox_is_refused() {
    let setup = setup().await;
    let client = connect(setup.server_with(|agents| {
        agents.show_mailbox(ADA, "Private", false);
        agents.allow_tool(ADA, AgentTool::Move, true);
    }))
    .await;
    let id = setup.ids()[0];
    let hidden = call(&client, "move", json!({"ids": [id], "to": "Private"})).await;
    let missing = call(&client, "move", json!({"ids": [id], "to": "Nowhere"})).await;
    assert_eq!(
        (reason(&hidden), reason(&missing), setup.queued()),
        (
            "no_visible_mailbox".to_owned(),
            "no_visible_mailbox".to_owned(),
            false
        )
    );
}
