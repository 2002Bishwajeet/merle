//! Signing in to Google and Microsoft from the command line, against a token endpoint and mail servers that
//! run here. Nothing talks to a real provider, and none of this needs the mail fixture.
#![cfg(target_os = "linux")]

mod common;

use std::fs::{self, File};
use std::io::{BufReader, Lines, Write as _};
use std::net::TcpListener;
use std::os::unix::net::UnixDatagram;
use std::os::unix::process::ExitStatusExt as _;
use std::process::{ChildStdin, ChildStdout, Command, Stdio};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use common::{
    Home, Refusal, Running, accepting, account, allowed_core_files, random_secret, refusing, run, submitting,
    wait_until,
};
use engine::testing::{TokenEndpoint, redirect_of};
use engine::{Account, Protocol, Provider};
use fixture::HOST;
use sha2::{Digest as _, Sha256};

const ADA: &str = "ada@rust-mail.test";
const DEVICE: &str = "device\thttps://login.invalid/device\tABC-DEF\n";

fn tokens(access: &str, refresh: Option<&str>) -> (u16, String) {
    (200, TokenEndpoint::tokens(access, refresh, 3600))
}

fn refused(error: &str) -> (u16, String) {
    (400, serde_json::json!({ "error": error }).to_string())
}

fn device_code(code: &str) -> (u16, String) {
    let answer = serde_json::json!({
        "device_code": code, "user_code": "ABC-DEF", "interval": 0, "expires_in": 900,
        "verification_uri": "https://login.invalid/device"
    });
    (200, answer.to_string())
}

/// `command` with `provider` at `endpoint`, whatever the servers of the account.
fn at<'a>(command: &'a mut Command, provider: &str, endpoint: &TokenEndpoint) -> &'a mut Command {
    command.env("MERLE_TEST_OAUTH", format!("{provider} {}", endpoint.url))
}

/// `account add --oauth` of ada, whose mail is read on the port `imap`.
fn adding(home: &Home, imap: u16) -> Command {
    let (imap, smtp) = (format!("{HOST}:{imap}"), format!("{HOST}:{}", submitting()));
    home.asked(&["account", "add", "--oauth", ADA, "--imap", &imap, "--smtp", &smtp])
}

/// `account add --oauth` of ada, who is there already.
fn signing_in_again(home: &Home) -> Command {
    home.asked(&["account", "add", "--oauth", ADA])
}

/// The account of ada, who signs in to `provider`.
fn ada(provider: Provider) -> Account {
    let mut ada = account(1, ADA, Protocol::Imap, accepting());
    ada.smtp.port = submitting();
    ada.oauth = Some(provider);
    ada
}

/// A command that prints a link for the browser and waits for the address it ends on.
struct Pasting {
    running: Running,
    typing: ChildStdin,
    prints: Lines<BufReader<ChildStdout>>,
    printed: String,
    url: String,
}

/// How a command ended, and all it printed and logged.
struct Ended {
    code: Option<i32>,
    output: String,
}

impl Pasting {
    fn start(command: &mut Command) -> Pasting {
        let mut running = Running::new(command.stdin(Stdio::piped()).stdout(Stdio::piped()));
        let (typing, mut prints) = running.pipes();
        let mut printed = String::new();
        while let Some(line) = prints.next().map(Result::unwrap) {
            printed += &format!("{line}\n");
            if let Some(url) = line.strip_prefix("browser\t") {
                let url = url.to_owned();
                return Pasting {
                    running,
                    typing,
                    prints,
                    printed,
                    url,
                };
            }
        }
        panic!("no link in {printed}, {}", running.log());
    }

    fn paste(mut self, address: &str) -> Ended {
        writeln!(self.typing, "{address}").unwrap();
        self.printed.extend(self.prints.map(Result::unwrap));
        let stopped = self.running.wait();
        Ended {
            code: stopped.status.code(),
            output: [self.printed, stopped.log].concat(),
        }
    }
}

fn saved_token(home: &Home) -> Option<String> {
    let saved = home.open().1.get(HOST, ADA).unwrap();
    saved.map(|token| token.expose().to_owned())
}

fn listed(home: &Home) -> String {
    let printed = run(&mut home.asked(&["account", "list"]), "").printed();
    printed.split('\t').nth(3).unwrap().to_owned()
}

fn challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier))
}

