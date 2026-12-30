//! An account's server: signing in to it, one sync that ends once the phone is in step, and the email a
//! reader opens before its text is here. The app keeps the password, in the Keychain or under the Keystore,
//! and hands it over with each call.

use std::net::ToSocketAddrs;
use std::sync::Arc;
use std::time::Duration;

use engine::{
    Account, AccountId, Credential, Error, Identities, Identity, MessageId, Protocol, SmtpServer, SyncEvent,
    TlsMode, fetch_body_up_to,
};
use mail_service::{Login, Report, SmtpLogin, Status, Worker, runtime};
use mail_store::Store;
use rustls::ClientConfig;
use tokio::sync::mpsc::unbounded_channel;

use crate::servers::offline;
use crate::{MailError, MailStore};

/// How long a sync that is in step waits for mail still being filed, or an answer to that, before it ends.
const QUIET: Duration = Duration::from_secs(1);
/// The largest signed or encrypted email downloaded: those come whole, with their attachments.
pub(crate) const WHOLE_MESSAGE_MAX: u64 = 25 * 1024 * 1024;

/// Where an account gets and sends its mail.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Servers {
    /// Spoken to over TLS from the start, usually on port 993.
    pub imap_host: String,
    pub imap_port: u16,
    pub username: String,
    pub smtp_host: String,
    pub smtp_port: u16,
    /// Turns to TLS after connecting, rather than from the start. It never goes without.
    pub smtp_starttls: bool,
    pub smtp_username: String,
}

#[uniffi::export]
impl MailStore {
    /// Signs in to both servers with `password`, then keeps the account and gives its id. One that signs in to
    /// the same server as the same user is replaced.
    pub fn add_account(&self, email: &str, password: &str, servers: Servers) -> Result<u64, MailError> {
        let mut account = account(email, servers);
        check(&account, password)?;
        let mut store = self.lock();
        if let Some(there) = store
            .accounts()?
            .into_iter()
            .find(|there| there.same_login(&account))
        {
            account.id = there.id;
            account.identities = there.identities;
            store.save_account(&account)?;
            return Ok(account.id.0);
        }
        Ok(store.add_account(&account)?.0)
    }

    /// Signs in to both servers of `account` again, with a new password for the app to keep.
    pub fn sign_in_again(&self, account: u64, password: &str) -> Result<(), MailError> {
        check(&self.account(AccountId(account))?, password)
    }

    /// Brings `account` in step with its server and ends: what was done on the phone goes there first, then
    /// new mail and older mail come here. One that is cut short goes on where it was the next time.
    pub fn sync(&self, account: u64, password: &str) -> Result<(), MailError> {
        let account = self.account(AccountId(account))?;
        self.wake_snoozed()?;
        let (host, port) = (account.host.clone(), account.port);
        let smtp = trusted(&account.smtp.host).1;
        let runtime = runtime();
        let (sender, mut reports) = unbounded_channel();
        let worker = Worker::start(
            &runtime,
            login(&account, password),
            smtp,
            self.place.clone(),
            sender,
        );
        let ended = runtime.block_on(async {
            let mut in_step = false;
            loop {
                let report = match in_step {
                    true => tokio::time::timeout(QUIET, reports.recv()).await.ok().flatten(),
                    false => reports.recv().await,
                };
                match report {
                    None => return Ok(()),
                    Some(Report::Sync(_, SyncEvent::Watching)) => in_step = true,
                    Some(Report::Sync(_, SyncEvent::Retrying { error, .. })) => {
                        return Err(explain(&error, &host, port));
                    }
                    Some(Report::Stopped(_, Status::LoginRefused)) => {
                        return Err(MailError::SignInRefused { host });
                    }
                    Some(Report::Stopped(_, Status::Stopped(why))) => {
                        return Err(MailError::Server {
                            host,
                            reason: why.to_string(),
                        });
                    }
                    Some(_) => {}
                }
            }
        });
        runtime.block_on(worker.stop());
        ended
    }

