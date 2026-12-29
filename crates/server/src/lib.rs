//! `merle-server`: Merle without a window, for a machine that is always on (ADR-0009). `serve` syncs
//! every account of a profile and sends its mail until it is told to stop. The other commands set up its
//! accounts and what agents may see and do, also while it runs. It listens on no port but those its
//! configuration opens on this machine: for agents here that have a token, and for the gateway that agents
//! elsewhere come through.

mod admin;
mod keys;
mod logger;
mod mcp;
mod oauth;
mod pgp;
mod serve;

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

use engine::{AccountId, AgentAccess, TlsMode};
use mail_mcp::DEFAULT_SCOPE;
use mail_pgp::Fingerprint;

use crate::admin::{Command, NewServers, Server, SignInWith};

const HELP: &str = "\
Usage: merle-server <command> [--profile <dir>]

  serve                              sync every account and send its mail until told to stop
  account add <email>                add an account, with the servers autoconfig finds
      --imap <host:port>             read it from this IMAP server instead
      --pop3 <host:port>             read it from this POP3 server instead
      --smtp <host:port>             send its mail through this server instead
      --tls <implicit|starttls|none> how to encrypt to the servers named here; by default starttls on
                                     ports 110, 143 and 587 and implicit on any other. none is for
                                     servers on this machine only
      --oauth                        sign in to Google or Microsoft, in a browser on any device, instead of
                                     with a password. For an account that is there, sign in again
  account list                       print each account: id, address, protocol, sync status and since when
  account remove <id>                remove an account, its mail here and its saved password
  agents on                          let agents use the accounts and mailboxes they may see
  agents off                         let agents use nothing
  agents show <id>                   let agents read an account, which starts closed to them. One where they
                                     may do more stays as it is
  agents allow <id> <read|draft|send>
                                     how far they may go with it: also write drafts, and also ask to send,
                                     which you approve on Merle's page, https://<public-host>/approve
  agents hide <id>                   close it to them again
  agents hide <id> <mailbox>         hide one of its mailboxes from them
  agents show <id> <mailbox>         show it to them again
  agents show                        print what agents may do with each account (nothing, read, draft or
                                     send), whether they read its encrypted mail, and which mailboxes
                                     they may see
  agents decrypt <id> <on|off>       let agents read an account's OpenPGP encrypted mail decrypted. It is
                                     off at first, and needs the account's key, Curve25519, P-256,
                                     P-384 or P-521: see pgp import
  agents recipient add <address>     let agents write to an address. They may write to no other
  agents recipient remove <address>  let them write to it no more
  agents recipient list              print the addresses they may write to
  token create <label>               make a token for an agent on this machine, and print it this once
      --scopes <scope,...>           what it is for: read (the default), draft, send (to ask to send), and
                                     each tool that changes mail by its name: mark_read, mark_unread, flag,
                                     unflag, add_keyword, remove_keyword, move, trash, undo_action
  token list                         print each token's id, label, scopes, when it was made and last used
  token revoke <id|all>              end a token, or all of them, and what their agents have open
  passkey add                        print a link that adds the passkey you sign in with when an agent
                                     elsewhere asks for your mail, and approve sends with. It works once,
                                     for 10 minutes
  passkey list                       print each passkey's id, when it was added and last used
  passkey remove <id>                let a passkey sign in no more
  grant list                         print what you gave each agent elsewhere: id, label, scopes, accounts,
                                     client, when it was given and last used, and when it ends
  grant revoke <id|all>              end a grant, or all of them, and what their agents have open
  pgp import <file>                  keep an armored OpenPGP secret key, to read encrypted mail with. It asks
                                     for the key's passphrase. - reads the key from standard input
  pgp list                           print each key's fingerprint, addresses, when it was made and when it
                                     expires
  pgp remove <fingerprint>           remove a key, after asking. Make sure you have it elsewhere
  key export                         print the root key, sealed under a passphrase you choose
  key import <file>                  restore the root key from what `key export` printed
  key rotate                         put everything under a new root key, with the server stopped
  --help                             print this

`account add` asks for the password, or reads it from standard input when that is no terminal. With
--oauth it prints the page to open on any device: for Microsoft with a code to type there, and for Google
it then asks for the address of the page the browser ends on. What a command prints is one record on each
line, its fields separated by tabs. A command that fails says why on standard error and exits with 1, or
with 2 when it was misspelt.

