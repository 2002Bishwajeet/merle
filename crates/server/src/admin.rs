//! The commands that set up a server's accounts and what agents may see. Each only writes to the store, so
//! it works while `serve` runs: that looks for changed accounts itself, and the MCP server reads the
//! settings on every call.

use std::fmt::Write as _;
use std::io::{self, BufRead as _, IsTerminal as _, Read as _, Write as _};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::SystemTime;

use engine::autoconfig::{self, Net};
use engine::{
    Account, AccountId, AgentAccess, Credential, Identities, Identity, MailboxId, Protocol, Secret,
    SmtpServer, TlsMode,
};
use jiff::Timestamp;
use mail_mcp::{SEND_SCOPE, ScopeError, check_scope};
use mail_pgp::Fingerprint;
use mail_service::autoconfig::HttpNet;
use mail_service::diagnostics::OneLine;
use mail_service::{Login, runtime};
use mail_smtp::is_loopback;
use mail_store::{
    AgentGrant, ClientAction, OpenedProfile, PasswordError, Passwords, PublicEndpoint, Store, TokenKey,
    profile_directory, to_journal,
};
use zeroize::Zeroizing;

use crate::serve::trusted;
use crate::usual_tls;
use crate::{keys, oauth, pgp};

/// The wrapper in packaging/linux/ that gives a command the server's root key.
pub(crate) const WRAPPER: &str = "merle-ctl";
const SOURCE: &str = "cli";
/// Far beyond any password or pasted address, and small enough to refuse a file piped in by mistake.
const LONGEST_SECRET: u64 = 4096;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Command {
    Add(String, NewServers, SignInWith),
    List,
    Remove(AccountId),
    LetAgents(bool),
    /// Opens an account to agents, to read, or closes it; or shows or hides one of its mailboxes.
    ShowAgents(AccountId, Option<String>, bool),
    ListAgents,
    /// How far agents may go with an account, by the word for it.
    AllowAgents(AccountId, AgentAccess),
    /// Lets agents read an account's encrypted mail decrypted, or not any more.
    DecryptForAgents(AccountId, bool),
    /// Lets agents write to an address, or not any more.
    AllowRecipient(String, bool),
    ListRecipients,
    /// A label and scopes.
    CreateToken(String, Vec<String>),
    ListTokens,
    /// One token, or all of them.
    RevokeTokens(Option<u64>),
    AddPasskey,
    ListPasskeys,
    RemovePasskey(u64),
    ListGrants,
    /// One grant, or all of them.
    RevokeGrants(Option<u64>),
    /// The secret key in a file, or on standard input when that is called `-`.
    ImportKey(PathBuf),
    ListKeys,
    RemoveKey(Fingerprint),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SignInWith {
    Password,
    OAuth,
}

/// The servers named on the command line, over the ones autoconfig finds. At most one of `imap` and `pop3`.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct NewServers {
    pub imap: Option<Server>,
    pub pop3: Option<Server>,
    pub smtp: Option<Server>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Server {
    pub host: String,
    pub port: u16,
    pub tls: TlsMode,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum Failed {
    #[error("{0}. Only the server's systemd unit gets it: run this command as root with {WRAPPER}")]
    NoRootKey(mail_store::Error),
    #[error(transparent)]
    Store(mail_store::Error),
    #[error(transparent)]
    Password(#[from] PasswordError),
    #[error("no mail servers were found for {0}: name them with --imap or --pop3, and --smtp")]
    NoServers(String),
    #[error(
        "these servers were found in a way that someone on the network could forge. If they are right, name them: {0}"
    )]
    Forgeable(String),
    #[error("{0} signs in with a password: leave out --oauth")]
    PasswordOnly(String),
    #[error("this build can't sign in to {0}: it was made without a client id for it (docs/RELEASING.md)")]
    NoClient(&'static str),
    #[error("nothing was saved. The sign-in to {provider} stopped: {error}")]
    OAuth {
        provider: &'static str,
        error: engine::Error,
    },
    #[error("{0} would get the password in clear text, which only a server on this machine may")]
    ClearText(String),
    #[error("account {} signs in to {host} as this user already", .id.0)]
    SameLogin { id: AccountId, host: String },
    #[error("no password was given")]
    NoPassword,
    #[error("what was typed can't be read: {0}")]
    Input(io::Error),
    #[error("nothing was saved. {server}: {why}")]
    SignIn { server: String, why: &'static str },
    #[error("there is no account {}", .0.0)]
    NoAccount(AccountId),
    #[error("account {} has no mailbox {name:?}", .account.0)]
    NoMailbox { account: AccountId, name: String },
    #[error(transparent)]
    Scope(#[from] ScopeError),
    #[error("there is no token {0}")]
    NoToken(u64),
    #[error("there is no grant {0}")]
    NoGrant(u64),
    #[error("there is no passkey {0}")]
    NoPasskey(u64),
    #[error(
        "the server has no address that a passkey could be for: set public-host, public-port and gateway in merle.conf"
    )]
    NoAddress,
    #[error(
        "an agent can only ask to send where you can approve it: set public-host, public-port and gateway in merle.conf"
    )]
    NoApprovalPage,
    #[error("agents can't see account {id}: open it to them first with `agents show {id}`", id = .0.0)]
    Closed(AccountId),
    #[error("the key can't be read: {0}")]
    KeyFile(io::Error),
    #[error("nothing was saved: that is no armored OpenPGP secret key")]
    NotASecretKey,
    #[error(
        "nothing was saved: the key has a passphrase, and none was given. In a pipe it is the line after the key"
    )]
    NoKeyPassphrase,
    #[error("nothing was saved: the passphrase is wrong, or the key is damaged")]
    KeyNotImported,
    #[error("nothing was saved: a newer copy of this key is kept already")]
    OlderKeyCopy,
    #[error(transparent)]
    KeyStore(mail_pgp::Error),
    #[error("one of the OpenPGP keys kept here is damaged")]
    KeptKey,
    #[error("there is no key {0}")]
    NoKey(Fingerprint),
    #[error("nothing was removed")]
    KeyKept,
    #[error("it is done, but isn't in the client log: {0}")]
    Unlogged(mail_store::Error),
    #[error("the export can't be read: {0}")]
    Export(io::Error),
    #[error("nothing was changed. Only root can seal a new root key: run the command above in bash, as root")]
    NotSealed,
    #[error("the root key can't be handed over: {0}. Running this again gives the same key")]
    NotHandedOver(io::Error),
    #[error("what it says can't be printed: {0}")]
    Output(#[from] io::Error),
}

