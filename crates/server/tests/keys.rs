//! `merle-server key` and the passphrase that unlocks a server (docs/SERVER.md): at a terminal, through
//! `systemd-ask-password` and inside the unit's sandbox. And `merle-server pgp`, for the owner's OpenPGP keys. None of these needs the mail fixture.
#![cfg(target_os = "linux")]

mod common;

use std::fs::{self, File, OpenOptions};
use std::io::{Read as _, Write as _};
use std::os::unix::fs::MetadataExt as _;
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::net::UnixDatagram;
use std::os::unix::process::ExitStatusExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};

use common::{
    Home, Running, alice, allowed_core_files, asked, has_part_of, locked_key, random_secret, run, wait_until,
};
use engine::Secret;
use mail_pgp::testing::TestKey;
use mail_store::{Backend, Passwords, give_root_key, open_profile_asking, open_server_profile};
use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};

const UNIT: &str = "../../packaging/linux/merle-server.service";
const SEALING: &str = "| systemd-creds encrypt --with-key=host+tpm2 --name=merle-root-key - \
                       /etc/credstore.encrypted/merle-root-key.new && mv ";

/// How a command that was typed at ended.
struct Typed {
    status: ExitStatus,
    /// What it wrote to a pipe at its standard output.
    out: Vec<u8>,
    log: String,
    /// What the terminal showed.
    screen: String,
}

impl Typed {
    fn worked(self) -> Typed {
        assert!(self.status.success(), "{}", self.log);
        self
    }

    fn refused(self, why: &str) -> Typed {
        assert_eq!(
            (self.status.code(), &*self.out),
            (Some(1), &[][..]),
            "{}",
            self.log
        );
        assert!(self.log.contains(why), "no {why:?} in {}", self.log);
        self
    }

    fn crashed(self) -> Typed {
        let ended = (self.status.signal().is_some(), self.status.core_dumped());
        assert_eq!((ended, &*self.out), ((true, false), &[][..]), "{}", self.log);
        assert!(
            self.log.contains("ERROR mail_server::logger: crashed at "),
            "{}",
            self.log
        );
        self
    }

    fn shows(&self, secret: &[u8]) -> bool {
        [self.log.as_bytes(), self.screen.as_bytes()]
            .iter()
            .any(|text| fixture::shows(text, secret))
    }
}

/// How each question ends.
const PROMPTS: [&str; 7] = [
    "unlocks Merle: ",
    "unlock Merle with: ",
    "the export: ",
    "The same again: ",
    "which stays hidden: ",
    "Passphrase of the key: ",
    "Type yes to remove it: ",
];

/// Runs `command` at a terminal, where one of `lines` is typed at each question. Its standard output is a pipe,
/// unless it is to be the terminal too.
fn typed(mut command: Command, lines: &[&str], out_to_terminal: bool) -> Typed {
    let screen = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).unwrap();
    grantpt(&screen).unwrap();
    unlockpt(&screen).unwrap();
    let name = ptsname(&screen, Vec::new()).unwrap().into_string().unwrap();
    let terminal = OpenOptions::new().read(true).write(true).open(name).unwrap();
    let out = match out_to_terminal {
        true => terminal.try_clone().unwrap().into(),
        false => Stdio::piped(),
    };
    command.stdin(terminal).stdout(out).stderr(Stdio::piped());
    let mut child = command.spawn().unwrap();
    drop(command);
    let (mut screen, mut stderr) = (File::from(screen), child.stderr.take().unwrap());
    let (mut log, mut lines) = (Vec::new(), lines.iter());
    let mut piece = [0; 4096];
    while let Ok(read @ 1..) = stderr.read(&mut piece) {
        log.extend_from_slice(&piece[..read]);
        if PROMPTS.iter().any(|prompt| log.ends_with(prompt.as_bytes())) {
            let line = lines.next().expect("a question that no line answers");
            screen.write_all(format!("{line}\n").as_bytes()).unwrap();
        }
    }
    let output = child.wait_with_output().unwrap();
    let mut shown = Vec::new();
    // The end of a terminal nobody has open is an error.
    screen.read_to_end(&mut shown).ok();
    Typed {
        status: output.status,
        out: output.stdout,
        log: String::from_utf8(log).unwrap(),
        screen: String::from_utf8(shown).unwrap(),
    }
}

