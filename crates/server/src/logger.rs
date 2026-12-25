//! What the server says and what it never does (docs/SECURITY-SERVER.md, SEC-2 to SEC-4).

use std::fmt::{self, Write as _};
use std::io::Write as _;

use env_logger::Env;
use log::{LevelFilter, Log, Metadata, Record};

/// The workspace's crates, which log no payload at any level: of an error that can quote a mail server,
/// only its [`kind`](engine::Error::kind).
const OURS: [&str; 10] = [
    "engine",
    "imap",
    "mail_mime",
    "mail_pgp",
    "mail_pop3",
    "mail_server",
    "mail_service",
    "mail_smime",
    "mail_smtp",
    "mail_store",
];

/// Logs to stderr at the levels `RUST_LOG` sets, by default `info`, one line for each record and without
/// colour. A panic is logged by its place only, as its message could show mail, and then ends the process
/// for the service manager to start again: a worker that is gone would leave its account unsynced.
pub(crate) fn start() {
    let logger = env_logger::Builder::from_env(Env::default().default_filter_or("info"))
        .format(|out, record| {
            let (level, target) = (record.level(), record.target());
            writeln!(out, "{level} {target}: {}", OneLine(record.args()))
        })
        .build();
    let level = logger.filter();
    if log::set_boxed_logger(Box::new(Capped(logger))).is_ok() {
        log::set_max_level(level);
    }
    std::panic::set_hook(Box::new(|panic| {
        match panic.location() {
            Some(place) => log::error!("crashed at {place}"),
            None => log::error!("crashed"),
        }
        std::process::abort();
    }));
}

/// Keeps the process out of core files, and its memory from other processes of its user.
pub(crate) fn hide_from_crash_dumps() {
    #[cfg(target_os = "linux")]
    if let Err(error) = rustix::process::set_dumpable_behavior(rustix::process::DumpableBehavior::NotDumpable)
    {
        log::warn!("a crash could write secrets to a core file: {error}");
    }
}

/// A logger that hears other libraries from `info` up only, whatever its filter says: below that, some log
/// the bytes they send and receive, which hold passwords, tokens and mail.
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
    let library = metadata.target().split("::").next().unwrap_or_default();
    metadata.level() <= LevelFilter::Info || OURS.contains(&library)
}

/// Escapes control characters, so text from elsewhere can't start a line of its own or steer a terminal.
pub(crate) struct OneLine<'a>(pub &'a fmt::Arguments<'a>);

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
    use std::sync::{Arc, Mutex};

    use engine::oauth::Grant;
    use engine::testing::{TokenEndpoint, test_client};
    use log::Level;

    use super::*;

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
    fn libraries_that_log_payloads_stay_at_info() {
        let capture = Capture::default();
        let logger = Capped(capture.clone());
        for target in [
            "io_imap::login",
            "ureq_proto",
            "rustls::client",
            "imap",
            "engine::sync",
        ] {
            for level in [Level::Info, Level::Trace] {
                let metadata = Metadata::builder().level(level).target(target).build();
                logger.log(&Record::builder().metadata(metadata).build());
            }
        }
        let expected = "INFO io_imap::login: \nINFO ureq_proto: \nINFO rustls::client: \n\
                        INFO imap: \nTRACE imap: \nINFO engine::sync: \nTRACE engine::sync: \n";
        assert_eq!(capture.text(), expected);
    }

    #[test]
    fn a_token_refresh_logged_at_trace_level_shows_no_token() {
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
    fn a_record_with_line_ends_and_escapes_is_one_plain_line() {
        let shown = OneLine(&format_args!("no\r\nINFO forged \u{1b}[31m, für dich")).to_string();
        assert_eq!(shown, "no\\r\\nINFO forged \\u{1b}[31m, für dich");
    }
}
