//! The endpoints where agents reach their mail (docs/SECURITY-SERVER.md). They have threads of their own, so that
//! nothing a request does holds up the sync, and a crash in one request ends only that request.

use std::fmt;
use std::io;
use std::num::NonZeroU16;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::SystemTime;

use mail_mcp::{Documents, HttpEndpoint, KeyringConnect, MailServer};
use mail_store::{Passwords, PublicEndpoint, Store, TokenKey, account_credential};
use rustls::ClientConfig;
use tokio::sync::oneshot;

const THREAD: &str = "merle-mcp";
const WORKERS: usize = 2;

#[derive(Debug, thiserror::Error)]
pub(crate) enum Failed {
    #[error(transparent)]
    Store(#[from] mail_store::Error),
    #[error("127.0.0.1:{0} can't be opened: {1}")]
    Port(NonZeroU16, io::Error),
}

/// Who an endpoint is for, and where it is.
#[derive(Clone)]
pub(crate) enum Place {
    /// Agents on this machine.
    Local(NonZeroU16),
    /// Agents elsewhere, who come through a gateway.
    Public(PublicEndpoint),
}

impl fmt::Display for Place {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Place::Local(port) => write!(f, "http://127.0.0.1:{port}/mcp"),
            Place::Public(PublicEndpoint { port, host, .. }) => {
                write!(f, "https://{host}/mcp, through the gateway to port {port}")
            }
        }
    }
}

impl Place {
    const fn port(&self) -> NonZeroU16 {
        match self {
            Place::Local(port) | Place::Public(PublicEndpoint { port, .. }) => *port,
        }
    }

    /// Whether anyone could use an endpoint here (AUTH-1): with a token or, for agents elsewhere, once the owner
    /// can sign in to give them one.
    pub(crate) fn is_wanted(&self, store: &Store) -> mail_store::Result<bool> {
        let now = SystemTime::now();
        let is_local = matches!(self, Place::Local(_));
        let grants = store.grants(now)?;
        let is_granted = grants.iter().any(|grant| grant.client.is_none() == is_local);
        Ok(is_granted || !is_local && (store.awaits_passkey(now)? || !store.passkeys()?.is_empty()))
    }

    async fn open(
        &self,
        server: MailServer<KeyringConnect>,
        key: TokenKey,
    ) -> io::Result<HttpEndpoint<KeyringConnect>> {
        match self {
            Place::Local(port) => HttpEndpoint::bind(server, key, *port).await,
            Place::Public(public) => HttpEndpoint::bind_public(server, key, public, documents()).await,
        }
    }
}

/// How remote agents' own documents are read.
#[cfg(not(feature = "testing"))]
fn documents() -> Documents {
    Documents::default()
}

/// As without the feature, or from this machine too when `MERLE_TEST_ANY_CERTIFICATE` is set.
#[cfg(feature = "testing")]
fn documents() -> Documents {
    match std::env::var_os("MERLE_TEST_ANY_CERTIFICATE") {
        Some(_) => Documents::from_this_machine_too(),
        None => Documents::default(),
    }
}

/// The mail in `store`, for every endpoint.
pub(crate) fn mail_server(
    store: Store,
    passwords: Passwords,
    tls: Arc<ClientConfig>,
) -> MailServer<KeyringConnect> {
    let connect = KeyringConnect::new(tls, move |account| {
        #[cfg(feature = "testing")]
        if std::env::var_os("MERLE_TEST_CRASH_CALL").is_some() {
            panic!("crashed signing in to {account:?}");
        }
        account_credential(passwords.clone(), account)
    });
    MailServer::new(store, connect)
}

/// A running endpoint. It stops when this is dropped.
pub(crate) struct Endpoint {
    _stop: oneshot::Sender<()>,
    thread: JoinHandle<()>,
}

impl Endpoint {
    pub(crate) fn start(
        server: MailServer<KeyringConnect>,
        key: TokenKey,
        place: Place,
    ) -> Result<Endpoint, Failed> {
        let port = place.port();
        let failed = |error| Failed::Port(port, error);
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(WORKERS)
            .thread_name(THREAD)
            .enable_all()
            .build()
            .map_err(failed)?;
        let (opened, open) = std::sync::mpsc::channel();
        let (stop, stopped) = oneshot::channel();
        let thread = std::thread::Builder::new()
            .name(THREAD.to_owned())
            .spawn(move || {
                runtime.block_on(async {
                    let endpoint = match place.open(server, key).await {
                        Ok(endpoint) => endpoint,
                        Err(error) => return drop(opened.send(Err(error))),
                    };
                    opened.send(Ok(())).ok();
                    let stopped = async { drop(stopped.await) };
                    endpoint.serve(stopped).await;
                });
                runtime.shutdown_background();
            })
            .map_err(failed)?;
        open.recv()
            .unwrap_or_else(|_| Err(io::ErrorKind::BrokenPipe.into()))
            .map_err(failed)?;
        Ok(Endpoint { _stop: stop, thread })
    }

    pub(crate) fn is_running(&self) -> bool {
        !self.thread.is_finished()
    }
}

/// Whether the current thread answers agents, where a crash ends one request and not the server (REQ-13).
pub(crate) fn answers_agents() -> bool {
    std::thread::current().name() == Some(THREAD)
}