/// Runs `command` without a terminal.
fn ran(mut command: Command) -> Typed {
    let output = command.stdin(Stdio::null()).output().unwrap();
    Typed {
        status: output.status,
        out: output.stdout,
        log: String::from_utf8(output.stderr).unwrap(),
        screen: String::new(),
    }
}

/// A profile with alice's account and `password`.
fn home_with(password: &str) -> Home {
    let home = Home::new();
    home.save(&alice(), password);
    home
}

fn password_in(passwords: &Passwords) -> Option<Secret> {
    let alice = alice();
    passwords.get(&alice.host, &alice.username).unwrap()
}

/// Exports the root key of `home` and returns the file it is in.
fn export(home: &Home, passphrase: &str) -> PathBuf {
    let export = typed(home.asked(&["key", "export"]), &[passphrase; 2], false).worked();
    let file = home.directory().join("merle root key.txt");
    fs::write(&file, export.out).unwrap();
    file
}

fn importing(home: &Home, file: &Path) -> Command {
    let mut command = home.asked(&["key", "import", file.to_str().unwrap()]);
    command.env_remove("CREDENTIALS_DIRECTORY");
    command
}

fn configure(home: &Home, text: &str) {
    fs::create_dir_all(&home.profile).unwrap();
    fs::write(home.profile.join("merle.conf"), text).unwrap();
}

/// A profile that `passphrase` unlocks, with alice's `password`.
fn locked_home(passphrase: &str, password: &str) -> Home {
    let home = Home::new();
    configure(&home, "unlock = device-unlock\n");
    let passwords = unlocked(&home, passphrase);
    let alice = alice();
    passwords.set(&alice.host, &alice.username, password).unwrap();
    home
}

fn unlocked(home: &Home, passphrase: &str) -> Passwords {
    let typed = |_| Ok(passphrase.into());
    let profile = Some(home.profile.clone());
    open_profile_asking(profile, Backend::DeviceUnlock, &typed, true)
        .unwrap()
        .1
        .unwrap()
}

/// Puts a `systemd-ask-password` before the machine's that notes what it is asked in the file `asked` and then
/// does `answer`.
fn answering(home: &Home, mut command: Command, answer: &str) -> Command {
    let directory = home.directory().join("bin");
    fs::create_dir_all(&directory).unwrap();
    let program = directory.join("systemd-ask-password");
    let asked = home.directory().join("asked");
    let script = format!(
        "#!/bin/sh\necho \"$@\" \"[$CREDENTIALS_DIRECTORY]\" >> '{}'\n{answer}\n",
        asked.display()
    );
    fs::write(&program, script).unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    let path = std::env::var("PATH").unwrap();
    command.env("PATH", format!("{}:{path}", directory.display()));
    command.stdin(Stdio::null());
    command
}

#[test]
fn an_export_moves_a_profile_to_a_fresh_root_key_credential() {
    let password = random_secret();
    let old = home_with(&password);
    let file = export(&old, "correct horse");

    let new = Home::new();
    fs::create_dir(&new.profile).unwrap();
    for name in ["mail.db", "mail.keys"] {
        fs::copy(old.profile.join(name), new.profile.join(name)).unwrap();
    }
    assert!(open_server_profile(&new.profile, &new.credentials()).is_err());
    typed(importing(&new, &file), &["incorrect horse"], false).refused("the passphrase is wrong");
    let imported = typed(importing(&new, &file), &["correct horse"], false).worked();
    give_root_key(&new.credentials(), imported.out.try_into().unwrap());
    assert_eq!(password_in(&new.open().1), Some(password.as_str().into()));

    let stranger = home_with("secret");
    typed(importing(&stranger, &file), &["correct horse"], false)
        .refused("the root key is not the one this profile was made with");
}

#[test]
fn an_export_needs_the_same_passphrase_twice() {
    let home = home_with("secret");
    let export = |lines: &[&str]| typed(home.asked(&["key", "export"]), lines, false);
    export(&["correct horse", "correct house"]).refused("the two that were typed differ");
    export(&["", ""]).refused("it is empty");
}

