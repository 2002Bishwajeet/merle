#![allow(dead_code)] // guard: each test binary uses a different subset of these helpers

use std::fmt::Write as _;
use std::fs;
use std::io::{BufRead as _, BufReader, Lines, Read as _, Write as _};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use engine::{
    Account, AccountId, Address, Envelope, Flags, Identities, Identity, LocalDraft, Mailbox, MailboxId,
    MailboxRole, MessageSummary, Protocol, SmtpServer, TlsMode, Uid,
};
use mail_pgp::testing::{TestKey, secret_parts};
use mail_service::openpgp::Keys;
use mail_store::{DATABASE, Passwords, Store, StoredMessage, give_root_key, open_server_profile};
use rustls::{ServerConnection, StreamOwned};
use tempfile::TempDir;

pub const PATIENCE: Duration = Duration::from_secs(60);
/// What the server has to exit within once it is told to stop.
pub const STOPS_WITHIN: Duration = Duration::from_secs(10);

pub fn random() -> [u8; 32] {
    let mut bytes = [0; 32];
    let mut source = fs::File::open("/dev/urandom").unwrap();
    source.read_exact(&mut bytes).unwrap();
    bytes
}

/// A secret no other test uses, of 64 letters and digits.
pub fn random_secret() -> String {
    random().iter().map(|byte| format!("{byte:02x}")).collect()
}

pub fn person(email: &str) -> Address {
    Address {
        name: None,
        email: email.into(),
    }
}

/// The account of `email` at the fixture, read over `protocol` on `port`.
pub fn account(id: u64, email: &str, protocol: Protocol, port: u16) -> Account {
    Account {
        id: AccountId(id),
        name: None,
        protocol,
        host: fixture::HOST.into(),
        port,
        tls: TlsMode::Implicit,
        username: email.into(),
        smtp: SmtpServer {
            port: fixture::SMTPS_PORT,
            ..SmtpServer::named_like(fixture::HOST, email)
        },
        identities: Identities::new(Identity {
            name: None,
            email: email.into(),
            reply_to: None,
            signature: String::new(),
        }),
        oauth: None,
    }
}

pub fn alice() -> Account {
    account(1, fixture::ALICE.email, Protocol::Imap, fixture::IMAPS_PORT)
}

/// A server's profile, and the credentials systemd would give the server.
pub struct Home {
    directory: TempDir,
    pub profile: PathBuf,
    pub root: [u8; 32],
}

impl Home {
    pub fn new() -> Home {
        let directory = tempfile::tempdir().unwrap();
        let profile = directory.path().join("profile");
        Home::at(directory, profile)
    }

    pub fn at(directory: TempDir, profile: PathBuf) -> Home {
        let home = Home {
            directory,
            profile,
            root: random(),
        };
        fs::create_dir(home.credentials()).unwrap();
        give_root_key(&home.credentials(), home.root);
        home
    }

    pub fn directory(&self) -> &Path {
        self.directory.path()
    }

    pub fn credentials(&self) -> PathBuf {
        self.directory().join("credentials")
    }

    pub fn database(&self) -> PathBuf {
        self.profile.join(DATABASE)
    }

    pub fn open(&self) -> (Store, Passwords) {
        let (opened, passwords) = open_server_profile(&self.profile, &self.credentials()).unwrap();
        (opened.store, passwords.unwrap())
    }

    pub fn store(&self) -> Store {
        self.open().0
    }

    pub fn save(&self, account: &Account, password: &str) {
        let (mut store, passwords) = self.open();
        store.save_account(account).unwrap();
        passwords.set(&account.host, &account.username, password).unwrap();
    }

    /// Hands a draft from `account` to bob, with `text` as its subject and body, over to be sent now.
    pub fn send(&self, id: u64, account: &Account, text: &str) {
        self.send_signed(id, account, text, false);
    }

