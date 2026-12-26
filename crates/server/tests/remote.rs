//! Agents elsewhere, who reach `merle-server serve` through a gateway with a grant the owner gave them
//! (docs/MCP.md). None of these needs the mail fixture.
#![cfg(target_os = "linux")]

mod common;
#[path = "../../mcp/tests/common/mod.rs"]
mod mcp;

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::os::unix::net::UnixDatagram;
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use common::{Home, Ran, Running, asked, random_secret, run, wait_until, with_mail};
use engine::AccountId;
use mail_mcp::testing::{Asked, Passkey};
use mail_store::{Agreement, ClientAction};
use rmcp::ServiceExt as _;
use rmcp::transport::StreamableHttpClientTransport;
use rmcp::transport::auth::{AuthClient, AuthorizationRequest, OAuthState};
use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;
use rustls::{ServerConnection, StreamOwned};
use serde_json::{Value, json};

/// The one header a gateway has to add, and what it says of the test itself.
const FORWARDED: &str = "X-Forwarded-For: 127.0.0.1\r\n";

/// A gateway with a certificate, whose own page is the document an agent describes itself with.
struct Gateway {
    /// Its name, with its port.
    host: String,
    server: SocketAddr,
}

impl Gateway {
    fn origin(&self) -> String {
        format!("https://{}", self.host)
    }

    fn client(&self) -> String {
        format!("https://{}/agent.json", self.host)
    }

    /// The lines that let the server be reached through it.
    fn settings(&self) -> String {
        let (host, port) = (&self.host, self.server.port());
        format!("public-host = {host}\npublic-port = {port}\ngateway = 127.0.0.1\n")
    }
}

/// Starts a gateway in front of the server of `home`, and says so to the server.
fn gateway(home: &Home) -> Gateway {
    let identity = mail_smime::testing::self_signed("gateway@rust-mail.test");
    let certificate = identity.certificate().to_der().unwrap();
    let tls = fixture::server_tls_config(certificate, identity.key_der().to_vec());
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let free = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let server = free.local_addr().unwrap();
    let gateway = Gateway {
        host: format!("localhost:{port}"),
        server,
    };
    let document = json!({
        "client_id": gateway.client(),
        "client_name": "Test agent",
        "redirect_uris": ["http://localhost/callback"],
    })
    .to_string();
    std::thread::spawn(move || {
        for client in listener.incoming() {
            let connection = ServerConnection::new(Arc::clone(&tls)).unwrap();
            let (stream, document) = (StreamOwned::new(connection, client.unwrap()), document.clone());
            std::thread::spawn(move || pass_on(BufReader::new(stream), server, &document));
        }
    });
    drop(home.store());
    std::fs::write(home.profile.join("merle.conf"), gateway.settings()).unwrap();
    gateway
}

/// Hands one request to the `server` and its answer back.
fn pass_on(
    mut client: BufReader<StreamOwned<ServerConnection, TcpStream>>,
    server: SocketAddr,
    document: &str,
) -> std::io::Result<()> {
    let (mut head, mut length) = (String::new(), 0);
    loop {
        let start = head.len();
        client.read_line(&mut head)?;
        let line = head[start..].to_ascii_lowercase();
        if let Some(value) = line.strip_prefix("content-length:") {
            length = value.trim().parse().map_err(std::io::Error::other)?;
        }
        if line.trim().is_empty() {
            head.truncate(start);
            break;
        }
    }
    let mut body = vec![0; length];
    client.read_exact(&mut body)?;
    let answer = if head.starts_with("GET /agent.json ") {
        format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{document}",
            document.len()
        )
        .into_bytes()
    } else {
        let mut server = TcpStream::connect(server)?;
        server.write_all(format!("{head}{FORWARDED}\r\n").as_bytes())?;
        server.write_all(&body)?;
        let mut answer = Vec::new();
        server.read_to_end(&mut answer)?;
        answer
    };
    client.get_mut().write_all(&answer)?;
    client.get_mut().conn.send_close_notify();
    client.get_mut().flush()
}

/// The browser of the owner, who has a passkey.
struct Owner {
    web: reqwest::Client,
    origin: String,
    passkey: Passkey,
}

fn web() -> reqwest::Client {
    fixture::give_reqwest_tls();
    let web = reqwest::Client::builder().tls_danger_accept_invalid_certs(true);
    web.redirect(reqwest::redirect::Policy::none()).build().unwrap()
}

