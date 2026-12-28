//! The HTTP endpoint against docs/SECURITY-SERVER.md: who gets in, for what, and how much of it.

mod common;

use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime};

use common::{all_scopes, call, failed, join, listen, listen_with, text, token_key};
use engine::testing::{FakeServer, FakeSession};
use engine::{
    Account, AccountAccess, AccountId, Address, AgentAccess, AgentTool, Agents, Connect, Envelope, Flags,
    Identities, Identity, ImapSession, Mailbox, MessageSummary, Protocol, TlsMode, Uid,
};
use mail_mcp::{HttpEndpoint, MailServer, Times};
use mail_store::{Key, Store};
use rmcp::RoleClient;
use rmcp::model::{ClientCapabilities, ClientConfig, Implementation};
use rmcp::service::RunningService;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::{TcpSocket, TcpStream};
use tokio::task::JoinSet;
use tokio::time::{Instant, sleep, timeout};

const PATIENCE: Duration = Duration::from_secs(20);
const SECRET: &str = "The launch code is 1234";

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

/// A mail server that never answers.
#[derive(Clone)]
struct Hangs;

impl Connect for Hangs {
    type Session = FakeSession;

    async fn connect(&self, _: &Account) -> engine::Result<FakeSession> {
        std::future::pending().await
    }
}

struct Setup {
    _directory: TempDir,
    path: PathBuf,
    made: AtomicU32,
}

fn address(email: &str) -> Address {
    Address {
        name: None,
        email: email.into(),
    }
}

/// A store with one message whose subject is [`SECRET`], where agents may use every tool that changes mail.
fn setup() -> Setup {
    let directory = TempDir::new().unwrap();
    let setup = Setup {
        path: directory.path().join("mail.db"),
        _directory: directory,
        made: AtomicU32::new(0),
    };
    let mut store = setup.store();
    let identity = Identity {
        name: None,
        email: "ada@example.com".into(),
        reply_to: None,
        signature: String::new(),
    };
    let account = Account {
        id: AccountId(1),
        name: None,
        protocol: Protocol::Imap,
        host: "imap.example.com".into(),
        port: 993,
        tls: TlsMode::Implicit,
        username: "ada".into(),
        smtp: engine::SmtpServer::named_like("imap.example.com", "ada"),
        identities: Identities::new(identity),
        oauth: None,
    };
    store.save_account(&account).unwrap();
    let inbox = Mailbox {
        name: "INBOX".into(),
        delimiter: Some('/'),
        role: Some(engine::MailboxRole::Inbox),
        spare_role: None,
        sync: None,
    };
    let inbox = store.save_mailbox(AccountId(1), &inbox).unwrap();
    let message = MessageSummary {
        uid: Uid::new(1).unwrap(),
        flags: Flags::default(),
        envelope: Envelope {
            from: vec![address("bob@example.com")],
            to: vec![address("ada@example.com")],
            subject: Some(SECRET.into()),
            message_id: Some("1@example.com".into()),
            ..Envelope::default()
        },
        modseq: None,
    };
    store.add_messages(inbox, &[message]).unwrap();
    store
        .change_settings(|settings| {
            settings.agents = Agents {
                enabled: true,
                accounts: vec![AccountAccess {
                    account: AccountId(1),
                    access: AgentAccess::Send,
                }],
                recipients: vec!["bob@example.com".into()],
                tools: AgentTool::ALL
                    .iter()
                    .map(|&tool| engine::ToolAccess {
                        account: AccountId(1),
                        tool,
                    })
                    .collect(),
                ..settings.agents.clone()
            }
        })
        .unwrap();
    setup
}

impl Setup {
    fn store(&self) -> Store {
        Store::open(&self.path, &Key::from_bytes([0x42; 32])).unwrap()
    }

    fn server(&self) -> MailServer<Fake> {
        MailServer::new(self.store(), Fake(FakeServer::new("ada", "secret")))
    }

    async fn listen(&self) -> SocketAddr {
        listen(self.server()).await
    }

    /// A new grant for `scopes`, and its token.
    fn token(&self, scopes: &[&str]) -> (u64, String) {
        let label = format!("agent {}", self.made.fetch_add(1, Ordering::SeqCst));
        let now = std::time::SystemTime::now();
        let made = self.store().create_local_token(&label, scopes, &token_key(), now);
        let (id, token) = made.unwrap();
        (id, token.expose().to_owned())
    }

