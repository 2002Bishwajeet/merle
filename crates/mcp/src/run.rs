use std::collections::HashSet;
use std::sync::{Arc, Mutex, PoisonError};

use engine::{Account, AccountId, TlsMode};
use mail_store::{KeySource, KeyringKey, PROFILE, PasswordError, Passwords, open_profile};
use rustls::ClientConfig;

use crate::{Connect, MailServer, serve_stdio};

/// `merle-mcp`: serves MCP over stdio against the app's store, with its key from the OS
/// keyring, until stdin closes.
pub fn run_default() -> i32 {
    #[cfg(feature = "testing")]
    if std::env::var_os("RUST_MAIL_TEST_KEY").is_some() {
        return run(&mail_store::TestKey);
    }
    run(&KeyringKey::new(PROFILE))
}

#[allow(clippy::print_stderr)] // guard: stdout carries MCP, so a startup failure goes to stderr
fn run(keys: &dyn KeySource) -> i32 {
    match serve(keys) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("merle-mcp: {error}");
            1
        }
    }
}

fn serve(keys: &dyn KeySource) -> Result<(), String> {
    let store = open_profile(keys, false).map_err(|e| e.to_string())?.store;
    let server = MailServer::new(store, KeyringConnect::new(imap::web_tls(), system_password))
        .following_agent_settings();
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?
        .block_on(serve_stdio(server))
        .map_err(|e| e.to_string())
}

fn system_password(account: &Account) -> Result<Option<String>, PasswordError> {
    Passwords::system()?.get(&account.host, &account.username)
}

/// Signs in with the account's password from the OS keyring. A refused sign-in is remembered
/// until the process exits, because retrying a refused password risks locking the account.
#[derive(Clone)]
struct KeyringConnect {
    tls: Arc<ClientConfig>,
    password: fn(&Account) -> Result<Option<String>, PasswordError>,
    refused: Arc<Mutex<HashSet<AccountId>>>,
}

impl KeyringConnect {
    fn new(tls: Arc<ClientConfig>, password: fn(&Account) -> Result<Option<String>, PasswordError>) -> Self {
        Self {
            tls,
            password,
            refused: Arc::default(),
        }
    }

    fn refused(&self) -> std::sync::MutexGuard<'_, HashSet<AccountId>> {
        self.refused.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Connect for KeyringConnect {
    type Session = imap::Session;

    async fn connect(&self, account: &Account) -> engine::Result<imap::Session> {
        if account.tls != TlsMode::Implicit {
            return Err(engine::Error::Network(
                "only IMAP over TLS (port 993) is supported".into(),
            ));
        }
        if self.refused().contains(&account.id) {
            return Err(engine::Error::Auth(
                "the sign-in was refused earlier; fix the password in the app and restart".into(),
            ));
        }
        let password = (self.password)(account)
            .map_err(|e| engine::Error::Auth(e.to_string()))?
            .ok_or_else(|| engine::Error::Auth(format!("no password saved for account {}", account.id.0)))?;
        let mut session = imap::Session::connect(&account.host, account.port, self.tls.clone()).await?;
        let signed_in = engine::ImapSession::login(&mut session, &account.username, &password).await;
        if matches!(signed_in, Err(engine::Error::Auth(_))) {
            self.refused().insert(account.id);
        }
        signed_in?;
        Ok(session)
    }
}

#[cfg(test)]
mod tests {
    use engine::{Identities, Identity};

    use super::*;

    fn account(tls: TlsMode) -> Account {
        Account {
            id: AccountId(1),
            name: None,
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
        }
    }

    #[tokio::test]
    async fn keyring_connect_refuses_accounts_without_implicit_tls() {
        let connect = KeyringConnect::new(imap::web_tls(), system_password);
        for tls in [TlsMode::StartTls, TlsMode::Plain] {
            let error = connect.connect(&account(tls)).await.err();
            assert!(
                matches!(error, Some(engine::Error::Network(_))),
                "{tls:?}: {error:?}"
            );
        }
    }

    #[tokio::test]
    async fn keyring_connect_fails_fast_for_an_account_whose_sign_in_was_refused() {
        let connect = KeyringConnect::new(imap::web_tls(), system_password);
        connect.refused().insert(AccountId(1));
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
        let connect = KeyringConnect::new(fixture::tls_config(), |_| Ok(None));
        let error = connect.connect(&account(TlsMode::Implicit)).await.err();
        assert_eq!(
            error,
            Some(engine::Error::Auth("no password saved for account 1".into()))
        );
    }

    #[tokio::test]
    async fn keyring_connect_with_a_keyring_that_fails_to_answer_is_an_auth_error_saying_so() {
        let connect = KeyringConnect::new(fixture::tls_config(), |_| {
            Err(PasswordError::Read("locked".into()))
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
    async fn keyring_connect_signs_in_with_the_password_it_reads_and_remembers_a_refusal() {
        if !fixture::start() {
            return;
        }
        fixture::reset();
        let connect = KeyringConnect::new(fixture::tls_config(), |_| {
            Ok(Some(fixture::ALICE.password.into()))
        });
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

        let connect = KeyringConnect::new(fixture::tls_config(), |_| Ok(Some("wrong".into())));
        let first = connect.connect(&alice()).await.err();
        assert!(matches!(first, Some(engine::Error::Auth(_))), "{first:?}");
        assert!(connect.refused().contains(&alice().id));
    }
}
