//! `merle-server serve` against the local mail fixture (scripts/fixture/): it syncs and sends, stops
//! cleanly in the middle of either, and shows no secret. Each test resets the server, so nextest runs
//! them one at a time (`.config/nextest.toml`).
#![cfg(target_os = "linux")]

mod common;

use std::fs;
use std::net::TcpListener;
use std::os::unix::process::ExitStatusExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};

use common::{
    Home, Link, Running, STOPS_WITHIN, Stopped, account, alice, allowed_core_files, due,
    has_systemd_and_sudo, holds, id, random_secret, stored, sudo, wait_until,
};
use engine::{Action, Flags, Messages, Protocol, StoreMode};
use fixture::{ALICE, BOB, Imap};
use mail_pgp::testing::secret_parts;
use mail_service::openpgp;

fn fresh_fixture() -> bool {
    if !fixture::start() {
        return false;
    }
    fixture::reset();
    true
}

fn deliver(to: &fixture::Account, subject: &str) {
    deliver_with(to, subject, "\r\nHello\r\n");
}

/// As [`deliver`], with `rest` the last of its header, the empty line and the body.
fn deliver_with(to: &fixture::Account, subject: &str, rest: &str) {
    let message = format!(
        "From: Dan <dan@rust-mail.test>\r\nTo: {}\r\nSubject: {subject}\r\n\
         Message-ID: <{}@rust-mail.test>\r\n{rest}",
        to.email,
        random_secret()
    );
    let append = format!("APPEND INBOX {{{}}}", message.len());
    let reply = Imap::login(to).run(&append, Some(message.as_bytes())).unwrap();
    assert!(reply.status.starts_with("OK"), "{}", reply.status);
}

/// How many messages bob has at the fixture.
fn received() -> usize {
    let reply = Imap::login(&BOB).run("SELECT INBOX", None).unwrap();
    let count = reply
        .untagged
        .iter()
        .find_map(|answer| answer.line.strip_suffix(" EXISTS"));
    count.unwrap().trim_start_matches("* ").parse().unwrap()
}

const UP_TO_DATE: &str = "account 1 is up to date";

#[test]
fn mail_delivered_while_the_server_idles_is_stored_and_a_queued_draft_is_sent() {
    if !fresh_fixture() {
        return;
    }
    let home = Home::new();
    home.save(&alice(), ALICE.password);
    home.send(7, &alice(), "Hello");
    let running = home.start();
    running.wait_for_log(UP_TO_DATE);
    running.wait_for_log("account 1 sent draft 7");
    let store = home.store();
    assert_eq!(
        stored(&store, alice().id, "INBOX").len(),
        fixture::seeded("INBOX")
    );

    deliver(&ALICE, "While it idles");
    let arrived = || holds(&store, alice().id, "While it idles");
    wait_until("new mail", arrived, || running.log());
    wait_until("sent mail", || received() == 1, || running.log());
    running.stop("TERM").cleanly();
}

#[test]
fn a_synced_message_loads_no_pictures_even_when_the_app_always_does() {
    if !fresh_fixture() {
        return;
    }
    let host = TcpListener::bind((fixture::HOST, 0)).unwrap();
    host.set_nonblocking(true).unwrap();
    let picture = format!("http://{}/a.png", host.local_addr().unwrap());
    let html = format!(
        "Content-Type: text/html\r\n\r\n<p>Hello</p><img src=\"{picture}\" width=\"40\" height=\"40\">\r\n"
    );
    deliver_with(&BOB, "With a picture", &html);
    let home = Home::new();
    // Over POP3 the server stores the whole message by itself, over IMAP only its envelope.
    let whole = Protocol::Pop3 {
        delete_after_days: None,
    };
    let bob = account(1, BOB.email, whole, fixture::POP3S_PORT);
    home.save(&bob, BOB.password);
    let mut store = home.store();
    store
        .change_settings(|settings| settings.load_pictures = true)
        .unwrap();
    let running = home.start();
    running.wait_for_log(UP_TO_DATE);
    running.stop("TERM").cleanly();
    let synced = stored(&store, bob.id, "INBOX").pop().unwrap();
    let body = store.body(synced.id).unwrap().unwrap();
    assert!(String::from_utf8_lossy(&body).contains(&picture));
    let asked = host.accept().map(|_| ()).map_err(|error| error.kind());
    assert_eq!(asked, Err(std::io::ErrorKind::WouldBlock));
}

