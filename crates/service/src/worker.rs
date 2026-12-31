//! One background worker for each account: it keeps the account in step with its server and runs
//! the junk filter, the categories, the downloads and the outbox beside that.

use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use engine::{
    Account, AccountId, Credential, Error, ImapSession, InboxChange, InboxChanges, MessageId, Pacing,
    Pop3Session as _, Protocol, Provider, ServerHit, ServerSearch, SyncEvent, Wake, watch_inbox, watch_pop3,
};
use imap::Session;
use mail_store::{Key, PasswordError, Store};
use rustls::ClientConfig;
use tokio::runtime::Runtime;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::{Notify, OwnedMutexGuard, oneshot};

use crate::download::{Downloads, FileWanted, InlineWanted, download_files, download_inline_images};
use crate::fetch::{BodyRequest, answer_within, fetch_bodies};
use crate::inbox::{file_inbox, filter_inbox};
use crate::outbox::{RoundAsked, Sending, SmtpLogin, Submission, send_drafts};
#[cfg(not(any(target_os = "ios", target_os = "android")))]
use crate::senders::{SystemDns, check_senders};

/// Long enough for a server to search a large mailbox.
const SERVER_SEARCH_TIMEOUT: Duration = Duration::from_secs(120);
/// How long work through stored mail leaves the store alone after each batch: longer than
/// the 100 ms SQLite's busy handler sleeps at most, so a write waiting for the lock gets it.
pub const BATCH_PAUSE: Duration = Duration::from_millis(250);
/// How long a job beside the sync keeps its store connection, and the pages it caches, after its last
/// work: opening another takes a few milliseconds.
pub const IDLE_STORE: Duration = Duration::from_secs(3);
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
    /// The POP3 server can't open the mailbox now, as while another app reads it; sync tries again
    /// by itself.
    InUse,
    /// The server refused the password; sync stopped so as not to lock the account.
    LoginRefused,
    /// Sync stopped for another reason, such as the database failing.
    Stopped(Stopped),
}