impl Failed {
    /// Why a sign-in was refused, for the logs, when that is what this is.
    fn refused_sign_in(&self) -> Option<&'static str> {
        match self {
            Failed::SignIn { why, .. } => Some(why),
            Failed::OAuth { error, .. } => Some(error.kind()),
            _ => None,
        }
    }
}

impl From<mail_store::Error> for Failed {
    fn from(error: mail_store::Error) -> Failed {
        match error {
            mail_store::Error::Unavailable(_) => Failed::NoRootKey(error),
            error => Failed::Store(error),
        }
    }
}

pub(crate) fn run(command: Command, profile: Option<PathBuf>) -> Result<(), Failed> {
    let create = matches!(command, Command::Add(..));
    let directory = profile.or_else(profile_directory);
    let (directory, config) = keys::configured(directory)?;
    let (OpenedProfile { mut store, .. }, passwords) = keys::open(Some(directory), create)?;
    match command {
        Command::Add(email, servers, with) => add(&mut store, &passwords?, &email, servers, with),
        Command::List => list(&store),
        Command::Remove(id) => remove(&mut store, &passwords?, id),
        Command::LetAgents(on) => {
            store.change_settings(|settings| settings.agents.enabled = on)?;
            logged(
                &mut store,
                if on { "agents.on" } else { "agents.off" },
                None,
                None,
            )
        }
        Command::ShowAgents(id, mailbox, visible) => show_agents(&mut store, id, mailbox.as_deref(), visible),
        Command::ListAgents => list_agents(&store),
        Command::AllowAgents(id, access) => {
            stored(&store, id)?;
            store.change_settings(|settings| settings.agents.set_access(id, access))?;
            say(&format!("agents may {} with account {}", access.key(), id.0));
            let allowed = client_action("agents.allow", Some(id), None, &format!("ok, {}", access.key()));
            store.log_client_action(&allowed).map_err(Failed::Unlogged)
        }
        Command::DecryptForAgents(id, on) => decrypt_for_agents(&mut store, id, on),
        Command::AllowRecipient(email, allowed) => {
            store.change_settings(|settings| settings.agents.allow_recipient(&email, allowed))?;
            let action = if allowed {
                "agents.recipient_add"
            } else {
                "agents.recipient_remove"
            };
            logged(&mut store, action, None, None)
        }
        Command::ListRecipients => {
            let recipients = store.settings()?.agents.recipients;
            Ok(print(
                &recipients
                    .iter()
                    .map(|email| record(&[email]))
                    .collect::<String>(),
            )?)
        }
        Command::CreateToken(label, scopes) => {
            if scopes.iter().any(|scope| scope == SEND_SCOPE) && config.public.is_none() {
                return Err(Failed::NoApprovalPage);
            }
            create_token(&mut store, &passwords?.token_key()?, &label, &scopes)
        }
        Command::ListTokens => list_tokens(&store),
        Command::RevokeTokens(id) => revoke(&mut store, id, true),
        Command::AddPasskey => {
            let address = config.public.ok_or(Failed::NoAddress)?;
            add_passkey(&mut store, &passwords?.token_key()?, &address)
        }
        Command::ListPasskeys => list_passkeys(&store),
        Command::RemovePasskey(id) => remove_passkey(&mut store, id),
        Command::ListGrants => list_grants(&store),
        Command::RevokeGrants(id) => revoke(&mut store, id, false),
        Command::ImportKey(file) => pgp::import(&mut store, &file),
        Command::ListKeys => pgp::list(&mut store),
        Command::RemoveKey(fingerprint) => pgp::remove(&mut store, fingerprint),
    }
}

