//! The commands that set up a server's accounts and agents. None of these needs the mail fixture.
#![cfg(target_os = "linux")]

mod common;
#[path = "../../mcp/tests/common/mod.rs"]
mod mcp;

use std::fs::OpenOptions;
use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::path::Path;
use std::time::{Duration, UNIX_EPOCH};

use common::{Home, Refusal, Running, account, alice, random_secret, refusing, run, wait_until};
use engine::testing::FakeSession;
use engine::{Account, AccountId, AgentAccess, Connect, Mailbox, Protocol};
use fixture::HOST;
use mail_mcp::MailServer;
use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
use rustix::termios::{LocalModes, tcgetattr};

fn asked(home: &Home, line: &str) -> common::Ran {
    let words: Vec<&str> = line.split_whitespace().collect();
    run(&mut home.asked(&words), "secret")
}

/// Saves alice's account with the mailboxes `names`.
fn with_mailboxes(home: &Home, names: &[&str]) {
    home.save(&alice(), "secret");
    let mut store = home.store();
    for name in names {
        let mailbox = Mailbox {
            name: (*name).into(),
            delimiter: Some('/'),
            role: None,
            spare_role: None,
            sync: None,
        };
        store.save_mailbox(alice().id, &mailbox).unwrap();
    }
}

fn closed_port() -> u16 {
    let listener = TcpListener::bind((HOST, 0)).unwrap();
    listener.local_addr().unwrap().port()
}

#[test]
fn a_command_that_makes_no_sense_or_fails_exits_non_zero() {
    let home = Home::new();
    with_mailboxes(&home, &["INBOX"]);
    for line in [
        "",
        "account",
        "account remove alice",
        "agents hide",
        "agents maybe",
    ] {
        let log = asked(&home, line).failed(2);
        assert!(log.contains("`merle-server --help` lists them"), "{log}");
    }
    for (line, why) in [
        ("account remove 9", "there is no account 9"),
        ("agents hide 9", "there is no account 9"),
        ("agents hide 1 Inbox", "account 1 has no mailbox \"Inbox\""),
        ("agents show 1 INBOX", "agents can't see account 1"),
    ] {
        let log = asked(&home, line).failed(1);
        assert!(log.contains(why), "{log}");
    }
}

#[test]
fn outside_a_unit_a_command_fails_and_names_the_wrapper() {
    let home = Home::new();
    let wrapper = packaged("merle-ctl");
    for line in [["account", "list"], ["agents", "on"]] {
        let log = run(home.asked(&line).env_remove("CREDENTIALS_DIRECTORY"), "").failed(1);
        assert!(log.contains("systemd passed no credentials"), "{log}");
        assert!(log.contains("merle-ctl"), "{log}");
    }
    assert!(wrapper.contains("/usr/bin/merle-server \"$@\""), "{wrapper}");
}

fn packaged(name: &str) -> String {
    let packaging = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packaging/linux");
    std::fs::read_to_string(packaging.join(name)).unwrap()
}

#[test]
fn the_wrapper_passes_the_units_credential_lines() {
    let (unit, wrapper) = (packaged("merle-server.service"), packaged("merle-ctl"));
    let shared: Vec<&str> = unit
        .lines()
        .filter(|line| {
            line.starts_with("LoadCredential") || line.starts_with("User=") || line.starts_with("State")
        })
        .collect();
    assert_eq!(shared.len(), 5, "{shared:?}");
    for line in shared {
        assert!(wrapper.contains(&format!("--property={line} \\\n")), "{line}");
    }
    for option in ["systemd-run ", "--pty", "--wait"] {
        assert!(wrapper.contains(option), "{option}");
    }
}

