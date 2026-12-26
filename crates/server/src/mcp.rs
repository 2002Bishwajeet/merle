//! The endpoint where agents on this machine reach their mail (docs/SECURITY-SERVER.md). It has threads of its
//! own, so that nothing a request does holds up the sync, and a crash in one request ends only that request.

use std::io;
use std::num::NonZeroU16;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread::JoinHandle;
use std::time::Duration;

use mail_mcp::{HttpEndpoint, KeyringConnect, MailServer};
use mail_store::{Passwords, Store, account_credential};
use rustls::ClientConfig;
use tokio::sync::oneshot;

use crate::oauth;

const THREAD: &str = "merle-mcp";
const WORKERS: usize = 2;
/// How long requests that still run have to end once the endpoint closes.
const STOP: Duration = Duration::from_secs(1);

#[derive(Debug, thiserror::Error)]
pub(crate) enum Failed {
    #[error(transparent)]
    Store(#[from] mail_store::Error),
    #[error("127.0.0.1:{0} can't be opened: {1}")]
    Port(NonZeroU16, io::Error),
}

/// The running endpoint. Dropping it closes it and waits until it has let go of its store: SQLCipher is torn
/// down when the program ends, and a thread that still uses it then crashes the program.
pub(crate) struct Endpoint {
    stop: Option<oneshot::Sender<()>>,
    /// Disconnected when the thread is done.
    running: Receiver<()>,
    thread: Option<JoinHandle<()>>,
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
        let (opened, open) = channel();
        let (runs, running): (Sender<()>, _) = channel();
        let (stop, stopped) = oneshot::channel();
        let thread = std::thread::Builder::new()
            .name(THREAD.to_owned())
            .spawn(move || {
                let _runs = runs;
                runtime.block_on(async {
                    let endpoint = match HttpEndpoint::bind(server, key, port).await {
                        Ok(endpoint) => endpoint,
                        Err(error) => return drop(opened.send(Err(error))),
                    };
                    opened.send(Ok(())).ok();
                    let stopped = async { drop(stopped.await) };
                    endpoint.serve(stopped).await;
                });
                runtime.shutdown_timeout(STOP);
            })
            .map_err(failed)?;
        open.recv()
            .unwrap_or_else(|_| Err(io::ErrorKind::BrokenPipe.into()))
            .map_err(failed)?;
        Ok(Endpoint {
            stop: Some(stop),
            running,
            thread: Some(thread),
        })
    }

    pub(crate) fn is_running(&self) -> bool {
        self.thread.as_ref().is_some_and(|thread| !thread.is_finished())
    }
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        self.stop = None;
        match self.running.recv_timeout(2 * STOP) {
            Err(RecvTimeoutError::Timeout) => {
                log::warn!("the endpoint for agents didn't stop in time and is cut off");
            }
            Ok(()) | Err(RecvTimeoutError::Disconnected) => {
                if let Some(thread) = self.thread.take() {
                    thread.join().ok();
                }
            }
        }
    }
}

/// Whether the current thread answers agents, where a crash ends one request and not the server (REQ-13).
pub(crate) fn answers_agents() -> bool {
    std::thread::current().name() == Some(THREAD)
}

#[cfg(test)]
mod tests {
    use std::net::{Ipv4Addr, TcpListener, TcpStream};

    use mail_store::{give_root_key, open_server_profile};

    use super::*;

    #[test]
    fn a_closed_endpoint_holds_nothing_any_more() {
        let home = tempfile::tempdir().unwrap();
        let credentials = home.path().join("credentials");
        std::fs::create_dir(&credentials).unwrap();
        give_root_key(&credentials, [7; 32]);
        for _ in 0..20 {
            let (opened, passwords) =
                open_server_profile(&home.path().join("profile"), &credentials).unwrap();
            let free = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            let port = free.local_addr().unwrap().port();
            drop(free);
            let tls = imap::web_tls();
            let held = Arc::downgrade(&tls);
            let port = NonZeroU16::new(port).unwrap();
            let endpoint = Endpoint::start(opened.store, passwords.unwrap(), tls, port).unwrap();
            let client = TcpStream::connect((Ipv4Addr::LOCALHOST, port.get())).unwrap();
            drop(endpoint);
            assert_eq!(held.strong_count(), 0);
            drop(client);
        }
    }
}