/// Why an account's sync stopped until someone starts it again.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Stopped {
    #[error(transparent)]
    Sync(#[from] Error),
    #[error(transparent)]
    Store(#[from] mail_store::Error),
    #[error(transparent)]
    Keyring(#[from] PasswordError),
    #[error("This build of Merle can't sign in with {}.", .0.name())]
    NoSignIn(Provider),
}

impl Status {
    /// Where `event` leaves the sync of an account, read over POP3 or not. `None` when it says nothing
    /// about that.
    pub fn after(event: &SyncEvent, pop3: bool) -> Option<Status> {
        match event {
            SyncEvent::Progress { .. } | SyncEvent::HistoryProgress { .. } | SyncEvent::Live => {
                Some(Status::Syncing)
            }
            SyncEvent::Watching => Some(Status::UpToDate),
            SyncEvent::Retrying { error, .. } => Some(match error {
                Error::Certificate(_) => Status::Untrusted,
                Error::Busy { .. } | Error::TooManyConnections(_) if pop3 => Status::InUse,
                _ => Status::Offline,
            }),
            SyncEvent::Failed { .. } | SyncEvent::Refused { .. } | SyncEvent::TooLarge { .. } => None,
        }
    }

    /// Since when an account that gets here has been failing, when before it had been since `before`.
    pub fn failing_since(&self, before: Option<SystemTime>) -> Option<SystemTime> {
        match self {
            Status::UpToDate => None,
            Status::Syncing | Status::NoPassword => before,
            Status::Offline
            | Status::InUse
            | Status::Untrusted
            | Status::LoginRefused
            | Status::Stopped(_) => before.or_else(|| Some(SystemTime::now())),
        }
    }
}

/// What a [`Worker`] tells whoever started it.
#[derive(Debug)]
pub enum Report {
    Sync(AccountId, SyncEvent),
    /// Sync got to a check for new mail, asked for with [`Wake::Everything`].
    Checking(AccountId),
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
    /// Who sent the message asked about with [`Worker::check_sender`] is known now.
    Checked(MessageId),
    /// A send round is about to send the drafts it took, which can no longer be taken back.
    Delivering,
    /// What became of the drafts a send round tried.
    Sending(AccountId, Vec<(u64, Sending)>),
}

/// How an account signs in to its IMAP or POP3 server.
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

    /// A session with the IMAP server, signed in.
    pub async fn connect(&self) -> engine::Result<Session> {
        imap::sign_in(
            &self.account,
            &self.credential,
            self.tls.clone(),
            imap::CONNECT_TIMEOUT,
        )
        .await
    }

    /// A session with the POP3 server, logged in, which holds the maildrop until it ends. Waits
    /// for the session that holds it now, the poll's or a check's.
    pub async fn connect_pop3(&self) -> engine::Result<mail_pop3::Session> {
        let Credential::Password(password) = &self.credential else {
            return Err(Error::Protocol("POP3 signs in with a password only".into()));
        };
        let maildrop = lock_maildrop(&self.account).await;
        let opening = mail_pop3::open(&self.account, password.expose(), self.tls.clone());
        let session = answer_within(imap::CONNECT_TIMEOUT, opening).await?;
        Ok(session.holding(maildrop))
    }

    /// Whether the POP3 server can be reached, without logging in: a poll may hold the maildrop.
    pub(crate) async fn reach_pop3(&self) -> engine::Result<()> {
        let connecting = mail_pop3::connect(&self.account, self.tls.clone());
        answer_within(imap::CONNECT_TIMEOUT, connecting).await.map(drop)
    }

    /// Signs in to the account's incoming server and out again.
    pub async fn check(&self) -> engine::Result<()> {
        match self.account.protocol {
            Protocol::Imap => self.connect().await.map(drop),
            Protocol::Pop3 { .. } => {
                let mut pop3 = self.connect_pop3().await?;
                // QUIT frees the maildrop for the poll that comes next; the login worked either way.
                pop3.quit().await.ok();
                Ok(())
            }
        }
    }

    /// Signs in to the account's SMTP server through `smtp` and out again.
    pub async fn check_smtp(&self, smtp: SmtpLogin) -> engine::Result<()> {
        let signing_in = async { smtp(&self.account.smtp, &self.credential)?.sign_in().await };
        answer_within(imap::CONNECT_TIMEOUT, signing_in).await
    }

    /// The next page of `search` on a connection of its own, with the search to go on with.
    pub async fn next_page(&self, search: ServerSearch) -> (ServerSearch, engine::Result<Vec<ServerHit>>) {
        Box::pin(next_page(search, self.connect())).await
    }
}

/// This process's turn at the maildrop of `account`: a POP3 server locks it for each session
/// (RFC 1939 §8), so a second one is refused as in use, or without a response code, as a wrong
/// password.
async fn lock_maildrop(account: &Account) -> OwnedMutexGuard<()> {
    type Maildrops = BTreeMap<(String, String), Arc<tokio::sync::Mutex<()>>>;
    static MAILDROPS: Mutex<Maildrops> = Mutex::new(BTreeMap::new());
    let lock = MAILDROPS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .entry(account.login_key())
        .or_default()
        .clone();
    lock.lock_owned().await
}

/// [`Login::next_page`] on the session `connecting` ends in.
pub async fn next_page<S: ImapSession>(
    mut search: ServerSearch,
    connecting: impl Future<Output = engine::Result<S>>,
) -> (ServerSearch, engine::Result<Vec<ServerHit>>) {
    let page = async {
        let mut imap = connecting.await?;
        next_page_on(&mut search, &mut imap).await
    }
    .await;
    (search, page)
}

/// The next page of `search` on a session signed in already.
pub async fn next_page_on(
    search: &mut ServerSearch,
    imap: &mut impl ImapSession,
) -> engine::Result<Vec<ServerHit>> {
    answer_within(SERVER_SEARCH_TIMEOUT, search.next_page(imap)).await
}

/// What a sync is asked to do while it is busy or waits, kept until it gets to it.
#[derive(Default)]
pub(crate) struct Wakes {
    notify: Notify,
    asked: Mutex<Asked>,
}

#[derive(Default)]
struct Asked {
    everything: bool,
    /// Each at most once, the first opened first: the engine fetches the history of the last next.
    mailboxes: VecDeque<String>,
}

impl Wakes {
    pub(crate) fn ask(&self, wake: Wake) {
        let mut asked = self.asked.lock().unwrap_or_else(PoisonError::into_inner);
        match wake {
            Wake::Replay => {}
            Wake::Everything => asked.everything = true,
            Wake::Mailbox(name) if asked.mailboxes.contains(&name) => {}
            Wake::Mailbox(name) => asked.mailboxes.push_back(name),
        }
        drop(asked);
        self.notify.notify_one();
    }

    /// The next thing asked for. Nothing is lost when this is dropped before it is ready.
    async fn next(&self) -> Wake {
        self.notify.notified().await;
        let mut asked = self.asked.lock().unwrap_or_else(PoisonError::into_inner);
        let wake = match std::mem::take(&mut asked.everything) {
            true => Wake::Everything,
            false => asked.mailboxes.pop_front().map_or(Wake::Replay, Wake::Mailbox),
        };
        if !asked.mailboxes.is_empty() {
            self.notify.notify_one();
        }
        wake
    }

    /// Everything asked for so far, in the order a sync gets to it.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn taken(&self) -> Vec<Wake> {
        use std::task::{Context, Poll, Waker};
        std::iter::from_fn(|| {
            match std::pin::pin!(self.next()).poll(&mut Context::from_waker(Waker::noop())) {
                Poll::Ready(wake) => Some(wake),
                Poll::Pending => None,
            }
        })
        .collect()
    }
}