    /// As [`Home::send`], signed with the sender's key if `sign`.
    pub fn send_signed(&self, id: u64, account: &Account, text: &str, sign: bool) {
        let draft = LocalDraft {
            sign,
            to: vec![person(fixture::BOB.email)],
            subject: text.into(),
            text: text.into(),
            plain: true,
            ..LocalDraft::new(id, account.id, person(&account.username))
        };
        let mut store = self.store();
        store.put_draft(&draft).unwrap();
        store.hand_over(id, None).unwrap();
    }

    /// `merle-server serve` on this profile, with none of the machine's own settings.
    pub fn command(&self) -> Command {
        self.asked(&["serve"])
    }

    /// `merle-server` asked for `words` on this profile, with none of the machine's own settings.
    pub fn asked(&self, words: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_merle-server"));
        command
            .args(words)
            .arg("--profile")
            .arg(&self.profile)
            .current_dir(self.directory())
            .env_remove("RUST_LOG")
            .env_remove("RUST_MAIL_HOME")
            .env("CREDENTIALS_DIRECTORY", self.credentials())
            .env("MERLE_TEST_ANY_CERTIFICATE", "1")
            .env("MERLE_TEST_LOOK", "100");
        command
    }

    pub fn start(&self) -> Running {
        Running::new(&mut self.command())
    }
}

/// What a command printed, logged and exited with.
#[derive(Debug, PartialEq, Eq)]
pub struct Ran {
    pub code: Option<i32>,
    pub printed: String,
    pub log: String,
}

impl Ran {
    pub fn printed(self) -> String {
        assert_eq!(self.code, Some(0), "{}", self.log);
        self.printed
    }

    /// The log of a command that has to fail with `code`, and print nothing.
    pub fn failed(self, code: i32) -> String {
        assert_eq!((self.code, &*self.printed), (Some(code), ""), "{}", self.log);
        self.log
    }
}

/// What `merle-server` does with the words of `line`, on the profile of `home`.
pub fn asked(home: &Home, line: &str) -> Ran {
    let words: Vec<&str> = line.split_whitespace().collect();
    run(&mut home.asked(&words), "")
}

/// An OpenPGP key of the owner's, as they bring it to a server.
pub struct LockedKey {
    pub fingerprint: String,
    /// The secret key as a store keeps it, without its passphrase.
    pub secret: Vec<u8>,
    /// The secret key under its passphrase.
    pub armored: String,
}

/// A new Curve25519 key of `email`.
pub fn locked_key(email: &str, passphrase: &str) -> LockedKey {
    let elsewhere = Home::new();
    let mut store = elsewhere.store();
    let fingerprint = TestKey::new(&[email]).save(&mut Keys(&mut store)).fingerprint();
    LockedKey {
        armored: mail_pgp::export_secret_key(&fingerprint, passphrase, &Keys(&mut store)).unwrap(),
        secret: store.secret_keys().unwrap().remove(0),
        fingerprint: fingerprint.0,
    }
}

/// Whether `output` shows any part of `secret`, an OpenPGP key, that its public key lacks.
pub fn has_part_of(output: &[u8], secret: &[u8]) -> bool {
    secret_parts(secret)
        .iter()
        .any(|part| fixture::shows(output, part))
}

/// Alice's account with two messages agents may see: one whose text is `line`, and one not downloaded yet.
pub fn with_mail(home: &Home, line: &str) {
    home.save(&alice(), "secret");
    let mut store = home.store();
    let inbox = Mailbox {
        name: "INBOX".into(),
        delimiter: Some('/'),
        role: Some(MailboxRole::Inbox),
        spare_role: None,
        sync: None,
    };
    let inbox = store.save_mailbox(alice().id, &inbox).unwrap();
    let message = |uid| MessageSummary {
        uid: Uid::new(uid).unwrap(),
        flags: Flags::default(),
        envelope: Envelope {
            subject: Some(line.to_owned()),
            ..Envelope::default()
        },
        modseq: None,
    };
    let ids = store.add_messages(inbox, &[message(1), message(2)]).unwrap();
    let raw = format!("From: bob@example.com\r\nSubject: {line}\r\n\r\n{line}\r\n");
    store.save_body(ids[0], raw.as_bytes()).unwrap();
    asked(home, "agents on").printed();
    asked(home, &format!("agents show {}", alice().id.0)).printed();
}