    fn revoke(&self, grant: u64) {
        let now = std::time::SystemTime::now();
        assert!(self.store().revoke_grant(grant, now).unwrap());
    }

    fn logged_calls(&self) -> usize {
        self.store().agent_log(1000).unwrap().len()
    }
}

struct Reply {
    status: u16,
    head: String,
    body: String,
}

impl Reply {
    fn read(answer: &[u8]) -> Reply {
        let answer = String::from_utf8_lossy(answer).into_owned();
        let (head, body) = answer.split_once("\r\n\r\n").unwrap_or((&answer, ""));
        let status = head.split(' ').nth(1).and_then(|status| status.parse().ok());
        Reply {
            status: status.unwrap_or_else(|| panic!("no answer: {answer:?}")),
            head: head.to_lowercase(),
            body: body.to_owned(),
        }
    }

    fn header(&self, name: &str) -> Option<&str> {
        let mut lines = self.head.lines();
        lines.find_map(|line| line.strip_prefix(name)?.strip_prefix(": "))
    }
}

/// Sends `request` as it is and reads the whole answer.
async fn send(address: SocketAddr, request: &[u8]) -> Reply {
    let mut stream = TcpStream::connect(address).await.unwrap();
    stream.write_all(request).await.unwrap();
    read(stream).await
}

async fn read(mut stream: TcpStream) -> Reply {
    let mut answer = Vec::new();
    timeout(PATIENCE, stream.read_to_end(&mut answer))
        .await
        .unwrap()
        .unwrap();
    Reply::read(&answer)
}

/// A request with `headers`, one on each line.
fn request(method: &str, address: SocketAddr, headers: &str, body: &str) -> Vec<u8> {
    let headers: String = headers
        .lines()
        .map(|line| format!("{}\r\n", line.trim()))
        .collect();
    let host = if headers.to_lowercase().contains("host:") {
        String::new()
    } else {
        format!("Host: {address}\r\n")
    };
    format!(
        "{method} /mcp HTTP/1.1\r\n{host}Accept: application/json, text/event-stream\r\n\
         Content-Type: application/json\r\n{headers}Content-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

fn searching() -> String {
    let search = json!({"name": "search", "arguments": {"query": "launch"}});
    json!({"jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": search}).to_string()
}

fn bearer(token: &str) -> String {
    format!("Authorization: Bearer {token}")
}

/// Opens a session of an older protocol revision, and returns its id or what was answered instead.
async fn open_session(address: SocketAddr, token: &str) -> Result<String, Reply> {
    let hello = json!({
        "jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "old", "version": "1"},
        },
    });
    let answer = send(
        address,
        &request("POST", address, &bearer(token), &hello.to_string()),
    )
    .await;
    let Some(id) = answer.header("mcp-session-id").map(str::to_owned) else {
        return Err(answer);
    };
    let ready = json!({"jsonrpc": "2.0", "method": "notifications/initialized"}).to_string();
    let accepted = send(
        address,
        &request("POST", address, &in_session(token, &id), &ready),
    )
    .await;
    assert_eq!(accepted.status, 202, "{}", accepted.body);
    Ok(id)
}

fn in_session(token: &str, session: &str) -> String {
    format!(
        "{}\nMcp-Session-Id: {session}\nMCP-Protocol-Version: 2025-06-18",
        bearer(token)
    )
}

async fn connect(address: SocketAddr, token: &str) -> RunningService<RoleClient, ClientConfig> {
    let agent = Implementation::new("agent", "1");
    join(
        address,
        token,
        ClientConfig::new(ClientCapabilities::default(), agent),
    )
    .await
}

async fn tools(client: &RunningService<RoleClient, ClientConfig>) -> Vec<String> {
    let tools = client.list_all_tools().await.unwrap();
    tools.into_iter().map(|tool| tool.name.into_owned()).collect()
}

#[tokio::test]
async fn the_endpoint_answers_on_loopback_only() {
    let setup = setup();
    let here = setup.listen().await;
    assert_eq!(here.ip(), Ipv4Addr::LOCALHOST);
    let elsewhere = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).unwrap();
    // Sends nothing: it only asks which of the machine's own addresses would.
    if elsewhere.connect((Ipv4Addr::new(192, 0, 2, 1), 9)).is_ok() {
        let own = elsewhere.local_addr().unwrap().ip();
        assert!(own.is_loopback() || TcpStream::connect((own, here.port())).await.is_err());
    }
    let port = here.port().try_into().unwrap();
    let taken = HttpEndpoint::bind(setup.server(), token_key(), port).await;
    assert!(taken.is_err());
}