#[test]
fn an_import_at_a_terminal_prints_the_systemd_creds_command_and_no_key() {
    let home = home_with("secret");
    let file = export(&home, "correct horse");
    let imported = typed(importing(&home, &file), &["correct horse"], true).worked();
    let command = format!(
        "merle-server key import '{}' --profile '{}' {SEALING}",
        file.display(),
        home.profile.display()
    );
    assert!(imported.screen.contains(&command), "{}", imported.screen);
    assert!(!imported.shows(&home.root), "{}", imported.screen);
}

#[test]
fn a_rotation_whose_new_key_would_not_go_to_a_pipe_changes_nothing() {
    let home = home_with("secret");
    let before = fs::read(home.profile.join("mail.keys")).unwrap();
    let kept = home.directory().join("kept");
    let mut command = home.asked(&["key", "rotate"]);
    command
        .stdout(File::create(&kept).unwrap())
        .stderr(Stdio::piped());
    let output = command.spawn().unwrap().wait_with_output().unwrap();
    let log = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(1), "{log}");
    let printed = fs::read_to_string(kept).unwrap();
    assert!(
        printed.contains(&format!("merle-ctl key rotate {SEALING}")),
        "{printed}"
    );
    assert_eq!(fs::read(home.profile.join("mail.keys")).unwrap(), before);
}

#[test]
fn a_rotated_root_key_opens_the_profile_and_the_old_one_no_longer_does() {
    let password = random_secret();
    let home = home_with(&password);
    let running = home.start();
    running.wait_for_log("runs, accounts: 1");
    ran(home.asked(&["key", "rotate"])).refused("this profile is open in Merle server");
    running.stop("TERM").cleanly();

    let new = ran(home.asked(&["key", "rotate"])).worked().out;
    assert_ne!(new, home.root);
    assert_eq!(password_in(&home.open().1), Some(password.as_str().into()));
    give_root_key(&home.credentials(), new.try_into().unwrap());
    let running = home.start();
    running.wait_for_log("runs, accounts: 1");
    running.stop("TERM").cleanly();
    assert_eq!(password_in(&home.open().1), Some(password.as_str().into()));
    give_root_key(&home.credentials(), home.root);
    ran(home.command()).refused("the root key is not the one this profile was made with");
}

#[test]
fn the_passphrase_is_asked_for_only_when_device_unlock_is_configured() {
    let home = home_with("secret");
    let file = export(&home, "correct horse");
    let serve = || answering(&home, home.command(), "echo correct horse");
    let running = Running::new(&mut serve());
    running.wait_for_log("runs, accounts: 1");
    running.stop("TERM").cleanly();

    configure(&home, "unlock = keyring\n");
    ran(serve()).refused("unlock is tpm2 or device-unlock");
    configure(&home, "unlock = device-unlock\n");
    ran(serve()).refused("no passphrase unlocks this profile yet");
    assert!(!home.directory().join("asked").exists());

    let imported = typed(importing(&home, &file), &["correct horse"], false).worked();
    assert_eq!(imported.out, b"");
    let running = Running::new(&mut serve());
    running.wait_for_log("runs, accounts: 1");
    let log = running.stop("TERM").cleanly();
    assert!(
        log.contains("INFO mail_store::sealed: the passphrase unlocked the profile"),
        "{log}"
    );
}

#[test]
fn a_passphrase_typed_at_a_terminal_is_not_shown() {
    let home = locked_home("correct horse", "secret");
    let shown = typed(home.asked(&["agents", "show"]), &["correct horse"], false).worked();
    let export = ["correct horse", "battery staple", "battery staple"];
    let exported = typed(home.asked(&["key", "export"]), &export, false).worked();
    // The line ends are all there is.
    assert_eq!((&*shown.screen, &*exported.screen), ("\r\n", "\r\n\r\n\r\n"));
    assert!(
        shown.log.contains("Passphrase that unlocks Merle: "),
        "{}",
        shown.log
    );
}

