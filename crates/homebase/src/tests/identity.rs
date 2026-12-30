//! A small fake identity: an HTTPS server on this machine that answers as odin-core does, for one login.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use engine::oauth::{url_decode, url_encode};
use rustls::{ServerConnection, StreamOwned};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use ureq::config::Config;
use ureq::http::Uri;
use ureq::tls::TlsConfig;
use ureq::unversioned::resolver::{ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::{DefaultConnector, NextTimeout};
use uuid::{Uuid, uuid};

use crate::Login;
use crate::crypto::{Envelope, Exchange, Key, WriteOnlyKey, aes_cbc_decrypt, decode, random, sealing};
use crate::drive::tests::WRITE_ONLY_KEY;
use crate::drive::{DriveKeys, KeyHeader, LockedHeader};
use crate::login::config;

pub(super) const DOMAIN: &str = "frodo.example.com";
pub(super) const ADDRESS: &str = "frodo@rust-mail.test";
pub(super) const PASSWORD: &str = "app-password-9f3c";
pub(super) const OLD: (&str, &str) = ("AAAA", "an old keyring\nin armour");
pub(super) const CURRENT: (&str, &str) = ("BBBB", "the current keyring\nin armour");

/// What anyone may ask an identity.
pub(super) const IDENT: &str = "GET /api/guest/v1/auth/ident";
const FILES: &str = "/api/v2/drives/92bbcad8-3558-417b-9376-9976c086a674/files";

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Drive {
    Private,
    /// Private, and no browser of the owner's has filled in this app's copy of its key.
    PrivateWithoutOurKey,
    Older,
    Missing,
}

/// How the owner's browser comes back from the sign-in.
pub(super) enum Owner {
    Agrees,
    Declines,
}

/// What a request asked, with its body decrypted.
#[derive(Clone)]
pub(super) struct Asked {
    pub(super) line: String,
    pub(super) host: String,
    pub(super) body: Value,
}

pub(super) struct Identity {
    drive: Drive,
    at: SocketAddr,
    token: Vec<u8>,
    shared_secret: Key,
    app_key: Key,
    drive_key: Key,
    write_only: WriteOnlyKey,
    files: Vec<Value>,
    /// How many files a page holds at most.
    page: usize,
    /// Requests that go wrong, and the status they are answered with.
    failing: Vec<(String, u16)>,
    /// The answer to the exchange that has this digest.
    issued: Mutex<Option<(String, Value)>>,
    asked: Mutex<Vec<Asked>>,
}

impl Identity {
    pub(super) fn with(drive: Drive) -> Arc<Identity> {
        Identity::serve(drive, 100, &[])
    }

    pub(super) fn paging(drive: Drive, page: usize) -> Arc<Identity> {
        Identity::serve(drive, page, &[])
    }

    pub(super) fn failing(drive: Drive, failing: &[(&str, u16)]) -> Arc<Identity> {
        Identity::serve(drive, 100, failing)
    }

    fn serve(drive: Drive, page: usize, failing: &[(&str, u16)]) -> Arc<Identity> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut identity = Identity {
            drive,
            at: listener.local_addr().unwrap(),
            token: random::<49>().unwrap().to_vec(),
            shared_secret: Key::new(random().unwrap()),
            app_key: Key::new(random().unwrap()),
            drive_key: Key::new(random().unwrap()),
            write_only: write_only_key(),
            files: Vec::new(),
            page,
            failing: failing
                .iter()
                .map(|(line, status)| ((*line).to_owned(), *status))
                .collect(),
            issued: Mutex::default(),
            asked: Mutex::default(),
        };
        let (old, current) = (
            uuid!("00000000-0000-4000-8000-000000000001"),
            uuid!("00000000-0000-4000-8000-000000000002"),
        );
        let keyring = |(fingerprint, armour): (&str, &str)| json!({ "secretKeyArmored": armour, "fingerprintHex": fingerprint, "userId": ADDRESS });
        let current_is = json!({ "keyFileUniqueId": current, "fingerprintHex": CURRENT.0 });
        identity.files = vec![
            identity.file(7301, old, &keyring(OLD)),
            identity.file(7302, Uuid::new_v4(), &current_is),
            identity.file(7304, Uuid::new_v4(), &json!({ "label": "Another device" })),
            identity.file(7301, current, &keyring(CURRENT)),
        ];
        let identity = Arc::new(identity);
        let server = mail_smime::testing::self_signed("identity@rust-mail.test");
        let certificate = server.certificate().to_der().unwrap();
        let tls = fixture::server_tls_config(certificate, server.key_der().to_vec());
        let serving = Arc::clone(&identity);
        thread::spawn(move || {
            for stream in listener.incoming() {
                let connection = ServerConnection::new(Arc::clone(&tls)).unwrap();
                // A client that isn't one of HTTPS gets nothing.
                serving.answer(StreamOwned::new(connection, stream.unwrap())).ok();
            }
        });
        identity
    }

    /// Reaches this identity whatever the host, so that a request to another one is seen too.
    pub(super) fn agent(&self) -> ureq::Agent {
        #[derive(Debug)]
        struct Here(SocketAddr);
        impl Resolver for Here {
            fn resolve(
                &self,
                _: &Uri,
                _: &Config,
                _: NextTimeout,
            ) -> Result<ResolvedSocketAddrs, ureq::Error> {
                let mut addresses = self.empty();
                addresses.push(self.0);
                Ok(addresses)
            }
        }
        let tls = TlsConfig::builder().disable_verification(true).build();
        let config = config().tls_config(tls).build();
        ureq::Agent::with_parts(config, DefaultConnector::default(), Here(self.at))
    }

    /// The login that a sign-in gives.
    pub(super) fn login(&self) -> Login {
        Login {
            agent: self.agent(),
            identity: DOMAIN.to_owned(),
            token: STANDARD.encode(&self.token).into(),
            shared_secret: self.shared_secret.clone(),
            app_key: self.app_key.clone(),
        }
    }

    pub(super) fn asked(&self) -> Vec<Asked> {
        self.asked.lock().unwrap().clone()
    }

    /// The method and path of every request so far.
    pub(super) fn lines(&self) -> Vec<String> {
        self.asked().into_iter().map(|asked| asked.line).collect()
    }

    /// Does what the owner's browser does with a sign-in's page, and gives what it is shown when it comes
    /// back.
    pub(super) fn browse(&self, url: &str, owner: &Owner) -> String {
        let asked = query(url);
        let answer = match owner {
            // Without the drive the app can't be registered, and the page only lets the owner cancel.
            Owner::Agrees if self.drive != Drive::Missing => {
                self.consent(asked["public_key"].as_str().unwrap())
            }
            _ => "error=cancelled-by-user".to_owned(),
        };
        let state = asked["state"].as_str().unwrap();
        come_back(url, &format!("{answer}&state={}", url_encode(state)))
    }

    /// The identity's side of the key exchange: what the browser goes back with.
    fn consent(&self, public_key: &str) -> String {
        let (exchange, salt) = (Exchange::new().unwrap(), random::<16>().unwrap());
        let key = exchange.derive(public_key, &salt).unwrap();
        let seal = |value: &[u8]| serde_json::to_value(Envelope::seal(&key, value).unwrap()).unwrap();
        let (token, shared_secret) = (seal(&self.token), seal(&self.shared_secret[..]));
        let app_key = sealing::seal(&sealing::public_key(public_key), &self.app_key[..]);
        let login = json!({
            "base64SharedSecretCipher": shared_secret["data"],
            "base64SharedSecretIv": shared_secret["iv"],
            "base64ClientAuthTokenCipher": token["data"],
            "base64ClientAuthTokenIv": token["iv"],
            "cipher": "aes-cbc",
            "zkAppKey": STANDARD.encode(app_key),
        });
        *self.issued.lock().unwrap() = Some((STANDARD.encode(Sha256::digest(&key[..])), login));
        format!(
            "identity={DOMAIN}&public_key={}&salt={}",
            url_encode(&exchange.public_jwk_base64url()),
            url_encode(&STANDARD.encode(salt))
        )
    }

    fn keys(&self) -> DriveKeys {
        match self.drive {
            Drive::Older => DriveKeys::Shared(self.shared_secret.clone()),
            _ => DriveKeys::Private {
                drive: self.drive_key.clone(),
                write_only: Some(write_only_key()),
            },
        }
    }

    /// A file as a query gives it. The current keyring came over the wire sealed, as from another identity.
    fn file(&self, kind: u32, id: Uuid, content: &Value) -> Value {
        let key = KeyHeader::random().unwrap();
        let is_sealed = self.drive != Drive::Older && content["fingerprintHex"] == CURRENT.0;
        let header = match is_sealed {
            true => key.seal(&self.write_only),
            false => self.keys().lock(&key, &random().unwrap()),
        };
        json!({
            "fileState": "active",
            "fileMetadata": { "appData": {
                "fileType": kind,
                "uniqueId": id,
                "content": key.encrypt(content.to_string().as_bytes()),
            } },
            "sharedSecretEncryptedKeyHeader": header,
        })
    }

    /// Reads one request and answers it.
    fn answer(&self, stream: StreamOwned<ServerConnection, TcpStream>) -> std::io::Result<()> {
        let mut client = BufReader::new(stream);
        let mut head = String::new();
        while client.read_line(&mut head)? > 2 {}
        let mut body = vec![0; header(&head, "Content-Length").parse().unwrap_or(0)];
        client.read_exact(&mut body)?;
        let client = client.get_mut();
        client.write_all(self.answered(&head, &body).as_bytes())?;
        client.conn.send_close_notify();
        client.flush()
    }

    fn answered(&self, head: &str, body: &[u8]) -> String {
        let line = head.split(" HTTP/").next().unwrap().to_owned();
        let is_token = line == "POST /api/v2/youauth/token";
        let is_upload = line == format!("POST {FILES}");
        let body = if is_upload {
            self.uploaded(header(head, "Content-Type"), body)
        } else if is_token {
            serde_json::from_slice(body).unwrap()
        } else if body.is_empty() {
            Value::Null
        } else {
            let sealed: Envelope = serde_json::from_slice(body).unwrap();
            serde_json::from_slice(&sealed.open(&self.shared_secret).unwrap()).unwrap()
        };
        self.asked.lock().unwrap().push(Asked {
            line: line.clone(),
            host: header(head, "Host").to_owned(),
            body: body.clone(),
        });
        let authorization = header(head, "Authorization");
        let is_open = is_token || line == IDENT;
        let is_ours = is_open || authorization == format!("Bearer {}", STANDARD.encode(&self.token));
        let failing = self.failing.iter().find(|(failing, _)| *failing == line);
        let (status, answer) = match failing {
            // What a careless server says of a request that went wrong.
            Some((_, status)) => (*status, json!({ "token": authorization, "body": body })),
            None if is_ours => self.reply(&line, &body),
            None => (401, Value::Null),
        };
        let (mark, answer) = match status == 200 && !is_open && !is_upload {
            true => {
                let sealed = Envelope::seal(&self.shared_secret, answer.to_string().as_bytes()).unwrap();
                ("X-SSE: 1\r\n", serde_json::to_string(&sealed).unwrap())
            }
            false => ("", answer.to_string()),
        };
        format!(
            "HTTP/1.1 {status} Answer\r\n{mark}Location: https://elsewhere.example.com/\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n{answer}",
            answer.len()
        )
    }

    fn reply(&self, line: &str, body: &Value) -> (u16, Value) {
        if line == format!("POST {FILES}/query-batch") {
            return (200, self.query(body));
        }
        if line == format!("POST {FILES}") {
            return (200, json!({ "file": {} }));
        }
        match line {
            "POST /api/v2/youauth/token" => match self.issued.lock().unwrap().take() {
                Some((digest, login)) if body["secret_digest"] == digest => (200, login),
                _ => (404, Value::Null),
            },
            IDENT => (200, json!({ "odinId": DOMAIN, "version": 1.0 })),
            "GET /api/v2/mail/status" => {
                let has_drive = self.drive != Drive::Missing;
                (
                    200,
                    json!({
                        "tenantMailEnabled": true,
                        "driveProvisioned": has_drive,
                        "mailboxProvisioned": has_drive,
                        "primaryEmailAddress": has_drive.then_some(ADDRESS),
                        "mode": if self.drive == Drive::Older { "standard" } else { "encrypted" },
                    }),
                )
            }
            "GET /api/v2/auth/context" => (200, self.context()),
            "POST /api/v2/mail/app-passwords" => (
                200,
                json!({ "id": "7/a", "secret": PASSWORD, "label": body["label"], "createdAt": 1_798_574_567_000_i64 }),
            ),
            "DELETE /api/v2/mail/app-passwords/7%2Fa" => (204, Value::Null),
            _ => (404, Value::Null),
        }
    }

    fn context(&self) -> Value {
        let mut grant = json!({
            "permissionedDrive": {
                "drive": {
                    "alias": "92bbcad83558417b93769976c086a674",
                    "type": "37e3480a4cd74a41a421ed49866bf07e",
                },
                "permission": 3,
            },
            "isZeroKnowledge": self.drive != Drive::Older,
        });
        if self.drive == Drive::Private {
            let write_only = decode(WRITE_ONLY_KEY).unwrap();
            grant["zkAppKeyEncryptedStorageKey"] =
                sealing::zk_lock(&self.app_key, &self.drive_key[..]).into();
            grant["zkStorageKeyEncryptedWriteOnlyPrivateKey"] =
                sealing::zk_lock(&self.drive_key, &write_only).into();
        }
        let mut other = grant.clone();
        other["permissionedDrive"]["drive"]["alias"] = json!(Uuid::new_v4());
        let grants = match self.drive {
            Drive::Missing => vec![other],
            _ => vec![other, grant],
        };
        json!({ "permissionContext": { "permissionGroups": [
            { "driveGrants": null },
            { "driveGrants": grants },
        ] } })
    }

    fn query(&self, asked: &Value) -> Value {
        let wanted = asked["queryParams"]["fileType"].as_array().unwrap();
        let mut files = self.files.clone();
        files.retain(|file| wanted.contains(&file["fileMetadata"]["appData"]["fileType"]));
        let cursor = asked["resultOptionsRequest"]["cursorState"].as_str();
        let start: usize = cursor.map_or(0, |cursor| cursor.parse().unwrap());
        let end = files.len().min(start + self.page);
        json!({
            "searchResults": files[start..end],
            "hasMoreRows": end < files.len(),
            "cursorState": end.to_string(),
        })
    }

    /// The two parts of an upload, and the content of the file, opened with the keys that the drive has.
    fn uploaded(&self, kind: &str, form: &[u8]) -> Value {
        let boundary = kind.strip_prefix("multipart/form-data; boundary=").unwrap();
        let find = |bytes: &[u8], wanted: &str| {
            let mut windows = bytes.windows(wanted.len());
            windows.position(|window| window == wanted.as_bytes()).unwrap()
        };
        let mut parts = Vec::new();
        let mut rest = form.strip_prefix(format!("--{boundary}").as_bytes()).unwrap();
        while rest != b"--\r\n" {
            let (head, end) = (find(rest, "\r\n\r\n"), find(rest, &format!("\r\n--{boundary}")));
            parts.push((std::str::from_utf8(&rest[..head]).unwrap(), &rest[head + 4..end]));
            rest = &rest[end + 4 + boundary.len()..];
        }
        let [(first, instructions), (second, metadata)] = parts[..] else {
            panic!("an upload has two parts, not {}", parts.len());
        };
        assert_eq!(
            [first, second],
            [
                "\r\nContent-Disposition: form-data; name=\"instructions\"\r\nContent-Type: application/json",
                "\r\nContent-Disposition: form-data; name=\"metadata\"\r\nContent-Type: application/octet-stream",
            ]
        );
        let instructions: Value = serde_json::from_slice(instructions).unwrap();
        let iv = decode(instructions["transferIv"].as_str().unwrap()).unwrap();
        let descriptor = aes_cbc_decrypt(&self.shared_secret, &iv, metadata).unwrap();
        let descriptor: Value = serde_json::from_slice(&descriptor).unwrap();
        let header = &descriptor["encryptedKeyHeader"];
        let header: LockedHeader = serde_json::from_value(header.clone()).unwrap();
        let content = descriptor["fileMetadata"]["appData"]["content"].as_str().unwrap();
        let content = self.keys().open(&header).unwrap().decrypt(content).unwrap();
        let content: Value = serde_json::from_slice(&content).unwrap();
        json!({ "instructions": instructions, "descriptor": descriptor, "content": content })
    }
}