pub(crate) fn print(text: &str) -> io::Result<()> {
    let mut out = io::stdout().lock();
    out.write_all(text.as_bytes())?;
    out.flush()
}

/// A line of output. The names in it can come from a mail server, so none can start a line or a field of
/// its own, or steer a terminal.
pub(crate) fn record(fields: &[&str]) -> String {
    let mut line = String::new();
    for (position, field) in fields.iter().enumerate() {
        let before = if position == 0 { "" } else { "\t" };
        write!(line, "{before}{}", OneLine(&format_args!("{field}")))
            .expect("writing to a String never fails");
    }
    line.push('\n');
    line
}

pub(crate) fn logged(
    store: &mut Store,
    action: &str,
    account: Option<AccountId>,
    mailbox: Option<MailboxId>,
) -> Result<(), Failed> {
    store
        .log_client_action(&client_action(action, account, mailbox, "ok"))
        .map_err(Failed::Unlogged)
}

pub(crate) fn client_action(
    action: &str,
    account: Option<AccountId>,
    mailbox: Option<MailboxId>,
    outcome: &str,
) -> ClientAction {
    ClientAction {
        at: SystemTime::now(),
        action: action.to_owned(),
        account,
        mailbox,
        grant: None,
        outcome: outcome.to_owned(),
        source: SOURCE.to_owned(),
        count: 1,
    }
}

/// Logs what was done with the grant `id` of `kind`, in the journal too (LOG-5).
fn logged_grant(store: &mut Store, kind: &str, id: u64, done: &str) -> Result<(), Failed> {
    say(&format!("the {kind} {id} was {done}"));
    let action = ClientAction {
        grant: Some(id),
        ..client_action(&format!("{kind}.{done}"), None, None, "ok")
    };
    store.log_client_action(&action).map_err(Failed::Unlogged)
}

pub(crate) fn say(done: &str) {
    log::info!("{done}");
    to_journal(6, done);
}

fn create_token(store: &mut Store, key: &TokenKey, label: &str, scopes: &[String]) -> Result<(), Failed> {
    let mut named: Vec<&str> = scopes.iter().map(String::as_str).collect();
    for scope in &named {
        check_scope(scope)?;
    }
    named.sort_unstable();
    named.dedup();
    let (id, token) = store.create_local_token(label, &named, key, SystemTime::now())?;
    #[cfg(feature = "testing")]
    crate::crash_if_asked(&token);
    let logged = logged_grant(store, "token", id, "created");
    let line = Zeroizing::new(record(&["token", &id.to_string(), token.expose()]));
    let printed = print(&line);
    logged?;
    Ok(printed?)
}

/// The grants of local tokens, or else those of remote agents.
fn grants(store: &Store, local: bool) -> Result<Vec<AgentGrant>, Failed> {
    let mut grants = store.grants(SystemTime::now())?;
    grants.retain(|grant| grant.client.is_none() == local);
    Ok(grants)
}

fn list_tokens(store: &Store) -> Result<(), Failed> {
    let mut lines = String::new();
    for grant in grants(store, true)? {
        lines += &record(&[
            &grant.id.to_string(),
            &grant.label,
            &grant.scopes.join(","),
            &utc(grant.created_at)?,
            &utc_or_never(grant.last_used_at)?,
        ]);
    }
    Ok(print(&lines)?)
}

fn list_grants(store: &Store) -> Result<(), Failed> {
    let mut lines = String::new();
    for grant in grants(store, false)? {
        let accounts: Vec<String> = grant
            .accounts
            .iter()
            .flatten()
            .map(|account| account.0.to_string())
            .collect();
        lines += &record(&[
            &grant.id.to_string(),
            &grant.label,
            &grant.scopes.join(","),
            &accounts.join(","),
            &grant.client.unwrap_or_default(),
            &utc(grant.created_at)?,
            &utc_or_never(grant.last_used_at)?,
            &utc_or_never(grant.expires_at)?,
        ]);
    }
    Ok(print(&lines)?)
}