#[test]
fn systemd_ask_password_answers_a_server_without_a_terminal() {
    let home = Home::new();
    configure(&home, "unlock = device-unlock\n");
    let serve = |answer: &str| {
        let mut command = answering(&home, home.command(), answer);
        command.env("XDG_RUNTIME_DIR", home.directory().join("run"));
        command
    };
    for _ in 0..2 {
        let running = Running::new(&mut serve("echo correct horse"));
        running.wait_for_log("runs, accounts: 0");
        running.stop("TERM").cleanly();
    }
    ran(serve("echo incorrect horse")).refused("ERROR mail_server: the passphrase is wrong");
    ran(serve("echo correct horse; exit 1")).refused("systemd-ask-password failed");

    let asked = fs::read_to_string(home.directory().join("asked")).unwrap();
    let options = "--no-tty --timeout=0 --id=merle";
    let new = format!("{options} New passphrase to unlock Merle with []\n{options} The same again []\n");
    let unlock = format!("{options} Passphrase that unlocks Merle []\n");
    assert_eq!(asked, [new, unlock.repeat(3)].concat());
    assert!(home.directory().join("run/systemd/ask-password").is_dir());
}

const TEST_UNIT: &str = "merle-server-unlock-test";

fn systemctl(arguments: &[&str]) -> bool {
    let output = Command::new("systemctl").arg("--user").args(arguments).output();
    output.is_ok_and(|output| output.status.success())
}

/// The shipped unit and its drop-in for a passphrase, installed with the user's service manager.
struct Installed {
    unit: PathBuf,
    runtime: PathBuf,
}

impl Installed {
    fn new(home: &Home) -> Installed {
        let runtime = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").unwrap());
        let unit = runtime.join(format!("systemd/user/{TEST_UNIT}.service"));
        let shipped = Path::new(env!("CARGO_MANIFEST_DIR")).join(UNIT);
        let drop_in =
            fs::read_to_string(shipped.with_extension("service.d").join("device-unlock.conf")).unwrap();
        // The user's service manager runs as one user, and its runtime directories are where ProtectHome hides
        // them. Nothing else of the sandbox is changed.
        let changes = format!(
            "[Service]\nUser=\nStateDirectory=\nProtectHome=no\nBindPaths={profile}\nRestart=no\n\
             ExecStart=\nExecStart={binary} serve --profile {profile}\n",
            profile = home.profile.display(),
            binary = env!("CARGO_BIN_EXE_merle-server"),
        );
        let drop_ins = unit.with_extension("service.d");
        fs::create_dir_all(&drop_ins).unwrap();
        fs::copy(shipped, &unit).unwrap();
        let renamed = drop_in.replace("=merle\n", &format!("={TEST_UNIT}\n"));
        let renamed = renamed.replace("%t/merle\n", &format!("%t/{TEST_UNIT}\n"));
        fs::write(drop_ins.join("device-unlock.conf"), renamed).unwrap();
        fs::write(drop_ins.join("test.conf"), changes).unwrap();
        let runtime = runtime.join(TEST_UNIT);
        assert!(systemctl(&["daemon-reload"]));
        Installed { unit, runtime }
    }

    fn log(&self) -> String {
        let id = Command::new("systemctl")
            .args(["--user", "show", "--property=InvocationID", "--value", TEST_UNIT])
            .output()
            .unwrap();
        let this_run = format!(
            "_SYSTEMD_INVOCATION_ID={}",
            String::from_utf8(id.stdout).unwrap().trim()
        );
        let output = Command::new("journalctl")
            .args(["--user", "--output=cat", "--no-pager", &this_run])
            .output()
            .unwrap();
        String::from_utf8(output.stdout).unwrap()
    }

    /// Where the question that waits for an answer takes it.
    fn question(&self) -> Option<PathBuf> {
        let questions = fs::read_dir(self.runtime.join("systemd/ask-password")).ok()?;
        questions.flatten().find_map(|file| {
            let name = file.file_name().into_string().unwrap();
            let question = name
                .starts_with("ask.")
                .then(|| fs::read_to_string(file.path()))?
                .ok()?;
            let socket = question.lines().find_map(|line| line.strip_prefix("Socket="))?;
            Some(PathBuf::from(socket))
        })
    }
}