#[test]
fn imap_and_pop3_accounts_sync_side_by_side_and_queued_changes_reach_the_server() {
    if !fresh_fixture() {
        return;
    }
    deliver(&BOB, "Over POP3");
    let home = Home::new();
    let keep = Protocol::Pop3 {
        delete_after_days: None,
    };
    let bob = account(2, BOB.email, keep, fixture::POP3S_PORT);
    home.save(&alice(), ALICE.password);
    home.save(&bob, BOB.password);
    let running = home.start();
    running.wait_for_log(UP_TO_DATE);
    running.wait_for_log("account 2 is up to date");
    running.stop("TERM").cleanly();

    let mut store = home.store();
    assert!(holds(&store, bob.id, "Over POP3"));
    let newest = stored(&store, alice().id, "INBOX").pop().unwrap();
    let mut mailboxes = store.mailboxes(alice().id).unwrap();
    mailboxes.retain(|(_, mailbox)| mailbox.name == "INBOX");
    let uid = newest.uid.unwrap();
    let flag = Action::Flag {
        messages: Messages {
            mailbox: "INBOX".into(),
            uid_validity: mailboxes[0].1.sync.unwrap().uid_validity,
            uids: vec![uid],
        },
        mode: StoreMode::Add,
        flags: Flags {
            flagged: true,
            ..Flags::default()
        },
    };
    store.queue(alice().id, &flag).unwrap();
    let running = home.start();
    let mut imap = Imap::login(&ALICE);
    imap.run("SELECT INBOX", None).unwrap();
    let mut flagged = || {
        let reply = imap.run(&format!("UID FETCH {} FLAGS", uid.get()), None).unwrap();
        reply
            .untagged
            .iter()
            .any(|answer| answer.line.contains("\\Flagged"))
    };
    wait_until("flag on the server", &mut flagged, || running.log());
    running.stop("TERM").cleanly();
}

#[test]
fn snoozed_mail_due_comes_back_while_the_server_runs() {
    if !fresh_fixture() {
        return;
    }
    let home = Home::new();
    home.save(&alice(), ALICE.password);
    let running = home.start();
    running.wait_for_log(UP_TO_DATE);
    running.stop("TERM").cleanly();

    let mut store = home.store();
    let inbox = common::mailbox(&store, alice().id, "INBOX").unwrap();
    let snoozed = stored(&store, alice().id, "INBOX").pop().unwrap();
    let until = SystemTime::now() + Duration::from_secs(2);
    store.snooze(inbox, snoozed.thread, until).unwrap();
    let running = home.start();
    let back = || store.next_wake().unwrap().is_none();
    wait_until("mail back", back, || running.log());
    running.stop("TERM").cleanly();
}

/// A server told to stop part way through the sync of its account, and its home. The link goes quiet
/// part way through the mail, so the signal always comes in the middle of the sync.
fn stopped_during_a_sync() -> (Home, Stopped) {
    let home = Home::new();
    let link = Link::quiet_after(30_000);
    let through = account(1, ALICE.email, Protocol::Imap, link.port);
    home.save(&through, ALICE.password);
    let running = home.start();
    wait_until("quiet link", || link.is_quiet(), || running.log());
    let stopped = running.stop("TERM");
    (home, stopped)
}

#[test]
fn perf_sigterm_during_a_sync_exits_0_in_time_and_leaves_the_store_consistent() {
    if !fresh_fixture() {
        return;
    }
    let (_home, stopped) = stopped_during_a_sync();
    assert!(
        stopped.took < STOPS_WITHIN,
        "it took {:?}:\n{}",
        stopped.took,
        stopped.log
    );
    stopped.cleanly();
}

#[test]
fn sigterm_during_a_sync_exits_0_and_leaves_the_store_consistent() {
    if !fresh_fixture() {
        return;
    }
    let (home, stopped) = stopped_during_a_sync();
    let log = stopped.cleanly();
    assert!(!log.contains(UP_TO_DATE), "{log}");

    let count = |home: &Home| {
        let store = home.store();
        assert_eq!(store.damage().unwrap(), Vec::<String>::new());
        stored(&store, alice().id, "INBOX").len()
    };
    assert!(count(&home) <= fixture::seeded("INBOX"));
    home.store().save_account(&alice()).unwrap();
    let running = home.start();
    running.wait_for_log(UP_TO_DATE);
    running.stop("TERM").cleanly();
    assert_eq!(count(&home), fixture::seeded("INBOX"));
}

