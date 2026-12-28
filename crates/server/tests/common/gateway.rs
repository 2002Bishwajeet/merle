//! A gateway in front of `merle-server serve`, and the owner's browser behind it.

#![allow(dead_code)] // guard: each test binary uses a different subset of these helpers

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;

use mail_mcp::testing::{Asked, Passkey};
use rustls::{ServerConnection, StreamOwned};
use serde_json::{Value, json};

use crate::common::{Home, Ran, Running, wait_until};

const COOKIE: &str = "__Host-merle-approvals";
/// The one header a gateway has to add, and what it says of the test itself.
const FORWARDED: &str = "X-Forwarded-For: 127.0.0.1\r\n";

/// A gateway with a certificate, whose own page is the document an agent describes itself with.
pub struct Gateway {
    /// Its name, with its port.
    pub host: String,
    pub server: SocketAddr,
}

impl Gateway {
    pub fn origin(&self) -> String {
        format!("https://{}", self.host)
    }

    pub fn client(&self) -> String {
        format!("https://{}/agent.json", self.host)
    }

    /// The lines that let the server be reached through it.
    pub fn settings(&self) -> String {
        let (host, port) = (&self.host, self.server.port());
        format!("public-host = {host}\npublic-port = {port}\ngateway = 127.0.0.1\n")
    }
}

/// Starts a gateway in front of the server of `home`, and says so to the server.
pub fn gateway(home: &Home) -> Gateway {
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
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n\
             {document}",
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

/// What `page` gives its script as `name`.
fn data(page: &str, name: &str) -> Value {
    let (_, rest) = page.split_once(&format!("data-{name}=\"")).unwrap();
    json!(rest.split('"').next().unwrap())
}

/// What a sign-in to approve sends gives the browser and the page.
pub struct Session {
    pub cookie: String,
    pub token: String,
}

/// The browser of the owner, who has a passkey.
pub struct Owner {
    pub web: reqwest::Client,
    origin: String,
    passkey: Passkey,
}

pub fn web() -> reqwest::Client {
    fixture::give_reqwest_tls();
    let web = reqwest::Client::builder().tls_danger_accept_invalid_certs(true);
    web.redirect(reqwest::redirect::Policy::none()).build().unwrap()
}

impl Owner {
    /// Adds a passkey with the `link` that the command line printed.
    pub async fn with(link: &str) -> Owner {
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
        let answer = self.answered(path, body, None).await;
        let (status, said) = (answer.status(), answer.text().await.unwrap());
        assert!(status.is_success(), "{path}: {status} {said}");
        serde_json::from_str(&said).unwrap()
    }

    async fn answered(&self, path: &str, body: &Value, session: Option<&Session>) -> reqwest::Response {
        let address = format!("{}{path}", self.origin);
        let mut request = self.web.post(address).header("origin", &self.origin);
        if let Some(Session { cookie, token }) = session {
            let cookie = format!("{COOKIE}={cookie}");
            request = request.header("cookie", cookie).header("x-merle-token", token);
        }
        request.json(body).send().await.unwrap()
    }

    /// Signs in on the page where agents' sends are approved.
    pub async fn signs_in_to_approve(&mut self) -> Session {
        let page = self.web.get(format!("{}/approve", self.origin));
        let page = page.send().await.unwrap().text().await.unwrap();
        let passkey = self.shows(&data(&page, "challenge"), &data(&page, "party"), false);
        let shown = json!({ "passkey": passkey });
        let answer = self.answered("/approve/sign-in", &shown, None).await;
        let cookie = answer.headers()["set-cookie"].to_str().unwrap();
        let value = cookie.strip_prefix(&format!("{COOKIE}=")).unwrap();
        let cookie = value.split(';').next().unwrap().to_owned();
        let said: Value = answer.json().await.unwrap();
        let token = said["token"].as_str().unwrap().to_owned();
        Session { cookie, token }
    }

    /// What the page shows of `send`.
    pub async fn reads(&self, session: &Session, send: u64) -> Value {
        let body = json!({ "send": send });
        let answer = self.answered("/approve/waiting", &body, Some(session)).await;
        answer.json::<Value>().await.unwrap()["send"].take()
    }

    /// Approves `mail`, as the page showed it.
    pub async fn approves(&mut self, session: &Session, mail: &Value) {
        let (send, digest) = (&mail["id"], &mail["digest"]);
        let body = json!({ "send": send, "digest": digest });
        let made = self.answered("/approve/challenge", &body, Some(session)).await;
        let made: Value = made.json().await.unwrap();
        let passkey = self.shows(&made["challenge"], &made["party"], false);
        let body = json!({ "send": send, "approve": true, "passkey": passkey });
        let answer = self.answered("/approve/decide", &body, Some(session)).await;
        assert!(answer.status().is_success(), "{}", answer.text().await.unwrap());
    }

    /// Opens the `page` an agent sent the browser to, and allows it to read and draft. Where the browser goes then,
    /// and the ticket of the consent.
    pub async fn allows(&mut self, page: &str) -> (String, String) {
        let shown = self.web.get(page).send().await.unwrap().text().await.unwrap();
        let passkey = self.shows(&data(&shown, "challenge"), &data(&shown, "party"), false);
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
pub fn link(ran: Ran) -> String {
    let printed = ran.printed();
    let link = printed.trim_end().strip_prefix("passkey\t").unwrap();
    link.to_owned()
}

pub fn wait_until_open(server: &Running, gateway: &Gateway) {
    let answers = || TcpStream::connect(gateway.server).is_ok();
    wait_until("open endpoint", answers, || server.log());
}