/// Ends the grant `id`, or all of them, among the local tokens or among those of remote agents.
fn revoke(store: &mut Store, id: Option<u64>, local: bool) -> Result<(), Failed> {
    let there: Vec<u64> = grants(store, local)?.iter().map(|grant| grant.id).collect();
    let ids = match id {
        Some(id) if there.contains(&id) => vec![id],
        Some(id) if local => return Err(Failed::NoToken(id)),
        Some(id) => return Err(Failed::NoGrant(id)),
        None => there,
    };
    for id in ids {
        store.revoke_grant(id, SystemTime::now())?;
        logged_grant(store, if local { "token" } else { "grant" }, id, "revoked")?;
    }
    Ok(())
}

/// Prints the address of the page that adds one passkey. Whoever opens it first can give agents access, so the
/// code in it is after a `#`, which browsers send to no server.
fn add_passkey(store: &mut Store, key: &TokenKey, address: &PublicEndpoint) -> Result<(), Failed> {
    let code = store.new_passkey_code(key, SystemTime::now())?;
    #[cfg(feature = "testing")]
    crate::crash_if_asked(&code);
    say("a link to add a passkey was made, for the next 10 minutes");
    let logged = logged(store, "passkey.link", None, None);
    let link = Zeroizing::new(format!("https://{}/passkey#{}", address.host, code.expose()));
    let line = Zeroizing::new(record(&["passkey", &link]));
    let printed = print(&line);
    logged?;
    Ok(printed?)
}

fn list_passkeys(store: &Store) -> Result<(), Failed> {
    let mut lines = String::new();
    for passkey in store.passkeys()? {
        lines += &record(&[
            &passkey.id.to_string(),
            &utc(passkey.created_at)?,
            &utc_or_never(passkey.last_used_at)?,
        ]);
    }
    Ok(print(&lines)?)
}

fn remove_passkey(store: &mut Store, id: u64) -> Result<(), Failed> {
    if !store.remove_passkey(id)? {
        return Err(Failed::NoPasskey(id));
    }
    say(&format!("the passkey {id} was removed"));
    let removed = client_action("passkey.remove", None, None, &format!("ok, passkey {id}"));
    store.log_client_action(&removed).map_err(Failed::Unlogged)
}

fn add(
    store: &mut Store,
    passwords: &Passwords,
    email: &str,
    named: NewServers,
    with: SignInWith,
) -> Result<(), Failed> {
    if with == SignInWith::OAuth && named == NewServers::default() {
        let mut accounts = store.accounts()?.into_iter();
        let there = accounts.find(|account| {
            account.oauth.is_some()
                && account
                    .identities
                    .default_identity()
                    .email
                    .eq_ignore_ascii_case(email)
        });
        if let Some(account) = there {
            return sign_in_again(store, passwords, &account);
        }
    }
    let (mut account, forgeable) = new_account(email, named, Arc::new(HttpNet::public_only()))?;
    if with == SignInWith::OAuth {
        let provider =
            oauth::provider(&account.host).ok_or_else(|| Failed::PasswordOnly(account.host.clone()))?;
        account.oauth = Some(provider);
    }
    let incoming = (protocol_name(account.protocol), &*account.host, account.port);
    let servers = [
        (incoming, account.tls),
        (("smtp", &account.smtp.host, account.smtp.port), account.smtp.tls),
    ];
    for ((_, host, port), tls) in servers {
        if tls == TlsMode::Plain && !is_loopback(host) {
            return Err(Failed::ClearText(address(host, port)));
        }
    }
    if let Some(there) = store.accounts()?.iter().find(|there| there.same_login(&account)) {
        let (id, host) = (there.id, there.host.clone());
        return Err(Failed::SameLogin { id, host });
    }
    for ((name, host, port), tls) in servers {
        print(&record(&[name, host, &port.to_string(), tls_name(tls)]))?;
    }
    if forgeable {
        return Err(Failed::Forgeable(options_naming(&account)));
    }

    let secret = signed_in(&account).inspect_err(|error| refused(store, None, error))?;
    // The password first: a running server that finds the account wants it at once.
    passwords.set(&account.host, &account.username, secret.expose())?;
    let id = match store.add_account(&account) {
        Ok(id) => id,
        Err(error) => {
            passwords.delete(&account.host, &account.username)?;
            return Err(error.into());
        }
    };
    works(store, "account.add", id)
}

/// Replaces how `account` signs in to its provider. A running server whose sign-in was refused notices.
fn sign_in_again(store: &mut Store, passwords: &Passwords, account: &Account) -> Result<(), Failed> {
    let id = account.id;
    let secret = signed_in(account).inspect_err(|error| refused(store, Some(id), error))?;
    passwords.set(&account.host, &account.username, secret.expose())?;
    store.set_failing_since(id, None)?;
    works(store, "account.sign_in", id)
}