#[tokio::test]
async fn a_request_through_a_gateway_is_refused() {
    let setup = setup();
    let here = setup.listen().await;
    let (_, token) = setup.token(&["read"]);
    for header in [
        "Forwarded: for=192.0.2.1",
        "X-Forwarded-For: 192.0.2.1",
        "x-forwarded-host: mail.example.com",
        "X-Forwarded-Proto: https",
        "X-Real-IP: 192.0.2.1",
        "Via: 1.1 gateway",
        "Tailscale-User-Login: ada@example.com",
    ] {
        let headers = format!("{}\n{header}", bearer(&token));
        let answer = send(here, &request("POST", here, &headers, &searching())).await;
        assert_eq!(answer.status, 403, "{header}");
        assert!(!answer.body.contains(SECRET));
    }
    assert_eq!(setup.logged_calls(), 0);
}

#[tokio::test]
async fn a_token_of_the_other_kind_is_refused() {
    let setup = setup();
    let here = setup.listen().await;
    let (_, token) = setup.token(&["read"]);
    let other = token.replace("merle_local_", "merle_access_");
    let answer = send(here, &request("POST", here, &bearer(&other), &searching())).await;
    assert_eq!(answer.status, 401);
}

#[tokio::test]
async fn a_request_without_a_valid_token_gets_401_and_no_tool_output() {
    let setup = setup();
    let here = setup.listen().await;
    let (_, token) = setup.token(&["read"]);
    let (_, other) = setup.token(&["read"]);
    let wrong = [
        String::new(),
        "Authorization:".into(),
        bearer(""),
        bearer(&token[..token.len() - 1]),
        format!("Authorization: Basic {token}"),
        format!("Authorization: {token}"),
        format!("{}\n{}", bearer(&token), bearer(&other)),
        format!("X-Api-Key: {token}"),
    ];
    for headers in wrong {
        let answer = send(here, &request("POST", here, &headers, &searching())).await;
        assert_eq!(answer.status, 401, "{headers}");
        assert!(answer.header("www-authenticate").unwrap().starts_with("bearer"));
        assert!(!answer.body.contains(SECRET) && !answer.body.contains("search"));
        assert!(!answer.head.contains("access-control-"));
    }
    let query = format!("POST /mcp?access_token={token} HTTP/1.1\r\nHost: {here}\r\n\r\n");
    assert_eq!(send(here, query.as_bytes()).await.status, 401);
    assert_eq!(setup.logged_calls(), 0);

    let answer = send(here, &request("POST", here, &bearer(&token), &searching())).await;
    assert_eq!(answer.header("cache-control"), Some("no-store"));
    assert!(answer.status != 401 && !answer.head.contains("access-control-"));
    let client = connect(here, &token).await;
    assert!(text(&call(&client, "search", json!({"query": "launch"})).await).contains(SECRET));
}

#[tokio::test]
async fn a_revoked_token_is_refused_at_once_and_its_streams_end() {
    let setup = setup();
    let here = setup.listen().await;
    let ((revoked, gone), (_, kept)) = (setup.token(&["read"]), setup.token(&["read"]));
    let mut streams = Vec::new();
    for token in [&gone, &kept] {
        let session = open_session(here, token)
            .await
            .map_err(|answer| answer.body)
            .unwrap();
        let mut stream = TcpStream::connect(here).await.unwrap();
        let listening = request("GET", here, &in_session(token, &session), "");
        stream.write_all(&listening).await.unwrap();
        let mut start = [0; 12];
        stream.read_exact(&mut start).await.unwrap();
        assert_eq!(&start, b"HTTP/1.1 200");
        streams.push(stream);
    }
    setup.revoke(revoked);
    let refused = send(here, &request("POST", here, &bearer(&gone), &searching())).await;
    assert_eq!(refused.status, 401);

    let mut kept_open = streams.pop().unwrap();
    read_rest(streams.pop().unwrap()).await;
    let mut rest = Vec::new();
    let ended = timeout(Duration::from_millis(500), kept_open.read_to_end(&mut rest)).await;
    assert!(ended.is_err(), "the other token's stream stays open");
}

