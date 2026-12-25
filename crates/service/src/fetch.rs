//! Message bodies and parts from the server: those a [`Worker`](crate::Worker) is asked for, and
//! those the MCP server reads.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::path::Path;
use std::time::Duration;

use engine::{
    Account, AccountId, Connect, Error, ImapSession, LocalStore, MessageId, PartBytes, fetch_body_up_to,
    fetch_part,
};
use imap::Session;
use mail_mime::{TransferDecoder, TransferEncoding};
use mail_store::{Key, Store};
use tokio::sync::Notify;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

use crate::worker::{IDLE_STORE, Login, Report, next_or_let_go, opened};

/// Long enough for a 25 MB message at 1 Mbit/s.
const BODY_TIMEOUT: Duration = Duration::from_secs(300);
/// A body connection unused for longer is closed rather than reused: sleep or a NAT may have cut
/// it without either end noticing, and the next download would wait out `BODY_TIMEOUT` on it.
const IDLE_CONNECTION: Duration = Duration::from_secs(60);

/// A body to download if it is at most `up_to` bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct BodyRequest {
    pub(crate) message: MessageId,
    pub(crate) up_to: u64,
}

impl From<BodyRequest> for MessageId {
    fn from(request: BodyRequest) -> Self {
        request.message
    }
}

/// Why a body [`fetch_missing`] was asked for isn't stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotFetched {
    /// The message is no longer on the server.
    Gone,
    /// More than the limit given would have to be downloaded.
    TooLarge,
    /// The mailbox was rebuilt on the server since sync last read it.
    Rebuilt,
}

/// Downloads to `store` the bodies `missing`, each a message and its account, over one session for
/// each of the `accounts` they are in. Returns those that can't be had and why; any other failure,
/// as when a server can't be reached, ends it. `whole_up_to` is that of [`fetch_body_up_to`].
pub async fn fetch_missing<C: Connect>(
    connect: &C,
    store: &mut impl LocalStore,
    accounts: &[Account],
    missing: Vec<(MessageId, AccountId)>,
    whole_up_to: u64,
) -> engine::Result<Vec<(MessageId, NotFetched)>> {
    let mut sessions: HashMap<AccountId, C::Session> = HashMap::new();
    let mut not_fetched = Vec::new();
    for (message, account) in missing {
        let Some(account) = accounts.iter().find(|a| a.id == account) else {
            continue;
        };
        let session = match sessions.entry(account.id) {
            Entry::Occupied(open) => open.into_mut(),
            Entry::Vacant(slot) => slot.insert(connect.connect(account).await?),
        };
        let why = match fetch_body_up_to(session, store, message, whole_up_to).await {
            Ok(_) => continue,
            Err(Error::Gone | Error::NotFound(_)) => NotFetched::Gone,
            Err(Error::TooLarge) => NotFetched::TooLarge,
            Err(Error::UidValidityChanged { .. }) => NotFetched::Rebuilt,
            Err(error) => return Err(error),
        };
        not_fetched.push((message, why));
    }
    Ok(not_fetched)
}

/// Streams `part` of `message` to `write` a chunk at a time, decoded from `encoding` on the way
/// unless the server did.
pub async fn stream_part(
    imap: &mut impl ImapSession,
    store: &mut impl LocalStore,
    message: MessageId,
    (part, encoding): (&[u32], TransferEncoding),
    mut write: impl FnMut(&[u8]) -> engine::Result<()>,
) -> engine::Result<()> {
    let mut decoder = None;
    let mut decoded = Vec::new();
    fetch_part(imap, store, message, part, |chunk, bytes| {
        let encoding = match bytes {
            PartBytes::Encoded => encoding,
            PartBytes::Decoded => TransferEncoding::Plain,
        };
        decoded.clear();
        decoder
            .get_or_insert_with(|| TransferDecoder::new(encoding))
            .decode(chunk, &mut decoded);
        write(&decoded)
    })
    .await?;
    if let Some(mut decoder) = decoder {
        decoded.clear();
        decoder.finish(&mut decoded);
        if !decoded.is_empty() {
            write(&decoded)?;
        }
    }
    Ok(())
}

/// `work`, or a network error once `limit` has passed without it finishing: a connection cut
/// without either end noticing stays silent forever.
pub(crate) async fn answer_within<T>(
    limit: Duration,
    work: impl Future<Output = engine::Result<T>>,
) -> engine::Result<T> {
    tokio::time::timeout(limit, work)
        .await
        .unwrap_or_else(|_| Err(no_answer(limit)))
}

/// `work`, or a network error once `limit` has passed since it started or `answered` was last
/// notified: a long download keeps going as long as its chunks keep coming.
pub(crate) async fn answer_while_answering<T>(
    limit: Duration,
    answered: &Notify,
    work: impl Future<Output = engine::Result<T>>,
) -> engine::Result<T> {
    let stalled = async { while tokio::time::timeout(limit, answered.notified()).await.is_ok() {} };
    tokio::select! {
        result = work => result,
        () = stalled => Err(no_answer(limit)),
    }
}

fn no_answer(limit: Duration) -> Error {
    Error::Network(format!("no answer within {limit:?}"))
}

pub(crate) async fn fetch_bodies(
    account: AccountId,
    login: &Login,
    database: &Path,
    key: &Key,
    mut requests: UnboundedReceiver<BodyRequest>,
    reports: &UnboundedSender<Report>,
) {
    let mut store = None;
    let mut session = None;
    loop {
        let request = next_or_let_go(&mut store, IDLE_STORE, requests.recv());
        let Some(first) = next_or_let_go(&mut session, IDLE_CONNECTION, request).await else {
            return;
        };
        let (BodyRequest { message, up_to }, skipped) = newest(first, &mut requests);
        for message in skipped {
            drop(reports.send(Report::Skipped(message)));
        }
        let result = fetch(login, database, key, &mut store, &mut session, message, up_to).await;
        drop(reports.send(Report::Body(account, message, result)));
    }
}

pub(crate) fn newest<R: Copy + Into<MessageId>>(
    first: R,
    requests: &mut UnboundedReceiver<R>,
) -> (R, Vec<MessageId>) {
    let mut newest = first;
    let mut older = Vec::new();
    while let Ok(next) = requests.try_recv() {
        older.push(std::mem::replace(&mut newest, next).into());
    }
    (newest, older)
}

async fn fetch(
    login: &Login,
    database: &Path,
    key: &Key,
    store: &mut Option<Store>,
    session: &mut Option<Session>,
    message: MessageId,
    up_to: u64,
) -> engine::Result<()> {
    let store = opened(store, database, key)?;
    if let Some(imap) = session.take() {
        let result = fetch_on(imap, store, session, message, up_to).await;
        // A server may drop a connection that sat idle between downloads.
        if !matches!(result, Err(Error::Network(_))) {
            return result;
        }
    }
    fetch_on(login.connect().await?, store, session, message, up_to).await
}

async fn fetch_on(
    mut imap: Session,
    store: &mut Store,
    session: &mut Option<Session>,
    message: MessageId,
    up_to: u64,
) -> engine::Result<()> {
    let result = answer_within(BODY_TIMEOUT, fetch_body_up_to(&mut imap, store, message, up_to))
        .await
        .map(drop);
    if !matches!(result, Err(Error::Network(_))) {
        *session = Some(imap);
    }
    result
}
