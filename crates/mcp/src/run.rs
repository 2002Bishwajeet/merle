use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use engine::oauth::Grant;
use engine::{Account, AccountId, Connect, Credential, Provider, Secret};
use mail_store::{Backend, OpenedProfile, open_profile, profile_directory};
use rustls::ClientConfig;

use crate::{MailServer, serve_stdio};

/// `merle-mcp`: serves MCP over stdio against the app's store, with its key from the OS
/// keyring, until stdin closes. It takes no arguments but `--version`: agents run it, and one with a
/// shell must not switch on what the user left off in the app's Settings (ADR-0008).
pub fn run_default() -> i32 {
    #[allow(clippy::print_stdout)] // guard: `--version` answers on stdout, and no MCP follows
    if std::env::args_os().skip(1).eq(["--version"]) {
        println!("merle-mcp {}", env!("CARGO_PKG_VERSION"));
        return 0;
    }
    if let Some(profile) = profile_directory() {
        mail_service::diagnostics::start("merle-mcp", &profile);
    }
    let arguments = std::env::args_os().len() > 1;
    #[cfg(feature = "testing")]
    if let Ok(mail) = std::env::var("RUST_MAIL_TEST_CRASH") {
        panic!("can't read {mail}");
    }
    #[cfg(feature = "testing")]
    if std::env::var_os("RUST_MAIL_TEST_KEY").is_some() {
        return run(Backend::Test, arguments);
    }
    run(Backend::Keyring, arguments)
}

#[allow(clippy::print_stderr)] // guard: stdout carries MCP, so a startup failure goes to stderr
fn run(backend: Backend, arguments: bool) -> i32 {
    let done = if arguments {
        Err("it takes no arguments. Switch agents' tools in the app's Settings, Agents.".to_owned())
    } else {
        serve(backend)
    };
    match done {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("merle-mcp: {error}");
            1
        }
    }
}

fn serve(backend: Backend) -> Result<(), String> {
    let (OpenedProfile { store, .. }, passwords) =
        open_profile(profile_directory(), backend, false).map_err(|e| e.to_string())?;
    let server = MailServer::new(
        store,
        KeyringConnect::new(imap::web_tls(), move |account| {
            let client = account.oauth.and_then(Provider::client);
            mail_store::account_credential(passwords.clone()?, account, client)
        }),
    );
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?
        .block_on(serve_stdio(server))
        .map_err(|e| e.to_string())
}

type ReadCredential = dyn Fn(&Account) -> mail_store::Result<Credential> + Send + Sync;

/// Signs in with the account's password, or OAuth refresh token, read from where
/// they are kept on every connection, so a password the owner changed is the one sent. Only an OAuth grant is
/// kept, by host and username, so its access token serves every connection until it nears
/// expiry. A refused sign-in is remembered, with the secret that was refused, until the keyring
/// holds another, because retrying a refused password risks locking the account.
#[derive(Clone)]
pub struct KeyringConnect {
    tls: Arc<ClientConfig>,
    credential: Arc<ReadCredential>,
    grants: Arc<Mutex<HashMap<(String, String), Grant>>>,
    refused: Arc<Mutex<HashMap<AccountId, Secret>>>,
}

impl KeyringConnect {
    pub fn new(
        tls: Arc<ClientConfig>,
        credential: impl Fn(&Account) -> mail_store::Result<Credential> + Send + Sync + 'static,
    ) -> Self {
        Self {
            tls,
            credential: Arc::new(credential),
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

    fn refused(&self) -> std::sync::MutexGuard<'_, HashMap<AccountId, Secret>> {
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

    fn oauth(refresh_token: &str) -> Credential {
        let client = engine::oauth::Client {
            authorize_url: "https://login.invalid/authorize".into(),
            token_url: "http://127.0.0.1:1/".into(),
            device_url: None,
            client_id: "id".into(),
            client_secret: None,
            scope: "mail".into(),
            profile_scope: None,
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
            sent.push(connect.credential(&alice()).unwrap().secret().expose().to_owned());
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
            sent.push((
                matches!(credential, Credential::OAuth(_)),
                credential.secret().expose().to_owned(),
            ));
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
        assert_eq!(second.refresh_token().expose(), "r1");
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
