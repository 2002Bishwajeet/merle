use std::cell::Cell;
use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use futures_util::Stream;
use rmcp::model::{ClientJsonRpcMessage, ServerJsonRpcMessage};
use rmcp::transport::common::server_side_http::ServerSseMessage;
use rmcp::transport::streamable_http_server::session::local::{
    LocalSessionManager, LocalSessionManagerError,
};
use rmcp::transport::streamable_http_server::session::{SessionId, SessionManager};

const SESSIONS_MAX: usize = 32;

tokio::task_local! {
    /// Who sent the request that runs in this task.
    pub(super) static CALLER: Caller;
}

pub(super) struct Caller {
    grant: u64,
    no_session_left: Cell<bool>,
}

impl Caller {
    pub(super) fn new(grant: u64) -> Caller {
        Caller {
            grant,
            no_session_left: Cell::new(false),
        }
    }

    pub(super) fn found_no_session_left(&self) -> bool {
        self.no_session_left.get()
    }
}

#[derive(Debug, thiserror::Error)]
pub(super) enum Error {
    #[error("there are {SESSIONS_MAX} sessions")]
    NoSessionLeft,
    #[error("there is no such session")]
    NotTheirs,
    #[error(transparent)]
    Session(#[from] LocalSessionManagerError),
}

/// rmcp's sessions, at most [`SESSIONS_MAX`] of them, each only for the grant that opened it (REQ-12). An id
/// proves nothing: a request with one needs its token too.
pub(super) struct Sessions {
    sessions: LocalSessionManager,
    grants: Mutex<HashMap<SessionId, u64>>,
    /// Held while a session is made, so that two at once don't both take the last place.
    opening: tokio::sync::Mutex<()>,
}

impl Sessions {
    /// Sessions that end once idle for `idle`, and keep nothing of an answer that was sent.
    pub(super) fn new(idle: Duration) -> Sessions {
        let mut sessions = LocalSessionManager::default();
        sessions.session_config.keep_alive = Some(idle);
        sessions.session_config.completed_cache_ttl = Duration::ZERO;
        Sessions {
            sessions,
            grants: Mutex::default(),
            opening: tokio::sync::Mutex::default(),
        }
    }

    fn grants(&self) -> MutexGuard<'_, HashMap<SessionId, u64>> {
        self.grants.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn count(&self) -> usize {
        self.grants().len()
    }

    /// Ends the sessions of every grant that is not in `live`.
    pub(super) async fn keep(&self, live: &[u64]) {
        let revoked: Vec<SessionId> = self
            .grants()
            .iter()
            .filter(|(_, grant)| !live.contains(grant))
            .map(|(id, _)| id.clone())
            .collect();
        for id in revoked {
            if let Err(error) = self.close_session(&id).await {
                log::warn!("the session of a revoked token didn't end cleanly: {error}");
            }
        }
    }

    fn is_the_callers(&self, id: &SessionId) -> bool {
        CALLER
            .try_with(|caller| self.grants().get(id) == Some(&caller.grant))
            .unwrap_or(false)
    }

    fn the_callers(&self, id: &SessionId) -> Result<&LocalSessionManager, Error> {
        self.is_the_callers(id)
            .then_some(&self.sessions)
            .ok_or(Error::NotTheirs)
    }
}

impl SessionManager for Sessions {
    type Error = Error;
    type Transport = <LocalSessionManager as SessionManager>::Transport;

    async fn create_session(&self) -> Result<(SessionId, Self::Transport), Error> {
        let _opening = self.opening.lock().await;
        let grant = CALLER
            .try_with(|caller| {
                let left = self.count() < SESSIONS_MAX;
                caller.no_session_left.set(!left);
                left.then_some(caller.grant)
            })
            .map_err(|_| Error::NotTheirs)?
            .ok_or(Error::NoSessionLeft)?;
        let (id, transport) = self.sessions.create_session().await?;
        self.grants().insert(id.clone(), grant);
        Ok((id, transport))
    }

    async fn initialize_session(
        &self,
        id: &SessionId,
        message: ClientJsonRpcMessage,
    ) -> Result<ServerJsonRpcMessage, Error> {
        Ok(self.the_callers(id)?.initialize_session(id, message).await?)
    }

    async fn has_session(&self, id: &SessionId) -> Result<bool, Error> {
        Ok(self.is_the_callers(id) && self.sessions.has_session(id).await?)
    }

    /// rmcp calls this also when a session ends on its own, where nobody sent a request. For a request it asks
    /// [`has_session`](SessionManager::has_session) first.
    async fn close_session(&self, id: &SessionId) -> Result<(), Error> {
        self.grants().remove(id);
        Ok(self.sessions.close_session(id).await?)
    }

    async fn create_stream(
        &self,
        id: &SessionId,
        message: ClientJsonRpcMessage,
    ) -> Result<impl Stream<Item = ServerSseMessage> + Send + Sync + 'static, Error> {
        Ok(self.the_callers(id)?.create_stream(id, message).await?)
    }

    async fn accept_message(&self, id: &SessionId, message: ClientJsonRpcMessage) -> Result<(), Error> {
        Ok(self.the_callers(id)?.accept_message(id, message).await?)
    }

    async fn create_standalone_stream(
        &self,
        id: &SessionId,
    ) -> Result<impl Stream<Item = ServerSseMessage> + Send + Sync + 'static, Error> {
        Ok(self.the_callers(id)?.create_standalone_stream(id).await?)
    }

    async fn resume(
        &self,
        id: &SessionId,
        last_event_id: String,
    ) -> Result<impl Stream<Item = ServerSseMessage> + Send + Sync + 'static, Error> {
        Ok(self.the_callers(id)?.resume(id, last_event_id).await?)
    }
}
