use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use engine::oauth::Grant;
use engine::{Account, AccountId, AgentTool, Connect, Credential};
use mail_store::{KeySource, KeyringKey, PROFILE, Store, open_profile};
use rustls::ClientConfig;

use crate::{MailServer, serve_stdio};

const TOOLS_USAGE: &str = "usage: merle-mcp tools [on|off <account> <tool>...]";

/// `merle-mcp`: serves MCP over stdio against the app's store, with its key from the OS
/// keyring, until stdin closes. `merle-mcp tools` lists or switches the tools agents may change
/// each account's mail with, as the app's Settings do.
pub fn run_default() -> i32 {
    let args: Vec<String> = std::env::args().skip(1).collect();
    #[cfg(feature = "testing")]
    if std::env::var_os("RUST_MAIL_TEST_KEY").is_some() {
        return run(&mail_store::TestKey, &args);
    }
    run(&KeyringKey::new(PROFILE), &args)
}

#[allow(clippy::print_stderr, clippy::print_stdout)] // guard: the CLI's output; MCP's startup failure goes to stderr
fn run(keys: &dyn KeySource, args: &[String]) -> i32 {
    let done = match args.split_first() {
        None => serve(keys),
        Some((command, rest)) if command == "tools" => {
            switch_tools(keys, rest).map(|listed| print!("{listed}"))
        }
        Some(_) => Err(TOOLS_USAGE.into()),
    };
    match done {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("merle-mcp: {error}");
            1
        }
    }
}

fn open_store(keys: &dyn KeySource) -> Result<Store, String> {
    Ok(open_profile(keys, false).map_err(|e| e.to_string())?.store)
}

/// Switches `tools` on or off for an account when `args` say so, and lists, a line per account,
/// its id, address and the tools on.
fn switch_tools(keys: &dyn KeySource, args: &[String]) -> Result<String, String> {
    let mut store = open_store(keys)?;
    let accounts = store.accounts().map_err(|e| e.to_string())?;
    let settings = match args {
        [] => store.settings().map_err(|e| e.to_string())?,
        [switch, account, tools @ ..] if matches!(switch.as_str(), "on" | "off") && !tools.is_empty() => {
            let account = account
                .parse()
                .ok()
                .map(AccountId)
                .filter(|id| accounts.iter().any(|a| a.id == *id))
                .ok_or_else(|| format!("there is no account {account}"))?;
            let tools = tools
                .iter()
                .map(|tool| {
                    AgentTool::from_key(tool).ok_or_else(|| {
                        let known: Vec<&str> = AgentTool::ALL.iter().map(|tool| tool.key()).collect();
                        format!("there is no tool {tool}; the tools are {}", known.join(", "))
                    })
                })
                .collect::<Result<Vec<_>, String>>()?;
            store
                .change_settings(|settings| {
                    for tool in tools {
                        settings.agents.allow_tool(account, tool, switch == "on");
                    }
                })
                .map_err(|e| e.to_string())?
        }
        _ => return Err(TOOLS_USAGE.into()),
    };
    Ok(accounts
        .iter()
        .map(|account| {
            let on: Vec<&str> = AgentTool::ALL
                .iter()
                .filter(|&&tool| {
                    settings
                        .agents
                        .tools
                        .iter()
                        .any(|a| a.account == account.id && a.tool == tool)
                })
                .map(|tool| tool.key())
                .collect();
            format!(
                "{}\t{}\t{}\n",
                account.id.0,
                account.identities.default_identity().email,
                on.join(" ")
            )
        })
        .collect())
}

fn serve(keys: &dyn KeySource) -> Result<(), String> {
    let store = open_store(keys)?;
    let server = MailServer::new(
        store,
        KeyringConnect::new(imap::web_tls(), mail_store::account_credential),
    )
    .following_agent_settings();
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?
        .block_on(serve_stdio(server))
        .map_err(|e| e.to_string())
}

/// Signs in with the account's password, or OAuth refresh token, read from the OS keyring on
/// every connection, so a password the owner changed is the one sent. Only an OAuth grant is
/// kept, by host and username, so its access token serves every connection until it nears
/// expiry. A refused sign-in is remembered, with the secret that was refused, until the keyring
/// holds another, because retrying a refused password risks locking the account.
#[derive(Clone)]
struct KeyringConnect {
    tls: Arc<ClientConfig>,
    credential: fn(&Account) -> mail_store::Result<Credential>,
    grants: Arc<Mutex<HashMap<(String, String), Grant>>>,
    refused: Arc<Mutex<HashMap<AccountId, String>>>,
}