Only the unit merle-server.service gets the key that opens the mail, so run every command but serve
with merle-ctl, as root: `merle-ctl account list`. On a server that a passphrase unlocks, run them as its
user instead. docs/SERVER.md says how to keep, restore and replace the root key.
";
const MISUSED: u8 = 2;
const LONGEST_LABEL: usize = 64;

/// Does what the command line `arguments` ask, without the program's name.
pub fn run(arguments: impl Iterator<Item = OsString>) -> ExitCode {
    logger::start();
    logger::hide_from_crash_dumps();
    let Some((command, profile)) = parse(arguments) else {
        log::error!("there is no such command: `merle-server --help` lists them");
        return ExitCode::from(MISUSED);
    };
    let done = match command {
        Asked::Help => admin::print(HELP).map_err(|error| error.to_string()),
        Asked::Serve => serve::serve(profile).map_err(|error| error.to_string()),
        Asked::Admin(command) => admin::run(command, profile).map_err(|error| error.to_string()),
        Asked::Key(command) => keys::run(command, profile).map_err(|error| error.to_string()),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            log::error!("{error}");
            ExitCode::FAILURE
        }
    }
}

/// Panics as a bug would, with a secret in the message.
#[cfg(feature = "testing")]
fn crash_if_asked(secret: &engine::Secret) {
    if std::env::var_os("MERLE_TEST_CRASH").is_some() {
        panic!("crashed with {}", secret.expose());
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Asked {
    Help,
    Serve,
    Admin(Command),
    Key(keys::Command),
}

/// What the command line asks for and the profile directory it names, if any, or `None` for anything but
/// what [`HELP`] lists.
fn parse(mut arguments: impl Iterator<Item = OsString>) -> Option<(Asked, Option<PathBuf>)> {
    let (mut words, mut profile) = (Vec::new(), None);
    while let Some(argument) = arguments.next() {
        if argument != "--profile" {
            words.push(argument.into_string().ok()?);
        } else if profile.replace(PathBuf::from(arguments.next()?)).is_some() {
            return None;
        }
    }
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let asked = match words[..] {
        ["--help" | "-h" | "help", ..] | [_, "--help" | "-h"] | [_, _, "--help" | "-h"] => Asked::Help,
        ["serve"] => Asked::Serve,
        ["account", "add", ref rest @ ..] => {
            let (email, servers, with) = added(rest)?;
            Asked::Admin(Command::Add(email, servers, with))
        }
        ["account", "list"] => Asked::Admin(Command::List),
        ["account", "remove", id] => Asked::Admin(Command::Remove(account(id)?)),
        ["agents", "on"] => Asked::Admin(Command::LetAgents(true)),
        ["agents", "off"] => Asked::Admin(Command::LetAgents(false)),
        ["agents", "show"] => Asked::Admin(Command::ListAgents),
        ["agents", "allow", id, access] => {
            Asked::Admin(Command::AllowAgents(account(id)?, access_named(access)?))
        }
        ["agents", "decrypt", id, switch @ ("on" | "off")] => {
            Asked::Admin(Command::DecryptForAgents(account(id)?, switch == "on"))
        }
        ["agents", "recipient", "list"] => Asked::Admin(Command::ListRecipients),
        ["agents", "recipient", asked @ ("add" | "remove"), email] => {
            let email = Some(email).filter(|email| engine::is_valid_email(email))?;
            Asked::Admin(Command::AllowRecipient(email.to_owned(), asked == "add"))
        }
        ["agents", shown @ ("show" | "hide"), id] => {
            Asked::Admin(Command::ShowAgents(account(id)?, None, shown == "show"))
        }
        ["agents", shown @ ("show" | "hide"), id, mailbox] => {
            let mailbox = Some(mailbox.to_owned());
            Asked::Admin(Command::ShowAgents(account(id)?, mailbox, shown == "show"))
        }
        ["token", "create", label, ref scopes @ ..] => {
            let scopes = match *scopes {
                [] => vec![DEFAULT_SCOPE.to_owned()],
                ["--scopes", scopes] => scopes.split(',').map(str::to_owned).collect(),
                _ => return None,
            };
            Asked::Admin(Command::CreateToken(label_of(label)?, scopes))
        }
        ["token", "list"] => Asked::Admin(Command::ListTokens),
        ["token", "revoke", "all"] => Asked::Admin(Command::RevokeTokens(None)),
        ["token", "revoke", id] => Asked::Admin(Command::RevokeTokens(Some(id.parse().ok()?))),
        ["passkey", "add"] => Asked::Admin(Command::AddPasskey),
        ["passkey", "list"] => Asked::Admin(Command::ListPasskeys),
        ["passkey", "remove", id] => Asked::Admin(Command::RemovePasskey(id.parse().ok()?)),
        ["grant", "list"] => Asked::Admin(Command::ListGrants),
        ["grant", "revoke", "all"] => Asked::Admin(Command::RevokeGrants(None)),
        ["grant", "revoke", id] => Asked::Admin(Command::RevokeGrants(Some(id.parse().ok()?))),
        ["pgp", "import", file] => Asked::Admin(Command::ImportKey(file.into())),
        ["pgp", "list"] => Asked::Admin(Command::ListKeys),
        ["pgp", "remove", fingerprint] => Asked::Admin(Command::RemoveKey(fingerprint_of(fingerprint)?)),
        ["key", "export"] => Asked::Key(keys::Command::Export),
        ["key", "import", file] => Asked::Key(keys::Command::Import(file.into())),
        ["key", "rotate"] => Asked::Key(keys::Command::Rotate),
        _ => return None,
    };
    Some((asked, profile))
}

/// `label`, if it is one line that no option was forgotten before.
fn label_of(label: &str) -> Option<String> {
    let fits = (1..=LONGEST_LABEL).contains(&label.chars().count());
    let plain = !label.starts_with('-') && !label.contains(char::is_control);
    (fits && plain && !label.trim().is_empty()).then(|| label.to_owned())
}

/// The fingerprint `typed`, of a key of version 4 or 6.
fn fingerprint_of(typed: &str) -> Option<Fingerprint> {
    let hex = typed.bytes().all(|byte| byte.is_ascii_hexdigit());
    (hex && matches!(typed.len(), 40 | 64)).then(|| Fingerprint(typed.to_ascii_uppercase()))
}

fn access_named(name: &str) -> Option<AgentAccess> {
    AgentAccess::from_key(name).filter(|access| *access != AgentAccess::Nothing)
}

fn account(id: &str) -> Option<AccountId> {
    id.parse().ok().map(AccountId)
}

/// The address, the servers and the way to sign in that `account add` was given.
fn added(words: &[&str]) -> Option<(String, NewServers, SignInWith)> {
    let (mut email, mut tls, mut servers) = (None, None, NewServers::default());
    let mut with = SignInWith::Password;
    let mut words = words.iter();
    while let Some(&word) = words.next() {
        let given_before = match word {
            "--imap" => servers.imap.replace(server(words.next()?)?).is_some(),
            "--pop3" => servers.pop3.replace(server(words.next()?)?).is_some(),
            "--smtp" => servers.smtp.replace(server(words.next()?)?).is_some(),
            "--tls" => tls.replace(tls_mode(words.next()?)?).is_some(),
            "--oauth" => std::mem::replace(&mut with, SignInWith::OAuth) == SignInWith::OAuth,
            _ if word.starts_with('-') || !engine::is_valid_email(word) => return None,
            _ => email.replace(word.to_owned()).is_some(),
        };
        if given_before {
            return None;
        }
    }
    let pop3_wants_a_password = with == SignInWith::OAuth;
    if servers.pop3.is_some() && (servers.imap.is_some() || pop3_wants_a_password) {
        return None;
    }
    let mut named: Vec<&mut Server> = [&mut servers.imap, &mut servers.pop3, &mut servers.smtp]
        .into_iter()
        .flatten()
        .collect();
    if let Some(tls) = tls {
        if named.is_empty() {
            return None;
        }
        named.iter_mut().for_each(|server| server.tls = tls);
    }
    Some((email?, servers, with))
}

/// The server at `address`, a host and a port, with the encryption usual on that port.
fn server(address: &str) -> Option<Server> {
    let (host, port) = address.rsplit_once(':')?;
    let host = host
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
        .unwrap_or(host);
    let port = port.parse().ok().filter(|&port| port != 0)?;
    (!host.is_empty()).then(|| Server {
        host: host.to_owned(),
        port,
        tls: usual_tls(port),
    })
}

fn usual_tls(port: u16) -> TlsMode {
    match port {
        110 | 143 | 587 => TlsMode::StartTls,
        _ => TlsMode::Implicit,
    }
}

fn tls_mode(name: &str) -> Option<TlsMode> {
    match name {
        "implicit" => Some(TlsMode::Implicit),
        "starttls" => Some(TlsMode::StartTls),
        "none" => Some(TlsMode::Plain),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(line: &str) -> Option<(Asked, Option<PathBuf>)> {
        parse(line.split_whitespace().map(OsString::from))
    }

    #[test]
    fn serve_takes_a_profile_directory_and_nothing_else() {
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
                Some((Asked::Serve, None)),
                Some((Asked::Serve, Some(PathBuf::from("/srv/mail")))),
                None,
                None,
                None,
                None,
                None,
            ]
        );
    }

    fn servers(line: &str) -> Option<NewServers> {
        match parsed(line)?.0 {
            Asked::Admin(Command::Add(_, servers, _)) => Some(servers),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_server_is_encrypted_as_usual_on_its_port_unless_told() {
        let modes = |options: &str| {
            let servers = servers(&format!("account add ada@example.org {options}"))?;
            let tls = |server: Option<Server>| server.map(|server| server.tls);
            Some([servers.imap, servers.pop3, servers.smtp].map(tls))
        };
        let (implicit, starttls) = (Some(TlsMode::Implicit), Some(TlsMode::StartTls));
        assert_eq!(
            [
                modes(""),
                modes("--imap mail.example.org:993 --smtp mail.example.org:587"),
                modes("--pop3 mail.example.org:110"),
                modes("--imap [::1]:1143 --smtp [::1]:1025 --tls starttls"),
            ],
            [
                Some([None, None, None]),
                Some([implicit, None, starttls]),
                Some([None, starttls, None]),
                Some([starttls, None, starttls]),
            ]
        );
    }

    #[test]
    fn an_oauth_account_is_asked_for_by_address_and_never_with_its_code() {
        let add = |with| Command::Add("ada@example.org".into(), NewServers::default(), with);
        assert_eq!(
            [
                "account add ada@example.org",
                "account add --oauth ada@example.org",
                "account add ada@example.org --oauth",
                "account add --oauth ada@example.org http://127.0.0.1:50000/?code=c&state=s",
            ]
            .map(|line| parsed(line).map(|(asked, _)| asked)),
            [
                Some(Asked::Admin(add(SignInWith::Password))),
                Some(Asked::Admin(add(SignInWith::OAuth))),
                Some(Asked::Admin(add(SignInWith::OAuth))),
                None,
            ]
        );
    }

    #[test]
    fn an_account_with_options_that_make_no_sense_is_refused() {
        for line in [
            "account add",
            "account add ada",
            "account add ada@example.org bob@example.org",
            "account add ada@example.org --imap mail.example.org",
            "account add ada@example.org --imap mail.example.org:0",
            "account add ada@example.org --imap a.example:993 --pop3 a.example:995",
            "account add ada@example.org --imap a.example:993 --imap b.example:993",
            "account add ada@example.org --tls implicit",
            "account add ada@example.org --imap a.example:993 --tls yes",
            "account add ada@example.org --password secret",
            "account add --oauth",
            "account add --oauth --oauth ada@example.org",
            "account add --oauth ada@example.org --pop3 a.example:995",
            "account remove ada@example.org",
            "agents hide",
            "agents allow 1",
            "agents allow 1 nothing",
            "agents allow 1 mark_read",
            "agents decrypt 1",
            "agents decrypt 1 yes",
            "agents decrypt on",
            "agents recipient add",
            "agents recipient add ada",
            "token create",
            "token create --scopes read",
            "token create notes read",
            "token create notes --scopes",
            "token create notes --address 0.0.0.0",
            "token revoke",
            "token revoke notes",
            "passkey",
            "passkey add notes",
            "passkey remove",
            "passkey remove all",
            "grant create notes",
            "grant revoke",
            "grant revoke notes",
            "pgp",
            "pgp import",
            "pgp remove",
            "pgp remove alice@rust-mail.test",
            "pgp remove 0123456789ABCDEF",
            "key",
            "key import",
            "key export backup.txt",
        ] {
            assert_eq!(parsed(line), None, "{line}");
        }
    }
}
