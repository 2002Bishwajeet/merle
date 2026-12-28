//! What Merle writes down about itself for a bug report. It stays on this machine: a log in the profile's
//! `logs`, and a file for each panic in its `crashes`.

use std::backtrace::Backtrace;
use std::env::consts::{ARCH, OS};
use std::fmt::{self, Write as _};
use std::fs::{self, File, TryLockError};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};

use env_logger::{Env, Target};
use jiff::Timestamp;
use log::{Level, LevelFilter, Log, Metadata, Record};
use mail_store::create_private;

/// The workspace's crates, which log no payload at any level: of an error that can quote a mail server,
/// only its [`kind`](engine::Error::kind), and of a correspondent no address.
const OURS: [&str; 13] = [
    "app",
    "engine",
    "imap",
    "mail_mcp",
    "mail_mime",
    "mail_pgp",
    "mail_pop3",
    "mail_render",
    "mail_server",
    "mail_service",
    "mail_smime",
    "mail_smtp",
    "mail_store",
];

/// Where other libraries quote what they read, even in a warning, so no record of theirs is logged: rPGP a
/// key's user IDs and packets, `lopdf` the objects of an attached PDF, `rmcp` the ids of sessions, and GPUI's
/// text view, in a debug build, the mail it shows.
const QUOTE_PAYLOADS: [&str; 4] = ["pgp", "lopdf", "rmcp", "gpui_base::text"];

/// A library whose every warning says that it mended a server's answer, which nobody can act on: it warns
/// about once a second while Gmail syncs. Its errors are logged.
const RECTIFIES: &str = "imap_codec";

/// The log and those before it, newest first. Every program that has the profile open writes to them.
const LOGS: [&str; 3] = ["merle.log", "merle.1.log", "merle.2.log"];
/// The size from which a log is put aside for a new one.
const LOG_LIMIT: u64 = 5_000_000;
/// How many crash reports are kept, the newest. A parser that panics on some mail writes one too, each time.
const CRASHES: usize = 10;

/// Logs to stderr, by default from `info` up.
pub fn log_to_stderr() {
    log_to(Target::Stderr, "info", String::new);
}

/// Logs to `profile`, by default from `warn` up, and writes a report there of each panic, which then goes on
/// as it would have. Neither holds a panic's message, as it could show mail.
pub fn start(program: &'static str, profile: &Path) {
    let logs = LogFile {
        directory: profile.join("logs"),
        limit: LOG_LIMIT,
    };
    log_to(Target::Pipe(Box::new(logs)), "warn", move || {
        format!("{:.3} {program} ", Timestamp::now())
    });
    let crashes = profile.join("crashes");
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        let place = panic
            .location()
            .map_or_else(|| "an unknown place".to_owned(), ToString::to_string);
        log::error!("panicked at {place}");
        if let Err(error) = report_crash(&crashes, program, &place) {
            log::error!("the crash report wasn't written: {error}");
        }
        default(panic);
    }));
}

/// Logs to `target` at the levels `RUST_LOG` sets, or else from `default` up: one line for each record,
/// after `prefix`, and without colour.
fn log_to(target: Target, default: &str, prefix: impl Fn() -> String + Send + Sync + 'static) {
    let logger = env_logger::Builder::from_env(Env::default().default_filter_or(default))
        .format(move |out, record| {
            let (prefix, level, target) = (prefix(), record.level(), record.target());
            writeln!(out, "{prefix}{level} {target}: {}", OneLine(record.args()))
        })
        .target(target)
        .build();
    let level = logger.filter();
    if log::set_boxed_logger(Box::new(Capped(logger))).is_ok() {
        log::set_max_level(level);
    }
}

/// Writes [`LOGS`] in `directory`. It opens the file for each line, as another program may have put it aside.
struct LogFile {
    directory: PathBuf,
    limit: u64,
}