/// Logs that `account` signed in, as `action`, and prints its id.
fn works(store: &mut Store, action: &str, account: AccountId) -> Result<(), Failed> {
    let id = account.0;
    to_journal(
        6,
        &format!("{action} from the command line: account {id} signed in"),
    );
    let logged = logged(store, action, Some(account), None);
    let printed = print(&record(&["account", &id.to_string()]));
    logged?;
    Ok(printed?)
}

/// Logs `error` if it is a refused sign-in, of the account that is there already or of a new one.
fn refused(store: &mut Store, account: Option<AccountId>, error: &Failed) {
    let Some(why) = error.refused_sign_in() else {
        return;
    };
    let (action, whose) = match account {
        Some(id) => ("account.sign_in", format!("account {}", id.0)),
        None => ("account.add", "a new account".to_owned()),
    };
    to_journal(
        4,
        &format!("{action} from the command line: {whose} didn't sign in: {why}"),
    );
    if let Err(error) = store.log_client_action(&client_action(action, account, None, why)) {
        log::warn!("the refused sign-in isn't in the client log: {error}");
    }
}

/// Asks the owner for what signs `account` in and tries it on both its servers. Returns the secret to save.
fn signed_in(account: &Account) -> Result<Secret, Failed> {
    let email = account.identities.default_identity().email;
    let credential = match account.oauth {
        Some(provider) => Credential::OAuth(oauth::sign_in(provider, &email)?),
        None => {
            let password = read_secret(&format!("Password for {email}: "))?;
            if password.expose().is_empty() {
                return Err(Failed::NoPassword);
            }
            Credential::Password(password)
        }
    };
    log::info!("signing in once to check it");
    #[cfg(feature = "testing")]
    crate::crash_if_asked(&credential.secret());
    sign_in(account, credential.clone()).map_err(|(server, error)| Failed::SignIn {
        server,
        why: error.kind(),
    })?;
    Ok(credential.secret())
}

/// The options that name the servers of `account` on the command line.
fn options_naming(account: &Account) -> String {
    let servers = [
        (
            protocol_name(account.protocol),
            &account.host,
            account.port,
            account.tls,
        ),
        ("smtp", &account.smtp.host, account.smtp.port, account.smtp.tls),
    ];
    let mut options = servers
        .map(|(name, host, port, _)| format!("--{name} {}", address(host, port)))
        .join(" ");
    let unusual = servers.iter().any(|&(_, _, port, tls)| tls != usual_tls(port));
    if unusual && account.tls == account.smtp.tls {
        options += &format!(" --tls {}", tls_name(account.tls));
    }
    options
}

/// The account of `email` with the servers in `named` and, for the others, the ones autoconfig finds
/// through `net`, and whether someone on the network could have chosen those. When all are named, an answer
/// that has one of them still tells the user names.
fn new_account(email: &str, named: NewServers, net: Arc<dyn Net>) -> Result<(Account, bool), Failed> {
    let keep = Protocol::Pop3 {
        delete_after_days: None,
    };
    let incoming = named
        .imap
        .map(|server| (Protocol::Imap, server))
        .or_else(|| named.pop3.map(|server| (keep, server)));
    let all_named = match (&incoming, &named.smtp) {
        (Some((_, incoming)), Some(smtp)) => Some((incoming, smtp)),
        _ => None,
    };
    let found = autoconfig::lookup(email, net).filter(|found| {
        all_named.is_none_or(|(incoming, smtp)| {
            incoming.host.eq_ignore_ascii_case(&found.host)
                || smtp.host.eq_ignore_ascii_case(&found.smtp.host)
        })
    });
    let forgeable = all_named.is_none() && found.as_ref().is_some_and(|found| !found.trusted());
    let username = found.as_ref().map_or(email, |found| &found.username).to_owned();
    let (protocol, server) = match (incoming, &found) {
        (Some(incoming), _) => incoming,
        (None, Some(found)) => {
            let tls = if found.starttls {
                TlsMode::StartTls
            } else {
                TlsMode::Implicit
            };
            let server = Server {
                host: found.host.clone(),
                port: found.port,
                tls,
            };
            (Protocol::Imap, server)
        }
        (None, None) => return Err(Failed::NoServers(email.to_owned())),
    };
    let found = found.map(|found| found.smtp);
    let smtp = match named.smtp {
        Some(Server { host, port, tls }) => SmtpServer {
            host,
            port,
            tls,
            username: found.map_or_else(|| username.clone(), |found| found.username),
        },
        None => found.unwrap_or_else(|| SmtpServer::named_like(&server.host, &username)),
    };
    let account = Account {
        id: AccountId(0),
        name: None,
        protocol,
        host: server.host,
        port: server.port,
        tls: server.tls,
        username,
        smtp,
        identities: Identities::new(Identity {
            name: None,
            email: email.to_owned(),
            reply_to: None,
            signature: String::new(),
        }),
        oauth: None,
    };
    Ok((account, forgeable))
}

