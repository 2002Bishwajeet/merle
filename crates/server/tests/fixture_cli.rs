//! `account add` and a server that runs meanwhile, against the local mail fixture (scripts/fixture/). Each
//! test resets the server, so nextest runs them one at a time (`.config/nextest.toml`).
#![cfg(target_os = "linux")]

mod common;
#[path = "../../mcp/tests/common/mod.rs"]
mod mcp;

use std::io::{BufRead as _, BufReader, Write as _};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::os::unix::process::ExitStatusExt as _;
use std::path::Path;
use std::process::{Command, Stdio};

use common::{
    Home, Ran, Refusal, Running, alice, allowed_core_files, asked, has_systemd_and_sudo, id, locked_key,
    person, random_secret, refusing, run, stored, sudo, wait_until,
};
use engine::Protocol;
use fixture::{ALICE, BOB, HOST, IMAPS_PORT, Imap, POP3S_PORT, SMTPS_PORT};
use mail_mime::Draft;
use mail_pgp::{Protection, ReadOnlyKeys, protect, public_keys};
use serde_json::json;

fn fresh_fixture() -> bool {
    if !fixture::start() {
        return false;
    }
    fixture::reset();
    true
}

/// `account add` of `email`, read from the `protocol` server on `port` and sent through the fixture.
fn adding(home: &Home, email: &str, protocol: &str, port: u16) -> Command {
    let (incoming, smtp) = (format!("{HOST}:{port}"), format!("{HOST}:{SMTPS_PORT}"));
    home.asked(&["account", "add", email, protocol, &incoming, "--smtp", &smtp])
}

fn add(home: &Home, account: &fixture::Account, password: &str) -> Ran {
    run(&mut adding(home, account.email, "--imap", IMAPS_PORT), password)
}

#[test]
fn an_account_is_saved_only_once_its_password_signs_in() {
    if !fresh_fixture() {
        return;
    }
    let home = Home::new();
    let refused = add(&home, &ALICE, "not the password");
    assert_eq!(refused.code, Some(1));
    assert!(
        refused.log.contains(&format!(
            "nothing was saved. {HOST}:{IMAPS_PORT}: the server refused the sign-in"
        )),
        "{}",
        refused.log
    );
    let (store, passwords) = home.open();
    let saved = || passwords.get(HOST, ALICE.email).unwrap();
    assert_eq!((store.accounts().unwrap(), saved()), (vec![], None));

    let printed = add(&home, &ALICE, ALICE.password).printed();
    let expected = |protocol: &str, port: u16, id: u64| {
        format!("{protocol}\t{HOST}\t{port}\timplicit\nsmtp\t{HOST}\t{SMTPS_PORT}\timplicit\naccount\t{id}\n")
    };
    assert_eq!(printed, expected("imap", IMAPS_PORT, 1));
    assert_eq!(store.accounts().unwrap(), [alice()]);
    assert_eq!(saved().unwrap().expose(), ALICE.password);

    let mut over_pop3 = adding(&home, BOB.email, "--pop3", POP3S_PORT);
    let printed = run(&mut over_pop3, BOB.password).printed();
    assert_eq!(printed, expected("pop3", POP3S_PORT, 2));
    let bob = store.accounts().unwrap().remove(1);
    assert_ne!(bob.protocol, Protocol::Imap);

    let again = add(&home, &ALICE, ALICE.password).failed(1);
    assert!(again.contains("account 1 signs in to"), "{again}");
}

#[test]
fn an_account_added_after_its_reader_left_is_logged() {
    if !fresh_fixture() {
        return;
    }
    let home = Home::new();
    let mut adding = adding(&home, ALICE.email, "--imap", IMAPS_PORT)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let servers = BufReader::new(adding.stdout.take().unwrap()).lines().take(2);
    assert_eq!(servers.map(Result::unwrap).count(), 2);
    let mut typing = adding.stdin.take().unwrap();
    writeln!(typing, "{}", ALICE.password).unwrap();
    assert_eq!(adding.wait().unwrap().code(), Some(1));
    let store = home.store();
    assert_eq!(store.accounts().unwrap(), [alice()]);
    let log = store.client_log(9).unwrap();
    let logged: Vec<_> = log
        .iter()
        .map(|line| (&*line.action, line.account, &*line.outcome))
        .collect();
    assert_eq!(logged, [("account.add", Some(alice().id), "ok")]);
}

#[test]
fn a_running_server_picks_up_an_added_and_a_removed_account() {
    if !fresh_fixture() {
        return;
    }
    let home = Home::new();
    let running = home.start();
    running.wait_for_log("runs, accounts: 0");
    add(&home, &ALICE, ALICE.password).printed();
    running.wait_for_log("account 1 is up to date");
    run(&mut home.asked(&["account", "remove", "1"]), "").printed();
    running.wait_for_log("account 1 was removed or changed");
    add(&home, &ALICE, ALICE.password).printed();
    running.wait_for_log("account 2 is up to date");
    running.stop("TERM").cleanly();
}