impl KeyringConnect {
    fn new(tls: Arc<ClientConfig>, credential: fn(&Account) -> mail_store::Result<Credential>) -> Self {
        Self {
            tls,
            credential,
            grants: Arc::default(),
            refused: Arc::default(),
        }
    }

    fn credential(&self, account: &Account) -> engine::Result<Credential> {
        let read = (self.credential)(account).map_err(|e| engine::Error::Auth(e.to_string()))?;
        let key = (account.host.clone(), account.username.clone());
        let mut grants = self.grants.lock().unwrap_or_else(PoisonError::into_inner);
        let Credential::OAuth(fresh) = read else {
            grants.remove(&key);
            return Ok(read);
        };
        match grants.get(&key) {
            Some(held) if held.refresh_token() == fresh.refresh_token() => {
                Ok(Credential::OAuth(held.clone()))
            }
            _ => {
                grants.insert(key, fresh.clone());
                Ok(Credential::OAuth(fresh))
            }
        }
    }

    fn refused(&self) -> std::sync::MutexGuard<'_, HashMap<AccountId, String>> {
        self.refused.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Connect for KeyringConnect {
    type Session = imap::Session;

    async fn connect(&self, account: &Account) -> engine::Result<imap::Session> {
        let credential = self.credential(account)?;
        let secret = credential.secret();
        if self.refused().get(&account.id) == Some(&secret) {
            return Err(engine::Error::Auth(
                "the sign-in was refused earlier; fix the password in the app".into(),
            ));
        }
        let signed_in = imap::sign_in(account, &credential, self.tls.clone(), imap::CONNECT_TIMEOUT).await;
        if matches!(signed_in, Err(engine::Error::Auth(_))) {
            self.refused().insert(account.id, secret);
        }
        signed_in
    }
}

#[cfg(test)]
mod tests {
    use engine::{Identities, Identity, TlsMode};

    use super::*;

    fn account(tls: TlsMode) -> Account {
        Account {
            id: AccountId(1),
            name: None,
            protocol: engine::Protocol::Imap,
            host: "imap.example.com".into(),
            port: 143,
            tls,
            username: "ada".into(),
            smtp: engine::SmtpServer::named_like("imap.example.com", "ada"),
            identities: Identities::new(Identity {
                name: None,
                email: "ada@example.com".into(),
                reply_to: None,
                signature: String::new(),
            }),
            oauth: None,
        }
    }

    fn password(password: &str) -> Credential {
        Credential::Password(password.into())
    }

    #[tokio::test]
    async fn keyring_connect_with_a_keyring_that_fails_to_answer_says_so_not_that_no_password_is_saved() {
        let connect = KeyringConnect::new(fixture::tls_config(), |_| {
            Err(mail_store::PasswordError::Read("locked".into()).into())
        });
        let error = connect.connect(&account(TlsMode::Implicit)).await.err();
        assert_eq!(
            error,
            Some(engine::Error::Auth(
                "The keyring didn't read the password: locked".into()
            ))
        );
    }

    #[tokio::test]
    async fn keyring_connect_refuses_accounts_without_implicit_tls() {
        let connect = KeyringConnect::new(imap::web_tls(), |_| Ok(password("secret")));
        for tls in [TlsMode::StartTls, TlsMode::Plain] {
            let error = connect.connect(&account(tls)).await.err();
            assert!(
                matches!(error, Some(engine::Error::Network(_))),
                "{tls:?}: {error:?}"
            );
        }
    }

    #[tokio::test]
    async fn keyring_connect_fails_fast_for_a_secret_that_was_refused() {
        let connect = KeyringConnect::new(imap::web_tls(), |_| Ok(password("old")));
        connect.refused().insert(AccountId(1), "old".into());
        let error = connect.connect(&account(TlsMode::Implicit)).await.err();
        assert!(matches!(error, Some(engine::Error::Auth(_))), "{error:?}");
    }

    fn alice() -> Account {
        Account {
            host: fixture::HOST.into(),
            port: fixture::IMAPS_PORT,
            username: fixture::ALICE.email.into(),
            smtp: engine::SmtpServer::named_like(fixture::HOST, fixture::ALICE.email),
            ..account(TlsMode::Implicit)
        }
    }

    #[tokio::test]
    async fn keyring_connect_without_a_saved_password_is_an_auth_error() {
        let connect = KeyringConnect::new(fixture::tls_config(), |_| {
            Err(mail_store::Error::Key("no password saved".into()))
        });
        let error = connect.connect(&account(TlsMode::Implicit)).await.err();
        assert!(matches!(error, Some(engine::Error::Auth(_))), "{error:?}");
    }

