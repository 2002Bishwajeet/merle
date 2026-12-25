#![allow(dead_code)] // guard: each test binary uses a different subset of these helpers

use std::fmt::Write as _;
use std::fs;
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use engine::{
    Account, AccountId, Address, Identities, Identity, LocalDraft, MailboxId, Protocol, SmtpServer, TlsMode,
};
use mail_store::{DATABASE, Passwords, Store, StoredMessage, give_root_key, open_server_profile};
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
        let draft = LocalDraft {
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

    /// `merle-server` on this profile, with none of the machine's own settings.
    pub fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_merle-server"));
        command
            .args(["serve", "--profile"])
            .arg(&self.profile)
            .current_dir(self.directory())
            .env_remove("RUST_LOG")
            .env_remove("RUST_MAIL_HOME")
            .env("CREDENTIALS_DIRECTORY", self.credentials())
            .env("MERLE_TEST_ANY_CERTIFICATE", "1");
        command
    }

    pub fn start(&self) -> Running {
        Running::new(&mut self.command())
    }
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
        let status = self.child.wait().unwrap();
        let took = started.elapsed();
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
        assert!(self.took < STOPS_WITHIN, "it took {:?}:\n{}", self.took, self.log);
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