#[test]
fn gmail_signs_in_with_the_pasted_address_of_the_browser() {
    let home = Home::new();
    let refresh = random_secret();
    let endpoint = TokenEndpoint::start(vec![tokens("access", Some(&refresh))]);
    let imap = accepting();
    // The port is random, so another program can have it, but a command that listened would hold the port of every start.
    let (pasting, address) = (0..10)
        .find_map(|_| {
            let pasting = Pasting::start(at(&mut adding(&home, imap), "google", &endpoint));
            let address = redirect_of(&pasting.url, "code=c0de");
            let port = address.split([':', '/']).nth(4).unwrap().parse::<u16>().unwrap();
            let free = TcpListener::bind((HOST, port)).is_ok() && TcpListener::bind(("::1", port)).is_ok();
            free.then_some((pasting, address))
        })
        .expect("the command listens on the port it names");
    let (_, asked) = pasting.url.split_once('?').unwrap();
    assert_eq!(
        TokenEndpoint::field(asked, "scope").as_deref(),
        Some(Provider::Google.scope())
    );
    let ended = pasting.paste(&address);
    assert_eq!(ended.code, Some(0), "{}", ended.output);
    assert!(ended.output.contains("account\t1"), "{}", ended.output);

    let accounts = home.store().accounts().unwrap();
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0].oauth, Some(Provider::Google));
    assert_eq!(saved_token(&home), Some(refresh.clone()));
    for file in fs::read_dir(&home.profile).unwrap() {
        let path = file.unwrap().path();
        assert!(
            !fixture::shows(&fs::read(&path).unwrap(), refresh.as_bytes()),
            "{path:?}"
        );
    }
    let requests = endpoint.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(
        TokenEndpoint::field(&requests[0], "code").as_deref(),
        Some("c0de")
    );
}

#[test]
fn outlook_signs_in_with_a_code_typed_on_another_device() {
    let home = Home::new();
    let endpoint = TokenEndpoint::start(vec![
        device_code("device"),
        refused("authorization_pending"),
        tokens("access", Some("refresh")),
    ]);
    let printed = run(
        at(&mut adding(&home, accepting()), "microsoft", &endpoint),
        "nothing",
    )
    .printed();
    assert!(printed.ends_with(&format!("{DEVICE}account\t1\n")), "{printed}");
    assert_eq!(
        home.store().accounts().unwrap()[0].oauth,
        Some(Provider::Microsoft)
    );
    assert_eq!(saved_token(&home).as_deref(), Some("refresh"));
}

#[test]
fn a_server_or_build_that_cannot_sign_in_is_refused_before_anything_is_asked() {
    let home = Home::new();
    let password_only = run(&mut adding(&home, 993), "").failed(1);
    assert!(
        password_only.contains("signs in with a password"),
        "{password_only}"
    );
    let no_client = run(adding(&home, 993).env("MERLE_TEST_OAUTH", "google"), "");
    assert_eq!(no_client.code, Some(1));
    assert!(
        no_client.log.contains("this build can't sign in to Google"),
        "{}",
        no_client.log
    );
    assert!(!no_client.printed.contains("browser"), "{}", no_client.printed);
    assert_eq!(home.store().accounts().unwrap(), []);
}

#[test]
fn an_address_of_another_sign_in_saves_nothing() {
    let home = Home::new();
    let endpoint = TokenEndpoint::start(vec![tokens("access", Some("refresh"))]);
    let start = |command: &mut Command| Pasting::start(at(command, "google", &endpoint));
    let (first, second) = (
        start(&mut adding(&home, accepting())),
        start(&mut adding(&home, accepting())),
    );
    let address = redirect_of(&first.url, "code=c0de");
    let refused = |ended: Ended| {
        assert_eq!(ended.code, Some(1), "{}", ended.output);
        assert!(
            ended.output.contains("not the one this sign-in ends on"),
            "{}",
            ended.output
        );
    };
    refused(second.paste(&address));
    assert_eq!(
        (home.store().accounts().unwrap(), saved_token(&home)),
        (vec![], None)
    );
    assert_eq!(first.paste(&address).code, Some(0));
    refused(start(&mut signing_in_again(&home)).paste(&address));
    assert_eq!(endpoint.requests().len(), 1);
}

#[test]
fn a_rotated_refresh_token_is_used_after_a_restart() {
    let home = Home::new();
    home.save(&ada(Provider::Microsoft), "first");
    let endpoint = TokenEndpoint::start(vec![tokens("access", Some("second")), tokens("access", None)]);
    for (requests, sent) in [(1, "first"), (2, "second")] {
        let running = Running::new(at(&mut home.command(), "microsoft", &endpoint));
        let asked = || endpoint.requests().len() == requests;
        wait_until("refresh", asked, || running.log());
        let form = endpoint.requests().pop().unwrap();
        assert_eq!(
            TokenEndpoint::field(&form, "refresh_token").as_deref(),
            Some(sent)
        );
        let kept = || saved_token(&home).as_deref() == Some("second");
        wait_until("rotated token", kept, || running.log());
        running.stop("TERM").cleanly();
    }
}