/// Alice's mail at the fixture gets a message with `text` that is encrypted to her `secret` key.
fn deliver_encrypted(secret: &[u8], text: &str) {
    let keys = ReadOnlyKeys(vec![secret.to_vec()]);
    let key = public_keys(&keys).unwrap().remove(0);
    let from = alice().identities.default_identity();
    let draft = Draft {
        to: vec![person(ALICE.email)],
        text: text.into(),
        ..Draft::new(&from)
    };
    let to = [(ALICE.email.to_owned(), key)];
    let message = protect(&draft, Protection::Encrypt, &to, &keys).unwrap();
    let append = format!("APPEND INBOX {{{}}}", message.len());
    let reply = Imap::login(&ALICE).run(&append, Some(&message)).unwrap();
    assert!(reply.status.starts_with("OK"), "{}", reply.status);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_reads_encrypted_mail_once_its_key_is_imported_and_the_switch_is_on() {
    if !fresh_fixture() {
        return;
    }
    let (text, key) = (random_secret(), locked_key(ALICE.email, "correct horse"));
    deliver_encrypted(&key.secret, &text);
    let home = Home::new();
    home.save(&alice(), ALICE.password);
    let free = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = free.local_addr().unwrap();
    drop(free);
    let port = format!("mcp-port = {}\n", address.port());
    std::fs::write(home.profile.join("merle.conf"), port).unwrap();
    for line in ["agents on", "agents show 1"] {
        asked(&home, line).printed();
    }
    let token = asked(&home, "token create notes").printed();
    let token = token.trim_end().rsplit('\t').next().unwrap();
    let server = home.start();
    server.wait_for_log("account 1 is up to date");
    let open = || TcpStream::connect(address).is_ok();
    wait_until("open endpoint", open, || server.log());
    let encrypted = stored(&home.store(), alice().id, "INBOX").pop().unwrap().id;

    let agent = mcp::join(address, token, ()).await;
    let read = async || {
        let read = mcp::call(&agent, "read_message", json!({ "id": encrypted.0 })).await;
        assert!(!mcp::failed(&read), "{}", mcp::text(&read));
        let read = mcp::unfenced(&read);
        let shown = read["body"].as_str().unwrap().contains(&text);
        (read["encryption"].as_str().unwrap().to_owned(), shown)
    };
    let mut seen = vec![read().await];
    let removing = format!("pgp remove {}", key.fingerprint);
    for (line, input) in [
        ("pgp import -", format!("{}correct horse", key.armored)),
        ("agents decrypt 1 on", String::new()),
        ("agents decrypt 1 off", String::new()),
        ("agents decrypt 1 on", String::new()),
        (&*removing, "yes".into()),
    ] {
        let words: Vec<&str> = line.split(' ').collect();
        run(&mut home.asked(&words), &input).printed();
        seen.push(read().await);
    }
    let placeholder = ("not_decrypted".to_owned(), false);
    let readable = ("decrypted".to_owned(), true);
    assert_eq!(
        seen,
        [
            &placeholder,
            &placeholder,
            &readable,
            &placeholder,
            &readable,
            &placeholder
        ]
        .map(Clone::clone)
    );
    server.stop("TERM").cleanly();
}

/// The steps of docs/SECURITY-SERVER.md, "The test for "no secret in logs"".
#[test]
fn no_secret_is_shown_by_a_command_that_works_is_refused_or_crashes() {
    if !fresh_fixture() {
        return;
    }
    let (password, wrong) = (random_secret(), random_secret());
    fixture::add_account("carol", &password);
    let repeating = refusing(Refusal {
        command: "LOGIN",
        with: "NO",
        text: String::new(),
    });
    let dropping = TcpListener::bind((HOST, 0)).unwrap();
    let dropping_port = dropping.local_addr().unwrap().port();
    std::thread::spawn(move || dropping.incoming().for_each(drop));

    let home = Home::new();
    let traced = |port: u16| {
        let mut command = adding(&home, "carol@rust-mail.test", "--imap", port);
        command.env("RUST_LOG", "trace").env("RUST_BACKTRACE", "full");
        command
    };
    let refused = [
        (IMAPS_PORT, "the server refused the sign-in"),
        (repeating, "the server refused the sign-in"),
        (dropping_port, "the server can't be reached"),
    ]
    .map(|(port, why)| {
        let ran = run(&mut traced(port), &wrong);
        assert_eq!(ran.code, Some(1), "{}", ran.log);
        assert!(ran.log.contains(why), "{}", ran.log);
        [ran.printed, ran.log].concat()
    });

    let mut crash = allowed_core_files(traced(IMAPS_PORT).env("MERLE_TEST_CRASH", "1"), home.directory());
    let secret_file = home.directory().join("typed");
    std::fs::write(&secret_file, format!("{password}\n")).unwrap();
    crash.stdin(std::fs::File::open(&secret_file).unwrap());
    let crashed = Running::new(&mut crash).wait();
    assert_eq!(
        (crashed.status.signal().is_some(), crashed.status.core_dumped()),
        (true, false),
        "{}",
        crashed.log
    );
    assert!(crashed.log.contains("crashed at "), "{}", crashed.log);

    let worked = run(&mut traced(IMAPS_PORT), &password);
    assert_eq!(worked.code, Some(0), "{}", worked.log);
    let secrets: [(&str, &[u8]); 3] = [
        ("password", password.as_bytes()),
        ("refused password", wrong.as_bytes()),
        ("root key", &home.root),
    ];
    let shown = refused
        .into_iter()
        .chain([crashed.log, [worked.printed, worked.log].concat()]);
    for log in shown {
        assert!(log.contains("INFO mail_server::admin: signing in once"), "{log}");
        for (name, secret) in secrets {
            assert!(
                !fixture::shows(log.as_bytes(), secret),
                "the {name} is shown: {log}"
            );
        }
    }
}

const TEST_NAME: &str = "merle-ctl-test";

/// Takes away what the test below leaves on the machine.
struct Uninstall([String; 2]);

impl Drop for Uninstall {
    fn drop(&mut self) {
        let remove = ["-n", "rm", "-rf"].map(str::to_owned);
        Command::new("sudo").args(remove).args(&self.0).output().ok();
    }
}

/// The shipped wrapper, with another program, user, state directory and root key, so that the machine needs
/// no `merle` user and keeps a server it may have.
#[test]
#[allow(clippy::print_stderr)] // guard: a skipped test says why on the test console
fn the_wrapper_adds_an_account_with_a_piped_password() {
    if !has_systemd_and_sudo() {
        eprintln!("SKIP: running a system unit needs systemd and sudo without a password, as in CI");
        return;
    }
    if !fresh_fixture() {
        return;
    }
    let state = format!("/var/lib/{TEST_NAME}");
    let binary = format!("/usr/local/bin/{TEST_NAME}");
    let home = Home::at(tempfile::tempdir().unwrap(), Path::new(&state).to_owned());
    let _uninstall = Uninstall([state.clone(), binary.clone()]);
    sudo(&[
        "install",
        "-m",
        "755",
        env!("CARGO_BIN_EXE_merle-server"),
        &binary,
    ]);

    let packaged = fixture::scripts().join("../../packaging/linux/merle-ctl");
    let shipped = std::fs::read_to_string(packaged).unwrap();
    let credentials = home.credentials().display().to_string();
    let changes = [
        ("/usr/bin/merle-server", binary),
        ("/var/lib/merle\n", format!("{state}\n")),
        (
            "User=merle ",
            format!("User={} --setenv=MERLE_TEST_ANY_CERTIFICATE=1 ", id("-un")),
        ),
        ("StateDirectory=merle ", format!("StateDirectory={TEST_NAME} ")),
        ("LoadCredentialEncrypted=", "LoadCredential=".to_owned()),
        (
            "merle-root-key:/etc/credstore.encrypted/merle-root-key",
            format!("merle-root-key:{credentials}/merle-root-key"),
        ),
        (
            "merle-root-key-sealed:/etc/credstore.encrypted/merle-root-key",
            format!("merle-root-key-sealed:{credentials}/merle-root-key-sealed"),
        ),
    ];
    let script = changes.iter().fold(shipped, |script, (from, to)| {
        assert!(script.contains(from), "{from}");
        script.replace(from, to)
    });
    let wrapper = home.directory().join("merle-ctl");
    std::fs::write(&wrapper, script).unwrap();
    let ctl = |words: &[&str], input: &str| {
        let mut command = Command::new("sudo");
        command.args(["-n", "sh"]).arg(&wrapper).args(words);
        run(&mut command, input)
    };

    let (imap, smtp) = (format!("{HOST}:{IMAPS_PORT}"), format!("{HOST}:{SMTPS_PORT}"));
    let add = ["account", "add", ALICE.email, "--imap", &imap, "--smtp", &smtp];
    let printed = ctl(&add, ALICE.password).printed();
    assert!(printed.ends_with("account\t1\n"), "{printed}");
    assert_eq!(home.store().accounts().unwrap(), [alice()]);
    assert_eq!(ctl(&["account", "remove", "9"], "").code, Some(1));
    let running = home.start();
    let synced = || running.log().contains("account 1 is up to date");
    wait_until("sync", synced, || running.log());
    running.stop("TERM").cleanly();
}