impl Drop for Installed {
    fn drop(&mut self) {
        systemctl(&["stop", TEST_UNIT]);
        fs::remove_file(&self.unit).ok();
        fs::remove_dir_all(self.unit.with_extension("service.d")).ok();
        systemctl(&["daemon-reload"]);
        systemctl(&["reset-failed", TEST_UNIT]);
    }
}

fn systemd_version() -> Option<u32> {
    let output = Command::new("systemctl")
        .args(["--user", "show", "--property=Version", "--value"])
        .output();
    let version = String::from_utf8(output.ok()?.stdout).ok()?;
    version
        .split(|letter: char| !letter.is_ascii_digit())
        .next()?
        .parse()
        .ok()
}

/// Answers as a password agent does (<https://systemd.io/PASSWORD_AGENTS/>).
#[test]
#[allow(clippy::print_stderr)] // guard: a skipped test says why on the test console
fn systemd_ask_password_runs_inside_the_units_sandbox() {
    if systemd_version().is_none_or(|version| version < 257) {
        eprintln!("SKIP: only since systemd 257 can a user other than root be asked for a password");
        return;
    }
    let home = locked_home("correct horse", "secret");
    let installed = Installed::new(&home);
    assert!(systemctl(&["start", TEST_UNIT]));
    wait_until("question", || installed.question().is_some(), || installed.log());
    let agent = UnixDatagram::unbound().unwrap();
    agent
        .send_to(b"+correct horse", installed.question().unwrap())
        .unwrap();
    let runs = || installed.log().contains("runs, accounts: 0");
    wait_until("running server", runs, || installed.log());
}

/// The steps of docs/SECURITY-SERVER.md, "The test for "no secret in logs"". A new root key that goes into the
/// pipe is checked to go nowhere else.
#[test]
fn no_secret_is_logged_by_an_export_an_import_a_rotation_an_unlock_or_a_crash() {
    let [password, passphrase, wrong] = [random_secret(), random_secret(), random_secret()];
    let home = home_with(&password);
    let locked = locked_home(&passphrase, &password);
    let file = export(&home, &passphrase);
    let corrupt = home.directory().join("corrupt.txt");
    let text = fs::read_to_string(&file).unwrap();
    fs::write(&corrupt, text.replacen('b', "c", 1)).unwrap();

    let traced = |mut command: Command| {
        command.env("RUST_LOG", "trace").env("RUST_BACKTRACE", "full");
        command
    };
    let crashing = |command: Command, home: &Home| {
        let mut command = allowed_core_files(&traced(command), home.directory());
        command.env("MERLE_TEST_CRASH", "1");
        command
    };
    let exporting = || home.asked(&["key", "export"]);
    let rotating = || home.asked(&["key", "rotate"]);
    let unlocking = || locked.asked(&["agents", "show"]);
    let (once, twice) = ([&*passphrase], [&*passphrase; 2]);
    let mut captures = vec![
        typed(traced(exporting()), &twice, false).worked(),
        typed(traced(exporting()), &[&passphrase, &wrong], false).refused("differ"),
        typed(traced(importing(&home, &file)), &once, false).worked(),
        typed(traced(importing(&home, &file)), &once, true).worked(),
        typed(traced(importing(&home, &file)), &[&wrong], false).refused("the passphrase is wrong"),
        typed(traced(importing(&home, &corrupt)), &once, false).refused("the export is corrupt"),
        typed(traced(unlocking()), &once, false).worked(),
        typed(traced(unlocking()), &[&wrong], false).refused("the passphrase is wrong"),
        typed(traced(locked.asked(&["key", "rotate"])), &once, false).worked(),
        typed(crashing(exporting(), &home), &twice, false).crashed(),
        typed(crashing(importing(&home, &file), &home), &once, false).crashed(),
        typed(crashing(unlocking(), &locked), &once, false).crashed(),
        ran(crashing(rotating(), &home)).crashed(),
    ];
    let rotated = ran(traced(rotating())).worked();
    let new_root = rotated.out.clone();
    captures.push(rotated);

    let secrets: [(&str, &[u8]); 5] = [
        ("password", password.as_bytes()),
        ("passphrase", passphrase.as_bytes()),
        ("wrong passphrase", wrong.as_bytes()),
        ("root key", &home.root),
        ("new root key", &new_root),
    ];
    for (number, capture) in captures.iter().enumerate() {
        for (name, secret) in secrets {
            assert!(
                !capture.shows(secret),
                "the {name} is in capture {number}: {}",
                capture.log
            );
        }
    }
    let marked = |text: &str| captures.iter().any(|capture| capture.log.contains(text));
    assert!(marked(
        "INFO mail_server::keys: everything is under a new root key"
    ));
    assert!(marked(
        "INFO mail_store::sealed: the passphrase unlocked the profile"
    ));
}