/// Signs in to both servers of `account` and out again. An error comes with the server it is about.
fn sign_in(account: &Account, credential: Credential) -> Result<(), (String, engine::Error)> {
    let (tls, submission) = trusted();
    let login = Login::new(account, credential, tls);
    runtime().block_on(async {
        let incoming = |error| (address(&account.host, account.port), error);
        login.check().await.map_err(incoming)?;
        let outgoing = |error| (address(&account.smtp.host, account.smtp.port), error);
        login.check_smtp(submission).await.map_err(outgoing)
    })
}

/// What is typed at `prompt`, which doesn't show it, or the first line of a standard input that is no
/// terminal.
pub(crate) fn read_secret(prompt: &str) -> Result<Secret, Failed> {
    let input = io::stdin();
    let mut line = Zeroizing::new(String::new());
    let hidden = match input.is_terminal() {
        true => Some(HiddenTyping::start().map_err(Failed::Input)?),
        false => None,
    };
    if hidden.is_some() {
        write!(io::stderr(), "{prompt}").map_err(Failed::Input)?;
    }
    input
        .lock()
        .take(LONGEST_SECRET)
        .read_line(&mut line)
        .map_err(Failed::Input)?;
    drop(hidden);
    Ok(line.trim_end_matches(['\r', '\n']).into())
}

/// Keeps the terminal at standard input from showing what is typed, until dropped.
#[cfg(unix)]
pub(crate) struct HiddenTyping(rustix::termios::Termios);

#[cfg(unix)]
impl HiddenTyping {
    pub(crate) fn start() -> io::Result<HiddenTyping> {
        use rustix::termios::{LocalModes, OptionalActions, tcgetattr, tcsetattr};

        let before = tcgetattr(io::stdin())?;
        let mut hidden = before.clone();
        hidden.local_modes.remove(LocalModes::ECHO);
        hidden.local_modes.insert(LocalModes::ECHONL);
        tcsetattr(io::stdin(), OptionalActions::Flush, &hidden)?;
        Ok(HiddenTyping(before))
    }
}

#[cfg(unix)]
impl Drop for HiddenTyping {
    fn drop(&mut self) {
        use rustix::termios::{OptionalActions, tcsetattr};

        if let Err(error) = tcsetattr(io::stdin(), OptionalActions::Now, &self.0) {
            log::warn!("the terminal still hides what is typed: {error}");
        }
    }
}

#[cfg(not(unix))]
pub(crate) struct HiddenTyping;

#[cfg(not(unix))]
impl HiddenTyping {
    pub(crate) fn start() -> io::Result<HiddenTyping> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "this terminal would show it, so pipe it in",
        ))
    }
}

fn list(store: &Store) -> Result<(), Failed> {
    let mut lines = String::new();
    for account in store.accounts()? {
        let (status, since) = sync_status(store, &account)?;
        lines += &record(&[
            &account.id.0.to_string(),
            &account.identities.default_identity().email,
            protocol_name(account.protocol),
            status,
            &since.map_or_else(|| Ok("-".to_owned()), utc)?,
        ]);
    }
    Ok(print(&lines)?)
}

/// What the store knows of how `account`'s sync goes, and since when.
fn sync_status(store: &Store, account: &Account) -> Result<(&'static str, Option<SystemTime>), Failed> {
    if let Some(since) = store.failing_since(account.id)? {
        let refused = store.login_refused(account.id)?;
        return Ok((if refused { "needs-sign-in" } else { "failing" }, Some(since)));
    }
    let mut synced_at = None;
    for (mailbox, _) in store.mailboxes(account.id)? {
        synced_at = synced_at.max(store.synced_at(mailbox)?);
    }
    // The mailboxes of a POP3 account are only here, so none says when it was synced.
    let synced = synced_at.is_some() || !store.downloads(account.id)?.is_empty();
    Ok((if synced { "synced" } else { "waiting" }, synced_at))
}

pub(crate) fn utc_or_never(time: Option<SystemTime>) -> io::Result<String> {
    time.map_or_else(|| Ok("-".to_owned()), utc)
}

pub(crate) fn utc(time: SystemTime) -> io::Result<String> {
    let time = Timestamp::try_from(time).map_err(io::Error::other)?;
    Ok(time.to_string())
}

fn remove(store: &mut Store, passwords: &Passwords, id: AccountId) -> Result<(), Failed> {
    let account = stored(store, id)?;
    // The password first: without the account, a second try after a failure wouldn't find it.
    passwords.delete(&account.host, &account.username)?;
    store.remove_account(id)?;
    logged(store, "account.remove", Some(id), None)
}