/// Runs `command` with `input` piped in.
pub fn run(command: &mut Command, input: &str) -> Ran {
    let command = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().unwrap();
    // A command that needs no password may be gone before it is written.
    child
        .stdin
        .take()
        .unwrap()
        .write_all(format!("{input}\n").as_bytes())
        .ok();
    let output = child.wait_with_output().unwrap();
    Ran {
        code: output.status.code(),
        printed: String::from_utf8(output.stdout).unwrap(),
        log: String::from_utf8(output.stderr).unwrap(),
    }
}

/// `command` in `directory`, by a shell that lets a crash write a core file, which only the process itself
/// then prevents.
pub fn allowed_core_files(command: &Command, directory: &Path) -> Command {
    let mut shell = Command::new("sh");
    shell.args(["-c", "ulimit -c unlimited; exec \"$@\"", "sh"]);
    shell.arg(command.get_program()).args(command.get_args());
    for (name, value) in command.get_envs() {
        if let Some(value) = value {
            shell.env(name, value);
        }
    }
    shell.current_dir(directory);
    shell
}

/// Whether the machine runs systemd and lets the tests use it, as in CI.
pub fn has_systemd_and_sudo() -> bool {
    let sudo_works = Command::new("sudo").args(["-n", "true"]).output();
    Path::new("/run/systemd/system").is_dir() && sudo_works.is_ok_and(|output| output.status.success())
}

pub fn sudo(arguments: &[&str]) -> String {
    let output = Command::new("sudo").arg("-n").args(arguments).output().unwrap();
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{arguments:?}: {said}");
    String::from_utf8(output.stdout).unwrap()
}

/// What `id` says of the user of the tests, such as its name for `-un`.
pub fn id(what: &str) -> String {
    let output = Command::new("id").arg(what).output().unwrap();
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// A running server and what it has logged.
pub struct Running {
    child: Child,
    log: Arc<Mutex<String>>,
    reading: Option<std::thread::JoinHandle<()>>,
}

impl Running {
    pub fn new(command: &mut Command) -> Running {
        let mut child = command.stderr(Stdio::piped()).spawn().unwrap();
        let log = Arc::new(Mutex::new(String::new()));
        let (lines, kept) = (BufReader::new(child.stderr.take().unwrap()), Arc::clone(&log));
        let reading = std::thread::spawn(move || {
            for line in lines.split(b'\n') {
                let line = line.unwrap();
                writeln!(kept.lock().unwrap(), "{}", String::from_utf8_lossy(&line)).unwrap();
            }
        });
        Running {
            child,
            log,
            reading: Some(reading),
        }
    }

    /// What it reads and what it prints, of a command that pipes them.
    pub fn pipes(&mut self) -> (ChildStdin, Lines<BufReader<ChildStdout>>) {
        let printed = BufReader::new(self.child.stdout.take().unwrap()).lines();
        (self.child.stdin.take().unwrap(), printed)
    }

    pub fn id(&self) -> u32 {
        self.child.id()
    }

    pub fn log(&self) -> String {
        self.log.lock().unwrap().clone()
    }

    pub fn wait_for_log(&self, text: &str) {
        wait_until(
            &format!("{text:?} in the log"),
            || self.log().contains(text),
            || self.log(),
        );
    }

    /// Sends the server `signal`, such as `TERM`, and waits until it exits.
    pub fn stop(self, signal: &str) -> Stopped {
        let id = self.id().to_string();
        let sent = Command::new("kill").args(["-s", signal, &id]).status().unwrap();
        assert!(sent.success(), "{}", self.log());
        self.wait()
    }

    pub fn wait(mut self) -> Stopped {
        let started = Instant::now();
        let log = Arc::clone(&self.log);
        let mut status = None;
        wait_until(
            "exit",
            || {
                status = self.child.try_wait().unwrap();
                status.is_some()
            },
            || log.lock().unwrap().clone(),
        );
        let took = started.elapsed();
        let status = status.expect("waited until it exited");
        self.reading.take().unwrap().join().unwrap();
        let log = self.log();
        Stopped { status, took, log }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.child.kill().ok();
        self.child.wait().ok();
    }
}

pub struct Stopped {
    pub status: ExitStatus,
    pub took: Duration,
    pub log: String,
}

impl Stopped {
    pub fn cleanly(self) -> String {
        assert_eq!(self.status.code(), Some(0), "{}", self.log);
        self.log
    }
}

/// Waits until `done`, or fails with what `why` tells.
pub fn wait_until(what: &str, mut done: impl FnMut() -> bool, why: impl Fn() -> String) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < PATIENCE, "no {what}: {}", why());
        std::thread::sleep(Duration::from_millis(50));
    }
}

