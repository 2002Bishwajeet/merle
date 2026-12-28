//! The endpoint for agents elsewhere, against docs/SECURITY-SERVER.md: how one gets a grant, and what it opens.

#[path = "remote/approval.rs"]
mod approval;
mod common;

use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime};

use common::token_key;
use engine::testing::{FakeServer, FakeSession};
use engine::{
    Account, AccountAccess, AccountId, Address, AgentAccess, AgentTool, Agents, Connect, Envelope, Flags,
    Identities, Identity, ImapSession, Mailbox, MessageId, MessageSummary, Protocol, TlsMode, ToolAccess,
    Uid,
};
use mail_mcp::testing::{Asked, Passkey, challenge};
use mail_mcp::{Documents, HttpEndpoint, MailServer};
use mail_store::{Agreement, CodeTrade, Key, PublicEndpoint, Store, Tokens, Traded};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;
use tokio::sync::Mutex;
use tokio::time::{sleep, timeout};

const PATIENCE: Duration = Duration::from_secs(20);
const HOST: &str = "mail.example.com";
const ORIGIN: &str = "https://mail.example.com";
const RESOURCE: &str = "https://mail.example.com/mcp";
const METADATA: &str = "/.well-known/oauth-protected-resource/mcp";
const CLIENT: &str = "https://agent.example/client.json";
const CALLBACK: &str = "https://agent.example/callback";
const VERIFIER: &str = "a-verifier-of-at-least-forty-three-characters";
const SECRET: &str = "The launch code is 1234";
/// Where the owner sits.
const HOME: &str = "192.0.2.1";
/// Where the agents run.
const CLOUD: &str = "198.51.100.7";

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

/// A running endpoint, over a store with three accounts: 1 is open to agents, 2 lets them read and 3 is closed.
struct Site {
    _directory: TempDir,
    path: PathBuf,
    address: SocketAddr,
    documents: Arc<Mutex<HashMap<String, String>>>,
    fetched: Arc<AtomicUsize>,
    passkey: Passkey,
}

fn document(client_id: &str, name: &str, redirect_uris: &[&str]) -> String {
    json!({ "client_id": client_id, "client_name": name, "redirect_uris": redirect_uris }).to_string()
}

fn save_account(store: &mut Store, id: u64) {
    let email = format!("ada{id}@example.com");
    let account = Account {
        id: AccountId(id),
        name: None,
        protocol: Protocol::Imap,
        host: "imap.example.com".into(),
        port: 993,
        tls: TlsMode::Implicit,
        username: email.clone(),
        smtp: engine::SmtpServer::named_like("imap.example.com", &email),
        identities: Identities::new(Identity {
            name: None,
            email: email.clone(),
            reply_to: None,
            signature: String::new(),
        }),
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
    let inbox = store.save_mailbox(AccountId(id), &inbox).unwrap();
    let message = MessageSummary {
        uid: Uid::new(1).unwrap(),
        flags: Flags::default(),
        envelope: Envelope {
            from: vec![Address {
                name: None,
                email: "bob@example.com".into(),
            }],
            subject: Some(format!("{SECRET} for account {id}")),
            message_id: Some(format!("{id}@example.com")),
            ..Envelope::default()
        },
        modseq: None,
    };
    store.add_messages(inbox, &[message]).unwrap();
}

fn store_at(path: &std::path::Path) -> Store {
    Store::open(path, &Key::from_bytes([0x42; 32])).unwrap()
}

/// A site whose owner has a passkey already.
async fn site() -> Site {
    let site = site_without_passkey().await;
    let mut store = site.store();
    let code = store.new_passkey_code(&token_key(), SystemTime::now()).unwrap();
    let start = site.start_passkey(code.expose()).await.json();
    let shown = site
        .passkey
        .add(&Asked::to_add(ORIGIN, HOST, start["challenge"].as_str().unwrap()));
    let added = site.finish_passkey(code.expose(), &shown).await;
    assert_eq!(added.status, 200, "{}", added.body);
    site
}

async fn site_without_passkey() -> Site {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join("mail.db");
    let mut store = store_at(&path);
    (1..=3).for_each(|id| save_account(&mut store, id));
    let access = |id, access| AccountAccess {
        account: AccountId(id),
        access,
    };
    store
        .change_settings(|settings| {
            settings.agents = Agents {
                enabled: true,
                accounts: vec![access(1, AgentAccess::Send), access(2, AgentAccess::Read)],
                recipients: vec!["bob@example.com".into()],
                tools: AgentTool::ALL
                    .iter()
                    .map(|&tool| ToolAccess {
                        account: AccountId(1),
                        tool,
                    })
                    .collect(),
                ..settings.agents.clone()
            }
        })
        .unwrap();

    let documents = Arc::new(Mutex::new(HashMap::from([(
        CLIENT.to_owned(),
        document(CLIENT, "Notes", &[CALLBACK, "http://localhost/callback"]),
    )])));
    let fetched = Arc::new(AtomicUsize::new(0));
    let read = {
        let (documents, fetched) = (Arc::clone(&documents), Arc::clone(&fetched));
        Documents::given_by(move |address| {
            fetched.fetch_add(1, Ordering::SeqCst);
            let documents = documents.blocking_lock();
            documents
                .get(address)
                .map(|document| document.clone().into_bytes())
        })
    };
    let public = PublicEndpoint {
        port: 1.try_into().unwrap(),
        host: HOST.into(),
        gateway: Ipv4Addr::LOCALHOST,
    };
    let server = MailServer::new(store, Fake(FakeServer::new("ada", "secret"))).approving_at(&public);
    let endpoint = HttpEndpoint::public_on_a_free_port(server, token_key(), &public, read);
    let endpoint = endpoint.await.unwrap();
    let address = endpoint.address().unwrap();
    tokio::spawn(endpoint.serve(std::future::pending()));
    Site {
        _directory: directory,
        path,
        address,
        documents,
        fetched,
        passkey: Passkey::generate(),
    }
}

struct Reply {
    status: u16,
    head: String,
    body: String,
}

impl Reply {
    fn header(&self, name: &str) -> Option<&str> {
        let named = |line: &str| {
            let (field, _) = line.split_once(": ")?;
            field.eq_ignore_ascii_case(name).then_some(field.len() + 2)
        };
        self.head.lines().find_map(|line| Some(&line[named(line)?..]))
    }

    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or_else(|_| panic!("no JSON: {}", self.body))
    }
}

