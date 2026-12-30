use std::time::Duration;

/// Engine errors. Messages are owned strings so the enum crosses FFI unchanged (ADR-0005).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("network error: {0}")]
    Network(String),
    /// The server's certificate didn't pass the check, so nothing was sent to it.
    #[error("certificate refused: {0}")]
    Certificate(String),
    #[error("authentication failed: {0}")]
    Auth(String),
    /// The server asked to be left alone for a while: for `wait` when it named how long.
    #[error("server busy: {reason}")]
    Busy { reason: String, wait: Option<Duration> },
    /// The server turned the connection away because the account has too many open.
    #[error("too many connections: {0}")]
    TooManyConnections(String),
    #[error("protocol error: {0}")]
    Protocol(String),
    #[error("not found: {0}")]
    NotFound(String),
    /// The message was deleted on the server, and is now removed from the store too.
    #[error("the message was deleted on the server")]
    Gone,
    /// The server is up but turned this away for now (an RFC 5321 4yz reply, a tagged NO to an
    /// IMAP FETCH, or one with a code such as `OVERQUOTA` or `INUSE`); a later attempt may succeed.
    #[error("deferred: {0}")]
    Deferred(String),
    /// The server refused the message or one of its addresses for good; retrying won't help.
    #[error("rejected: {0}")]
    Rejected(String),
    /// The connection or the server's answer was lost after the whole message went to the SMTP
    /// server, so it may have been sent: sending it again could send it twice.
    #[error("may have been sent: {0}")]
    Uncertain(String),
    /// The server renumbered the mailbox; every cached UID in it is void (RFC 9051 §2.3.1.1).
    #[error("UIDVALIDITY of {mailbox} changed")]
    UidValidityChanged { mailbox: String },
    /// The message is larger than the caller was willing to fetch whole.
    #[error("the message is too large to fetch")]
    TooLarge,
    /// The local store failed to read or write.
    #[error("store: {0}")]
    Store(String),
}

impl Error {
    /// What went wrong, for a log: without the text, which can be the server's own and hold a password
    /// it repeats, or mail.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Network(_) => "the server can't be reached",
            Self::Certificate(_) => "the server's certificate is refused",
            Self::Auth(_) => "the server refused the sign-in",
            Self::Busy { .. } | Self::TooManyConnections(_) | Self::Deferred(_) => "the server is busy",
            Self::Protocol(_) => "the server's answer makes no sense",
            Self::Rejected(_) => "the server refused it",
            Self::NotFound(_) | Self::Gone | Self::UidValidityChanged { .. } => {
                "it is no longer on the server"
            }
            Self::Uncertain(_) => "the server's answer was lost",
            Self::TooLarge => "it is too large",
            Self::Store(_) => "the database failed",
        }
    }

    pub(crate) fn is_busy(&self) -> bool {
        matches!(self, Self::Busy { .. } | Self::TooManyConnections(_))
    }

    /// Whether the action that met this error runs again: the session ended or the server
    /// turned it away for now. Anything else is given up, so no marker of it may stay on the
    /// server. A deferred action that has used up its retries is given up too; the engine
    /// clears its marker then, as the session layer cannot know the count.
    pub fn is_retried(&self) -> bool {
        self.ends_session() || matches!(self, Self::Deferred(_))
    }

    pub(crate) fn ends_session(&self) -> bool {
        matches!(self, Self::Network(_) | Self::Certificate(_) | Self::Auth(_)) || self.is_busy()
    }
}

pub type Result<T, E = Error> = std::result::Result<T, E>;