pub fn mailbox(store: &Store, account: AccountId, name: &str) -> Option<MailboxId> {
    let mailboxes = store.mailboxes(account).unwrap();
    mailboxes
        .into_iter()
        .find(|(_, mailbox)| mailbox.name == name)
        .map(|(id, _)| id)
}

/// The messages stored in `account`'s mailbox `name`, oldest first.
pub fn stored(store: &Store, account: AccountId, name: &str) -> Vec<StoredMessage> {
    let Some(mailbox) = mailbox(store, account, name) else {
        return Vec::new();
    };
    let uids = store.uids(mailbox).unwrap();
    uids.into_iter()
        .map(|uid| {
            store
                .message_at(mailbox, uid)
                .unwrap()
                .expect("a listed message is stored")
        })
        .collect()
}

pub fn holds(store: &Store, account: AccountId, subject: &str) -> bool {
    let messages = stored(store, account, "INBOX");
    messages
        .iter()
        .any(|message| message.envelope.subject.as_deref() == Some(subject))
}

pub fn due(store: &Store, account: AccountId) -> bool {
    store.any_draft_due(account, SystemTime::now()).unwrap()
}

/// A port that passes connections on to the fixture's IMAP server until it has passed on a number of
/// bytes, then goes quiet, as a link that fails without a word does.
pub struct Link {
    pub port: u16,
    left: Arc<AtomicUsize>,
    open: Arc<Mutex<Vec<TcpStream>>>,
}

impl Link {
    pub fn quiet_after(bytes: usize) -> Link {
        let listener = TcpListener::bind((fixture::HOST, 0)).unwrap();
        let link = Link {
            port: listener.local_addr().unwrap().port(),
            left: Arc::new(AtomicUsize::new(bytes)),
            open: Arc::default(),
        };
        let (left, open) = (Arc::clone(&link.left), Arc::clone(&link.open));
        std::thread::spawn(move || {
            for client in listener.incoming() {
                let client = client.unwrap();
                let server = TcpStream::connect((fixture::HOST, fixture::IMAPS_PORT)).unwrap();
                let ends = [&client, &server].map(|end| end.try_clone().unwrap());
                open.lock().unwrap().extend(ends);
                let (up, down) = (client.try_clone().unwrap(), server.try_clone().unwrap());
                std::thread::spawn(move || std::io::copy(&mut &up, &mut &server));
                let left = Arc::clone(&left);
                std::thread::spawn(move || pass(down, client, &left));
            }
        });
        link
    }

    pub fn is_quiet(&self) -> bool {
        self.left.load(Ordering::SeqCst) == 0
    }

    /// Drops every connection there is.
    pub fn cut(&self) {
        for end in self.open.lock().unwrap().drain(..) {
            end.shutdown(Shutdown::Both).ok();
        }
    }
}

/// How a mail server answers a command it refuses: with `with`, the command's line and then `text`.
pub struct Refusal {
    pub command: &'static str,
    pub with: &'static str,
    pub text: String,
}