#[test]
fn an_unlock_reaches_the_journal_when_stderr_is_not_it() {
    let home = locked_home("correct horse", "secret");
    let socket = home.directory().join("journal");
    let journal = UnixDatagram::bind(&socket).unwrap();
    journal.set_nonblocking(true).unwrap();
    let show = || {
        let mut command = home.asked(&["agents", "show"]);
        command.env("MERLE_TEST_JOURNAL", &socket);
        command
    };
    let sent = || {
        let mut datagram = [0; 1024];
        let read = journal.recv(&mut datagram).ok()?;
        Some(String::from_utf8(datagram[..read].to_vec()).unwrap())
    };
    let line = |priority: u8, message: &str| {
        Some(format!(
            "PRIORITY={priority}\nSYSLOG_IDENTIFIER=merle-server\nMESSAGE={message}\n"
        ))
    };

    typed(show(), &["incorrect horse"], false).refused("the passphrase is wrong");
    let refused = "the profile was not unlocked: the passphrase is wrong";
    assert_eq!((sent(), sent()), (line(4, refused), None));
    typed(show(), &["correct horse"], false).worked();
    let unlocked = "the passphrase unlocked the profile";
    assert_eq!((sent(), sent()), (line(6, unlocked), None));

    // As under the unit, where stderr's line is the journal's.
    let stderr = File::create(home.directory().join("stderr")).unwrap();
    let file = stderr.metadata().unwrap();
    let mut command = answering(&home, show(), "echo correct horse");
    command.env("JOURNAL_STREAM", format!("{}:{}", file.dev(), file.ino()));
    command.stdout(Stdio::null()).stderr(stderr);
    assert!(command.status().unwrap().success());
    assert_eq!(sent(), None);
}

/// Writes `text` to a file of `home` and returns its path.
fn file_with(home: &Home, text: &str) -> String {
    let file = home.directory().join("key.asc");
    fs::write(&file, text).unwrap();
    file.to_str().unwrap().to_owned()
}

/// The fingerprints `pgp list` prints.
fn listed(home: &Home) -> Vec<String> {
    let printed = asked(home, "pgp list").printed();
    let first = |line: &str| line.split('\t').next().unwrap().to_owned();
    printed.lines().map(first).collect()
}

#[test]
fn a_key_with_a_passphrase_is_asked_for_it_and_kept_sealed() {
    let home = home_with("secret");
    let key = locked_key(alice().username.as_str(), "correct horse");
    let file = file_with(&home, &key.armored);
    let from_file = home.asked(&["pgp", "import", &file]);
    let imported = typed(from_file, &["correct horse"], false).worked();
    // The line end is all there is.
    assert_eq!(imported.screen, "\r\n");
    let printed = String::from_utf8(imported.out).unwrap();
    assert!(
        printed.starts_with(&format!("{}\t{}\t", key.fingerprint, alice().username)),
        "{printed}"
    );
    assert_eq!(
        home.store().secret_keys().unwrap(),
        std::slice::from_ref(&key.secret)
    );
    for entry in fs::read_dir(&home.profile).unwrap() {
        let path = entry.unwrap().path();
        if path.is_file() {
            assert!(!has_part_of(&fs::read(&path).unwrap(), &key.secret), "{path:?}");
        }
    }

    let other = home_with("secret");
    let pasted = [&*key.armored, "correct horse"];
    let pasted = typed(other.asked(&["pgp", "import", "-"]), &pasted, false).worked();
    assert!(!pasted.screen.contains("BEGIN PGP"), "{}", pasted.screen);
    assert_eq!(listed(&other), [&*key.fingerprint]);
}