/// An account's worker, stopped when dropped. What becomes of the work asked for here comes back
/// as [`Report`]s.
pub struct Worker {
    login: Login,
    wake: Arc<Wakes>,
    send: Arc<Notify>,
    rounds: UnboundedSender<RoundAsked>,
    bodies: UnboundedSender<BodyRequest>,
    senders: UnboundedSender<MessageId>,
    arrived: Arc<Notify>,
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
        let wake = Arc::new(Wakes::default());
        let send = Arc::new(Notify::new());
        let (rounds, asked) = unbounded_channel();
        let (bodies, requests) = unbounded_channel();
        let (senders, opened_messages) = unbounded_channel();
        let arrived = Arc::new(Notify::new());
        let (files, files_wanted) = unbounded_channel();
        let (inline, inline_wanted) = unbounded_channel();
        let work = run(
            login.clone(),
            submission,
            (database, key),
            (wake.clone(), (send.clone(), asked)),
            (requests, (files_wanted, inline_wanted)),
            (opened_messages, arrived.clone()),
            reports,
        );
        Worker {
            login,
            wake,
            send,
            rounds,
            bodies,
            senders,
            arrived,
            downloads: Downloads { files, inline },
            task: runtime.spawn(work),
        }
    }

    pub fn login(&self) -> &Login {
        &self.login
    }

    /// Has sync replay the queued changes now, or connect again now rather than after its pause.
    pub fn wake(&self) {
        self.ask(Wake::Replay);
    }

    /// As [`Worker::wake`], and has sync do what `wake` says once it gets to it.
    pub fn ask(&self, wake: Wake) {
        self.wake.ask(wake);
    }

    /// [`Worker::wake`] for one who hears the reports, and mustn't keep the worker alive for it.
    pub fn waker(&self) -> impl Fn() + Send + Sync + use<> {
        let wake = self.wake.clone();
        move || wake.ask(Wake::Replay)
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

    /// Checks who `message`, which the user opened, is from, if nobody has yet.
    pub fn check_sender(&self, message: MessageId) {
        self.senders.send(message).ok();
    }

    /// Checks who the mail nobody could check is from, as the account trusts more now.
    pub fn check_senders(&self) {
        self.arrived.notify_one();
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
        let notified = std::pin::pin!(self.wake.notify.notified());
        let mut waker = std::task::Context::from_waker(std::task::Waker::noop());
        notified.poll(&mut waker).is_ready()
    }

    /// Takes what sync was asked to do and hasn't got to yet, as while its server doesn't answer.
    #[cfg(any(test, feature = "testing"))]
    pub fn asked(&self) -> Vec<Wake> {
        self.wake.taken()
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
    (database, key): (PathBuf, Key),
    (wake, send): (Arc<Wakes>, (Arc<Notify>, UnboundedReceiver<RoundAsked>)),
    (requests, (files, inline)): (
        UnboundedReceiver<BodyRequest>,
        (UnboundedReceiver<FileWanted>, UnboundedReceiver<InlineWanted>),
    ),
    (opened_messages, arrived): (UnboundedReceiver<MessageId>, Arc<Notify>),
    reports: UnboundedSender<Report>,
) {
    let account = submission.account.id;
    let (changes, changed) = unbounded_channel();
    let due = Notify::new();
    let sync = async {
        let store = match Store::open(&database, &key) {
            Ok(store) => store,
            Err(error) => {
                drop(reports.send(Report::Stopped(account, Status::Stopped(error.into()))));
                return;
            }
        };
        let mut pacing = Pacing::default();
        let on_event = |event| {
            // A failure brings no mail, and filing would sign in to the server that sync leaves alone.
            if !matches!(event, SyncEvent::Retrying { .. }) {
                due.notify_one();
                arrived.notify_one();
            }
            drop(reports.send(Report::Sync(account, event)));
        };
        let error = match login.account.protocol {
            Protocol::Imap => {
                watch_inbox(
                    || login.connect(),
                    tokio::time::sleep,
                    || next_wake(&wake, account, &reports),
                    &mut pacing,
                    &mut InboxChanges::new(store, |change| drop(changes.send(change))),
                    account,
                    on_event,
                )
                .await
            }
            Protocol::Pop3 { delete_after_days } => {
                watch_pop3(
                    || login.connect_pop3(),
                    tokio::time::sleep,
                    || next_check(&wake, account, &reports),
                    &mut pacing,
                    &mut InboxChanges::new(store, |change| drop(changes.send(change))),
                    account,
                    delete_after_days,
                    on_event,
                )
                .await
            }
        };
        drop(reports.send(Report::Stopped(account, stopped(&error, &pacing))));
    };
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    let checking = check_senders(
        &login.account,
        (&database, &key),
        &SystemDns,
        opened_messages,
        &arrived,
        &reports,
    );
    // ponytail: nobody is checked on phones, as what verifies DKIM brings a resolver they can't have (Cargo.toml).
    #[cfg(any(target_os = "ios", target_os = "android"))]
    let checking = async { drop(opened_messages) };
    tokio::join!(
        sync,
        filter_inbox(
            account,
            matches!(login.account.protocol, Protocol::Imap).then_some(|| login.connect()),
            (&database, &key),
            changed,
            &wake.notify,
            &reports
        ),
        file_inbox(account, &login, (&database, &key), &due, &wake.notify, &reports),
        fetch_bodies(account, &login, &database, &key, requests, &reports),
        checking,
        download_files(&login, (&database, &key), files),
        download_inline_images(&login, (&database, &key), inline),
        send_drafts(&login, &submission, &database, &key, (&send.0, send.1), &reports)
    );
}

/// What `account`'s sync is asked to do next, reported when that is a check for new mail: the pass
/// it waited for has just said the account is up to date.
pub(crate) async fn next_wake(wakes: &Wakes, account: AccountId, reports: &UnboundedSender<Report>) -> Wake {
    let wake = wakes.next().await;
    if wake == Wake::Everything {
        drop(reports.send(Report::Checking(account)));
    }
    wake
}

/// Waits until `account` is asked for a check for new mail, reported as [`next_wake`] does. The
/// other wakes ask nothing of a POP3 server: actions stay local and it has only the Inbox.
pub(crate) async fn next_check(wakes: &Wakes, account: AccountId, reports: &UnboundedSender<Report>) {
    while next_wake(wakes, account, reports).await != Wake::Everything {}
}

/// What `next` ends in. Lets go of what `kept` holds once that took longer than `idle`.
pub(crate) async fn next_or_let_go<T, K: Default>(
    kept: &mut K,
    idle: Duration,
    next: impl Future<Output = T>,
) -> T {
    let mut next = std::pin::pin!(next);
    if let Ok(next) = tokio::time::timeout(idle, &mut next).await {
        return next;
    }
    *kept = K::default();
    next.await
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

/// Where an account stands once its sync gave up with `error`.
pub(crate) fn stopped(error: &Error, pacing: &Pacing) -> Status {
    if pacing.needs_password() {
        Status::LoginRefused
    } else {
        Status::Stopped(error.clone().into())
    }
}