    #[tokio::test]
    async fn keyring_connect_signs_in_with_the_password_it_reads_and_remembers_what_it_refused() {
        if !fixture::start() {
            return;
        }
        fixture::reset();
        let connect = KeyringConnect::new(fixture::tls_config(), |_| Ok(password(fixture::ALICE.password)));
        let mut session = connect
            .connect(&alice())
            .await
            .expect("the saved password signs in");
        assert!(
            !engine::ImapSession::list_mailboxes(&mut session)
                .await
                .unwrap()
                .is_empty()
        );

        let connect = KeyringConnect::new(fixture::tls_config(), |_| Ok(password("wrong")));
        let first = connect.connect(&alice()).await.err();
        assert!(matches!(first, Some(engine::Error::Auth(_))), "{first:?}");
        assert!(connect.refused().contains_key(&alice().id));
    }

    fn oauth(refresh_token: &str) -> Credential {
        let client = engine::oauth::Client {
            authorize_url: "https://login.invalid/authorize".into(),
            token_url: "http://127.0.0.1:1/".into(),
            client_id: "id".into(),
            client_secret: None,
            scope: "mail".into(),
            extra: Vec::new(),
            redirect_host: "127.0.0.1".into(),
        };
        Credential::OAuth(Grant::new(client, refresh_token.into()))
    }

    #[tokio::test]
    async fn keyring_connect_reads_the_password_on_every_connect_and_never_keeps_it() {
        static SAVED: Mutex<String> = Mutex::new(String::new());
        let connect = KeyringConnect::new(imap::web_tls(), |_| {
            Ok(password(&SAVED.lock().unwrap_or_else(PoisonError::into_inner)))
        });
        let mut sent = Vec::new();
        for saved in ["old", "new"] {
            *SAVED.lock().unwrap() = saved.into();
            sent.push(connect.credential(&alice()).unwrap().secret());
        }
        assert_eq!(sent, ["old", "new"]);
        assert!(connect.grants.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn keyring_connect_never_reuses_the_credential_of_the_other_variant() {
        static SAVED: Mutex<Option<Credential>> = Mutex::new(None);
        let connect = KeyringConnect::new(imap::web_tls(), |_| {
            Ok(SAVED.lock().unwrap().clone().expect("a credential is saved"))
        });
        let mut sent = Vec::new();
        for saved in [oauth("r1"), password("p"), oauth("r1"), oauth("r2")] {
            *SAVED.lock().unwrap() = Some(saved);
            let credential = connect.credential(&alice()).unwrap();
            sent.push((matches!(credential, Credential::OAuth(_)), credential.secret()));
        }
        let key = (alice().host, alice().username);
        let kept: Vec<_> = connect.grants.lock().unwrap().keys().cloned().collect();
        assert_eq!(
            (sent, kept),
            (
                vec![
                    (true, "r1".to_owned()),
                    (false, "p".to_owned()),
                    (true, "r1".to_owned()),
                    (true, "r2".to_owned())
                ],
                vec![key]
            )
        );
    }

    #[tokio::test]
    async fn keyring_connect_keeps_the_grant_while_the_refresh_token_is_the_same() {
        let connect = KeyringConnect::new(imap::web_tls(), |_| Ok(oauth("r1")));
        let (Credential::OAuth(first), Credential::OAuth(second)) = (
            connect.credential(&alice()).unwrap(),
            connect.credential(&alice()).unwrap(),
        ) else {
            panic!("both are OAuth");
        };
        let held = connect.grants.lock().unwrap().len();
        assert_eq!(held, 1);
        first.refused();
        assert_eq!(second.refresh_token(), "r1");
    }

    #[tokio::test]
    async fn keyring_connect_signs_in_with_a_changed_password_and_never_the_old_one() {
        if !fixture::start() {
            return;
        }
        fixture::reset();
        static SAVED: Mutex<String> = Mutex::new(String::new());
        let connect = KeyringConnect::new(fixture::tls_config(), |_| {
            Ok(password(&SAVED.lock().unwrap_or_else(PoisonError::into_inner)))
        });
        let mut outcomes = Vec::new();
        for saved in [
            fixture::ALICE.password,
            "changed",
            "changed",
            fixture::ALICE.password,
        ] {
            *SAVED.lock().unwrap() = saved.into();
            outcomes.push(match connect.connect(&alice()).await {
                Ok(_) => "signed in".to_owned(),
                Err(engine::Error::Auth(message)) => message,
                Err(other) => format!("{other:?}"),
            });
        }
        assert_eq!(outcomes[0], "signed in");
        assert!(!outcomes[1].contains("earlier"), "{outcomes:?}");
        assert!(outcomes[2].contains("refused earlier"), "{outcomes:?}");
        assert_eq!(outcomes[3], "signed in");
    }
}
