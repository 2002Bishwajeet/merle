//! `merle-server serve` as systemd runs it: its profile, its root key, its log, its signals and its unit.
//! None of these needs the mail fixture.
#![cfg(target_os = "linux")]

mod common;

use std::net::TcpListener;
use std::process::{Command, Output};
use std::time::{Duration, SystemTime};

use common::{Home, Running, due, wait_until};
use mail_store::{AgentCall, DATABASE, Holder, SyncLock};

#[test]
fn the_profile_is_the_argument_else_the_variable_else_the_default() {
    let home = Home::new();
    let [argument, variable, data] = ["argument", "variable", "data"].map(|name| home.directory().join(name));
    let default = data.join("rust-mail");
    let made = |named: bool, set: bool| {
        let mut command = home.command();
        command.env("XDG_DATA_HOME", &data);
        if set {
            command.env("RUST_MAIL_HOME", &variable);
        }
        let mut plain = Command::new(command.get_program());
        plain.arg("serve").current_dir(home.directory());
        if named {
            plain.arg("--profile").arg(&argument);
        }
        for (name, value) in command.get_envs() {
            match value {
                Some(value) => plain.env(name, value),
                None => plain.env_remove(name),
            };
        }
        let running = Running::new(&mut plain);
        running.wait_for_log("runs, accounts: 0");
        running.stop("TERM").cleanly();
        [&argument, &variable, &default].map(|directory| directory.join(DATABASE).exists())
    };
    assert_eq!(
        [made(true, true), made(false, true), made(false, false)],
        [[true, false, false], [true, true, false], [true, true, true]]
    );
}

fn refused(command: &mut Command) -> String {
    let Output { status, stderr, .. } = command.output().unwrap();
    let log = String::from_utf8(stderr).unwrap();
    assert_eq!(status.code(), Some(1), "{log}");
    log
}

#[test]
fn a_server_without_its_root_key_is_refused_and_makes_no_store() {
    let home = Home::new();
    let log = refused(home.command().env_remove("CREDENTIALS_DIRECTORY"));
    assert!(log.contains("systemd passed no credentials"), "{log}");
    assert!(!home.profile.exists());
}

#[test]
fn a_profile_another_process_syncs_is_refused_and_says_who_has_it() {
    let home = Home::new();
    drop(home.store());
    let _syncing = SyncLock::take(&home.database(), Holder::App).unwrap();
    let log = refused(&mut home.command());
    assert!(log.contains(&format!("{}", std::process::id())), "{log}");
}

#[test]
fn logs_go_to_stderr_at_the_level_rust_log_sets_and_without_colour() {
    let nobody = TcpListener::bind((fixture::HOST, 0))
        .unwrap()
        .local_addr()
        .unwrap();
    let home = Home::new();
    let mut account = common::alice();
    account.port = nobody.port();
    home.save(&account, "secret");
    let logged = |level: Option<&str>, until: &str| {
        let mut command = home.command();
        if let Some(level) = level {
            command.env("RUST_LOG", level);
        }
        let running = Running::new(&mut command);
        running.wait_for_log(until);
        let log = running.stop("TERM").cleanly();
        assert!(!log.contains('\u{1b}'), "{log:?}");
        ["INFO ", "WARN ", "DEBUG "].map(|level| log.lines().any(|line| line.starts_with(level)))
    };
    let unreachable = "WARN mail_server::serve: account 1 can't reach its server and tries again";
    assert_eq!(
        [
            logged(None, unreachable),
            logged(Some("warn"), unreachable),
            logged(
                Some("debug"),
                "DEBUG mail_server::serve: account 1: the server can't be reached"
            ),
        ],
        [[true, true, false], [false, true, false], [true, true, true]]
    );
}

#[test]
fn agents_calls_of_over_a_year_ago_leave_the_log() {
    let home = Home::new();
    let old = AgentCall {
        at: SystemTime::now() - Duration::from_secs(366 * 24 * 60 * 60),
        client: None,
        tool: "search".into(),
        arguments: "{}".into(),
        outcome: "ok".into(),
        account: None,
        draft: None,
        message_id: None,
        send: None,
        uid: None,
    };
    home.store().log_agent_call(&old).unwrap();
    let running = home.start();
    let forgotten = || home.store().agent_log(1).unwrap().is_empty();
    wait_until("shorter log", forgotten, || running.log());
    running.stop("TERM").cleanly();
}

#[test]
fn sigint_stops_a_server_whose_mail_server_never_answers() {
    let silent = TcpListener::bind((fixture::HOST, 0)).unwrap();
    let home = Home::new();
    let mut account = common::alice();
    account.port = silent.local_addr().unwrap().port();
    home.save(&account, "secret");
    home.send(7, &account, "Hello");
    let running = home.start();
    running.wait_for_log("runs, accounts: 1");
    silent.accept().unwrap();
    running.stop("INT").cleanly();
    assert!(due(&home.store(), account.id));
}

/// Runs the server for a while in a network namespace of its own, where every socket is its own.
#[test]
fn the_server_listens_on_no_port() {
    let home = Home::new();
    home.save(&common::alice(), "secret");
    let own_network: &[&str] = match Command::new("unshare").args(["-rn", "true"]).output() {
        Ok(output) if output.status.success() => &["unshare", "-rn"],
        _ => &["sudo", "-n", "--preserve-env", "unshare", "-n"],
    };
    let script = r#"
        "$@" & server=$!
        sleep 3
        cat /proc/net/tcp /proc/net/tcp6 /proc/net/udp /proc/net/udp6
        kill -s TERM $server
        wait $server"#;
    let server = home.command();
    let mut command = Command::new(own_network[0]);
    command.args(&own_network[1..]).args(["sh", "-c", script, "sh"]);
    command.arg(server.get_program()).args(server.get_args());
    for (name, value) in server.get_envs() {
        if let Some(value) = value {
            command.env(name, value);
        }
    }
    let Output {
        status,
        stdout,
        stderr,
    } = command.output().unwrap();
    let (sockets, log) = (
        String::from_utf8(stdout).unwrap(),
        String::from_utf8(stderr).unwrap(),
    );
    assert!(status.success() && log.contains("runs, accounts: 1"), "{log}");
    assert_eq!(sockets.matches("local_address").count(), 4, "{sockets}");
    // TCP state 0A is LISTEN, and an unconnected UDP socket is 07.
    let open: Vec<_> = sockets
        .lines()
        .filter(|line| matches!(line.split_whitespace().nth(3), Some("0A" | "07")))
        .collect();
    assert!(open.is_empty(), "{open:?}");
}

/// `verify` wants the command to exist, so it gets this build's. BOX-3 of docs/SECURITY-SERVER.md asks for
/// an exposure of 1.5 or lower, which `--threshold` takes in tenths.
#[test]
fn the_unit_passes_systemds_checks() {
    let unit =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packaging/linux/merle-server.service");
    let shipped = std::fs::read_to_string(&unit).unwrap();
    let built = shipped.replace("/usr/bin/merle-server", env!("CARGO_BIN_EXE_merle-server"));
    assert_ne!(built, shipped);
    let directory = tempfile::tempdir().unwrap();
    let copy = directory.path().join("merle-server.service");
    std::fs::write(&copy, built).unwrap();
    let check = |arguments: &[&str]| {
        let output = Command::new("systemd-analyze")
            .args(arguments)
            .arg(&copy)
            .output()
            .unwrap();
        let said = [output.stdout, output.stderr].concat();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&said));
    };
    check(&["verify", "--recursive-errors=no"]);
    check(&["security", "--offline=true", "--threshold=15"]);
}