impl LogFile {
    fn is_full(&self) -> bool {
        fs::metadata(self.directory.join(LOGS[0])).is_ok_and(|log| log.len() >= self.limit)
    }

    /// Puts a full log aside, unless another program does so now or just did.
    fn rotate(&self) -> io::Result<()> {
        let lock = File::create(self.directory.with_extension("lock"))?;
        if matches!(lock.try_lock(), Err(TryLockError::WouldBlock)) || !self.is_full() {
            return Ok(());
        }
        let [log, older, oldest] = LOGS.map(|name| self.directory.join(name));
        if older.exists() {
            fs::rename(&older, oldest)?;
        }
        fs::rename(log, older)
    }
}

impl Write for LogFile {
    fn write(&mut self, line: &[u8]) -> io::Result<usize> {
        if self.is_full() {
            self.rotate()?;
        }
        open(&self.directory, LOGS[0])?.write(line)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Opens the file `name` to add to it, creating it and `directory` when they don't exist yet.
fn open(directory: &Path, name: &str) -> io::Result<File> {
    create_private(directory)?;
    File::options()
        .create(true)
        .append(true)
        .open(directory.join(name))
}

fn report_crash(directory: &Path, program: &str, place: &str) -> io::Result<()> {
    let now = Timestamp::now();
    let name = now.strftime("%Y-%m-%dT%H-%M-%S%.6fZ.txt").to_string();
    let mut report = BufWriter::new(open(directory, &name)?);
    let version = env!("CARGO_PKG_VERSION");
    writeln!(
        report,
        "{program} {version}\n{OS} {ARCH}\n{now}\npanicked at {place}\n"
    )?;
    write!(report, "{}", Backtrace::force_capture())?;
    report.flush()?;
    drop_old_reports(directory)
}

fn drop_old_reports(directory: &Path) -> io::Result<()> {
    let mut reports = fs::read_dir(directory)?
        .map(|entry| Ok(entry?.path()))
        .collect::<io::Result<Vec<_>>>()?;
    reports.sort_unstable();
    let old = reports.len().saturating_sub(CRASHES);
    reports[..old].iter().try_for_each(fs::remove_file)
}

/// A logger that hears other libraries from `info` up only, whatever its filter says: below that, some log
/// the bytes they send and receive, which hold passwords, tokens and mail. It never hears [`QUOTE_PAYLOADS`],
/// or the warnings of [`RECTIFIES`].
struct Capped<L>(L);

impl<L: Log> Log for Capped<L> {
    fn enabled(&self, metadata: &Metadata) -> bool {
        may_log(metadata) && self.0.enabled(metadata)
    }

    fn log(&self, record: &Record) {
        if may_log(record.metadata()) {
            self.0.log(record);
        }
    }

    fn flush(&self) {
        self.0.flush();
    }
}

fn may_log(metadata: &Metadata) -> bool {
    let target = metadata.target();
    let is_in = |module: &&str| {
        let rest = target.strip_prefix(module);
        rest.is_some_and(|rest| rest.is_empty() || rest.starts_with("::"))
    };
    !QUOTE_PAYLOADS.iter().any(is_in)
        && !(metadata.level() == Level::Warn && is_in(&RECTIFIES))
        && (metadata.level() <= LevelFilter::Info || OURS.iter().any(is_in))
}

/// Escapes control characters, so text from elsewhere can't start a line of its own or steer a terminal.
pub struct OneLine<'a>(pub &'a fmt::Arguments<'a>);

impl fmt::Display for OneLine<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for letter in self.0.to_string().chars() {
            match letter.is_control() {
                true => write!(f, "{}", letter.escape_default())?,
                false => f.write_char(letter)?,
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::process::{Command, Output};
    use std::sync::{Arc, Mutex};

    use engine::oauth::Grant;
    use engine::testing::{TokenEndpoint, test_client};
    use mail_pgp::PublicKey;
    use mail_pgp::testing::TestKey;
    use mail_store::{Key, Store};
    use tempfile::TempDir;

    use super::*;
    use crate::{openpgp, smime};

    /// Keeps what it is given, one line for each record.
    #[derive(Clone, Default)]
    struct Capture(Arc<Mutex<String>>);

    impl Capture {
        fn text(&self) -> String {
            self.0.lock().unwrap().clone()
        }
    }

    impl Log for Capture {
        fn enabled(&self, _: &Metadata) -> bool {
            true
        }

        fn log(&self, record: &Record) {
            let (level, target) = (record.level(), record.target());
            let args = record.args();
            writeln!(self.0.lock().unwrap(), "{level} {target}: {args}").unwrap();
        }

        fn flush(&self) {}
    }

    #[test]
    fn only_the_crates_of_merle_log_below_info() {
        let capture = Capture::default();
        let logger = Capped(capture.clone());
        for target in [
            "io_imap::login",
            "ureq_proto",
            "rustls::client",
            "imap",
            "app::mail",
            "mail_mcp::run",
        ] {
            for level in [Level::Info, Level::Trace] {
                let metadata = Metadata::builder().level(level).target(target).build();
                logger.log(&Record::builder().metadata(metadata).build());
            }
        }
        let expected = "INFO io_imap::login: \nINFO ureq_proto: \nINFO rustls::client: \n\
                        INFO imap: \nTRACE imap: \nINFO app::mail: \nTRACE app::mail: \n\
                        INFO mail_mcp::run: \nTRACE mail_mcp::run: \n";
        assert_eq!(capture.text(), expected);
    }

    #[test]
    fn libraries_that_quote_payloads_are_never_logged() {
        let capture = Capture::default();
        let logger = Capped(capture.clone());
        for target in [
            "pgp",
            "pgp::composed::signed_key::shared",
            "lopdf::object",
            "rmcp::transport::streamable_http_server::session::local",
            "gpui_base::text::format::markdown",
            "gpui_base::dock",
            "mail_pgp::keys",
        ] {
            for level in [Level::Error, Level::Info, Level::Trace] {
                let metadata = Metadata::builder().level(level).target(target).build();
                logger.log(&Record::builder().metadata(metadata).build());
            }
        }
        let expected = "ERROR gpui_base::dock: \nINFO gpui_base::dock: \nERROR mail_pgp::keys: \n\
                        INFO mail_pgp::keys: \nTRACE mail_pgp::keys: \n";
        assert_eq!(capture.text(), expected);
    }

    #[test]
    fn the_imap_parsers_warnings_are_never_logged() {
        let capture = Capture::default();
        let logger = Capped(capture.clone());
        for target in ["imap_codec", "imap_codec::response", "imap::session"] {
            for level in [Level::Error, Level::Warn, Level::Info] {
                let metadata = Metadata::builder().level(level).target(target).build();
                logger.log(&Record::builder().metadata(metadata).build());
            }
        }
        let expected = "ERROR imap_codec: \nINFO imap_codec: \nERROR imap_codec::response: \n\
                        INFO imap_codec::response: \nERROR imap::session: \nWARN imap::session: \n\
                        INFO imap::session: \n";
        assert_eq!(capture.text(), expected);
    }

    #[test]
    fn no_log_or_stderr_names_the_owner_of_an_unsigned_user_id() {
        const NAME: &str = "no_log_or_stderr_names_the_owner_of_an_unsigned_user_id";
        if let Some(profile) = std::env::var_os(CHILD) {
            let profile = Path::new(&profile);
            if profile.join("stderr").exists() {
                log_to_stderr();
            } else {
                start("merle", profile);
            }
            let key = TestKey::new(&["alice@example.org"])
                .add_unsigned_user("Carol Contact <carol@example.org>")
                .public_key()
                .to_armored()
                .unwrap();
            let parsed = PublicKey::from_armored(&key).unwrap();
            assert_eq!(parsed.emails(), ["alice@example.org"]);
            log::warn!("a harmless marker");
            return;
        }
        for stderr in [false, true] {
            let profile = TempDir::new().unwrap();
            if stderr {
                File::create(profile.path().join("stderr")).unwrap();
            }
            let output = child(NAME, profile.path(), Some("trace"));
            assert!(output.status.success(), "{output:?}");
            let log = match stderr {
                true => String::from_utf8(output.stderr).unwrap(),
                false => fs::read_to_string(profile.path().join("logs/merle.log")).unwrap(),
            };
            assert!(log.contains("a harmless marker"), "{log}");
            assert!(!log.contains("Carol") && !log.contains("carol@"), "{log}");
        }
    }

    #[test]
    fn no_program_logs_a_token_it_refreshes_at_trace_level() {
        let (uncapped, capped) = (Capture::default(), Capture::default());
        struct Both(Capture, Capped<Capture>);
        impl Log for Both {
            fn enabled(&self, _: &Metadata) -> bool {
                true
            }

            fn log(&self, record: &Record) {
                self.0.log(record);
                self.1.log(record);
            }

            fn flush(&self) {}
        }
        let logger = Both(uncapped.clone(), Capped(capped.clone()));
        log::set_boxed_logger(Box::new(logger)).unwrap();
        log::set_max_level(LevelFilter::Trace);

        let [refresh, access, rotated] = ["refresh", "access", "rotated"].map(|name| name.repeat(6));
        let answer = TokenEndpoint::tokens(&access, Some(&rotated), 3600);
        let endpoint = TokenEndpoint::start(vec![(200, answer)]);
        let grant = Grant::new(test_client(&endpoint), refresh.as_str().into());
        assert_eq!(grant.access_token().unwrap().expose(), access);
        log::info!("a harmless marker");

        let shown = |capture: &Capture| {
            let text = capture.text();
            [&refresh, &access, &rotated].map(|token| fixture::shows(text.as_bytes(), token.as_bytes()))
        };
        assert_eq!((shown(&uncapped)[1], shown(&capped)), (true, [false; 3]));
        assert!(capped.text().contains("a harmless marker"));
    }

    #[test]
    fn a_full_log_is_rotated_and_three_files_are_kept() {
        let profile = TempDir::new().unwrap();
        let directory = profile.path().join("logs");
        let mut log = LogFile {
            directory: directory.clone(),
            limit: 8,
        };
        for line in [
            "one\n", "two\n", "three\n", "four\n", "five\n", "six\n", "seven\n", "eight\n",
        ] {
            log.write_all(line.as_bytes()).unwrap();
        }
        let kept = LOGS.map(|name| fs::read_to_string(directory.join(name)).unwrap());
        let files = fs::read_dir(&directory).unwrap().count();
        assert_eq!(
            (kept.each_ref().map(String::as_str), files),
            (["seven\neight\n", "five\nsix\n", "three\nfour\n"], 3)
        );
    }

    #[test]
    fn a_crash_report_names_the_function_that_panicked() {
        const NAME: &str = "a_crash_report_names_the_function_that_panicked";
        #[inline(never)]
        fn crashes_here() {
            panic!("Carol");
        }
        if let Some(profile) = std::env::var_os(CHILD) {
            start("merle", Path::new(&profile));
            crashes_here();
            return;
        }
        let profile = TempDir::new().unwrap();
        assert!(!child(NAME, profile.path(), None).status.success());
        let mut reports = fs::read_dir(profile.path().join("crashes")).unwrap();
        let report = fs::read_to_string(reports.next().unwrap().unwrap().path()).unwrap();
        assert!(
            report.contains("crashes_here") && !report.contains("Carol"),
            "{report}"
        );
    }

    /// The test above tells `strip` apart only in a release build, which the gate's tests aren't.
    #[test]
    fn releases_keep_the_symbols_that_name_a_crash() {
        let strip = include_str!("../../../Cargo.toml")
            .lines()
            .skip_while(|line| *line != "[profile.release]")
            .skip(1)
            .take_while(|line| !line.starts_with('['))
            .find_map(|line| line.strip_prefix("strip = "));
        assert_eq!(strip, Some("\"debuginfo\""));
    }

    #[test]
    fn only_the_newest_crash_reports_are_kept() {
        let profile = TempDir::new().unwrap();
        let directory = profile.path().join("crashes");
        for day in 10..=20 {
            open(&directory, &format!("2026-12-{day}T00-00-00.000000Z.txt")).unwrap();
        }
        report_crash(&directory, "merle", "here").unwrap();
        let mut names: Vec<_> = fs::read_dir(&directory)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort_unstable();
        assert_eq!((names.len(), &names[0][..10]), (CRASHES, "2026-12-12"));
    }

    /// The profile of a test that runs itself again as a child process.
    const CHILD: &str = "MERLE_TEST_CHILD";

    /// The test `name`, run again in a process of its own on `profile`.
    fn child(name: &str, profile: &Path, levels: Option<&str>) -> Output {
        let mut child = Command::new(std::env::current_exe().unwrap());
        child
            .args([&format!("diagnostics::tests::{name}"), "--exact"])
            .env(CHILD, profile)
            .env_remove("RUST_LOG");
        if let Some(levels) = levels {
            child.env("RUST_LOG", levels);
        }
        child.output().unwrap()
    }

    #[test]
    fn the_log_holds_warnings_unless_rust_log_asks_for_more() {
        if let Some(profile) = std::env::var_os(CHILD) {
            start("merle", Path::new(&profile));
            log::warn!("a warning");
            log::debug!("a detail");
            return;
        }
        let logged = [None, Some("debug"), Some("error")].map(|levels| {
            let profile = TempDir::new().unwrap();
            let output = child(
                "the_log_holds_warnings_unless_rust_log_asks_for_more",
                profile.path(),
                levels,
            );
            assert!(output.status.success(), "{output:?}");
            let log = fs::read_to_string(profile.path().join("logs/merle.log")).unwrap_or_default();
            [
                "merle WARN mail_service::diagnostics::tests: a warning",
                "a detail",
            ]
            .map(|line| log.contains(line))
        });
        assert_eq!(logged, [[true, false], [true, true], [false, false]]);
    }

    #[test]
    fn the_log_escapes_line_ends_and_leaves_out_whose_key_cannot_be_read() {
        const NAME: &str = "the_log_escapes_line_ends_and_leaves_out_whose_key_cannot_be_read";
        if let Some(profile) = std::env::var_os(CHILD) {
            let profile = Path::new(&profile);
            start("merle", profile);
            log::warn!("no\r\nWARN forged \u{1b}[31m, für dich");
            let mut store = Store::open(&profile.join("mail.db"), &Key::from_bytes([7; 32])).unwrap();
            store.import_public_key("bob@example.org", b"no key").unwrap();
            store
                .save_smime_certificate("bob@example.org", b"no certificate", 0)
                .unwrap();
            assert!(openpgp::contact_key(&store, "bob@example.org").is_none());
            assert!(smime::recipient_certificate(&store, &[], "bob@example.org").is_none());
            return;
        }
        let profile = TempDir::new().unwrap();
        let output = child(NAME, profile.path(), None);
        assert!(output.status.success(), "{output:?}");
        let log = fs::read_to_string(profile.path().join("logs/merle.log")).unwrap();
        let expected = [
            ": no\\r\\nWARN forged \\u{1b}[31m, für dich",
            ": a contact's key can't be read: ",
            ": a contact's certificate can't be read: ",
        ];
        let lines: Vec<_> = log.lines().collect();
        assert_eq!(lines.len(), expected.len(), "{log}");
        for (line, expected) in lines.iter().zip(expected) {
            assert!(line.contains(expected) && !line.contains("bob"), "{log}");
        }
    }
}