async fn read_rest(mut stream: TcpStream) {
    let mut rest = Vec::new();
    let ended = timeout(PATIENCE, stream.read_to_end(&mut rest)).await;
    ended.expect("the stream ends").ok();
}

#[tokio::test]
async fn a_foreign_origin_or_host_is_refused() {
    let setup = setup();
    let here = setup.listen().await;
    let (_, token) = setup.token(&["read"]);
    let port = here.port();
    let status = async |header: String| {
        let headers = format!("{}\n{header}", bearer(&token));
        send(here, &request("POST", here, &headers, &searching()))
            .await
            .status
    };
    for origin in [
        "https://evil.example",
        "null",
        "http://localhost",
        &format!("http://{here}"),
    ] {
        assert_eq!(status(format!("Origin: {origin}")).await, 403, "{origin}");
    }
    for host in [
        format!("evil.example:{port}"),
        "127.0.0.1:1".into(),
        "127.0.0.1".into(),
        format!("127.0.0.1.evil.example:{port}"),
        format!("0.0.0.0:{port}"),
        String::new(),
        format!("127.0.0.1:{port}\nHost: evil.example:{port}"),
    ] {
        let refused = status(format!("Host: {host}")).await;
        assert!([400, 421].contains(&refused), "{host}: {refused}");
    }
    let named = format!("POST http://evil.example/mcp HTTP/1.1\r\nHost: {here}\r\n");
    let named = format!("{named}{}\r\nContent-Length: 0\r\n\r\n", bearer(&token));
    assert_eq!(send(here, named.as_bytes()).await.status, 421);
    let allowed = status(format!("Host: LocalHost:{port}")).await;
    assert!(![403, 421].contains(&allowed), "{allowed}");
}

#[tokio::test]
async fn a_body_over_the_limit_is_refused() {
    const LIMIT: usize = 32 << 20;
    let setup = setup();
    let here = setup.listen().await;
    let (_, token) = setup.token(&["read"]);
    let head = format!("POST /mcp HTTP/1.1\r\nHost: {here}\r\n{}\r\n", bearer(&token));
    let announced = format!("{head}Content-Length: {}\r\n\r\n", LIMIT + 1);
    assert_eq!(send(here, announced.as_bytes()).await.status, 413);

    let mut chunked = format!("{head}Transfer-Encoding: chunked\r\n\r\n{:x}\r\n", LIMIT + 1).into_bytes();
    chunked.resize(chunked.len() + LIMIT + 1, b' ');
    let stream = TcpStream::connect(here).await.unwrap();
    let (mut reading, mut writing) = stream.into_split();
    let sending = tokio::spawn(async move { writing.write_all(&chunked).await.map(|()| writing) });
    let mut answer = Vec::new();
    timeout(PATIENCE, reading.read_to_end(&mut answer))
        .await
        .unwrap()
        .ok();
    assert_eq!(Reply::read(&answer).status, 413);
    sending.abort();
}

#[tokio::test]
async fn a_malformed_request_gets_a_4xx() {
    let setup = setup();
    let here = setup.listen().await;
    let (_, token) = setup.token(&["read"]);
    let auth = bearer(&token);
    let deep = format!("{}{}", "[".repeat(100_000), "]".repeat(100_000));
    for body in [
        "",
        "{",
        "[]",
        "null",
        "\"search\"",
        "{\"jsonrpc\":\"2.0\"}",
        &deep,
    ] {
        let answer = send(here, &request("POST", here, &auth, body)).await;
        assert!(
            (400..500).contains(&answer.status),
            "{:.40}: {}",
            body,
            answer.status
        );
    }
    for method in ["PUT", "OPTIONS", "GET", "DELETE"] {
        let answer = send(here, &request(method, here, &auth, "")).await;
        assert!((400..500).contains(&answer.status), "{method}: {}", answer.status);
    }
    let elsewhere = format!("POST /other HTTP/1.1\r\nHost: {here}\r\n{auth}\r\n\r\n");
    assert_eq!(send(here, elsewhere.as_bytes()).await.status, 404);
    let long = format!("{auth}\nX-Long: {}", "a".repeat(64 << 10));
    assert_eq!(send(here, &request("POST", here, &long, "")).await.status, 431);
    assert_eq!(send(here, b"nonsense\r\n\r\n").await.status, 400);
}