    /// Downloads the text of an email that isn't here yet, so that it can be opened. `password` is what the app has
    /// kept, if it still does.
    pub fn download(&self, message: u64, password: Option<String>) -> Result<(), MailError> {
        let message = MessageId(message);
        let mailbox = self.lock().message(message)?.ok_or(MailError::Gone)?.mailbox;
        let (id, _) = crate::place_of(&self.lock(), mailbox)?.ok_or(MailError::Gone)?;
        let (account, login) = self.login(id, password)?;
        // A connection of its own, so the list can go on reading.
        let mut store = Store::open(&self.place.0, &self.place.1)?;
        let fetching = async {
            let mut imap = login.connect().await?;
            fetch_body_up_to(&mut imap, &mut store, message, WHOLE_MESSAGE_MAX).await
        };
        match runtime().block_on(fetching) {
            Ok(_) => Ok(()),
            Err(error) => Err(not_fetched(&error, &account)),
        }
    }
}

impl MailStore {
    pub(crate) fn account(&self, id: AccountId) -> Result<Account, MailError> {
        let mut accounts = self.lock().accounts()?.into_iter();
        accounts.find(|account| account.id == id).ok_or(MailError::Gone)
    }

    /// An account and how to sign in to it, with the password the app still has.
    pub(crate) fn login(
        &self,
        id: AccountId,
        password: Option<String>,
    ) -> Result<(Account, Login), MailError> {
        let account = self.account(id)?;
        let Some(password) = password else {
            return Err(MailError::NoPassword {
                email: account.identities.default_identity().email,
            });
        };
        let login = login(&account, &password);
        Ok((account, login))
    }
}

/// Why something of an email of `account` didn't download.
pub(crate) fn not_fetched(error: &Error, account: &Account) -> MailError {
    match error {
        Error::Gone | Error::NotFound(_) => MailError::Gone,
        error => explain(error, &account.host, account.port),
    }
}

fn account(email: &str, servers: Servers) -> Account {
    Account {
        id: AccountId(0),
        name: None,
        protocol: Protocol::Imap,
        host: servers.imap_host,
        port: servers.imap_port,
        tls: TlsMode::Implicit,
        username: servers.username,
        smtp: SmtpServer {
            host: servers.smtp_host,
            port: servers.smtp_port,
            tls: match servers.smtp_starttls {
                true => TlsMode::StartTls,
                false => TlsMode::Implicit,
            },
            username: servers.smtp_username,
        },
        identities: Identities::new(Identity {
            name: None,
            email: email.to_owned(),
            reply_to: None,
            signature: String::new(),
        }),
        oauth: None,
    }
}

/// Whether both servers of `account` take `password`.
fn check(account: &Account, password: &str) -> Result<(), MailError> {
    let login = login(account, password);
    let SmtpServer { host, port, .. } = &account.smtp;
    runtime().block_on(async {
        login
            .check()
            .await
            .map_err(|error| explain(&error, &account.host, account.port))?;
        login
            .check_smtp(trusted(host).1)
            .await
            .map_err(|error| explain(&error, host, *port))
    })
}

fn login(account: &Account, password: &str) -> Login {
    Login::new(
        account,
        Credential::Password(password.into()),
        trusted(&account.host).0,
    )
}

/// The certificates `host` is checked against, and how mail is submitted to it.
pub(crate) fn trusted(host: &str) -> (Arc<ClientConfig>, SmtpLogin) {
    // The test server on this machine signs its own; builds without `sample` don't have this.
    #[cfg(feature = "sample")]
    if host == fixture::HOST {
        return (fixture::tls_config(), mail_smtp::Smtp::accepting_any_certificate);
    }
    #[cfg(not(feature = "sample"))]
    let _ = host;
    (imap::web_tls(), mail_smtp::Smtp::new)
}

pub(crate) fn explain(error: &Error, host: &str, port: u16) -> MailError {
    let host = host.to_owned();
    match error {
        Error::Auth(_) => MailError::SignInRefused { host },
        Error::Network(_) if (&*host, port).to_socket_addrs().is_err() && offline() => MailError::Offline,
        Error::Network(_) => MailError::Unreachable { host, port },
        Error::Certificate(_) => MailError::Untrusted { host },
        Error::TooLarge => MailError::TooLarge,
        other => MailError::Server {
            host,
            reason: other.to_string(),
        },
    }
}