#[test]
fn a_revoked_account_says_so_until_it_is_signed_in_again() {
    let home = Home::new();
    home.save(&ada(Provider::Microsoft), "revoked");
    let endpoint = TokenEndpoint::start(vec![refused("invalid_grant"), tokens("access", None)]);
    let running = Running::new(at(&mut home.command(), "microsoft", &endpoint));
    running.wait_for_log("ERROR mail_server::serve: account 1 needs signing in again");
    let says_so = || listed(&home) == "needs-sign-in";
    wait_until("status", says_so, || running.log());

    let provider = TokenEndpoint::start(vec![device_code("device"), tokens("access", Some("new"))]);
    let printed = run(at(&mut signing_in_again(&home), "microsoft", &provider), "").printed();
    assert_eq!(printed, format!("{DEVICE}account\t1\n"));
    assert_ne!(listed(&home), "needs-sign-in");
    running.wait_for_log("account 1 was signed in again");
    let asked = || endpoint.requests().len() == 2;
    wait_until("refresh", asked, || running.log());
    let form = endpoint.requests().pop().unwrap();
    assert_eq!(
        TokenEndpoint::field(&form, "refresh_token").as_deref(),
        Some("new")
    );
    let log = running.stop("TERM").cleanly();
    assert_eq!(log.matches("needs signing in again").count(), 1, "{log}");
    assert_eq!(home.store().accounts().unwrap().len(), 1);
}

#[test]
fn sign_ins_are_in_the_client_log_and_the_journal() {
    let home = Home::new();
    let socket = home.directory().join("journal");
    let journal = UnixDatagram::bind(&socket).unwrap();
    journal.set_nonblocking(true).unwrap();
    let endpoint = TokenEndpoint::start(vec![
        device_code("device"),
        refused("access_denied"),
        device_code("device"),
        tokens("access", Some("refresh")),
        device_code("device"),
        refused("expired_token"),
        device_code("device"),
        tokens("access", Some("refresh")),
    ]);
    for (mut command, code) in [
        (adding(&home, accepting()), 1),
        (adding(&home, accepting()), 0),
        (signing_in_again(&home), 1),
        (signing_in_again(&home), 0),
    ] {
        command.env("MERLE_TEST_JOURNAL", &socket);
        let ran = run(at(&mut command, "microsoft", &endpoint), "");
        assert_eq!(ran.code, Some(code), "{}", ran.log);
    }
    let mut log = home.store().client_log(9).unwrap();
    log.reverse();
    let logged: Vec<_> = log
        .iter()
        .map(|line| {
            let account = line.account.map(|account| account.0);
            (&*line.action, account, &*line.outcome, &*line.source)
        })
        .collect();
    let why = "the server refused the sign-in";
    assert_eq!(
        logged,
        [
            ("account.add", None, why, "cli"),
            ("account.add", Some(1), "ok", "cli"),
            ("account.sign_in", Some(1), why, "cli"),
            ("account.sign_in", Some(1), "ok", "cli"),
        ]
    );
    let sent = std::iter::from_fn(|| {
        let mut datagram = [0; 1024];
        let read = journal.recv(&mut datagram).ok()?;
        Some(String::from_utf8(datagram[..read].to_vec()).unwrap())
    });
    let line = |priority: u8, message: &str| {
        format!("PRIORITY={priority}\nSYSLOG_IDENTIFIER=merle-server\nMESSAGE={message}\n")
    };
    assert_eq!(
        sent.collect::<Vec<_>>(),
        [
            line(
                4,
                &format!("account.add from the command line: a new account didn't sign in: {why}")
            ),
            line(6, "account.add from the command line: account 1 signed in"),
            line(
                4,
                &format!("account.sign_in from the command line: account 1 didn't sign in: {why}")
            ),
            line(6, "account.sign_in from the command line: account 1 signed in"),
        ]
    );
}

/// Whether `output` has the PKCE verifier behind the challenge in `url`.
fn shows_verifier(output: &str, url: &str) -> bool {
    let of_a_verifier = |letter: char| letter.is_ascii_alphanumeric() || "-_".contains(letter);
    output
        .split(|letter| !of_a_verifier(letter))
        .flat_map(|run| run.as_bytes().windows(43))
        .any(|window| url.contains(&challenge(std::str::from_utf8(window).unwrap())))
}