#[test]
fn unsent_mail_stays_queued_and_goes_out_at_the_next_start() {
    if !fresh_fixture() {
        return;
    }
    let home = Home::new();
    let mut unreachable = alice();
    unreachable.smtp.port = 1;
    home.save(&unreachable, ALICE.password);
    home.send(7, &unreachable, "Hello");
    let running = home.start();
    running.wait_for_log("account 1: draft 7 waits to be sent");
    running.stop("TERM").cleanly();
    assert_eq!((due(&home.store(), alice().id), received()), (true, 0));

    home.store().save_account(&alice()).unwrap();
    let running = home.start();
    running.wait_for_log("account 1 sent draft 7");
    running.stop("TERM").cleanly();
    assert_eq!((due(&home.store(), alice().id), received()), (false, 1));
}

/// The steps of docs/SECURITY-SERVER.md, "The test for "no secret in logs"".
#[test]
fn no_secret_is_logged_at_trace_level_by_a_sync_a_refused_sign_in_a_dropped_connection_or_a_crash() {
    if !fresh_fixture() {
        return;
    }
    let [password, wrong, body] = [random_secret(), random_secret(), random_secret()];
    fixture::add_account("carol", &password);
    let link = Link::quiet_after(usize::MAX);
    let home = Home::new();
    let carol = account(1, "carol@rust-mail.test", Protocol::Imap, link.port);
    home.save(&carol, &password);
    let mut store = home.store();
    mail_pgp::generate_key(&common::person(&carol.username), &mut openpgp::Keys(&mut store)).unwrap();
    let key = store.secret_keys().unwrap().remove(0);
    home.send_signed(7, &carol, &body, true);
    home.save(
        &account(2, BOB.email, Protocol::Imap, fixture::IMAPS_PORT),
        &wrong,
    );
    let mut command = home.command();
    command.env("RUST_LOG", "trace").env("RUST_BACKTRACE", "full");
    let running = Running::new(&mut command);
    running.wait_for_log(UP_TO_DATE);
    running.wait_for_log("account 1 sent draft 7");
    running.wait_for_log("account 2: its server refused the sign-in");
    link.cut();
    running.wait_for_log("account 1 can't reach its server");
    let worked = running.stop("TERM").cleanly();

    home.store().copy_secret_keys("COPIED").unwrap();
    home.send(8, &carol, &body);
    let running = Running::new(&mut command);
    running.wait_for_log("the secret keys can't be read: key store: the private key COPIED doesn't open");
    let refused = running.stop("TERM").cleanly();

    command.env("MERLE_TEST_CRASH", "1");
    let mut crash = allowed_core_files(&command, home.directory());
    let crashed = Running::new(&mut crash).wait();
    assert_eq!(
        (crashed.status.signal().is_some(), crashed.status.core_dumped()),
        (true, false),
        "{}",
        crashed.log
    );
    assert!(
        crashed.log.contains("ERROR mail_server::logger: crashed at "),
        "{}",
        crashed.log
    );

    let secrets: [(&str, &[u8]); 4] = [
        ("password", password.as_bytes()),
        ("refused password", wrong.as_bytes()),
        ("subject or body", body.as_bytes()),
        ("root key", &home.root),
    ];
    let key = secret_parts(&key);
    let key = key.iter().map(|part| ("OpenPGP secret key", part.as_slice()));
    let secrets: Vec<_> = secrets.into_iter().chain(key).collect();
    for log in [worked, refused, crashed.log] {
        assert!(log.contains("INFO mail_server::serve: merle-server "), "{log}");
        for &(name, secret) in &secrets {
            assert!(
                !fixture::shows(log.as_bytes(), secret),
                "the {name} is in the log: {log}"
            );
        }
    }
}

/// `VmRSS`, which the kernel shows of a process that hides the rest of its memory.
fn resident_kib(id: u32) -> u64 {
    let status = fs::read_to_string(format!("/proc/{id}/status")).unwrap();
    let line = status
        .lines()
        .find_map(|line| line.strip_prefix("VmRSS:"))
        .unwrap();
    line.trim().trim_end_matches(" kB").parse().unwrap()
}

#[test]
#[allow(clippy::print_stderr)] // guard: the measurement is the point of the test
fn perf_idle_memory_with_one_account_is_measured() {
    if !fresh_fixture() {
        return;
    }
    let home = Home::new();
    home.save(&alice(), ALICE.password);
    // As often as outside the tests.
    let running = Running::new(home.command().env_remove("MERLE_TEST_LOOK"));
    running.wait_for_log(UP_TO_DATE);
    std::thread::sleep(Duration::from_secs(2));
    let resident = resident_kib(running.id()) / 1024;
    running.stop("TERM").cleanly();
    eprintln!("merle-server idles at {resident} MB with one account");
    assert!(resident < 64, "{resident} MB");
}