#[test]
fn a_password_is_never_sent_in_clear_text_off_this_machine() {
    let home = Home::new();
    let here = closed_port();
    let add = |servers: &str| {
        let line = format!("account add alice@rust-mail.test {servers} --tls none");
        asked(&home, &line)
    };
    for servers in [
        format!("--imap mail.example.org:143 --smtp {HOST}:{here}"),
        format!("--imap {HOST}:{here} --smtp mail.example.org:25"),
        format!("--pop3 mail.example.org:110 --smtp {HOST}:{here}"),
    ] {
        let log = add(&servers).failed(1);
        assert!(log.contains("would get the password in clear text"), "{log}");
    }
    let tried = add(&format!("--imap {HOST}:{here} --smtp localhost:{here}"));
    assert_eq!(tried.code, Some(1));
    assert!(tried.log.contains("the server can't be reached"), "{}", tried.log);
    assert_eq!(home.store().accounts().unwrap(), []);
}

#[test]
fn accounts_are_listed_with_their_sync_status() {
    let home = Home::new();
    with_mailboxes(&home, &["INBOX"]);
    let keep = Protocol::Pop3 {
        delete_after_days: None,
    };
    home.save(&account(2, "bob@rust-mail.test", keep, 995), "secret");
    home.save(&account(3, "carol@rust-mail.test", Protocol::Imap, 993), "secret");
    let mut store = home.store();
    let inbox = common::mailbox(&store, alice().id, "INBOX").unwrap();
    store.settle_moves(inbox).unwrap();
    let since = UNIX_EPOCH + Duration::from_secs(1_798_000_000);
    store.set_failing_since(AccountId(2), Some(since)).unwrap();

    let printed = asked(&home, "account list").printed();
    let lines: Vec<Vec<&str>> = printed.lines().map(|line| line.split('\t').collect()).collect();
    let synced_at = lines[0][4];
    assert!(
        synced_at.starts_with("20") && synced_at.ends_with('Z'),
        "{synced_at}"
    );
    assert_eq!(
        lines,
        [
            ["1", "alice@rust-mail.test", "imap", "synced", synced_at],
            [
                "2",
                "bob@rust-mail.test",
                "pop3",
                "failing",
                "2026-12-23T04:26:40Z"
            ],
            ["3", "carol@rust-mail.test", "imap", "waiting", "-"],
        ]
    );
}

#[test]
fn a_removed_account_takes_its_password_along() {
    let home = Home::new();
    let bob = account(2, "bob@rust-mail.test", Protocol::Imap, 993);
    home.save(&alice(), "secret");
    home.save(&bob, "secret");
    assert_eq!(asked(&home, "account remove 1").printed(), "");
    let (store, passwords) = home.open();
    let kept = [alice(), bob.clone()]
        .map(|account| passwords.get(&account.host, &account.username).unwrap().is_some());
    assert_eq!((store.accounts().unwrap(), kept), (vec![bob], [false, true]));
}

#[derive(Clone)]
struct Offline;

impl Connect for Offline {
    type Session = FakeSession;

    async fn connect(&self, _: &Account) -> engine::Result<FakeSession> {
        Err(engine::Error::Network("offline".into()))
    }
}