#[tokio::test]
async fn repeated_failures_are_slowed_and_locked_out_but_a_valid_token_works() {
    let setup = setup();
    let here = setup.listen().await;
    let (_, token) = setup.token(&["read"]);
    let mut statuses = Vec::new();
    let mut last = None;
    for _ in 0..20 {
        let wrong = bearer("merle_local_wrong");
        let answer = send(here, &request("POST", here, &wrong, &searching())).await;
        statuses.push(answer.status);
        last = Some(answer);
    }
    assert_eq!(statuses, [[401; 10], [429; 10]].concat());
    let retry_after = last.unwrap().header("retry-after").unwrap().parse::<u64>();
    assert_eq!(retry_after, Ok(60 * 60));
    let missing = send(here, &request("POST", here, "", &searching())).await;
    assert_eq!(missing.status, 401, "a request without a token is no guess");

    let client = connect(here, &token).await;
    assert!(!failed(
        &call(&client, "search", json!({"query": "launch"})).await
    ));

    let started = Instant::now();
    loop {
        let log = setup.store().client_log(9).unwrap();
        if let Some(line) = log.first() {
            assert_eq!(
                (&*line.action, &*line.outcome, &*line.source, log.len()),
                ("mcp.request", "refused", "127.0.0.1", 1)
            );
            break;
        }
        assert!(started.elapsed() < PATIENCE, "the refusals are logged");
        sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn connections_without_a_token_can_not_keep_an_agent_out() {
    let setup = setup();
    let here = setup.listen().await;
    let (_, token) = setup.token(&["read"]);
    let mut strangers = Vec::new();
    for host in 1..=10 {
        for _ in 0..4 {
            let socket = TcpSocket::new_v4().unwrap();
            let source = Ipv4Addr::new(127, 0, 0, host);
            if socket.bind((source, 0).into()).is_ok() {
                strangers.push(socket.connect(here).await.unwrap());
            }
        }
    }
    let client = connect(here, &token).await;
    assert!(!failed(
        &call(&client, "search", json!({"query": "launch"})).await
    ));
    let oldest = read_rest(strangers.remove(0));
    oldest.await;
}

/// The agent connects last, so nothing displaces it: only a queue to be accepted would hold it up.
#[tokio::test]
async fn perf_a_flood_of_connections_without_a_token_does_not_hold_up_an_agent() {
    let setup = setup();
    let here = setup.listen().await;
    let (_, token) = setup.token(&["read"]);
    let mut strangers = Vec::new();
    for _ in 0..400 {
        strangers.push(TcpStream::connect(here).await.unwrap());
    }
    let answered = async {
        let client = connect(here, &token).await;
        call(&client, "search", json!({"query": "launch"})).await
    };
    let found = timeout(Duration::from_secs(2), answered).await;
    assert!(!failed(&found.expect("an answer in 2 s")));
}

#[tokio::test]
async fn a_connection_that_never_finishes_its_headers_is_closed() {
    let setup = setup();
    let times = Times {
        headers: Duration::from_millis(200),
        ..Times::default()
    };
    let here = listen_with(setup.server(), times).await;
    for sent in ["", "POST /mcp HTTP/1.1\r\nHost: "] {
        let mut stream = TcpStream::connect(here).await.unwrap();
        stream.write_all(sent.as_bytes()).await.unwrap();
        read_rest(stream).await;
    }
}

#[tokio::test]
async fn an_open_event_stream_gets_comment_lines() {
    let setup = setup();
    let times = Times {
        stream_comment: Duration::from_millis(100),
        ..Times::default()
    };
    let here = listen_with(setup.server(), times).await;
    let (_, token) = setup.token(&["read"]);
    let session = open_session(here, &token)
        .await
        .map_err(|answer| answer.body)
        .unwrap();
    let stream = TcpStream::connect(here).await.unwrap();
    let mut stream = BufReader::new(stream);
    let listening = request("GET", here, &in_session(&token, &session), "");
    stream.write_all(&listening).await.unwrap();
    let mut lines = stream.lines();
    let comments = async {
        for _ in 0..2 {
            while !lines.next_line().await.unwrap().unwrap().starts_with(':') {}
        }
    };
    timeout(PATIENCE, comments).await.expect("two comment lines");
}

#[tokio::test]
async fn a_third_large_body_waits_for_one_of_two() {
    const LARGE: usize = (1 << 20) + 1;
    let setup = setup();
    let here = setup.listen().await;
    let (_, token) = setup.token(&["read"]);
    let mut held = Vec::new();
    for _ in 0..2 {
        let mut stream = TcpStream::connect(here).await.unwrap();
        let whole = request("POST", here, &bearer(&token), &" ".repeat(LARGE + 1));
        stream.write_all(&whole[..whole.len() - 1]).await.unwrap();
        held.push(stream);
    }
    let third = request("POST", here, &bearer(&token), &" ".repeat(LARGE));
    let started = Instant::now();
    // It is answered as long as the server has not read the other two so far.
    while timeout(Duration::from_secs(1), send(here, &third)).await.is_ok() {
        assert!(started.elapsed() < PATIENCE, "a third large body never waits");
    }
    let small = request("POST", here, &bearer(&token), "{");
    assert!((400..500).contains(&send(here, &small).await.status));
    held.pop();
    let answer = timeout(PATIENCE, send(here, &third)).await;
    assert!((400..500).contains(&answer.expect("its turn comes").status));
}

#[tokio::test]
async fn delete_ends_a_session_and_another_token_cannot_use_it() {
    let setup = setup();
    let here = setup.listen().await;
    let ((_, owner), (_, other)) = (setup.token(&["read"]), setup.token(&["read"]));
    let session = open_session(here, &owner)
        .await
        .map_err(|answer| answer.body)
        .unwrap();
    let ask = async |method: &str, token: &str, body: &str| {
        send(here, &request(method, here, &in_session(token, &session), body)).await
    };
    for method in ["POST", "GET", "DELETE"] {
        let body = if method == "POST" {
            searching()
        } else {
            String::new()
        };
        let answer = ask(method, &other, &body).await;
        assert_eq!(answer.status, 404, "{method}");
        assert!(!answer.body.contains(SECRET));
    }
    let without = format!("Mcp-Session-Id: {session}");
    assert_eq!(
        send(here, &request("POST", here, &without, &searching()))
            .await
            .status,
        401
    );

    let answer = ask("POST", &owner, &searching()).await;
    assert!(
        answer.status == 200 && answer.body.contains(SECRET),
        "{}",
        answer.body
    );
    assert!((200..300).contains(&ask("DELETE", &owner, "").await.status));
    assert_eq!(ask("POST", &owner, &searching()).await.status, 404);
}

#[tokio::test]
async fn a_session_keeps_no_answer_it_has_sent() {
    let setup = setup();
    let here = setup.listen().await;
    let (_, token) = setup.token(&["read"]);
    let session = open_session(here, &token)
        .await
        .map_err(|answer| answer.body)
        .unwrap();
    let headers = in_session(&token, &session);
    let answer = send(here, &request("POST", here, &headers, &searching())).await;
    let events: Vec<&str> = answer
        .body
        .lines()
        .filter_map(|line| line.strip_prefix("id: "))
        .collect();
    let first = events.first().expect("the answer's events have ids");
    let again = format!("{headers}\nLast-Event-ID: {first}");
    let mut stream = TcpStream::connect(here).await.unwrap();
    stream.write_all(&request("GET", here, &again, "")).await.unwrap();
    let mut replayed = Vec::new();
    timeout(Duration::from_secs(1), stream.read_to_end(&mut replayed))
        .await
        .ok();
    assert!(!String::from_utf8_lossy(&replayed).contains(SECRET));
}

#[tokio::test]
async fn an_idle_session_expires() {
    let setup = setup();
    let times = Times {
        session_idle: Duration::from_millis(300),
        ..Times::default()
    };
    let here = listen_with(setup.server(), times).await;
    let (_, token) = setup.token(&["read"]);
    let session = open_session(here, &token)
        .await
        .map_err(|answer| answer.body)
        .unwrap();
    let late = request("POST", here, &in_session(&token, &session), &searching());
    // Asking keeps the session, so each wait is longer than the last.
    let mut idle = Duration::from_millis(400);
    loop {
        sleep(idle).await;
        let status = send(here, &late).await.status;
        if status == 404 {
            break;
        }
        assert!(status == 200 && idle < PATIENCE, "{status} after {idle:?}");
        idle *= 2;
    }
}

#[tokio::test]
async fn at_most_32_sessions_exist() {
    let setup = setup();
    let here = setup.listen().await;
    let (_, token) = setup.token(&["read"]);
    let mut sessions = Vec::new();
    let refused = loop {
        match open_session(here, &token).await {
            Ok(session) => sessions.push(session),
            Err(refused) => break refused,
        }
        assert!(sessions.len() <= 32);
    };
    assert_eq!((sessions.len(), refused.status), (32, 503));
    assert!(refused.header("retry-after").is_some());
    let end = request("DELETE", here, &in_session(&token, &sessions[0]), "");
    send(here, &end).await;
    assert!(open_session(here, &token).await.is_ok());
}

#[tokio::test]
async fn sending_is_neither_listed_nor_accepted_without_a_page_to_approve_on() {
    let setup = setup();
    let here = setup.listen().await;
    let scopes = [all_scopes(), vec!["send"]].concat();
    let (_, token) = setup.token(&scopes);
    let client = connect(here, &token).await;
    let listed = tools(&client).await;
    assert!(!listed.iter().any(|tool| tool.starts_with("send_")), "{listed:?}");
    let instructions = client.peer_info().and_then(|server| server.instructions.clone());
    assert!(!instructions.unwrap().contains("send_email"));
    let args = json!({"to": ["bob@example.com"], "subject": "Lunch?", "body": "Noon?"});
    assert!(failed(&call(&client, "send_email", args).await));
    assert!(failed(&call(&client, "send_status", json!({ "send": 1 })).await));
    let store = setup.store();
    let queued = store.waiting_sends(std::time::SystemTime::now()).unwrap();
    assert!(queued.is_empty() && store.pending_agent_send().unwrap().is_none());
}

#[tokio::test]
async fn a_tool_outside_the_scopes_is_neither_listed_nor_accepted() {
    let setup = setup();
    let here = setup.listen().await;
    let reads = [
        "list_mailboxes",
        "read_attachment",
        "read_message",
        "read_thread",
        "search",
    ];
    let every = [
        &reads[..],
        &["create_draft", "discard_draft", "revise_draft"],
        &all_scopes()[2..],
    ]
    .concat();
    for (scopes, opened) in [
        (vec!["read"], reads.to_vec()),
        (
            vec!["draft"],
            vec!["create_draft", "discard_draft", "revise_draft"],
        ),
        (vec!["read", "mark_read"], [&reads[..], &["mark_read"]].concat()),
        (all_scopes(), every),
    ] {
        let (_, token) = setup.token(&scopes);
        let client = connect(here, &token).await;
        let (mut listed, mut opened) = (tools(&client).await, opened);
        listed.sort_unstable();
        opened.sort_unstable();
        assert_eq!(listed, opened, "{scopes:?}");
    }
    let (_, token) = setup.token(&["read"]);
    let client = connect(here, &token).await;
    let draft = json!({"to": ["bob@example.com"], "subject": "Lunch?", "body": "Noon?"});
    for (tool, args) in [
        ("create_draft", draft),
        ("discard_draft", json!({"draft": 1})),
        ("mark_read", json!({"ids": [1]})),
        ("trash", json!({"ids": [1]})),
        ("undo_action", json!({"change": 1})),
    ] {
        let refused = call(&client, tool, args).await;
        assert!(failed(&refused) && text(&refused).contains("token"), "{tool}");
    }
    assert!(setup.store().agent_changes(9).unwrap().is_empty());
}

#[tokio::test]
async fn an_account_closed_to_agents_is_closed_to_every_token() {
    let setup = setup();
    let here = setup.listen().await;
    let (_, token) = setup.token(&all_scopes());
    let client = connect(here, &token).await;
    let search = json!({"query": "launch"});
    assert!(text(&call(&client, "search", search.clone()).await).contains(SECRET));
    setup
        .store()
        .change_settings(|settings| settings.agents.set_access(AccountId(1), AgentAccess::Nothing))
        .unwrap();
    assert!(!text(&call(&client, "search", search).await).contains(SECRET));
    assert!(!text(&call(&client, "list_mailboxes", json!({})).await).contains("INBOX"));
    let draft = json!({"to": ["bob@example.com"], "subject": "Lunch?", "body": "Noon?"});
    for (tool, args) in [
        ("read_message", json!({"id": 1})),
        ("create_draft", draft),
        ("mark_read", json!({"ids": [1]})),
    ] {
        let refused = call(&client, tool, args).await;
        assert!(failed(&refused) && !text(&refused).contains(SECRET), "{tool}");
    }
    assert!(setup.store().agent_changes(9).unwrap().is_empty());
}

#[tokio::test]
async fn the_log_names_the_client_and_the_token() {
    let setup = setup();
    let here = setup.listen().await;
    let (id, token) = setup.token(&["read"]);
    let client = connect(here, &token).await;
    call(&client, "search", json!({"query": "launch"})).await;
    let logged = setup.store().agent_log(1).unwrap().remove(0);
    let grant = logged.grant.unwrap();
    assert_eq!(
        (logged.client.as_deref(), grant.id, &*grant.label),
        (Some("agent"), id, "agent 0")
    );
    let used = setup.store().grants(SystemTime::now()).unwrap()[0].last_used_at;
    assert!(used.is_some());
}

/// Clients of a server have threads of their own, as here.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn calls_still_running_count_toward_the_limit_of_their_token() {
    let setup = setup();
    let here = listen(MailServer::new(setup.store(), Hangs)).await;
    let ((_, busy), (_, other)) = (setup.token(&["read"]), setup.token(&["read"]));
    let (busy, other) = (Arc::new(connect(here, &busy).await), connect(here, &other).await);
    let mut calls = JoinSet::new();
    for _ in 0..62 {
        let client = Arc::clone(&busy);
        calls.spawn(async move { call(&client, "read_message", json!({"id": 1})).await });
    }
    for _ in 0..2 {
        let refused = timeout(PATIENCE, calls.join_next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(text(&refused).contains("60 a minute"), "{}", text(&refused));
    }
    assert!(!failed(&call(&other, "search", json!({"query": "launch"})).await));
}

#[tokio::test]
async fn tokens_own_their_drafts_changes_and_limits() {
    let setup = setup();
    let here = setup.listen().await;
    let ((first, one), (_, two)) = (setup.token(&all_scopes()), setup.token(&all_scopes()));
    let (one, two) = (connect(here, &one).await, connect(here, &two).await);
    let draft = json!({"to": ["bob@example.com"], "subject": "Lunch?", "body": "Noon?"});
    let drafted = call(&one, "create_draft", draft).await;
    let drafted: Value = serde_json::from_str(text(&drafted)).unwrap();
    let changed = call(&one, "mark_read", json!({"ids": [1]})).await;
    let changed: Value = serde_json::from_str(text(&changed)).unwrap();
    let revision = json!({"draft": drafted["draft"], "subject": "Dinner?"});
    let undo = json!({"change": changed["change"]});
    assert!(failed(&call(&two, "revise_draft", revision.clone()).await));
    assert!(failed(&call(&two, "undo_action", undo.clone()).await));

    setup.revoke(first);
    let now = std::time::SystemTime::now();
    let again = setup
        .store()
        .create_local_token("agent 0", &all_scopes(), &token_key(), now);
    let again = connect(here, again.unwrap().1.expose()).await;
    assert!(failed(&call(&again, "revise_draft", revision).await));
    assert!(failed(&call(&again, "undo_action", undo).await));

    let mut made = 0;
    while !failed(&call(&two, "list_mailboxes", json!({})).await) {
        made += 1;
    }
    assert_eq!(made, 58, "60 a minute, and two were refused");
    assert!(!failed(&call(&again, "list_mailboxes", json!({})).await));
}

#[tokio::test]
async fn all_tokens_together_have_a_limit_of_their_own() {
    let setup = setup();
    let here = setup.listen().await;
    for _ in 0..2 {
        let client = connect(here, &setup.token(&["read"]).1).await;
        for _ in 0..60 {
            assert!(!failed(&call(&client, "list_mailboxes", json!({})).await));
        }
    }
    let third = connect(here, &setup.token(&["read"]).1).await;
    let refused = call(&third, "list_mailboxes", json!({})).await;
    assert!(
        failed(&refused) && text(&refused).contains("together"),
        "{}",
        text(&refused)
    );
}