/// What a page or a client asks for; each header is a line.
struct Request<'a> {
    method: &'a str,
    path: &'a str,
    /// The address the gateway saw.
    from: &'a str,
    headers: String,
    body: String,
}

fn get(path: &str) -> Request<'_> {
    Request {
        method: "GET",
        path,
        from: HOME,
        headers: format!("Host: {HOST}"),
        body: String::new(),
    }
}

fn page_posts<'a>(path: &'a str, body: &Value) -> Request<'a> {
    Request {
        method: "POST",
        headers: format!("Host: {HOST}\nOrigin: {ORIGIN}\nContent-Type: application/json"),
        body: body.to_string(),
        ..get(path)
    }
}

fn client_posts<'a>(path: &'a str, fields: &[(&str, &str)]) -> Request<'a> {
    let mut form = form_urlencoded::Serializer::new(String::new());
    Request {
        method: "POST",
        from: CLOUD,
        headers: format!("Host: {HOST}\nContent-Type: application/x-www-form-urlencoded"),
        body: form.extend_pairs(fields).finish(),
        ..get(path)
    }
}

/// An MCP request with the header lines `headers`, as clients of today's protocol send it.
fn mcp<'a>(headers: &str, method: &str, mut params: Value) -> Request<'a> {
    params["_meta"] = json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientInfo": { "name": "its own name", "version": "1" },
        "io.modelcontextprotocol/clientCapabilities": {},
    });
    let message = json!({ "jsonrpc": "2.0", "id": 7, "method": method, "params": params });
    Request {
        method: "POST",
        from: CLOUD,
        headers: format!(
            "Host: {HOST}\nContent-Type: application/json\nAccept: application/json, text/event-stream\n\
             MCP-Protocol-Version: 2026-07-28\nMcp-Method: {method}\n{headers}"
        ),
        body: message.to_string(),
        ..get("/mcp")
    }
}

/// A call of `tool` with the header line `authorization`.
fn calls<'a>(authorization: &str, tool: &str, arguments: &Value) -> Request<'a> {
    let headers = format!("Mcp-Name: {tool}\n{authorization}");
    mcp(
        &headers,
        "tools/call",
        json!({ "name": tool, "arguments": arguments }),
    )
}

fn searches<'a>(token: &str) -> Request<'a> {
    let authorization = format!("Authorization: Bearer {token}");
    calls(&authorization, "search", &json!({ "query": "launch" }))
}

/// The query of an authorization request, with `changed` in place of its usual fields; an empty one is left out.
fn asks(changed: &[(&str, &str)]) -> String {
    let challenge = challenge(VERIFIER);
    let usual = [
        ("response_type", "code"),
        ("client_id", CLIENT),
        ("redirect_uri", CALLBACK),
        ("code_challenge", &challenge),
        ("code_challenge_method", "S256"),
        ("resource", RESOURCE),
        ("scope", "read draft"),
        ("state", "abc"),
    ];
    let mut query = form_urlencoded::Serializer::new(String::new());
    for (name, value) in usual {
        let value = changed
            .iter()
            .find(|(changed, _)| *changed == name)
            .map_or(value, |(_, value)| value);
        if !value.is_empty() {
            query.append_pair(name, value);
        }
    }
    query.finish()
}

/// What `name` is in the query of `address`.
fn field(address: &str, name: &str) -> Option<String> {
    let query = address.split_once('?')?.1;
    let mut fields = form_urlencoded::parse(query.as_bytes());
    fields.find_map(|(field, value)| (field == name).then(|| value.into_owned()))
}

impl Site {
    fn store(&self) -> Store {
        store_at(&self.path)
    }

    async fn send(&self, request: &Request<'_>) -> Reply {
        let mut stream = TcpStream::connect(self.address).await.unwrap();
        let headers = request.headers.replace('\n', "\r\n");
        let forwarded = if request.from.is_empty() {
            String::new()
        } else {
            format!("X-Forwarded-For: {}\r\n", request.from)
        };
        let sent = format!(
            "{} {} HTTP/1.1\r\n{headers}\r\n{forwarded}Content-Length: {}\r\n\r\n{}",
            request.method,
            request.path,
            request.body.len(),
            request.body
        );
        stream.write_all(sent.as_bytes()).await.unwrap();
        let mut answer = Vec::new();
        timeout(PATIENCE, stream.read_to_end(&mut answer))
            .await
            .unwrap()
            .unwrap();
        let answer = String::from_utf8(answer).unwrap();
        let (head, body) = answer
            .split_once("\r\n\r\n")
            .unwrap_or_else(|| panic!("no answer: {answer:?}"));
        Reply {
            status: head.split(' ').nth(1).unwrap().parse().unwrap(),
            head: head.to_owned(),
            body: body.to_owned(),
        }
    }

    /// A connection from `from` whose request never comes to its end.
    async fn unfinished(&self, from: &str) -> TcpStream {
        let mut stream = TcpStream::connect(self.address).await.unwrap();
        let head = format!(
            "POST /token HTTP/1.1\r\nHost: {HOST}\r\nX-Forwarded-For: {from}\r\nContent-Length: 9\r\n\r\n"
        );
        stream.write_all(head.as_bytes()).await.unwrap();
        stream
    }

    async fn status(&self, request: &Request<'_>) -> u16 {
        self.send(request).await.status
    }

    async fn start_passkey(&self, code: &str) -> Reply {
        self.send(&page_posts("/passkey/start", &json!({ "code": code })))
            .await
    }

    async fn finish_passkey(&self, code: &str, passkey: &Value) -> Reply {
        let finish = json!({ "code": code, "passkey": passkey });
        self.send(&page_posts("/passkey/finish", &finish)).await
    }

