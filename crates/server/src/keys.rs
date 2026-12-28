//! The root key's way out of the server and back (ADR-0009, section 2): the `key` commands, and how the owner
//! is asked for a passphrase.

use std::fs::{self, File};
use std::io::{self, IsTerminal as _, Read, Write as _};
use std::path::{Path, PathBuf};
use std::process::{self, Stdio};

use engine::Secret;
use mail_store::{
    Backend, Key, Passphrase, RootKeyExport, SEAL_COMMAND, ServerConfig, WithPasswords, export_root_key,
    import_root_key, open_profile_asking, profile_directory, rotate_root_key,
};
use zeroize::Zeroizing;

use crate::admin::{Failed, HiddenTyping, WRAPPER, print};

/// Where the unit looks for the sealed root key.
const CREDENTIAL: &str = "/etc/credstore.encrypted/merle-root-key";
/// Far beyond any passphrase, and what one read of a terminal fits in.
const LONGEST_PASSPHRASE: usize = 1024;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Command {
    Export,
    Import(PathBuf),
    Rotate,
}

/// Opens the server profile in `directory` the way it is configured to be unlocked.
pub(crate) fn open(directory: Option<PathBuf>, create: bool) -> mail_store::Result<WithPasswords> {
    let (directory, config) = configured(directory)?;
    open_profile_asking(Some(directory), config.unlock, &ask, create)
}

/// The server profile in `directory`, and its configuration.
pub(crate) fn configured(directory: Option<PathBuf>) -> mail_store::Result<(PathBuf, ServerConfig)> {
    let directory = directory.ok_or(mail_store::Error::NoProfileDirectory)?;
    let config = ServerConfig::read(&directory)?;
    Ok((directory, config))
}

pub(crate) fn run(command: Command, profile: Option<PathBuf>) -> Result<(), Failed> {
    let (directory, config) = configured(profile.or_else(profile_directory))?;
    let backend = config.unlock;
    match command {
        Command::Export => {
            let export = export_root_key(Some(directory), backend, &ask)?;
            Ok(print(&format!("{export}\n"))?)
        }
        Command::Import(file) => import(&file, directory, backend),
        Command::Rotate => rotate(directory, backend),
    }
}

fn import(file: &Path, directory: PathBuf, backend: Backend) -> Result<(), Failed> {
    let export: RootKeyExport = fs::read_to_string(file).map_err(Failed::Export)?.parse()?;
    let ours = format!(
        "merle-server key import {} --profile {}",
        quoted(file),
        quoted(&directory)
    );
    let Some(key) = import_root_key(Some(directory), backend, export, &ask)? else {
        log::info!("the passphrase of the export unlocks this profile from now on");
        return Ok(());
    };
    match pipe_out()? {
        Some(pipe) => hand_over(&key, pipe),
        None => {
            log::info!(
                "the export is good. To seal its root key to this machine, run this in bash, as root:"
            );
            Ok(print(&sealing(&ours))?)
        }
    }
}

fn rotate(directory: PathBuf, backend: Backend) -> Result<(), Failed> {
    let pipe = pipe_out()?;
    if backend == Backend::Tpm2 && pipe.is_none() {
        print(&sealing(&format!("{WRAPPER} key rotate")))?;
        return Err(Failed::NotSealed);
    }
    let new = rotate_root_key(Some(directory), backend, &ask)?;
    if let (Some(key), Some(pipe)) = (new, pipe) {
        hand_over(&key, pipe)?;
    }
    log::info!("everything is under a new root key. Export it, as an earlier export no longer opens this");
    Ok(())
}

/// The command line that seals the root key `ours` writes. It replaces the credential only once all of it went
/// well, as an empty one would lock the server out.
fn sealing(ours: &str) -> String {
    format!(
        "set -o pipefail; {ours} | {SEAL_COMMAND} - {CREDENTIAL}.new && mv {CREDENTIAL}.new {CREDENTIAL}\n"
    )
}

/// `path` as one word of a shell's command line.
fn quoted(path: &Path) -> String {
    format!("'{}'", path.display().to_string().replace('\'', r"'\''"))
}

/// Writes the root key itself, unbuffered so that no copy stays behind.
fn hand_over(key: &Key, mut pipe: File) -> Result<(), Failed> {
    #[cfg(feature = "testing")]
    crate::crash_if_asked(&format!("{:?}", key.expose()).into());
    pipe.write_all(key.expose()).map_err(Failed::NotHandedOver)
}

/// Standard output, if it is a pipe: the only place a root key may go, as a pipe keeps nothing.
#[cfg(unix)]
fn pipe_out() -> io::Result<Option<File>> {
    use std::os::fd::AsFd as _;
    use std::os::unix::fs::FileTypeExt as _;

    let out = File::from(io::stdout().as_fd().try_clone_to_owned()?);
    Ok(out.metadata()?.file_type().is_fifo().then_some(out))
}