/// The steps of docs/SECURITY-SERVER.md, "The test for "no secret in logs"".
#[test]
fn no_secret_of_a_sign_in_is_shown_when_it_works_is_refused_or_crashes() {
    let home = Home::new();
    let [access, refresh, rotated, code, device, client_secret] = std::array::from_fn(|_| random_secret());
    let traced = |mut command: Command, provider: &str, endpoint: &TokenEndpoint| {
        command
            .env(
                "MERLE_TEST_OAUTH",
                format!("{provider} {} {client_secret}", endpoint.url),
            )
            .env("RUST_LOG", "trace")
            .env("RUST_BACKTRACE", "full");
        command
    };
    let granted = || tokens(&access, Some(&refresh));
    let repeating = || {
        refusing(Refusal {
            command: "AUTHENTICATE",
            with: "NO",
            text: String::new(),
        })
    };
    let dropping = TcpListener::bind((HOST, 0)).unwrap();
    let dropping_port = dropping.local_addr().unwrap().port();
    std::thread::spawn(move || dropping.incoming().for_each(drop));

    let mut outputs = Vec::new();
    let answer = format!("code={code}");
    for (imap, replies, why) in [
        (repeating(), vec![granted(), granted()], "refused the sign-in"),
        (dropping_port, vec![granted()], "can't be reached"),
        (993, vec![refused(&code)], "no known error code"),
        (993, vec![refused("invalid_grant")], "invalid_grant"),
        (accepting(), vec![granted()], "account.add"),
    ] {
        let endpoint = TokenEndpoint::start(replies);
        let pasting = Pasting::start(&mut traced(adding(&home, imap), "google", &endpoint));
        let url = pasting.url.clone();
        let ended = pasting.paste(&redirect_of(&url, &answer));
        assert_eq!(
            ended.code,
            Some(i32::from(why != "account.add")),
            "{}",
            ended.output
        );
        assert!(
            why == "account.add" || ended.output.contains(why),
            "{}",
            ended.output
        );
        let verifier = TokenEndpoint::field(&endpoint.requests()[0], "code_verifier").unwrap();
        assert!(url.contains(&challenge(&verifier)));
        assert!(shows_verifier(&verifier, &url));
        assert!(!fixture::shows(ended.output.as_bytes(), verifier.as_bytes()));
        outputs.push(ended.output);
    }

    let outlook = Home::new();
    outlook.save(&ada(Provider::Microsoft), "old");
    let endpoint = TokenEndpoint::start(vec![device_code(&device), refused(&device)]);
    let again = run(
        &mut traced(signing_in_again(&outlook), "microsoft", &endpoint),
        "",
    );
    assert_eq!(again.code, Some(1), "{}", again.log);
    outputs.push([again.printed, again.log].concat());
    let endpoint = TokenEndpoint::start(vec![device_code(&device), granted()]);
    let again = run(
        &mut traced(signing_in_again(&outlook), "microsoft", &endpoint),
        "",
    );
    assert_eq!(again.code, Some(0), "{}", again.log);
    outputs.push([again.printed, again.log].concat());

    let typed = home.directory().join("typed");
    fs::write(&typed, format!("http://127.0.0.1:50000/?{answer}&state=s\n")).unwrap();
    for (home, provider, replies) in [
        (&home, "google", vec![]),
        (&outlook, "microsoft", vec![device_code(&device), granted()]),
    ] {
        let endpoint = TokenEndpoint::start(replies);
        let mut command = traced(signing_in_again(home), provider, &endpoint);
        command.env("MERLE_TEST_CRASH", "1");
        let printed = home.directory().join(provider);
        let mut crash = allowed_core_files(&command, home.directory());
        crash
            .stdin(File::open(&typed).unwrap())
            .stdout(File::create(&printed).unwrap());
        let crashed = Running::new(&mut crash).wait();
        assert_eq!(
            (crashed.status.signal().is_some(), crashed.status.core_dumped()),
            (true, false),
            "{}",
            crashed.log
        );
        assert!(crashed.log.contains("crashed at "), "{}", crashed.log);
        let printed = fs::read_to_string(printed).unwrap();
        assert!(!shows_verifier(&crashed.log, &printed), "{}", crashed.log);
        outputs.push([printed, crashed.log].concat());
    }
    for output in &outputs {
        assert!(output.contains("INFO mail_server::oauth: open that "), "{output}");
    }

    let endpoint = TokenEndpoint::start(vec![tokens(&access, Some(&rotated)), refused("invalid_grant")]);
    for text in ["account 1 is up to date", "account 1 needs signing in again"] {
        let running = Running::new(&mut traced(home.command(), "google", &endpoint));
        running.wait_for_log(text);
        let log = running.stop("TERM").cleanly();
        assert!(log.contains("INFO mail_server::serve: merle-server "), "{log}");
        outputs.push(log);
    }
    assert_eq!(saved_token(&home), Some(rotated.clone()));

    let secrets = [
        ("access token", &access),
        ("refresh token", &refresh),
        ("rotated refresh token", &rotated),
        ("authorization code", &code),
        ("device code", &device),
        ("client secret", &client_secret),
    ];
    for output in outputs {
        for (name, secret) in secrets {
            assert!(
                !fixture::shows(output.as_bytes(), secret.as_bytes()),
                "the {name} is shown: {output}"
            );
        }
    }
}
