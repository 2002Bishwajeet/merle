//! One background worker for each account: it keeps the account in step with its server and runs
//! the junk filter, the categories, the downloads and the outbox beside that.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use engine::{
    Account, AccountId, Credential, Error, ImapSession, InboxChange, InboxChanges, MessageId, Pacing,
    ServerHit, ServerSearch, SyncEvent, Wake, watch_inbox,
};
use imap::Session;
use mail_store::{Key, Store};
use rustls::ClientConfig;
use tokio::runtime::Runtime;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::{Notify, oneshot};

use crate::download::{Downloads, FileWanted, InlineWanted, download_files, download_inline_images};
use crate::fetch::{BodyRequest, answer_within, fetch_bodies};
use crate::inbox::{file_inbox, filter_inbox};
use crate::outbox::{RoundAsked, Sending, SmtpLogin, Submission, send_drafts};

/// Long enough for a server to search a large mailbox.
const SERVER_SEARCH_TIMEOUT: Duration = Duration::from_secs(120);
/// How long work through stored mail leaves the store alone after each batch: longer than
/// the 100 ms SQLite's busy handler sleeps at most, so a write waiting for the lock gets it.
pub const BATCH_PAUSE: Duration = Duration::from_millis(250);
/// The longest snoozed or scheduled mail waits before the clock is read again.
pub(crate) const WAKE_CHECK: Duration = Duration::from_secs(60);

/// How long to wait for `at`, at most a minute at a time: a timer's clock stops while the computer
/// sleeps, so a long wait would end late.
pub fn wait_for(at: SystemTime) -> Duration {
    at.duration_since(SystemTime::now())
        .unwrap_or_default()
        .min(WAKE_CHECK)
}

/// Where an account's sync stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// No password in the keyring, so nothing syncs.
    NoPassword,
    Syncing,
    UpToDate,
    /// The server can't be reached; sync tries again by itself.
    Offline,
    /// The server's certificate didn't pass the check; sync tries again by itself.
    Untrusted,
    /// The server refused the password; sync stopped so as not to lock the account.
    LoginRefused,
    /// Sync stopped for another reason, such as the database failing.
    Stopped(String),
}

/// What a [`Worker`] tells whoever started it.
#[derive(Debug)]
pub enum Report {
    Sync(AccountId, SyncEvent),
    /// Sync stopped and won't try again by itself.
    Stopped(AccountId, Status),
    /// The body asked for with [`Worker::fetch_body`] is stored, or why it isn't.
    Body(AccountId, MessageId, engine::Result<()>),
    /// Sync stored new mail in an Inbox, or saw Inbox mail read, moved or deleted.
    Inbox(InboxChange),
    /// The junk filter moved new mail to Junk, or mail was filed under categories.
    Filtered,
    /// A newer request came in before the download started, so it never did.
    Skipped(MessageId),
    /// What became of the drafts a send round tried.
    Sending(AccountId, Vec<(u64, Sending)>),
}

/// How an account signs in to its IMAP server.
#[derive(Clone)]
pub struct Login {
    pub account: Account,
    pub credential: Credential,
    pub tls: Arc<ClientConfig>,
}

impl Login {
    pub fn new(account: &Account, credential: Credential, tls: Arc<ClientConfig>) -> Login {
        Login {
            account: account.clone(),
            credential,
            tls,
        }
    }

    /// A session with the server, signed in.
    pub async fn connect(&self) -> engine::Result<Session> {
        imap::sign_in(
            &self.account,
            &self.credential,
            self.tls.clone(),
            imap::CONNECT_TIMEOUT,
        )
        .await
    }

    /// The next page of `search` on a connection of its own, with the search to go on with.
    pub async fn next_page(&self, search: ServerSearch) -> (ServerSearch, engine::Result<Vec<ServerHit>>) {
        Box::pin(next_page(search, self.connect())).await
    }
}

/// [`Login::next_page`] on the session `connecting` ends in.
pub async fn next_page<S: ImapSession>(
    mut search: ServerSearch,
    connecting: impl Future<Output = engine::Result<S>>,
) -> (ServerSearch, engine::Result<Vec<ServerHit>>) {
    let page = async {
        let mut imap = connecting.await?;
        answer_within(SERVER_SEARCH_TIMEOUT, search.next_page(&mut imap)).await
    }
    .await;
    (search, page)
}

/// An account's worker, stopped when dropped. What becomes of the work asked for here comes back
/// as [`Report`]s.
pub struct Worker {
    login: Login,
    wake: Arc<Notify>,
    send: Arc<Notify>,
    rounds: UnboundedSender<RoundAsked>,
    bodies: UnboundedSender<BodyRequest>,
    downloads: Downloads,
    task: tokio::task::JoinHandle<()>,
}