/// The value of a request's header, or nothing.
fn header<'a>(head: &'a str, name: &str) -> &'a str {
    let mut lines = head.lines().filter_map(|line| line.split_once(": "));
    let found = lines.find(|(given, _)| given.eq_ignore_ascii_case(name));
    found.map_or("", |(_, value)| value)
}

fn write_only_key() -> WriteOnlyKey {
    WriteOnlyKey::from_pkcs8(&decode(WRITE_ONLY_KEY).unwrap()).unwrap()
}

/// The query of an address, by name.
pub(super) fn query(url: &str) -> Value {
    let (_, query) = url.split_once('?').unwrap();
    let pairs = query.split('&').map(|pair| pair.split_once('=').unwrap());
    pairs
        .map(|(name, value)| (name.to_owned(), Value::from(url_decode(value))))
        .collect()
}

/// Sends the browser from the page at `url` back to Merle with `answer`, and gives the first line it gets.
pub(super) fn come_back(url: &str, answer: &str) -> String {
    let redirect = query(url)["redirect_uri"].as_str().unwrap().to_owned();
    let host = redirect.strip_prefix("http://").unwrap().trim_end_matches('/');
    let mut merle = TcpStream::connect(host).unwrap();
    // In one write, as browsers do: Merle answers and closes after its first read.
    let request = format!("GET /?{answer} HTTP/1.1\r\nHost: {host}\r\n\r\n");
    merle.write_all(request.as_bytes()).unwrap();
    let mut shown = String::new();
    BufReader::new(merle).read_line(&mut shown).unwrap();
    shown.trim_end().to_owned()
}