#[cfg(not(unix))]
fn pipe_out() -> io::Result<Option<File>> {
    Ok(None)
}

/// Asks at the terminal, or without one through `systemd-ask-password`. A new passphrase is typed twice.
fn ask(what: Passphrase) -> mail_store::Result<Secret> {
    let untyped = |why: &dyn std::fmt::Display| mail_store::Error::Untyped(why.to_string());
    let (prompt, new) = match what {
        Passphrase::Unlock => ("Passphrase that unlocks Merle", false),
        Passphrase::New => ("New passphrase to unlock Merle with", true),
        Passphrase::ForExport => ("New passphrase for the export", true),
        Passphrase::OfExport => ("Passphrase of the export", false),
    };
    let hidden = match io::stdin().is_terminal() {
        true => Some(HiddenTyping::start().map_err(|error| untyped(&error))?),
        false => None,
    };
    let typed = |prompt: &str| {
        match &hidden {
            Some(_) => at_terminal(prompt),
            None => from_systemd(prompt),
        }
        .map_err(|error| untyped(&error))
    };
    let passphrase = typed(prompt)?;
    if passphrase.expose().is_empty() {
        return Err(untyped(&"it is empty"));
    }
    if new && typed("The same again")? != passphrase {
        return Err(untyped(&"the two that were typed differ"));
    }
    #[cfg(feature = "testing")]
    crate::crash_if_asked(&passphrase);
    Ok(passphrase)
}

fn at_terminal(prompt: &str) -> io::Result<Secret> {
    write!(io::stderr(), "{prompt}: ")?;
    line(terminal()?)
}

#[cfg(unix)]
fn terminal() -> io::Result<File> {
    use std::os::fd::AsFd as _;

    Ok(File::from(io::stdin().as_fd().try_clone_to_owned()?))
}

#[cfg(not(unix))]
fn terminal() -> io::Result<File> {
    Err(io::ErrorKind::Unsupported.into())
}

/// Waits until the owner answers `prompt` with a password agent, such as `systemd-tty-ask-password-agent`.
fn from_systemd(prompt: &str) -> io::Result<Secret> {
    // Only root may ask the whole system. Another user asks in this directory, which has to be there.
    if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR") {
        fs::create_dir_all(Path::new(&runtime).join("systemd/ask-password"))?;
    }
    log::info!("waiting for an answer to systemd-ask-password: {prompt}");
    let mut asking = process::Command::new("systemd-ask-password")
        .args(["--no-tty", "--timeout=0", "--id=merle", prompt])
        // It would take a credential named `password` for the answer.
        .env_remove("CREDENTIALS_DIRECTORY")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()?;
    let answer = match asking.stdout.take() {
        Some(answer) => line(answer),
        None => Err(io::ErrorKind::BrokenPipe.into()),
    };
    match asking.wait()?.success() {
        true => answer,
        false => Err(io::Error::other("systemd-ask-password failed")),
    }
}

/// The first line of `input`, read without a buffer that would keep a copy.
fn line(mut input: impl Read) -> io::Result<Secret> {
    let mut bytes = Zeroizing::new([0; LONGEST_PASSPHRASE]);
    let mut length = 0;
    while !bytes[..length].contains(&b'\n') {
        match input.read(&mut bytes[length..]) {
            Ok(0) if length == bytes.len() => return Err(io::Error::other("it is too long")),
            Ok(0) => break,
            Ok(read) => length += read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    let line = bytes[..length]
        .split(|byte| *byte == b'\n')
        .next()
        .unwrap_or_default();
    let line = std::str::from_utf8(line).map_err(|_| io::Error::other("it is not UTF-8"))?;
    Ok(line.trim_end_matches('\r').into())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Gives one byte at a time, as a terminal may.
    struct Slowly<'a>(&'a [u8]);

    impl Read for Slowly<'_> {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            let count = self.0.len().min(buffer.len()).min(1);
            self.0.read(&mut buffer[..count])
        }
    }

    #[test]
    fn a_passphrase_is_one_whole_line() {
        let read = |input: &[u8]| line(Slowly(input)).map_err(|error| error.to_string());
        let too_long = [b'a'; LONGEST_PASSPHRASE + 1];
        assert_eq!(
            read("cörrect horse \r\nmore\n".as_bytes()),
            Ok("cörrect horse ".into())
        );
        assert_eq!(read(b"no line end"), Ok("no line end".into()));
        assert_eq!(read(b""), Ok("".into()));
        assert_eq!(read(b"\xff\n"), Err("it is not UTF-8".into()));
        assert_eq!(read(&too_long), Err("it is too long".into()));
    }

    #[test]
    fn a_path_is_one_word_of_the_command_that_is_printed() {
        assert_eq!(quoted(Path::new("/srv/it's $HOME")), r"'/srv/it'\''s $HOME'");
    }
}