#[test]
fn a_key_is_read_from_standard_input_with_its_passphrase_after_it() {
    let home = home_with("secret");
    let importing = |input: &str| run(&mut home.asked(&["pgp", "import", "-"]), input);
    let (locked, open) = (
        locked_key("alice@rust-mail.test", "correct horse"),
        TestKey::new(&["bob@rust-mail.test"]),
    );
    let none = importing(&locked.armored).failed(1);
    assert!(
        none.contains("the key has a passphrase, and none was given"),
        "{none}"
    );
    importing(&format!("{}correct horse", locked.armored)).printed();
    importing(&open.to_armored()).printed();
    assert_eq!(
        listed(&home),
        [locked.fingerprint, open.public_key().fingerprint().0]
    );
}

#[test]
fn a_file_that_is_no_secret_key_or_a_wrong_passphrase_saves_nothing() {
    let home = home_with("secret");
    let key = locked_key("alice@rust-mail.test", "correct horse");
    let importing = |text: &str, passphrase: &str| {
        let file = file_with(&home, text);
        run(&mut home.asked(&["pgp", "import", &file]), passphrase).failed(1)
    };
    let public = TestKey::new(&["bob@rust-mail.test"]).public_key();
    for (text, passphrase, why) in [
        (&*key.armored, "incorrect horse", "the passphrase is wrong"),
        (
            &public.to_armored().unwrap(),
            "",
            "that is no armored OpenPGP secret key",
        ),
        ("", "", "that is no armored OpenPGP secret key"),
    ] {
        let log = importing(text, passphrase);
        assert!(log.contains(why), "no {why:?} in {log}");
    }
    let missing = asked(&home, "pgp import missing.asc").failed(1);
    assert!(missing.contains("the key can't be read"), "{missing}");
    assert_eq!(listed(&home), Vec::<String>::new());
}

#[test]
fn keys_are_listed_and_one_is_removed_only_after_a_yes() {
    let home = home_with("secret");
    let key = TestKey::new(&["alice@rust-mail.test", "ada@example.org"]).certify(1, Some(3650));
    let other = TestKey::new(&["bob@rust-mail.test"]);
    for key in [&key, &other] {
        run(&mut home.asked(&["pgp", "import", "-"]), &key.to_armored()).printed();
    }
    let (first, second) = (
        key.public_key().fingerprint().0,
        other.public_key().fingerprint().0,
    );
    assert_eq!(
        asked(&home, "pgp list").printed(),
        format!(
            "{first}\talice@rust-mail.test,ada@example.org\t2020-01-01T00:00:00Z\t2029-12-29T00:00:00Z\n\
             {second}\tbob@rust-mail.test\t2020-01-01T00:00:00Z\t-\n"
        )
    );

    let removing =
        |fingerprint: &str, answer: &str| run(&mut home.asked(&["pgp", "remove", fingerprint]), answer);
    for answer in ["", "no", "y"] {
        let kept = removing(&first, answer).failed(1);
        assert!(kept.contains("alice@rust-mail.test"), "{kept}");
        assert!(kept.contains("nothing was removed"), "{kept}");
    }
    assert_eq!(listed(&home), [&*first, &*second]);
    let at_terminal = home.asked(&["pgp", "remove", &first.to_lowercase()]);
    typed(at_terminal, &["yes"], false).worked();
    assert_eq!(listed(&home), [&*second]);
    let gone = removing(&first, "yes").failed(1);
    assert!(gone.contains(&format!("there is no key {first}")), "{gone}");
}