    /// The challenge on the page that `query` leads to.
    async fn challenge(&self, query: &str) -> String {
        let page = self.send(&get(&format!("/authorize?{query}"))).await;
        assert_eq!(page.status, 200, "{}", page.body);
        let (_, rest) = page.body.split_once("data-challenge=\"").unwrap();
        rest.split('"').next().unwrap().to_owned()
    }

    async fn sign_in_with(&self, query: &str, passkey: &Value) -> Reply {
        let shown = json!({ "request": query, "passkey": passkey });
        self.send(&page_posts("/authorize/sign-in", &shown)).await
    }

    /// What the consent page shows for the request `query`, once the owner signed in.
    async fn sign_in(&mut self, query: &str) -> Reply {
        let challenge = self.challenge(query).await;
        let shown = self.passkey.sign_in(&Asked::to_sign_in(ORIGIN, HOST, &challenge));
        self.sign_in_with(query, &shown).await
    }

    async fn decide(&self, decision: &Value) -> Reply {
        self.send(&page_posts("/authorize/decide", decision)).await
    }

    /// Where the owner's browser goes when they allow `scopes` on `accounts`.
    async fn allow(&mut self, label: &str, scopes: &[&str], accounts: &[u64]) -> String {
        let consent = self.sign_in(&asks(&[("scope", "read draft send")])).await.json();
        let allowed = json!({
            "ticket": consent["ticket"], "allow": true, "label": label, "scopes": scopes, "accounts": accounts,
        });
        let answer = self.decide(&allowed).await;
        assert_eq!(answer.status, 200, "{}", answer.body);
        answer.json()["location"].as_str().unwrap().to_owned()
    }

    async fn trade(&self, code: &str, changed: &[(&str, &str)]) -> Reply {
        let mut fields = vec![
            ("grant_type", "authorization_code"),
            ("code", code),
            ("client_id", CLIENT),
            ("redirect_uri", CALLBACK),
            ("code_verifier", VERIFIER),
            ("resource", RESOURCE),
        ];
        for (name, value) in changed {
            fields.retain(|(field, _)| field != name);
            if !value.is_empty() {
                fields.push((name, value));
            }
        }
        self.send(&client_posts("/token", &fields)).await
    }

    async fn refresh(&self, token: &str) -> Reply {
        let fields = [
            ("grant_type", "refresh_token"),
            ("refresh_token", token),
            ("client_id", CLIENT),
        ];
        self.send(&client_posts("/token", &fields)).await
    }

    /// The access and refresh token of a new grant for `scopes` on `accounts`.
    async fn connect(&mut self, label: &str, scopes: &[&str], accounts: &[u64]) -> (String, String) {
        let location = self.allow(label, scopes, accounts).await;
        let tokens = self.trade(&field(&location, "code").unwrap(), &[]).await.json();
        let token = |name: &str| tokens[name].as_str().unwrap().to_owned();
        (token("access_token"), token("refresh_token"))
    }

    /// The tokens of a grant made in the store at `then`.
    fn tokens_at(&self, resource: &str, then: SystemTime) -> Tokens {
        let mut store = self.store();
        let agreement = Agreement {
            passkey: store.passkeys().unwrap()[0].id,
            label: "notes".into(),
            scopes: vec!["read".into()],
            accounts: vec![AccountId(1)],
            client_id: CLIENT.into(),
            resource: resource.into(),
            redirect_uri: CALLBACK.into(),
            challenge: challenge(VERIFIER),
        };
        let (_, code) = store.agree(&agreement, &token_key(), then).unwrap().unwrap();
        let trade = CodeTrade {
            code: code.expose(),
            client_id: CLIENT,
            resource,
            redirect_uri: CALLBACK,
            verifier: VERIFIER,
        };
        match store.trade_code(&trade, &token_key(), then).unwrap() {
            Traded::Tokens(tokens) => tokens,
            other => panic!("{other:?}"),
        }
    }

    async fn call(&self, token: &str, tool: &str, arguments: &Value) -> Reply {
        let authorization = format!("Authorization: Bearer {token}");
        self.send(&calls(&authorization, tool, arguments)).await
    }

    async fn listed(&self, token: &str) -> Vec<String> {
        let request = mcp(&format!("Authorization: Bearer {token}"), "tools/list", json!({}));
        let answer = self.send(&request).await;
        let named = answer.body.split("\"name\":\"").skip(1);
        named
            .map(|rest| rest.split('"').next().unwrap().to_owned())
            .collect()
    }
}

#[tokio::test]
async fn the_metadata_leads_from_a_401_to_the_authorization_server() {
    let site = site().await;
    let answer = site
        .send(&calls("Accept-Language: en", "search", &json!({})))
        .await;
    assert_eq!(answer.status, 401);
    let pointer = format!("Bearer realm=\"merle\", resource_metadata=\"{ORIGIN}{METADATA}\"");
    assert_eq!(answer.header("www-authenticate"), Some(&*pointer));

    let resource = site.send(&get(METADATA)).await.json();
    assert_eq!(resource["resource"], RESOURCE);
    assert_eq!(resource["authorization_servers"], json!([ORIGIN]));
    assert_eq!(resource["scopes_supported"], json!(["read", "draft", "send"]));
    let at_root = site.send(&get("/.well-known/oauth-protected-resource")).await;
    assert_eq!(at_root.json(), resource);

    let server = site
        .send(&get("/.well-known/oauth-authorization-server"))
        .await
        .json();
    assert_eq!(server["issuer"], ORIGIN);
    assert_eq!(server["authorization_endpoint"], format!("{ORIGIN}/authorize"));
    assert_eq!(server["token_endpoint"], format!("{ORIGIN}/token"));
    assert_eq!(server["code_challenge_methods_supported"], json!(["S256"]));
    assert_eq!(server["token_endpoint_auth_methods_supported"], json!(["none"]));
    assert_eq!(server["client_id_metadata_document_supported"], true);
    assert_eq!(server["authorization_response_iss_parameter_supported"], true);
    assert_eq!(server.get("registration_endpoint"), None);
    for path in [
        "/register",
        "/mcp/",
        "/",
        "/authorize/",
        "/.well-known/openid-configuration",
    ] {
        assert_eq!(site.status(&get(path)).await, 404, "{path}");
        assert_eq!(site.status(&page_posts(path, &json!({}))).await, 404, "{path}");
    }
}