#[tokio::test]
async fn a_mailbox_hidden_while_an_agent_is_connected_leaves_its_list() {
    let home = Home::new();
    with_mailboxes(&home, &["INBOX", "Private"]);
    let agent = mcp::connect(MailServer::new(home.store(), Offline)).await;
    let listed = async || {
        let result = mcp::call(&agent, "list_mailboxes", serde_json::json!({})).await;
        if mcp::failed(&result) {
            return None;
        }
        let listed = mcp::unfenced(&result);
        let accounts = listed["accounts"].as_array().unwrap();
        let mailboxes = accounts
            .iter()
            .flat_map(|account| account["mailboxes"].as_array().unwrap());
        Some(
            mailboxes
                .map(|mailbox| mailbox["mailbox"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>(),
        )
    };
    let mut seen = vec![listed().await];
    for line in [
        "agents on",
        "agents show 1",
        "agents hide 1 Private",
        "agents hide 1",
        "agents show 1",
        "agents show 1 Private",
        "agents off",
    ] {
        assert_eq!(asked(&home, line).printed(), "");
        seen.push(listed().await);
    }
    let names = |names: &[&str]| Some(names.iter().map(|&name| name.to_owned()).collect::<Vec<_>>());
    let (both, inbox) = (names(&["INBOX", "Private"]), names(&["INBOX"]));
    assert_eq!(
        seen,
        [
            None,
            names(&[]),
            both.clone(),
            inbox.clone(),
            names(&[]),
            inbox,
            both,
            None
        ]
    );
}

#[test]
fn what_agents_may_see_is_printed_whether_they_are_on_or_not() {
    let home = Home::new();
    with_mailboxes(&home, &["INBOX", "Private"]);
    let closed = asked(&home, "agents show").printed();
    for line in ["agents show 1", "agents hide 1 Private"] {
        asked(&home, line).printed();
    }
    assert_eq!(
        [closed, asked(&home, "agents show").printed()],
        [
            "agents\toff\naccount\t1\talice@rust-mail.test\tnothing\ndecrypt\t1\toff\n\
             mailbox\t1\tINBOX\thidden\n\
             mailbox\t1\tPrivate\thidden\n",
            "agents\toff\naccount\t1\talice@rust-mail.test\tread\ndecrypt\t1\toff\n\
             mailbox\t1\tINBOX\tvisible\n\
             mailbox\t1\tPrivate\thidden\n"
        ]
    );
}

#[test]
fn the_decryption_switch_is_set_and_printed_for_an_account_agents_read() {
    let home = Home::new();
    with_mailboxes(&home, &["INBOX"]);
    let switch = || {
        let printed = asked(&home, "agents show").printed();
        let line = printed.lines().find(|line| line.starts_with("decrypt\t1\t"));
        line.unwrap().rsplit('\t').next().unwrap().to_owned()
    };
    let refused = asked(&home, "agents decrypt 1 on").failed(1);
    assert!(refused.contains("agents can't see account 1"), "{refused}");
    let missing = asked(&home, "agents decrypt 9 on").failed(1);
    assert!(missing.contains("there is no account 9"), "{missing}");
    let mut seen = vec![switch()];

    asked(&home, "agents show 1").printed();
    seen.push(switch());
    let turned_on = asked(&home, "agents decrypt 1 on");
    assert!(
        turned_on
            .log
            .contains("agents may now read the text and attachments of account 1's OpenPGP encrypted mail"),
        "{}",
        turned_on.log
    );
    assert!(
        turned_on
            .log
            .contains("when a Curve25519, P-256, P-384 or P-521 key"),
        "{}",
        turned_on.log
    );
    assert_eq!(turned_on.printed(), "");
    seen.push(switch());
    asked(&home, "agents decrypt 1 off").printed();
    seen.push(switch());
    asked(&home, "agents decrypt 1 on").printed();
    asked(&home, "agents hide 1").printed();
    asked(&home, "agents show 1").printed();
    seen.push(switch());
    assert_eq!(seen, ["off", "off", "on", "off", "off"]);
}

/// The level of account 1 as `agents show` prints it.
fn printed_level(home: &Home) -> String {
    let printed = asked(home, "agents show").printed();
    let account = printed.lines().find(|line| line.starts_with("account\t1\t"));
    account.unwrap().split('\t').nth(3).unwrap().to_owned()
}

#[test]
fn agents_show_opens_an_account_to_read_and_hide_closes_it() {
    let home = Home::new();
    with_mailboxes(&home, &["INBOX"]);
    let levels: Vec<[String; 3]> = AgentAccess::ALL
        .iter()
        .map(|&access| {
            home.store()
                .change_settings(|settings| settings.agents.set_access(alice().id, access))
                .unwrap();
            let before = printed_level(&home);
            asked(&home, "agents show 1").printed();
            let shown = printed_level(&home);
            asked(&home, "agents hide 1").printed();
            [before, shown, printed_level(&home)]
        })
        .collect();
    assert_eq!(
        levels,
        [
            ["nothing", "read", "nothing"],
            ["read", "read", "nothing"],
            ["draft", "draft", "nothing"],
            ["send", "send", "nothing"]
        ]
    );
}

#[test]
fn the_command_line_gives_no_level_above_read() {
    let home = Home::new();
    with_mailboxes(&home, &["INBOX"]);
    asked(&home, "agents on").printed();
    asked(&home, "agents show 1").printed();
    for line in [
        "agents send 1",
        "agents draft 1",
        "agents show 1 --send",
        "agents show 1 send",
        "agents show 1 INBOX send",
        "agents send on",
    ] {
        assert_ne!(asked(&home, line).code, Some(0), "{line}");
    }
    assert_eq!(printed_level(&home), "read");
}

#[test]
fn what_the_commands_change_is_logged() {
    let home = Home::new();
    with_mailboxes(&home, &["INBOX"]);
    let port = closed_port();
    let refused = format!("account add bob@rust-mail.test --imap {HOST}:{port} --smtp {HOST}:{port}");
    for line in [
        "agents on",
        "agents hide 1 INBOX",
        &refused,
        "account remove 1",
        "agents off",
    ] {
        asked(&home, line);
    }
    let store = home.store();
    let mut log = store.client_log(9).unwrap();
    log.reverse();
    let lines: Vec<_> = log
        .iter()
        .map(|line| {
            let account = line.account.map(|account| account.0);
            (
                &*line.action,
                account,
                line.mailbox.is_some(),
                &*line.outcome,
                &*line.source,
            )
        })
        .collect();
    assert_eq!(
        lines,
        [
            ("agents.on", None, false, "ok", "cli"),
            ("agents.hide", Some(1), true, "ok", "cli"),
            ("account.add", None, false, "the server can't be reached", "cli"),
            ("account.remove", Some(1), false, "ok", "cli"),
            ("agents.off", None, false, "ok", "cli"),
        ]
    );
}

#[test]
fn a_typed_password_is_asked_for_and_not_echoed() {
    let password = random_secret();
    let port = refusing(Refusal {
        command: "LOGIN",
        with: "NO",
        text: String::new(),
    });
    let terminal = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).unwrap();
    grantpt(&terminal).unwrap();
    unlockpt(&terminal).unwrap();
    let name = ptsname(&terminal, Vec::new()).unwrap().into_string().unwrap();
    let keyboard = OpenOptions::new().read(true).write(true).open(name).unwrap();

    let home = Home::new();
    let servers = [&format!("{HOST}:{port}"), "--smtp", &format!("{HOST}:{port}")];
    let mut command = home.asked(
        &[
            &["account", "add", "alice@rust-mail.test", "--imap"][..],
            &servers,
        ]
        .concat(),
    );
    let adding = Running::new(command.stdin(keyboard));
    drop(command);
    let hidden = || {
        !tcgetattr(&terminal)
            .unwrap()
            .local_modes
            .contains(LocalModes::ECHO)
    };
    wait_until("hidden typing", hidden, || adding.log());
    let mut terminal = std::fs::File::from(terminal);
    terminal.write_all(format!("{password}\n").as_bytes()).unwrap();
    let stopped = adding.wait();
    assert_eq!(stopped.status.code(), Some(1));
    assert!(
        stopped.log.contains("Password for alice@rust-mail.test: "),
        "{}",
        stopped.log
    );
    assert!(
        stopped.log.contains("the server refused the sign-in"),
        "{}",
        stopped.log
    );

    // The end of a terminal nobody has open is an error.
    let mut shown = Vec::new();
    terminal.read_to_end(&mut shown).ok();
    assert_eq!(String::from_utf8_lossy(&shown), "\r\n");
}
