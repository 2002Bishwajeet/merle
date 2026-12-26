//! The endpoint where agents on this machine reach their mail (docs/SECURITY-SERVER.md). It has threads of its
//! own, so that nothing a request does holds up the sync, and a crash in one request ends only that request.

use std::io;
use std::num::NonZeroU16;
use std::sync::Arc;
use std::thread::JoinHandle;

use mail_mcp::{HttpEndpoint, KeyringConnect, MailServer};
use mail_store::{Passwords, Store, account_credential};
use rustls::ClientConfig;
use tokio::sync::oneshot;

use crate::oauth;

const THREAD: &str = "merle-mcp";
const WORKERS: usize = 2;

#[derive(Debug, thiserror::Error)]
pub(crate) enum Failed {
    #[error(transparent)]
    Store(#[from] mail_store::Error),
    #[error("127.0.0.1:{0} can't be opened: {1}")]
    Port(NonZeroU16, io::Error),
}

/// The running endpoint. It stops when this is dropped.
pub(crate) struct Endpoint {
    _stop: oneshot::Sender<()>,
    thread: JoinHandle<()>,
}

impl Endpoint {
    pub(crate) fn start(
        store: Store,
        passwords: Passwords,
        tls: Arc<ClientConfig>,
        port: NonZeroU16,
    ) -> Result<Endpoint, Failed> {
        let key = passwords.token_key()?;
        let connect = KeyringConnect::new(tls, move |account| {
            #[cfg(feature = "testing")]
            if std::env::var_os("MERLE_TEST_CRASH_CALL").is_some() {
                panic!("crashed signing in to {account:?}");
            }
            account_credential(passwords.clone(), account, account.oauth.and_then(oauth::client))
        });
        let server = MailServer::new(store, connect);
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
                    let endpoint = match HttpEndpoint::bind(server, key, port).await {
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
