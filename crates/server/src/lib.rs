//! `merle-server`: Merle without a window, for a machine that is always on (ADR-0009). `serve` syncs
//! every account of a profile and sends its mail until it is told to stop. It listens on no port.

mod logger;
mod serve;

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "usage: merle-server serve [--profile <dir>]";
const MISUSED: u8 = 2;

/// Does what the command line `arguments` ask, without the program's name.
pub fn run(arguments: impl Iterator<Item = OsString>) -> ExitCode {
    logger::start();
    logger::hide_from_crash_dumps();
    let Some(profile) = parse(arguments) else {
        log::error!("{USAGE}");
        return ExitCode::from(MISUSED);
    };
    match serve::serve(profile) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            log::error!("{error}");
            ExitCode::FAILURE
        }
    }
}

/// The profile directory `serve` was given, if any, or `None` for anything but [`USAGE`].
fn parse(mut arguments: impl Iterator<Item = OsString>) -> Option<Option<PathBuf>> {
    let serve = arguments.next()? == "serve";
    let profile = match arguments.next() {
        Some(option) if option == "--profile" => Some(PathBuf::from(arguments.next()?)),
        Some(_) => return None,
        None => None,
    };
    (serve && arguments.next().is_none()).then_some(profile)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serve_takes_a_profile_directory_and_nothing_else() {
        let parsed = |line: &str| parse(line.split_whitespace().map(OsString::from));
        assert_eq!(
            [
                "serve",
                "serve --profile /srv/mail",
                "serve --profile",
                "serve /srv/mail",
                "serve --profile /srv/mail now",
                "sync",
                "",
            ]
            .map(parsed),
            [
                Some(None),
                Some(Some(PathBuf::from("/srv/mail"))),
                None,
                None,
                None,
                None,
                None,
            ]
        );
    }
}