impl Owner {
    /// Adds a passkey with the `link` that the command line printed.
    async fn with(link: &str) -> Owner {
        let (page, code) = link.split_once('#').unwrap();
        let mut owner = Owner {
            web: web(),
            origin: page.strip_suffix("/passkey").unwrap().to_owned(),
            passkey: Passkey::generate(),
        };
        assert!(owner.web.get(page).send().await.unwrap().status().is_success());
        let started = owner.posts("/passkey/start", &json!({ "code": code })).await;
        let shown = owner.shows(&started["challenge"], &started["party"], true);
        owner
            .posts("/passkey/finish", &json!({ "code": code, "passkey": shown }))
            .await;
        owner
    }

    fn shows(&mut self, challenge: &Value, party: &Value, new: bool) -> Value {
        let (challenge, party) = (challenge.as_str().unwrap(), party.as_str().unwrap());
        if new {
            self.passkey.add(&Asked::to_add(&self.origin, party, challenge))
        } else {
            self.passkey
                .sign_in(&Asked::to_sign_in(&self.origin, party, challenge))
        }
    }

    async fn posts(&self, path: &str, body: &Value) -> Value {
        let request = self
            .web
            .post(format!("{}{path}", self.origin))
            .header("origin", &self.origin);
        let answer = request.json(body).send().await.unwrap();
        let (status, said) = (answer.status(), answer.text().await.unwrap());
        assert!(status.is_success(), "{path}: {status} {said}");
        serde_json::from_str(&said).unwrap()
    }

    /// Opens the `page` an agent sent the browser to, and allows it to read and draft. Where the browser goes then,
    /// and the ticket of the consent.
    async fn allows(&mut self, page: &str) -> (String, String) {
        let shown = self.web.get(page).send().await.unwrap().text().await.unwrap();
        let data = |name: &str| {
            let (_, rest) = shown.split_once(&format!("data-{name}=\"")).unwrap();
            json!(rest.split('"').next().unwrap())
        };
        let passkey = self.shows(&data("challenge"), &data("party"), false);
        let request = page.split_once('?').unwrap().1;
        let asked = self
            .posts(
                "/authorize/sign-in",
                &json!({ "request": request, "passkey": passkey }),
            )
            .await;
        assert_eq!(
            (&asked["client"], &asked["is_local"]),
            (&json!("Test agent"), &json!(true))
        );
        let ticket = asked["ticket"].as_str().unwrap().to_owned();
        let decision = json!({
            "ticket": ticket, "allow": true, "label": "Notes", "scopes": asked["scopes"], "accounts": [1],
        });
        let decided = self.posts("/authorize/decide", &decision).await;
        (decided["location"].as_str().unwrap().to_owned(), ticket)
    }
}

/// The link that `passkey add` printed.
fn link(ran: Ran) -> String {
    let printed = ran.printed();
    let link = printed.trim_end().strip_prefix("passkey\t").unwrap();
    link.to_owned()
}

fn wait_until_open(server: &Running, gateway: &Gateway) {
    let answers = || TcpStream::connect(gateway.server).is_ok();
    wait_until("open endpoint", answers, || server.log());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_mcp_client_signs_in_through_a_gateway_and_calls_a_tool() {
    let home = Home::new();
    with_mail(&home, "Lunch at noon");
    let gateway = gateway(&home);
    let link = link(asked(&home, "passkey add"));
    let server = home.start();
    wait_until_open(&server, &gateway);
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
fn grants_and_passkeys_are_listed_and_ended_from_the_command_line() {
    let home = Home::new();
    let gateway = gateway(&home);
    let (mut store, passwords) = home.open();
    let key = passwords.token_key().unwrap();
    let now = SystemTime::now();
    let agreement = Agreement {
        label: "Notes".into(),
        scopes: vec!["read".into()],
        accounts: vec![AccountId(1), AccountId(2)],
        client_id: gateway.client(),
        resource: format!("{}/mcp", gateway.origin()),
        redirect_uri: "http://localhost/callback".into(),
        challenge: "challenge".into(),
    };
    let grants = [(); 3].map(|()| store.agree(&agreement, &key, now).unwrap().0);
    let link = link(asked(&home, "passkey add"));
    let (page, code) = link.split_once('#').unwrap();
    assert_eq!(page, format!("{}/passkey", gateway.origin()));
    let passkey = store
        .add_passkey(code, b"one", &[4; 65], 0, &key, now)
        .unwrap()
        .unwrap();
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
            ("mail", &line),
            ("address", fixture::ALICE.email),
        ] {
            let shown = fixture::shows(capture.as_bytes(), secret.as_bytes());
            assert!(!shown, "the {name} is in capture {number}");
        }
    }
}
