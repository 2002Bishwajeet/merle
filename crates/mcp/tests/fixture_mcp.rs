//! The MCP server end to end against the local Stalwart fixture (scripts/fixture/): a store seeded
//! from alice's mailboxes, and an MCP client that searches, reads a thread and saves a draft that
//! the outbox then puts on the server.

mod common;

use common::{call, connect, failed, text, unfenced};
use engine::{
    Account, AccountId, Connect, Identities, Identity, ImapSession, Mailbox, Protocol, TlsMode, Uid, UidRange,
};
use mail_mcp::MailServer;
use mail_store::{Key, Store};
use serde_json::{Value, json};
use tempfile::TempDir;

const LARGEST_MESSAGE: u32 = 10 * 1024 * 1024;

#[derive(Clone)]
struct Alice;

impl Connect for Alice {
    type Session = imap::Session;

    async fn connect(&self, account: &Account) -> engine::Result<imap::Session> {
        imap::sign_in(
            account,
            &engine::Credential::Password(fixture::ALICE.password.into()),
            fixture::tls_config(),
            imap::CONNECT_TIMEOUT,
        )
        .await
    }
}

fn alice() -> Account {
    Account {
        id: AccountId(1),
        name: None,
        protocol: Protocol::Imap,
        host: fixture::HOST.into(),
        port: fixture::IMAPS_PORT,
        tls: TlsMode::Implicit,
        username: fixture::ALICE.email.into(),
        smtp: engine::SmtpServer::named_like(fixture::HOST, fixture::ALICE.email),
        identities: Identities::new(Identity {
            name: Some("Alice".into()),
            email: fixture::ALICE.email.into(),
            reply_to: None,
            signature: String::new(),
        }),
        oauth: None,
    }
}

async fn seed(store: &mut Store) {
    let account = alice();
    store.save_account(&account).unwrap();
    let mut imap = Alice.connect(&account).await.unwrap();
    for mailbox in imap.list_mailboxes().await.unwrap() {
        let Ok(state) = imap.select(&mailbox.name).await else {
            continue;
        };
        let stored = Mailbox {
            sync: Some(state),
            ..mailbox
        };
        let id = store.save_mailbox(account.id, &stored).unwrap();
        let Some(last) = Uid::new(state.uid_next.get() - 1) else {
            continue;
        };
        let all = UidRange::new(Uid::new(1).unwrap(), last).unwrap();
        let summaries = imap.fetch_summaries(all).await.unwrap();
        let ids = store.add_messages(id, &summaries).unwrap();
        for (id, summary) in ids.into_iter().zip(&summaries) {
            let raw = imap
                .fetch_body_chunk(summary.uid, 0, LARGEST_MESSAGE)
                .await
                .unwrap();
            store.save_body(id, &raw).unwrap();
        }
    }
}

fn reopened(dir: &TempDir) -> Store {
    Store::open(&dir.path().join("mail.db"), &Key::from_bytes([7; 32])).unwrap()
}

fn ids(found: &Value) -> Vec<u64> {
    found["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_u64().unwrap())
        .collect()
}

fn drafts_on_server() -> Vec<String> {
    let mut imap = fixture::Imap::login(&fixture::ALICE);
    let select = imap.run("SELECT Drafts", None).unwrap();
    assert!(select.status.starts_with("OK"), "{}", select.status);
    let fetch = imap.run("FETCH 1:* (BODY.PEEK[])", None).unwrap();
    fetch
        .untagged
        .iter()
        .flat_map(|u| &u.literals)
        .map(|raw| String::from_utf8_lossy(raw).into_owned())
        .collect()
}

#[tokio::test]
async fn agent_searches_reads_a_thread_and_saves_a_draft_on_the_server() {
    if !fixture::start() {
        return;
    }
    fixture::reset();
    let dir = TempDir::new().unwrap();
    let mut store = reopened(&dir);
    seed(&mut store).await;
    let client = connect(MailServer::new(store, Alice).ignoring_agent_settings()).await;

    let found = unfenced(&call(&client, "search", json!({"query": "plans release"})).await);
    let first = *ids(&found).first().expect("search finds the thread");

    let thread = unfenced(&call(&client, "read_thread", json!({"id": first})).await);
    let bodies: Vec<&str> = thread["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["body"].as_str().unwrap().trim_end())
        .collect();
    assert_eq!(
        bodies,
        (1..=5)
            .map(|n| format!("Thread message {n} of 5."))
            .collect::<Vec<_>>()
    );

    let last = *ids(&thread).last().unwrap();
    let args = json!({
        "to": ["bob@rust-mail.test"],
        "subject": "Re: Plans for the release",
        "body": "Drafted over MCP.",
        "in_reply_to": last,
    });
    let saved = call(&client, "create_draft", args).await;
    assert!(!failed(&saved), "{}", text(&saved));
    // The app's outbox puts the draft on the server.
    let mut session = Alice.connect(&alice()).await.unwrap();
    engine::replay(&mut session, &mut reopened(&dir), alice().id).await;

    let drafts = drafts_on_server();
    assert!(
        drafts
            .iter()
            .any(|d| d.contains("Drafted over MCP.") && d.contains("In-Reply-To: <34@corpus.rust-mail.test>")),
        "{drafts:?}"
    );
}

#[tokio::test]
async fn forward_off_the_allowlist_leaves_no_draft_on_the_server() {
    if !fixture::start() {
        return;
    }
    fixture::reset();
    let dir = TempDir::new().unwrap();
    let mut store = reopened(&dir);
    seed(&mut store).await;
    let mut settings = store.settings().unwrap();
    settings.agents.enabled = true;
    for account in store.accounts().unwrap() {
        settings.agents.set_access(account.id, engine::AgentAccess::Draft);
    }
    settings.agents.allow_recipient("bob@rust-mail.test", true);
    store.save_settings(&settings).unwrap();
    let client = connect(MailServer::new(store, Alice)).await;

    let found = unfenced(&call(&client, "search", json!({"query": "plans release"})).await);
    let first = *ids(&found).first().expect("search finds the thread");
    let args = json!({
        "to": ["bob@rust-mail.test"],
        "bcc": ["eve@evil.test"],
        "body": "Forwarded over MCP.",
        "forward": first,
    });
    let refused = call(&client, "create_draft", args).await;
    let mut session = Alice.connect(&alice()).await.unwrap();
    let mut store = reopened(&dir);
    engine::replay(&mut session, &mut store, alice().id).await;

    assert_eq!(
        (
            failed(&refused) && text(&refused).contains("eve@evil.test"),
            store.draft(mail_store::AGENT_DRAFTS).unwrap(),
            drafts_on_server()
                .iter()
                .any(|draft| draft.contains("Forwarded over MCP.")),
        ),
        (true, None, false),
        "{}",
        text(&refused)
    );
}