fn stored(store: &Store, id: AccountId) -> Result<Account, Failed> {
    let mut accounts = store.accounts()?.into_iter();
    accounts
        .find(|account| account.id == id)
        .ok_or(Failed::NoAccount(id))
}

fn show_agents(store: &mut Store, id: AccountId, mailbox: Option<&str>, visible: bool) -> Result<(), Failed> {
    stored(store, id)?;
    let mailbox = match mailbox {
        None => None,
        Some(name) => {
            let mut mailboxes = store.mailboxes(id)?.into_iter();
            let there = mailboxes.find(|(_, mailbox)| mailbox.name == name);
            Some(there.ok_or_else(|| Failed::NoMailbox {
                account: id,
                name: name.to_owned(),
            })?)
        }
    };
    // Opening the account clears the mailboxes shown while it was closed.
    if visible && mailbox.is_some() && store.settings()?.agents.access(id) == AgentAccess::Nothing {
        return Err(Failed::Closed(id));
    }
    store.change_settings(|settings| {
        let agents = &mut settings.agents;
        match &mailbox {
            Some((_, mailbox)) => agents.show_mailbox(id, &mailbox.name, visible),
            None if visible => agents.set_access(id, agents.access(id).max(AgentAccess::Read)),
            None => agents.set_access(id, AgentAccess::Nothing),
        }
    })?;
    let action = if visible { "agents.show" } else { "agents.hide" };
    logged(store, action, Some(id), mailbox.map(|(id, _)| id))
}

fn decrypt_for_agents(store: &mut Store, id: AccountId, on: bool) -> Result<(), Failed> {
    stored(store, id)?;
    if on && store.settings()?.agents.access(id) == AgentAccess::Nothing {
        return Err(Failed::Closed(id));
    }
    store.change_settings(|settings| settings.agents.allow_decryption(id, on))?;
    let (switch, done) = match on {
        true => (
            "on",
            format!(
                "agents may now read the text and attachments of account {}'s OpenPGP encrypted mail, in the \
                 mailboxes they see, when a Curve25519, P-256, P-384 or P-521 key that `pgp list` prints opens it",
                id.0
            ),
        ),
        false => (
            "off",
            format!(
                "agents no longer read account {}'s encrypted mail, only that it is encrypted",
                id.0
            ),
        ),
    };
    say(&done);
    let action = client_action("agents.decrypt", Some(id), None, &format!("ok, {switch}"));
    store.log_client_action(&action).map_err(Failed::Unlogged)
}

fn list_agents(store: &Store) -> Result<(), Failed> {
    let mut agents = store.settings()?.agents;
    let mut lines = record(&["agents", if agents.enabled { "on" } else { "off" }]);
    // What they see once they are on is what there is to set up while they are off.
    agents.enabled = true;
    let word = |visible: bool| if visible { "visible" } else { "hidden" };
    for account in store.accounts()? {
        let id = account.id.0.to_string();
        let email = account.identities.default_identity().email;
        lines += &record(&["account", &id, &email, agents.access(account.id).key()]);
        let decrypts = agents.decrypts(account.id);
        lines += &record(&["decrypt", &id, if decrypts { "on" } else { "off" }]);
        for (_, mailbox) in store.mailboxes(account.id)? {
            let visible = word(agents.sees_mailbox(account.id, &mailbox.name, mailbox.purpose()));
            lines += &record(&["mailbox", &id, &mailbox.name, visible]);
        }
    }
    Ok(print(&lines)?)
}

fn address(host: &str, port: u16) -> String {
    match host.contains(':') {
        true => format!("[{host}]:{port}"),
        false => format!("{host}:{port}"),
    }
}

fn protocol_name(protocol: Protocol) -> &'static str {
    match protocol {
        Protocol::Imap => "imap",
        Protocol::Pop3 { .. } => "pop3",
    }
}

fn tls_name(tls: TlsMode) -> &'static str {
    match tls {
        TlsMode::Implicit => "implicit",
        TlsMode::StartTls => "starttls",
        TlsMode::Plain => "none",
    }
}

#[cfg(test)]
mod tests {
    use engine::autoconfig::Unanswered;

    use super::*;

    const CONFIG: &str = r#"<clientConfig><emailProvider>
        <incomingServer type="imap"><hostname>imap.example.org</hostname><port>993</port>
            <socketType>SSL</socketType><username>%EMAILLOCALPART%</username></incomingServer>
        <outgoingServer type="smtp"><hostname>out.example.org</hostname><port>587</port>
            <socketType>STARTTLS</socketType><username>%EMAILADDRESS%</username></outgoingServer>
        </emailProvider></clientConfig>"#;