/// Starts an IMAP server that refuses what `refusal` says, and has one message in its Inbox. Returns its
/// port.
pub fn refusing(refusal: Refusal) -> u16 {
    scripted(move |stream| answer(stream, &refusal))
}

/// As [`refusing`], for a server that takes every command.
pub fn accepting() -> u16 {
    refusing(Refusal {
        command: "nothing a client says",
        with: "NO",
        text: String::new(),
    })
}

/// Starts an SMTP server that takes any sign-in with an OAuth token. Returns its port.
pub fn submitting() -> u16 {
    scripted(|mut stream| {
        stream.get_mut().write_all(b"220 ready\r\n")?;
        let mut line = String::new();
        while stream.read_line(&mut line)? > 0 {
            let answer: &[u8] = match &line[..4] {
                "EHLO" => b"250-here\r\n250 AUTH XOAUTH2\r\n",
                "AUTH" => b"235 welcome\r\n",
                _ => b"250 done\r\n",
            };
            stream.get_mut().write_all(answer)?;
            line.clear();
        }
        Ok(())
    })
}

type Client = BufReader<StreamOwned<ServerConnection, TcpStream>>;

/// Starts a mail server that treats each client as `answer` does. Returns its port.
fn scripted(answer: impl Fn(Client) -> std::io::Result<()> + Send + Sync + 'static) -> u16 {
    let identity = mail_smime::testing::self_signed("server@rust-mail.test");
    let certificate = identity.certificate().to_der().unwrap();
    let tls = fixture::server_tls_config(certificate, identity.key_der().to_vec());
    let listener = TcpListener::bind((fixture::HOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let answer = Arc::new(answer);
    std::thread::spawn(move || {
        for client in listener.incoming() {
            let connection = ServerConnection::new(Arc::clone(&tls)).unwrap();
            let stream = BufReader::new(StreamOwned::new(connection, client.unwrap()));
            let answer = Arc::clone(&answer);
            std::thread::spawn(move || answer(stream));
        }
    });
    port
}

/// Answers a client until it is gone.
fn answer(mut stream: Client, refusal: &Refusal) -> std::io::Result<()> {
    stream
        .get_mut()
        .write_all(b"* OK [CAPABILITY IMAP4rev1 SASL-IR AUTH=XOAUTH2] ready\r\n")?;
    let mut line = String::new();
    while stream.read_line(&mut line)? > 0 {
        let (tag, command) = line.trim_end().split_once(' ').unwrap_or_default();
        let answer = match command.starts_with(refusal.command) {
            true => format!("{tag} {} {command} {}\r\n", refusal.with, refusal.text),
            false => format!("{}{tag} OK done\r\n", data(command)),
        };
        stream.get_mut().write_all(answer.as_bytes())?;
        line.clear();
    }
    Ok(())
}

fn data(command: &str) -> &'static str {
    let answers = [
        ("CAPABILITY", "* CAPABILITY IMAP4rev1 SASL-IR AUTH=XOAUTH2\r\n"),
        ("LIST", "* LIST () \"/\" INBOX\r\n"),
        (
            "SELECT",
            "* 1 EXISTS\r\n* OK [UIDVALIDITY 1] valid\r\n* OK [UIDNEXT 2] next\r\n",
        ),
        ("UID SEARCH", "* SEARCH 1\r\n"),
    ];
    let answer = answers.iter().find(|(name, _)| command.starts_with(name));
    answer.map_or("", |(_, data)| data)
}

fn pass(mut from: TcpStream, mut to: TcpStream, left: &AtomicUsize) {
    let mut buffer = [0; 1024];
    while let Ok(read @ 1..) = from.read(&mut buffer) {
        let take = |left: usize| Some(left.saturating_sub(read));
        let allowed = left.try_update(Ordering::SeqCst, Ordering::SeqCst, take).unwrap();
        if to.write_all(&buffer[..read.min(allowed)]).is_err() {
            return;
        }
    }
}
