//! The owner's OpenPGP keys on a server, which has no Settings to bring them in with: the `pgp` commands.

use std::fs::File;
use std::io::{self, BufRead as _, IsTerminal as _, Read as _, Write as _};
use std::path::Path;
use std::time::SystemTime;

use mail_pgp::{Error, Fingerprint, PublicKey, has_passphrase, import_secret_key};
use mail_service::openpgp::{Keys, own_keys};
use mail_store::Store;
use zeroize::Zeroizing;

use crate::admin::{
    Failed, HiddenTyping, client_action, logged, print, read_secret, record, say, utc, utc_or_never,
};

/// Far beyond any key, even one with a photo and many signatures.
const LONGEST_KEY: usize = 1 << 20;
const STDIN: &str = "-";

/// Keeps the secret key in `file` as the app does: without its passphrase, in the store that seals it.
pub(crate) fn import(store: &mut Store, file: &Path) -> Result<(), Failed> {
    let armored = armored_in(file).map_err(Failed::KeyFile)?;
    // What rPGP says of a key can quote it (SEC-3), so none of its errors is shown.
    let locked = has_passphrase(&armored).map_err(|_| Failed::NotASecretKey)?;
    let passphrase = match locked {
        true => read_secret("Passphrase of the key: ")?,
        false => "".into(),
    };
    if locked && passphrase.expose().is_empty() {
        return Err(Failed::NoKeyPassphrase);
    }
    #[cfg(feature = "testing")]
    crate::crash_if_asked(&format!("{} {}", passphrase.expose(), *armored).into());
    let key =
        import_secret_key(&armored, passphrase.expose(), &mut Keys(store)).map_err(|error| match error {
            Error::Store(_) => Failed::KeyStore(error),
            Error::OlderCopy => Failed::OlderKeyCopy,
            _ => Failed::KeyNotImported,
        })?;
    let logged = done(store, "pgp.import", &key.fingerprint(), "saved");
    let printed = print(&line(&key)?);
    logged?;
    Ok(printed?)
}

pub(crate) fn list(store: &mut Store) -> Result<(), Failed> {
    let lines: String = kept(store)?.iter().map(line).collect::<Result<_, _>>()?;
    let logged = logged(store, "pgp.list", None, None);
    let printed = print(&lines);
    logged?;
    Ok(printed?)
}

pub(crate) fn remove(store: &mut Store, fingerprint: Fingerprint) -> Result<(), Failed> {
    let key = kept(store)?
        .into_iter()
        .find(|key| key.fingerprint() == fingerprint)
        .ok_or_else(|| Failed::NoKey(fingerprint.clone()))?;
    let addresses = record(&[&key.emails().join(", ")]);
    let asked = format!(
        "Mail encrypted to {fingerprint} ({}) can't be read here without this key.\n\
         Type yes to remove it: ",
        addresses.trim_end()
    );
    if !agreed(&asked).map_err(Failed::Input)? {
        return Err(Failed::KeyKept);
    }
    if !store.remove_secret_key(&fingerprint.0)? {
        return Err(Failed::NoKey(fingerprint));
    }
    done(store, "pgp.remove", &fingerprint, "removed")
}

/// Logs what was done with a key, in the journal too.
fn done(store: &mut Store, action: &str, fingerprint: &Fingerprint, done: &str) -> Result<(), Failed> {
    say(&format!("the OpenPGP key {fingerprint} was {done}"));
    let action = client_action(action, None, None, &format!("ok, key {fingerprint}"));
    store.log_client_action(&action).map_err(Failed::Unlogged)
}

fn kept(store: &Store) -> Result<Vec<PublicKey>, Failed> {
    own_keys(store).map_err(|error| match error {
        Error::Store(_) => Failed::KeyStore(error),
        _ => Failed::KeptKey,
    })
}

fn line(key: &PublicKey) -> io::Result<String> {
    Ok(record(&[
        &key.fingerprint().0,
        &key.emails().join(","),
        &utc(key.created())?,
        &utc_or_never(key.expires(SystemTime::now()))?,
    ]))
}

/// What is in `file`, or on standard input up to the end of the first key, so that its passphrase can follow.
/// It is read into memory that never moves, as a move would leave a copy behind.
fn armored_in(file: &Path) -> io::Result<Zeroizing<String>> {
    let mut armored = Zeroizing::new(String::with_capacity(LONGEST_KEY));
    if file != Path::new(STDIN) {
        File::open(file)?
            .take(LONGEST_KEY as u64)
            .read_to_string(&mut armored)?;
        return Ok(armored);
    }
    let input = io::stdin();
    let _hidden = match input.is_terminal() {
        true => {
            let hidden = HiddenTyping::start()?;
            write!(io::stderr(), "Paste the armored secret key, which stays hidden: ")?;
            Some(hidden)
        }
        false => None,
    };
    let mut input = input.lock().take(LONGEST_KEY as u64);
    let mut start = 0;
    while input.read_line(&mut armored)? > 0 && !armored[start..].starts_with("-----END PGP ") {
        start = armored.len();
    }
    Ok(armored)
}

/// Whether the owner answers `question` with a yes. No answer is a no.
fn agreed(question: &str) -> io::Result<bool> {
    write!(io::stderr(), "{question}")?;
    let mut answer = String::new();
    io::stdin().lock().take(16).read_line(&mut answer)?;
    Ok(answer.trim().eq_ignore_ascii_case("yes"))
}