#[tokio::test]
async fn only_an_access_token_merle_issued_for_this_resource_is_accepted() {
    let site = site().await;
    let now = SystemTime::now();
    let valid = site.tokens_at(RESOURCE, now);
    let expired = site.tokens_at(RESOURCE, now - Duration::from_secs(60 * 60));
    let elsewhere = site.tokens_at("https://other.example/mcp", now);
    let revoked = site.tokens_at(RESOURCE, now);
    site.store().revoke_grant(revoked.grant.id, now).unwrap();
    let (_, local) = site
        .store()
        .create_local_token("local", &["read"], &token_key(), now)
        .unwrap();
    let answer = site.send(&searches(valid.access.expose())).await;
    assert!(
        answer.status == 200 && answer.body.contains(SECRET),
        "{}",
        answer.body
    );

    for (why, token) in [
        ("expired", expired.access.expose()),
        ("for another resource", elsewhere.access.expose()),
        ("revoked", revoked.access.expose()),
        ("a refresh token", valid.refresh.expose()),
        ("local", local.expose()),
        (
            "unknown",
            "merle_access_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        ),
        ("empty", ""),
    ] {
        let answer = site.send(&searches(token)).await;
        assert_eq!(answer.status, 401, "{why}");
        let said = answer.header("www-authenticate").unwrap();
        assert!(
            said.contains("error=\"invalid_token\"") && said.contains(METADATA),
            "{said}"
        );
        assert!(!answer.body.contains(SECRET));
    }
    let in_the_query = format!("/mcp?access_token={}", valid.access.expose());
    let request = Request {
        path: &in_the_query,
        ..calls("Accept-Language: en", "search", &json!({}))
    };
    assert_eq!(site.status(&request).await, 401);
}

#[tokio::test]
async fn a_token_or_identity_from_the_gateway_is_refused() {
    let site = site().await;
    let gateways_own =
        "eyJhbGciOiJub25lIn0.eyJzdWIiOiJvd25lciIsImF1ZCI6Imh0dHBzOi8vbWFpbC5leGFtcGxlLmNvbS9tY3AifQ.";
    for from_gateway in [
        &*format!("Authorization: Bearer {gateways_own}"),
        &*format!("Authorization: DPoP {gateways_own}"),
        &*format!("Cf-Access-Jwt-Assertion: {gateways_own}"),
        &*format!("X-Forwarded-Access-Token: {gateways_own}"),
        "Tailscale-User-Login: owner@example.com",
        "X-Forwarded-User: owner@example.com",
        "Remote-User: owner",
    ] {
        let answer = site.send(&calls(from_gateway, "search", &json!({}))).await;
        assert_eq!(answer.status, 401, "{from_gateway}");
        assert!(!answer.body.contains(SECRET));
    }
    assert!(site.store().agent_log(9).unwrap().is_empty());
}

#[tokio::test]
async fn an_authorization_request_needs_s256_and_this_resource() {
    let site = site().await;
    for (changed, why) in [
        (("code_challenge", ""), "code_challenge"),
        (("code_challenge_method", ""), "S256"),
        (("code_challenge_method", "plain"), "S256"),
        (("code_challenge", "short"), "S256"),
        (("resource", ""), "resource"),
        (("resource", "https://other.example/mcp"), "another server"),
        (("response_type", "token"), "response_type=code"),
        (("client_id", "notes"), "id"),
        (("redirect_uri", "http://agent.example/callback"), "https"),
        (("scope", "trash"), "nothing"),
    ] {
        let request = format!("/authorize?{}", asks(&[changed]));
        // Each comes from another address, as only ten a minute may come from one.
        let from = format!("192.0.2.{}", 10 + why.len());
        let page = site
            .send(&Request {
                from: &from,
                ..get(&request)
            })
            .await;
        assert_eq!(page.status, 400, "{changed:?}");
        assert!(page.body.contains(why), "{changed:?}: {}", page.body);
        assert_eq!(page.header("location"), None, "nobody vouches for the client yet");
    }
    assert_eq!(site.fetched.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn the_client_is_known_by_its_document_which_is_read_after_the_sign_in() {
    let mut site = site().await;
    let stranger = Passkey::generate().sign_in(&Asked::to_sign_in(
        ORIGIN,
        HOST,
        &site.challenge(&asks(&[])).await,
    ));
    assert_eq!(site.sign_in_with(&asks(&[]), &stranger).await.status, 403);
    assert_eq!(
        site.fetched.load(Ordering::SeqCst),
        0,
        "only the owner makes Merle connect"
    );

    let consent = site.sign_in(&asks(&[])).await;
    assert_eq!((consent.status, site.fetched.load(Ordering::SeqCst)), (200, 1));

    let other = document("https://other.example/client.json", "Notes", &[CALLBACK]);
    for (document, why) in [
        (None, "can't be read"),
        (Some("<html>".to_owned()), "can't be read"),
        (Some(other), "another one's"),
    ] {
        *site.documents.lock().await = document
            .map(|document| (CLIENT.to_owned(), document))
            .into_iter()
            .collect();
        let refused = site.sign_in(&asks(&[])).await;
        assert_eq!(refused.status, 400);
        assert!(
            refused.json()["problem"].as_str().unwrap().contains(why),
            "{}",
            refused.body
        );
    }
    assert!(site.store().grants(SystemTime::now()).unwrap().is_empty());
}

#[tokio::test]
async fn a_redirect_uri_that_is_not_registered_is_refused() {
    let mut site = site().await;
    for (redirect_uri, status) in [
        ("https://agent.example/callback/other", 400),
        ("https://other.example/callback", 400),
        ("http://127.0.0.1:3118/callback", 400),
        ("http://localhost:3118/callback", 200),
    ] {
        let answer = site.sign_in(&asks(&[("redirect_uri", redirect_uri)])).await;
        assert_eq!(answer.status, status, "{redirect_uri}: {}", answer.body);
        assert_eq!(
            answer.json().get("ticket").is_some(),
            status == 200,
            "{redirect_uri}"
        );
    }
}

#[tokio::test]
async fn only_the_owners_passkey_signs_in() {
    let mut site = site().await;
    let query = asks(&[]);
    let challenge = site.challenge(&query).await;
    let right = Asked::to_sign_in(ORIGIN, HOST, &challenge);
    let refused = [
        (
            "another page",
            Asked {
                origin: "https://mail.example.com.other.example",
                ..right.clone()
            },
        ),
        (
            "another server",
            Asked {
                party: "other.example",
                ..right.clone()
            },
        ),
        (
            "the owner not verified",
            Asked {
                is_verified: false,
                ..right.clone()
            },
        ),
        (
            "the answer to another question",
            Asked {
                kind: "webauthn.create",
                ..right.clone()
            },
        ),
        (
            "a challenge of its own",
            Asked {
                challenge: "AAAA",
                ..right.clone()
            },
        ),
    ];
    for (why, asked) in refused {
        let shown = site.passkey.sign_in(&asked);
        assert_eq!(site.sign_in_with(&query, &shown).await.status, 403, "{why}");
    }
    let shown = site.passkey.sign_in(&right);
    assert_eq!(site.sign_in_with(&query, &shown).await.status, 200);
    assert_eq!(
        site.sign_in_with(&query, &shown).await.status,
        403,
        "the challenge was used"
    );
}

#[tokio::test]
async fn a_copy_of_the_owners_passkey_is_refused() {
    let mut site = site().await;
    let query = asks(&[]);
    let mut another = Passkey::generate();
    another.id.clone_from(&site.passkey.id);
    let challenge = site.challenge(&query).await;
    let forged = another.sign_in(&Asked::to_sign_in(ORIGIN, HOST, &challenge));
    assert_eq!(
        site.sign_in_with(&query, &forged).await.status,
        403,
        "another key"
    );
    assert_eq!(site.sign_in(&query).await.status, 200);
    let challenge = site.challenge(&query).await;
    site.passkey.count = 0;
    let old = site.passkey.sign_in(&Asked::to_sign_in(ORIGIN, HOST, &challenge));
    assert_eq!(
        site.sign_in_with(&query, &old).await.status,
        403,
        "its counter went back"
    );
}

#[tokio::test]
async fn the_first_passkey_needs_the_code_from_the_command_line() {
    let site = site_without_passkey().await;
    for guess in ["", "merle_passkey_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"] {
        assert_eq!(site.start_passkey(guess).await.status, 403);
    }
    let code = site
        .store()
        .new_passkey_code(&token_key(), SystemTime::now())
        .unwrap();
    let started = site.start_passkey(code.expose()).await.json();
    let challenge = started["challenge"].as_str().unwrap();
    assert_eq!(started["party"], HOST);
    let right = Asked::to_add(ORIGIN, HOST, challenge);
    let shown = site.passkey.add(&right);
    assert_eq!(
        site.finish_passkey("merle_passkey_AAAA", &shown).await.status,
        403
    );
    assert_eq!(
        site.finish_passkey(code.expose(), &shown).await.status,
        403,
        "its challenge was used"
    );

    let elsewhere = Asked {
        origin: "https://other.example",
        ..right
    };
    assert_eq!(
        site.finish_passkey(code.expose(), &site.passkey.add(&elsewhere))
            .await
            .status,
        403
    );
    let started = site.start_passkey(code.expose()).await.json();
    let shown = site.passkey.add(&Asked::to_add(
        ORIGIN,
        HOST,
        started["challenge"].as_str().unwrap(),
    ));
    assert_eq!(site.finish_passkey(code.expose(), &shown).await.status, 200);
    assert_eq!(
        site.start_passkey(code.expose()).await.status,
        403,
        "the code was used"
    );
    assert_eq!(site.store().passkeys().unwrap().len(), 1);
}

#[tokio::test]
async fn the_consent_names_the_client_where_its_codes_go_the_scopes_and_the_accounts() {
    let mut site = site().await;
    let mut consent = site.sign_in(&asks(&[])).await.json();
    let ticket = consent["ticket"].take();
    assert_eq!(
        consent,
        json!({
            "ticket": null, "client": "Notes", "client_host": "agent.example", "redirect_host": "agent.example",
            "is_local": false, "scopes": ["read", "draft"],
            "accounts": [{"id": 1, "address": "ada1@example.com"}, {"id": 2, "address": "ada2@example.com"}],
        })
    );
    let refused = site
        .decide(&json!({ "ticket": ticket, "allow": false }))
        .await
        .json();
    let location = refused["location"].as_str().unwrap();
    assert!(location.starts_with("https://agent.example/callback?"));
    let fields = ["error", "state", "iss", "code"].map(|name| field(location, name));
    let expected = [Some("access_denied"), Some("abc"), Some(ORIGIN), None];
    assert_eq!(fields, expected.map(|value| value.map(str::to_owned)));
    let decided_again = site.decide(&json!({ "ticket": ticket, "allow": true })).await;
    assert_eq!(decided_again.status, 403, "a ticket is used once");

    let location = site.allow("  My\u{202e} notes\n", &["read"], &[2]).await;
    let fields = ["state", "iss"].map(|name| field(&location, name).unwrap());
    assert_eq!(fields, ["abc", ORIGIN]);
    let grants = site.store().grants(SystemTime::now()).unwrap();
    assert_eq!(
        (&*grants[0].label, &*grants[0].scopes),
        ("My notes", &["read".to_owned()][..])
    );
    assert_eq!(grants[0].accounts, Some(vec![AccountId(2)]));

    let consent = site
        .sign_in(&asks(&[("redirect_uri", "http://localhost:3118/callback")]))
        .await;
    assert_eq!(consent.json()["is_local"], true, "its document lists https too");
}

#[tokio::test]
async fn a_decision_is_refused_once_the_passkey_that_signed_in_is_removed() {
    let mut site = site().await;
    let mut store = site.store();
    let code = store.new_passkey_code(&token_key(), SystemTime::now()).unwrap();
    let second = store.add_passkey(
        code.expose(),
        b"second",
        &[4; 65],
        0,
        &token_key(),
        SystemTime::now(),
    );
    second.unwrap().unwrap();
    let removed = store.passkeys().unwrap()[0].id;
    let mut tickets = Vec::new();
    for _ in 0..2 {
        tickets.push(site.sign_in(&asks(&[])).await.json()["ticket"].take());
    }
    store.remove_passkey(removed).unwrap();
    for (ticket, allow) in tickets.iter().zip([true, false]) {
        let decision = json!({
            "ticket": ticket, "allow": allow, "label": "notes", "scopes": ["read"], "accounts": [1],
        });
        let answer = site.decide(&decision).await;
        assert_eq!(answer.status, 403, "{}", answer.body);
        assert_eq!(answer.json().get("location"), None);
    }
    assert!(store.grants(SystemTime::now()).unwrap().is_empty());
}

#[tokio::test]
async fn a_grant_has_only_scopes_that_were_asked_for_and_allowed() {
    let mut site = site().await;
    let consent = site
        .sign_in(&asks(&[("scope", "read move undo_action")]))
        .await
        .json();
    assert_eq!(consent["scopes"], json!(["read"]));
    let page = site.send(&get(&format!("/authorize?{}", asks(&[])))).await.body;
    assert_eq!(page.matches("name=\"scope\"").count(), 3);

    for (scopes, accounts) in [
        (json!(["read", "send"]), json!([1])),
        (json!(["read", "trash"]), json!([1])),
        (json!([]), json!([1])),
        (json!(["read"]), json!([])),
        (json!(["read"]), json!([3])),
    ] {
        let consent = site.sign_in(&asks(&[])).await.json();
        let decision = json!({
            "ticket": consent["ticket"], "allow": true, "label": "notes", "scopes": scopes, "accounts": accounts,
        });
        assert_eq!(site.decide(&decision).await.status, 400, "{scopes} {accounts}");
    }
    assert!(site.store().grants(SystemTime::now()).unwrap().is_empty());

    let (token, _) = site.connect("notes", &["read", "draft"], &[1]).await;
    let mut listed = site.listed(&token).await;
    listed.sort();
    let readers = [
        "list_mailboxes",
        "read_attachment",
        "read_message",
        "read_thread",
        "search",
    ];
    let mut expected = [&["create_draft", "discard_draft", "revise_draft"][..], &readers].concat();
    expected.sort_unstable();
    assert_eq!(listed, expected);
    let changes = AgentTool::ALL.iter().map(|tool| tool.key());
    for tool in changes.chain(["undo_action", "send_email"]) {
        let answer = site.call(&token, tool, &json!({ "ids": [1] })).await;
        assert!(
            answer.body.contains("token is not for this tool"),
            "{tool}: {}",
            answer.body
        );
    }
}

#[tokio::test]
async fn a_call_outside_the_scopes_gets_403_and_is_logged() {
    let mut site = site().await;
    let (token, _) = site.connect("notes", &["read"], &[1]).await;
    let draft = json!({ "to": ["bob@example.com"], "body": "Hi" });
    let answer = site.call(&token, "create_draft", &draft).await;
    assert_eq!(answer.status, 403, "{}", answer.body);
    let said = answer.header("www-authenticate").unwrap();
    for part in ["error=\"insufficient_scope\"", "scope=\"read draft\"", METADATA] {
        assert!(said.contains(part), "{said}");
    }
    let log = site.store().agent_log(9).unwrap();
    assert_eq!((log.len(), &*log[0].tool), (1, "create_draft"));
    assert_eq!(
        site.call(&token, "search", &json!({ "query": "launch" }))
            .await
            .status,
        200
    );
}

#[tokio::test]
async fn a_grant_reaches_only_its_accounts() {
    let mut site = site().await;
    let (one, _) = site.connect("one", &["read", "draft"], &[1]).await;
    let (two, _) = site.connect("two", &["read", "draft"], &[2]).await;
    for (token, own, other) in [(&one, 1, 2), (&two, 2, 1)] {
        let (own, other) = (format!("account {own}"), format!("account {other}"));
        let found = site.send(&searches(token)).await.body;
        assert!(found.contains(&own) && !found.contains(&other), "{found}");
        let mailboxes = site.call(token, "list_mailboxes", &json!({})).await.body;
        assert!(
            !mailboxes.contains(&format!("ada{}@", &other[8..])),
            "{mailboxes}"
        );
    }
    assert!(site.listed(&one).await.contains(&"create_draft".to_owned()));
    assert!(
        !site.listed(&two).await.contains(&"create_draft".to_owned()),
        "account 2 is only read"
    );
    let draft = json!({ "to": ["bob@example.com"], "body": "Hi", "account": 1 });
    let answer = site.call(&two, "create_draft", &draft).await;
    assert!(answer.body.contains("no such account"), "{}", answer.body);
}

#[tokio::test]
async fn a_code_is_traded_once_and_only_with_what_it_was_made_for() {
    let mut site = site().await;
    let location = site.allow("notes", &["read"], &[1]).await;
    let code = field(&location, "code").unwrap();
    for (changed, error) in [
        (
            ("code_verifier", "another-verifier-of-forty-three-characters!"),
            "invalid_grant",
        ),
        (
            ("client_id", "https://other.example/client.json"),
            "invalid_grant",
        ),
        (("redirect_uri", "http://localhost/callback"), "invalid_grant"),
        (("resource", "https://other.example/mcp"), "invalid_grant"),
        (("code", "merle_code_AAAA"), "invalid_grant"),
        (("code_verifier", ""), "invalid_request"),
        (("resource", ""), "invalid_request"),
        (("grant_type", "password"), "unsupported_grant_type"),
    ] {
        let answer = site.trade(&code, &[changed]).await;
        assert_eq!(
            (answer.status, &answer.json()["error"]),
            (400, &json!(error)),
            "{changed:?}"
        );
    }
    let tokens = site.trade(&code, &[]).await.json();
    assert_eq!(
        (&tokens["token_type"], &tokens["scope"]),
        (&json!("Bearer"), &json!("read"))
    );
    assert_eq!(tokens["expires_in"], 3600);
    let access = tokens["access_token"].as_str().unwrap();
    assert_eq!(site.status(&searches(access)).await, 200);

    let again = site.trade(&code, &[]).await;
    assert_eq!(
        (again.status, &again.json()["error"]),
        (400, &json!("invalid_grant"))
    );
    assert_eq!(
        site.status(&searches(access)).await,
        401,
        "somebody else may have the code"
    );
    let refreshed = site.refresh(tokens["refresh_token"].as_str().unwrap()).await;
    assert_eq!(refreshed.json()["error"], "invalid_grant");
    let log = site.store().client_log(9).unwrap();
    assert!(
        log.iter()
            .any(|row| row.action == "grant.revoke" && row.grant.is_some())
    );
}

#[tokio::test]
async fn an_agent_can_end_its_own_grant() {
    let mut site = site().await;
    let (access, refresh) = site.connect("notes", &["read"], &[1]).await;
    let renewed = site.refresh(&refresh).await.json();
    let refresh = renewed["refresh_token"].as_str().unwrap();
    assert_eq!(
        site.status(&searches(renewed["access_token"].as_str().unwrap()))
            .await,
        200
    );

    let revoke = |client_id| [("token", refresh), ("client_id", client_id)];
    let other = client_posts("/revoke", &revoke("https://other.example/client.json"));
    assert_eq!(site.status(&other).await, 200, "it learns nothing");
    assert_eq!(site.status(&searches(&access)).await, 200);
    assert_eq!(site.status(&client_posts("/revoke", &revoke(CLIENT))).await, 200);
    assert_eq!(site.status(&searches(&access)).await, 401);
}

#[tokio::test]
async fn the_log_names_the_grant_and_not_the_name_the_agent_gives() {
    let mut site = site().await;
    let (first, _) = site.connect("Notes", &["read"], &[1]).await;
    let (second, _) = site.connect("Notes", &["read"], &[1]).await;
    for token in [&first, &second] {
        assert_eq!(site.status(&searches(token)).await, 200);
    }
    let grants: Vec<u64> = site
        .store()
        .grants(SystemTime::now())
        .unwrap()
        .iter()
        .map(|grant| grant.id)
        .collect();
    let mut logged: Vec<(u64, String)> = site
        .store()
        .agent_log(9)
        .unwrap()
        .into_iter()
        .map(|call| call.grant.unwrap())
        .map(|grant| (grant.id, grant.label))
        .collect();
    logged.sort();
    assert_eq!(
        logged,
        [(grants[0], "Notes".to_owned()), (grants[1], "Notes".to_owned())]
    );

    let log = site.store().client_log(9).unwrap();
    let made: Vec<_> = log.iter().filter(|row| row.action == "grant.create").collect();
    assert_eq!(made.len(), 2);
    assert!(made.iter().all(|row| row.grant.is_some() && row.source == HOME));
    assert_eq!(log.iter().filter(|row| row.action == "sign_in").count(), 2);
}

#[tokio::test]
async fn requests_without_a_credential_are_limited_by_source() {
    let mut site = site().await;
    let (access, refresh) = site.connect("notes", &["read"], &[1]).await;
    let page = format!("/authorize?{}", asks(&[]));
    let stranger = |from| Request { from, ..get(&page) };
    for n in 0..10 {
        assert_eq!(site.status(&stranger(CLOUD)).await, 200, "{n}");
    }
    let refused = site.send(&stranger(CLOUD)).await;
    assert_eq!(refused.status, 429);
    let wait: u64 = refused.header("retry-after").unwrap().parse().unwrap();
    assert!((1..=60).contains(&wait), "{wait}");
    let empty = client_posts("/token", &[("grant_type", "refresh_token")]);
    assert_eq!(site.status(&empty).await, 429);
    assert_eq!(
        site.status(&stranger("203.0.113.9")).await,
        200,
        "from another address"
    );

    assert_eq!(
        site.refresh(&refresh).await.status,
        200,
        "a valid token is not a stranger's"
    );
    assert_eq!(site.status(&searches(&access)).await, 200);
}

#[tokio::test]
async fn repeated_failures_lock_a_source_out_and_a_valid_credential_still_works() {
    let mut site = site().await;
    let (access, refresh) = site.connect("notes", &["read"], &[1]).await;
    let mut store = site.store();
    let now = SystemTime::now();
    // Spread over the last minutes, so that only the count of ten minutes is reached.
    for n in 0..18 {
        let then = now - Duration::from_secs(540 - n * 30);
        assert_eq!(store.count_failed_auth(CLOUD, then).unwrap(), None);
    }
    assert_eq!(site.refresh("merle_refresh_AAAA").await.status, 400, "the 19th");
    let locked = site.trade("merle_code_AAAA", &[]).await;
    assert_eq!((locked.status, locked.header("retry-after")), (429, Some("3600")));
    let page = format!("/authorize?{}", asks(&[]));
    let locked = site
        .send(&Request {
            from: CLOUD,
            ..get(&page)
        })
        .await;
    assert_eq!(locked.status, 429, "not even the page");
    assert_eq!(site.status(&get(&page)).await, 200, "from another address");

    assert_eq!(site.status(&searches(&access)).await, 200);
    assert_eq!(site.refresh(&refresh).await.status, 200);
}

#[tokio::test]
async fn a_forged_forwarded_header_changes_nobodys_limits() {
    let site = site().await;
    let page = format!("/authorize?{}", asks(&[]));
    for n in 0..10 {
        // The gateway adds the address it saw after whatever the client claims.
        let from = format!("203.0.113.{n}, {CLOUD}");
        assert_eq!(
            site.status(&Request {
                from: &from,
                ..get(&page)
            })
            .await,
            200
        );
    }
    let victim = Request {
        from: "203.0.113.1",
        ..get(&page)
    };
    assert_eq!(site.status(&victim).await, 200, "nobody else pays");
    let forger = Request {
        from: "203.0.113.77, 198.51.100.7",
        ..get(&page)
    };
    assert_eq!(site.status(&forger).await, 429);

    for nobody in ["", "unknown", "198.51.100.7,"] {
        assert_eq!(
            site.status(&Request {
                from: nobody,
                ..get(&page)
            })
            .await,
            400,
            "{nobody:?}"
        );
    }
}

#[tokio::test]
async fn a_page_of_another_site_can_do_nothing() {
    let site = site().await;
    let posts = [
        "/authorize/sign-in",
        "/authorize/decide",
        "/passkey/start",
        "/passkey/finish",
    ];
    for (n, path) in posts.into_iter().enumerate() {
        let right = page_posts(path, &json!({}));
        for headers in [
            right.headers.replace(ORIGIN, "https://other.example"),
            right.headers.replace(ORIGIN, "null"),
            right.headers.replace(&format!("\nOrigin: {ORIGIN}"), ""),
            right.headers.replace("application/json", "text/plain"),
        ] {
            let from = format!("192.0.2.{}", 10 + n);
            let wrong = Request {
                headers,
                from: &from,
                ..page_posts(path, &json!({}))
            };
            assert_eq!(site.status(&wrong).await, 403, "{path} {}", wrong.headers);
        }
        assert_eq!(site.status(&get(path)).await, 405, "{path}");
    }
    for (path, status) in [("/token", 403), ("/mcp", 403)] {
        let headers = format!("Host: {HOST}\nOrigin: https://other.example");
        let foreign = Request {
            headers,
            ..client_posts(path, &[])
        };
        assert_eq!(site.status(&foreign).await, status, "{path}");
    }
    for path in ["/authorize", "/token", "/mcp", METADATA, "/page.css"] {
        let headers = "Host: other.example".to_owned();
        assert_eq!(
            site.status(&Request { headers, ..get(path) }).await,
            421,
            "{path}"
        );
    }

    let page = format!("/authorize?{}", asks(&[]));
    for path in [&*page, "/passkey", "/authorize.js", METADATA] {
        let answer = site.send(&get(path)).await;
        let policy = answer.header("content-security-policy").unwrap();
        assert!(
            policy.contains("frame-ancestors 'none'") && !policy.contains("unsafe"),
            "{policy}"
        );
        assert_eq!(answer.header("referrer-policy"), Some("no-referrer"));
        assert_eq!(answer.header("cache-control"), Some("no-store"));
        assert!(
            !answer.head.to_lowercase().contains("access-control-"),
            "{}",
            answer.head
        );
        assert!(!answer.body.contains(" style=") && !answer.body.contains(" onclick="));
    }
}

#[tokio::test]
async fn a_request_that_makes_no_sense_gets_a_4xx() {
    let site = site().await;
    let long = "x".repeat((16 << 10) + 1);
    let of = |path, body: &str| Request {
        body: body.to_owned(),
        ..page_posts(path, &json!({}))
    };
    for (n, (request, status)) in [
        (of("/authorize/sign-in", &long), 413),
        (of("/token", &long), 413),
        (of("/authorize/sign-in", "{}"), 400),
        (of("/authorize/sign-in", "[[[["), 400),
        (of("/authorize/decide", "{\"ticket\": 1}"), 400),
        (of("/passkey/start", "\u{0}"), 400),
        (of("/passkey/finish", "{\"code\": \"a\", \"passkey\": {}}"), 400),
        (of("/token", "%%%=&&&&;;"), 400),
        (of("/revoke", ""), 400),
        (get("/authorize"), 400),
        (get("/authorize?%00%ff=%"), 400),
    ]
    .into_iter()
    .enumerate()
    {
        let from = format!("192.0.2.{}", 100 + n);
        let (path, request) = (
            request.path,
            Request {
                from: &from,
                ..request
            },
        );
        let answer = site.send(&request).await;
        assert_eq!(answer.status, status, "{path} {}", request.body);
    }
    assert_eq!(site.status(&get("/passkey")).await, 200, "it still answers");
}

#[tokio::test]
async fn strangers_of_one_source_can_not_keep_the_others_out() {
    let site = site().await;
    let mut other = site.unfinished("203.0.113.9").await;
    let mut first = site.unfinished(CLOUD).await;
    let _more = [
        site.unfinished(CLOUD).await,
        site.unfinished(CLOUD).await,
        site.unfinished(CLOUD).await,
    ];
    let _fifth = site.unfinished(CLOUD).await;
    let closed = timeout(PATIENCE, first.read_to_end(&mut Vec::new())).await;
    assert!(closed.is_ok(), "the fifth takes the place of the first");
    other.write_all(b"grant_typ").await.unwrap();
    let mut answer = String::new();
    timeout(PATIENCE, other.read_to_string(&mut answer))
        .await
        .unwrap()
        .unwrap();
    assert!(answer.starts_with("HTTP/1.1 400"), "{answer}");
}

#[tokio::test]
async fn strangers_of_many_sources_can_not_cut_off_the_owner_who_signed_in() {
    let mut site = site().await;
    let query = asks(&[]);
    let challenge = site.challenge(&query).await;
    let shown = site.passkey.sign_in(&Asked::to_sign_in(ORIGIN, HOST, &challenge));
    let slow = Arc::clone(&site.documents).lock_owned().await;
    let flood = async {
        while site.fetched.load(Ordering::SeqCst) == 0 {
            sleep(Duration::from_millis(5)).await;
        }
        let mut strangers = Vec::new();
        for n in 0..40 {
            strangers.push(site.unfinished(&format!("203.0.113.{n}")).await);
        }
        let closed = timeout(PATIENCE, strangers[0].read_to_end(&mut Vec::new())).await;
        assert!(
            closed.is_ok(),
            "the newer ones took its place, and that of any older one"
        );
        drop(slow);
    };
    let (consent, ()) = tokio::join!(site.sign_in_with(&query, &shown), flood);
    assert_eq!(consent.status, 200, "{}", consent.body);
}