const TEST_UNIT: &str = "merle-server-test";

/// The shipped unit, installed under another name and run as the user of the tests, so that the machine
/// needs no `merle` user and keeps a server it may have. Nothing of the sandbox is changed.
struct Installed {
    binary: String,
    unit: String,
    state: PathBuf,
    /// Seconds since 1970. What an earlier run logged isn't this one's.
    since: u64,
}

impl Installed {
    fn new(credentials: &Path) -> Installed {
        let installed = Installed {
            binary: format!("/usr/local/bin/{TEST_UNIT}"),
            unit: format!("/run/systemd/system/{TEST_UNIT}.service"),
            state: Path::new("/var/lib").join(TEST_UNIT),
            since: SystemTime::UNIX_EPOCH.elapsed().unwrap().as_secs(),
        };
        let changes = format!(
            "[Service]\nUser={user}\nStateDirectory=\nStateDirectory={TEST_UNIT}\n\
             LoadCredentialEncrypted=\nLoadCredential=\nLoadCredential=merle-root-key:{key}/merle-root-key\n\
             LoadCredential=merle-root-key-sealed:{key}/merle-root-key-sealed\n\
             Environment=MERLE_TEST_ANY_CERTIFICATE=1\n\
             ExecStart=\nExecStart={binary} serve --profile ${{STATE_DIRECTORY}}\n",
            user = id("-un"),
            key = credentials.display(),
            binary = installed.binary,
        );
        let change = credentials.join("test.conf");
        fs::write(&change, changes).unwrap();
        let shipped = fixture::scripts().join("../../packaging/linux/merle-server.service");
        let install = |from: &Path, to: &str, mode: &str| {
            sudo(&["install", "-D", "-m", mode, &from.display().to_string(), to]);
        };
        install(
            Path::new(env!("CARGO_BIN_EXE_merle-server")),
            &installed.binary,
            "755",
        );
        install(&shipped, &installed.unit, "644");
        install(&change, &format!("{}.d/test.conf", installed.unit), "644");
        let state = installed.state.display().to_string();
        sudo(&[
            "install",
            "-d",
            "-m",
            "700",
            "-o",
            &id("-un"),
            "-g",
            &id("-gn"),
            &state,
        ]);
        sudo(&["systemctl", "daemon-reload"]);
        installed
    }

    fn log(&self) -> String {
        let since = format!("--since=@{}", self.since);
        sudo(&[
            "journalctl",
            "--unit",
            TEST_UNIT,
            &since,
            "--output=cat",
            "--no-pager",
        ])
    }
}

impl Drop for Installed {
    fn drop(&mut self) {
        let drop_ins = format!("{}.d", self.unit);
        let state = self.state.display().to_string();
        for arguments in [
            ["systemctl", "stop", TEST_UNIT].as_slice(),
            &["rm", "-rf", &self.binary, &self.unit, &drop_ins, &state],
            &["systemctl", "daemon-reload"],
        ] {
            Command::new("sudo").arg("-n").args(arguments).output().ok();
        }
    }
}

/// A system call the sandbox refuses shows only when it is made (docs/SECURITY-SERVER.md, BOX-3).
#[test]
#[allow(clippy::print_stderr)] // guard: a skipped test says why on the test console
fn the_server_syncs_and_sends_inside_its_systemd_sandbox() {
    if !has_systemd_and_sudo() {
        eprintln!("SKIP: installing a system unit needs systemd and sudo without a password, as in CI");
        return;
    }
    if !fresh_fixture() {
        return;
    }
    let directory = tempfile::tempdir().unwrap();
    let home = Home::at(directory, Path::new("/var/lib").join(TEST_UNIT));
    let installed = Installed::new(&home.credentials());
    home.save(&alice(), ALICE.password);
    home.send(7, &alice(), "Hello");
    sudo(&["systemctl", "start", TEST_UNIT]);
    let logged = |text: &str| wait_until(text, || installed.log().contains(text), || installed.log());
    logged(UP_TO_DATE);
    logged("account 1 sent draft 7");
    deliver(&ALICE, "Into the sandbox");
    let store = home.store();
    let arrived = || holds(&store, alice().id, "Into the sandbox");
    wait_until("new mail", arrived, || installed.log());
    wait_until("sent mail", || received() == 1, || installed.log());
    sudo(&["systemctl", "stop", TEST_UNIT]);
    let ended = sudo(&["systemctl", "show", "--property=Result,ExecMainStatus", TEST_UNIT]);
    assert_eq!(
        ended.trim(),
        "Result=success\nExecMainStatus=0",
        "{}",
        installed.log()
    );
}