#[test]
fn each_pgp_command_and_the_decryption_switch_are_in_the_client_log() {
    let home = home_with("secret");
    let key = TestKey::new(&["alice@rust-mail.test"]);
    let fingerprint = key.public_key().fingerprint();
    run(&mut home.asked(&["pgp", "import", "-"]), &key.to_armored()).printed();
    for line in [
        "pgp list",
        "agents show 1",
        "agents decrypt 1 on",
        "agents decrypt 1 off",
    ] {
        asked(&home, line).printed();
    }
    let removing = ["pgp", "remove", &fingerprint.0];
    run(&mut home.asked(&removing), "yes").printed();
    let mut log = home.store().client_log(9).unwrap();
    log.reverse();
    let lines: Vec<_> = log
        .iter()
        .map(|line| {
            let account = line.account.map(|account| account.0);
            (&*line.action, account, &*line.outcome, &*line.source)
        })
        .collect();
    let with_key = format!("ok, key {fingerprint}");
    assert_eq!(
        lines,
        [
            ("pgp.import", None, &*with_key, "cli"),
            ("pgp.list", None, "ok", "cli"),
            ("agents.show", Some(1), "ok", "cli"),
            ("agents.decrypt", Some(1), "ok, on", "cli"),
            ("agents.decrypt", Some(1), "ok, off", "cli"),
            ("pgp.remove", None, &*with_key, "cli"),
        ]
    );
}

/// The steps of docs/SECURITY-SERVER.md, "The test for "no secret in logs"".
#[test]
fn no_part_of_a_key_or_its_passphrase_is_shown_by_a_pgp_command() {
    let [passphrase, wrong] = [random_secret(), random_secret()];
    let home = home_with("secret");
    let key = locked_key(alice().username.as_str(), &passphrase);
    let file = file_with(&home, &key.armored);
    let traced = |words: &[&str]| {
        let mut command = home.asked(words);
        command.env("RUST_LOG", "trace").env("RUST_BACKTRACE", "full");
        command
    };
    let importing = || traced(&["pgp", "import", &file]);
    let half = file_with_half(&home, &key.armored);
    let mut crash = allowed_core_files(&importing(), home.directory());
    crash.env("MERLE_TEST_CRASH", "1");
    let pasted = [&*key.armored, &*passphrase];
    let captures = [
        typed(importing(), &[&wrong], false).refused("the passphrase is wrong"),
        typed(importing(), &[""], false).refused("none was given"),
        ran(traced(&["pgp", "import", &half])).refused("that is no armored OpenPGP secret key"),
        typed(crash, &[&passphrase], false).crashed(),
        typed(importing(), &[&passphrase], false).worked(),
        typed(traced(&["pgp", "import", "-"]), &pasted, false).worked(),
        ran(traced(&["pgp", "list"])).worked(),
        ran(traced(&["agents", "show", "1"])).worked(),
        ran(traced(&["agents", "decrypt", "1", "on"])).worked(),
        ran(traced(&["agents", "show"])).worked(),
        typed(traced(&["pgp", "remove", &key.fingerprint]), &["no"], false).refused("nothing was removed"),
        typed(traced(&["pgp", "remove", &key.fingerprint]), &["yes"], false).worked(),
    ];
    let logged = format!("{:?}", home.store().client_log(20).unwrap());
    let shown = captures.iter().flat_map(|capture| {
        [
            capture.log.as_bytes(),
            capture.screen.as_bytes(),
            &capture.out[..],
        ]
    });
    for output in shown.chain([logged.as_bytes()]) {
        let text = String::from_utf8_lossy(output);
        assert!(!has_part_of(output, &key.secret), "the key is shown: {text}");
        for line in key.armored.lines().filter(|line| line.len() == 64) {
            assert!(!text.contains(line), "a line of the armored key is shown: {text}");
        }
        for (name, secret) in [
            ("passphrase", passphrase.as_bytes()),
            ("wrong passphrase", wrong.as_bytes()),
            ("root key", &home.root),
        ] {
            assert!(!fixture::shows(output, secret), "the {name} is shown: {text}");
        }
    }
    let marker = format!("INFO mail_server::admin: the OpenPGP key {} was", key.fingerprint);
    assert!(captures.iter().any(|capture| capture.log.contains(&marker)));
}

/// As [`file_with`], for only the first half of `armored`.
fn file_with_half(home: &Home, armored: &str) -> String {
    let file = home.directory().join("half.asc");
    fs::write(&file, &armored[..armored.len() / 2]).unwrap();
    file.to_str().unwrap().to_owned()
}