impl Worker {
    /// Starts the worker of the account `login` signs in to on `runtime`: it submits mail through
    /// `smtp`, keeps what it downloads in `database`, opened with `key`, and answers on `reports`.
    pub fn start(
        runtime: &Runtime,
        login: Login,
        smtp: SmtpLogin,
        (database, key): (PathBuf, Key),
        reports: UnboundedSender<Report>,
    ) -> Worker {
        let submission = Submission {
            account: login.account.clone(),
            connect: smtp,
        };
        let wake = Arc::new(Notify::new());
        let send = Arc::new(Notify::new());
        let (rounds, asked) = unbounded_channel();
        let (bodies, requests) = unbounded_channel();
        let (files, files_wanted) = unbounded_channel();
        let (inline, inline_wanted) = unbounded_channel();
        let work = run(
            login.clone(),
            submission,
            database,
            key,
            (wake.clone(), (send.clone(), asked)),
            (requests, (files_wanted, inline_wanted)),
            reports,
        );
        Worker {
            login,
            wake,
            send,
            rounds,
            bodies,
            downloads: Downloads { files, inline },
            task: runtime.spawn(work),
        }
    }

    pub fn login(&self) -> &Login {
        &self.login
    }

    /// Has sync replay the queued changes now, or connect again now rather than after its pause.
    pub fn wake(&self) {
        self.wake.notify_one();
    }

    /// Has the outbox look now for drafts handed over to be sent.
    pub fn send_due(&self) {
        self.send.notify_one();
    }

    /// As [`Worker::send_due`], answered once a send round that started after this is over, for
    /// [`wait_for_rounds`](crate::wait_for_rounds). `None` when the worker is gone.
    pub fn send_round(&self) -> Option<oneshot::Receiver<()>> {
        let (done, round) = oneshot::channel();
        self.rounds.send(done).ok()?;
        self.send.notify_one();
        Some(round)
    }

    /// Asks for the body of `message` if it is at most `up_to` bytes; false when the worker is gone.
    pub fn fetch_body(&self, message: MessageId, up_to: u64) -> bool {
        self.bodies.send(BodyRequest { message, up_to }).is_ok()
    }

    pub fn downloads(&self) -> Downloads {
        self.downloads.clone()
    }

    /// Stops the worker and waits until it is gone, so it writes nothing to the store any more.
    pub async fn stop(mut self) {
        self.task.abort();
        (&mut self.task).await.ok();
    }

    /// Whether [`Worker::wake`] was called and sync hasn't noticed yet, as while its server
    /// doesn't answer.
    #[cfg(any(test, feature = "testing"))]
    pub fn woken(&self) -> bool {
        let notified = std::pin::pin!(self.wake.notified());
        let mut waker = std::task::Context::from_waker(std::task::Waker::noop());
        notified.poll(&mut waker).is_ready()
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// One worker thread: the UI never waits on it, and mail is I/O bound.
pub fn runtime() -> Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .thread_name("mail-sync")
        .enable_all()
        .build()
        .expect("start the mail runtime")
}

async fn run(
    login: Login,
    submission: Submission,
    database: PathBuf,
    key: Key,
    (wake, send): (Arc<Notify>, (Arc<Notify>, UnboundedReceiver<RoundAsked>)),
    (requests, (files, inline)): (
        UnboundedReceiver<BodyRequest>,
        (UnboundedReceiver<FileWanted>, UnboundedReceiver<InlineWanted>),
    ),
    reports: UnboundedSender<Report>,
) {
    let account = submission.account.id;
    let (changes, changed) = unbounded_channel();
    let due = Notify::new();
    let sync = async {
        let store = match Store::open(&database, &key) {
            Ok(store) => store,
            Err(error) => {
                drop(reports.send(Report::Stopped(account, Status::Stopped(error.to_string()))));
                return;
            }
        };
        let mut store = InboxChanges::new(store, |change| drop(changes.send(change)));
        let mut pacing = Pacing::default();
        let error = watch_inbox(
            || login.connect(),
            tokio::time::sleep,
            || {
                let wake = wake.clone();
                async move {
                    wake.notified().await;
                    Wake::Replay
                }
            },
            &mut pacing,
            &mut store,
            account,
            |event| {
                due.notify_one();
                drop(reports.send(Report::Sync(account, event)));
            },
        )
        .await;
        drop(reports.send(Report::Stopped(account, stopped(&error, &pacing))));
    };
    tokio::join!(
        sync,
        filter_inbox(
            account,
            || login.connect(),
            (&database, &key),
            changed,
            &wake,
            &reports
        ),
        file_inbox(account, &login, (&database, &key), &due, &wake, &reports),
        fetch_bodies(account, &login, &database, &key, requests, &reports),
        download_files(&login, (&database, &key), files),
        download_inline_images(&login, (&database, &key), inline),
        send_drafts(&login, &submission, &database, &key, (&send.0, send.1), &reports)
    );
}

pub(crate) fn opened<'a>(
    store: &'a mut Option<Store>,
    database: &Path,
    key: &Key,
) -> mail_store::Result<&'a mut Store> {
    match store {
        Some(store) => Ok(store),
        None => Ok(store.insert(Store::open(database, key)?)),
    }
}

/// Where an account stands once `watch_inbox` gave up with `error`.
pub(crate) fn stopped(error: &Error, pacing: &Pacing) -> Status {
    if pacing.needs_password() {
        Status::LoginRefused
    } else {
        Status::Stopped(error.to_string())
    }
}