    /// Answers with [`CONFIG`] at the URLs that start with it.
    struct At(&'static str);

    impl Net for At {
        fn get(&self, url: &str) -> Result<Option<String>, Unanswered> {
            Ok(url.starts_with(self.0).then(|| CONFIG.to_owned()))
        }

        fn mx(&self, _: &str) -> Option<String> {
            None
        }
    }

    const BY_THE_DOMAIN: &str = "https://autoconfig.example.org/";

    fn planned(named: NewServers, answers_at: &'static str) -> Result<(Account, bool), Failed> {
        new_account("ada@example.org", named, Arc::new(At(answers_at)))
    }

    fn server(host: &str, port: u16) -> Server {
        Server {
            host: host.to_owned(),
            port,
            tls: TlsMode::Implicit,
        }
    }

    /// Each server as host, port, encryption and user name.
    fn servers(account: &Account) -> [(String, u16, TlsMode, String); 2] {
        let smtp = account.smtp.clone();
        [
            (
                account.host.clone(),
                account.port,
                account.tls,
                account.username.clone(),
            ),
            (smtp.host, smtp.port, smtp.tls, smtp.username),
        ]
    }

    #[test]
    fn an_account_uses_the_servers_autoconfig_finds() {
        let (account, forgeable) = planned(NewServers::default(), BY_THE_DOMAIN).unwrap();
        let ada = "ada@example.org".to_owned();
        assert_eq!(
            (servers(&account), account.protocol, forgeable),
            (
                [
                    (
                        "imap.example.org".into(),
                        993,
                        TlsMode::Implicit,
                        "ada".to_owned()
                    ),
                    ("out.example.org".into(), 587, TlsMode::StartTls, ada),
                ],
                Protocol::Imap,
                false
            )
        );
    }

    #[test]
    fn a_server_named_on_the_command_line_replaces_the_one_found() {
        let named = NewServers {
            pop3: Some(server("pop.example.net", 995)),
            ..NewServers::default()
        };
        let (account, _) = planned(named, BY_THE_DOMAIN).unwrap();
        let [incoming, smtp] = servers(&account);
        assert_eq!((&*incoming.0, &*smtp.0), ("pop.example.net", "out.example.org"));
        assert!(matches!(account.protocol, Protocol::Pop3 { .. }));
    }

    #[test]
    fn servers_all_named_on_the_command_line_are_used_whatever_autoconfig_finds() {
        let named = NewServers {
            imap: Some(server("imap.example.net", 993)),
            smtp: Some(server("smtp.example.net", 465)),
            ..NewServers::default()
        };
        let (account, forgeable) = planned(named, "http://autoconfig.example.org/").unwrap();
        let [incoming, smtp] = servers(&account);
        assert_eq!(
            (&*incoming.3, &*smtp.3, forgeable),
            ("ada@example.org", "ada@example.org", false)
        );
    }

    /// Answers over plain HTTP with an IMAP server that has an unusual port.
    struct UnusualPort;

    impl Net for UnusualPort {
        fn get(&self, url: &str) -> Result<Option<String>, Unanswered> {
            let config = CONFIG.replace("993", "1143").replace("SSL", "STARTTLS");
            Ok(url
                .starts_with("http://autoconfig.example.org/")
                .then_some(config))
        }

        fn mx(&self, _: &str) -> Option<String> {
            None
        }
    }

    #[test]
    fn naming_the_servers_as_advised_gives_the_account_that_was_found() {
        let new = |named| new_account("ada@example.org", named, Arc::new(UnusualPort)).unwrap();
        let (found, forgeable) = new(NewServers::default());
        assert!(forgeable);
        let options = options_naming(&found);
        assert_eq!(
            options,
            "--imap imap.example.org:1143 --smtp out.example.org:587 --tls starttls"
        );
        let words: Vec<&str> = ["ada@example.org"]
            .into_iter()
            .chain(options.split(' '))
            .collect();
        let (_, named, _) = crate::added(&words).unwrap();
        assert_eq!(new(named), (found, false));
    }

    #[test]
    fn an_answer_over_plain_http_is_told_apart_and_no_answer_is_an_error() {
        let over_http = planned(NewServers::default(), "http://autoconfig.example.org/");
        let nothing = planned(NewServers::default(), "gopher:");
        assert!(over_http.unwrap().1);
        assert!(matches!(nothing, Err(Failed::NoServers(_))), "{nothing:?}");
    }

    #[test]
    fn a_name_from_a_mail_server_makes_no_field_or_line_of_its_own() {
        assert_eq!(
            record(&["mailbox", "1", "a\tvisible\n\u{1b}[2J"]),
            "mailbox\t1\ta\\tvisible\\n\\u{1b}[2J\n"
        );
    }
}
