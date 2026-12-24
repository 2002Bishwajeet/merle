//! The open profile: its store, and for each account with a saved password a worker on a
//! background runtime that keeps the account in step (`engine::watch_inbox`), downloads the
//! bodies asked for (`engine::fetch_body`), streams the attachments asked for to their files
//! (`engine::fetch_part`) and sends the drafts handed over to it, each on a connection and a store
//! connection of its own. The UI reads the store directly, except for bodies ([`Bodies`]), and
//! hears about changes as [`MailEvent`]s.

use std::collections::{HashMap, HashSet};
use std::io::{Seek as _, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use engine::autoconfig::{self, Found};
use engine::oauth::{self, Grant, SignIn};
use engine::{
    Acceptance, Account, AccountId, Action, Address, Category, CategoryStore as _, Credential, Delivery,
    Error, Filed, Identities, Identity, ImapSession, InboxChange, InboxChanges, JunkStore as _, LocalDraft,
    MailboxId, MailboxRole, MessageId, Messages, Outbox, Outgoing, Pacing, PartBytes, Provider, ServerHit,
    ServerSearch, Settings, StoreMode, SyncEvent, ThreadId, TlsMode, Transport, Undo, Wake, fetch_body_up_to,
    fetch_part, file_lacking, filter_junk, watch_inbox,
};
use gpui_kit::{App, AppContext as _, Context, Entity, EventEmitter, Subscription, Task};
use imap::Session;
use mail_mime::{Attachment, Draft, TransferDecoder, TransferEncoding, build_message};
use mail_pgp::{Fingerprint, PublicKey};
use mail_smtp::{Smtp, SmtpServer, server_saves_sent};
use mail_store::{AgentSend, FormerCategory, Holder, Key, PasswordError, Store, SyncLock};
use rustls::ClientConfig;
use tempfile::NamedTempFile;
use tokio::runtime::Runtime;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::{Notify, oneshot};
use tokio::time::Instant;

use crate::agents::{ApprovalFile, approval_files, carries_files};
use crate::openpgp::{self, ContactKey, KeyStatus, Keys, Readable};
use crate::photo::{self, Photo};
use crate::profile::{Passwords, Profile};
use crate::smime;

/// Long enough for a 25 MB message at 1 Mbit/s.
const BODY_TIMEOUT: Duration = Duration::from_secs(300);
/// Long enough for a 1 MiB chunk of an attachment at 150 kbit/s.
const CHUNK_TIMEOUT: Duration = Duration::from_secs(60);
/// Long enough for a server to search a large mailbox.
const SERVER_SEARCH_TIMEOUT: Duration = Duration::from_secs(120);
/// The longest new mail waits for the junk filter before it is announced unjudged.
const FILTER_TIMEOUT: Duration = Duration::from_secs(30);
/// A body connection unused for longer is closed rather than reused: sleep or a NAT may have cut
/// it without either end noticing, and the next download would wait out `BODY_TIMEOUT` on it.
const IDLE_CONNECTION: Duration = Duration::from_secs(60);
/// How long mail that couldn't be sent waits before the next try, unless sync wakes it sooner.
const SEND_RETRY: Duration = Duration::from_secs(60);
/// How many rounds that reach the IMAP server a draft may wait through before it goes back to
/// the drafts: an SMTP server that is never reached may not be where it was guessed to be, and
/// one may keep turning a message away.
const SEND_TRIES: u32 = 5;
const SUGGESTIONS: usize = 8;
/// How long quitting waits for mail sent in its undo window to go.
const QUIT_SEND: Duration = Duration::from_secs(30);
/// How many older bodies [`Mail::fill_owed_snippets`] parses between its writes to the store.
const SNIPPETS_PER_BATCH: usize = 50;
/// How long [`Mail::fill_owed_snippets`] leaves the store alone after each batch: longer than
/// the 100 ms SQLite's busy handler sleeps at most, so a write waiting for the lock gets it.
const SNIPPETS_PAUSE: Duration = Duration::from_millis(250);
/// How many messages [`file_inbox`] files between its writes to the store, [`SNIPPETS_PAUSE`]
/// apart.
const FILED_PER_BATCH: usize = 50;
/// The longest snoozed or scheduled mail waits before the clock is read again.
const WAKE_CHECK: Duration = Duration::from_secs(60);
/// How often the store is checked for what agents did over MCP, which runs in its own process.
const AGENT_CHECK: Duration = Duration::from_secs(1);

/// How long to wait for `at`, at most [`WAKE_CHECK`]: a timer's clock stops while the computer
/// sleeps, so a long wait would end late.
fn wait_for(at: SystemTime) -> Duration {
    at.duration_since(SystemTime::now())
        .unwrap_or_default()
        .min(WAKE_CHECK)
}

/// A page of a server search, with the search to go on with, or `None` if the mail runtime
/// stopped before it answered.
pub type ServerPage = Option<(ServerSearch, engine::Result<Vec<ServerHit>>)>;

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

/// How far the fetch under way has got, as the last [`SyncEvent::Progress`] said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncProgress {
    pub mailbox: String,
    pub done: usize,
    pub total: usize,
}

impl SyncProgress {
    /// "Fetching Inbox · 3,120 of 5,040".
    pub fn line(&self) -> String {
        format!("Fetching {}", self.counts())
    }

    /// "3,120 of 5,040, you can start reading", over the mail that is already here.
    pub(crate) fn readable(&self) -> String {
        format!(
            "{} of {}, you can start reading",
            grouped_digits(self.done),
            grouped_digits(self.total)
        )
    }

    /// "Inbox · 3,120 of 5,040 headers", as the first sync step says it.
    pub fn headers_line(&self) -> String {
        format!("{} headers", self.counts())
    }

    /// "3,120 of 5,040 messages in Inbox are here", as the page of an added account says it.
    pub fn arrived_line(&self) -> String {
        format!(
            "{} of {} messages in {} are here",
            grouped_digits(self.done),
            grouped_digits(self.total),
            self.mailbox_name()
        )
    }

    /// How much of the fetch is stored, from 0 to 100 in tenths, as a progress bar takes it.
    pub fn percent(&self) -> f32 {
        let permille = match self.total {
            0 => 1000,
            total => self.done.min(total).saturating_mul(1000) / total,
        };
        f32::from(u16::try_from(permille).unwrap_or(1000)) / 10.
    }

    /// The mailbox and how far through it: "Inbox · 3,120 of 5,040".
    pub fn counts(&self) -> String {
        format!(
            "{} · {} of {}",
            self.mailbox_name(),
            grouped_digits(self.done),
            grouped_digits(self.total)
        )
    }

    fn mailbox_name(&self) -> &str {
        match self.mailbox.eq_ignore_ascii_case("INBOX") {
            true => "Inbox",
            false => &self.mailbox,
        }
    }
}

/// `count` with its thousands grouped by commas, as in 5,040.
fn grouped_digits(count: usize) -> String {
    let digits = count.to_string();
    let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}

pub struct AccountState {
    pub account: Account,
    pub status: Status,
    /// Kept while the account syncs, from its last progress report.
    pub progress: Option<SyncProgress>,
    /// When its sync last caught up with the server, since the app started.
    pub synced_at: Option<SystemTime>,
    /// When its sync first failed after it last worked, in this run or an earlier one.
    pub failing_since: Option<SystemTime>,
    pub photo: Option<Photo>,
    worker: Option<Worker>,
}

impl AccountState {
    /// The account's address.
    pub fn email(&self) -> String {
        self.account.identities.default_identity().email
    }

    /// What the sidebar calls the account: the name the user gave it, or its address.
    pub fn label(&self) -> String {
        self.account.name.clone().unwrap_or_else(|| self.email())
    }

    /// Who the account is: the name the user gave it, else the one its mail goes out with, else its
    /// address.
    pub fn title(&self) -> String {
        let sender = self.account.identities.default_identity().name;
        let name = self.account.name.clone().or(sender);
        name.filter(|name| !name.is_empty())
            .unwrap_or_else(|| self.email())
    }

    /// A short sentence on the sync, or `None` when it is up to date.
    pub fn status_line(&self) -> Option<String> {
        match &self.status {
            Status::UpToDate => None,
            Status::Syncing => Some(self.progress.as_ref().map_or_else(
                || format!("Connecting to {}…", self.account.host),
                SyncProgress::line,
            )),
            Status::NoPassword => Some(match self.account.oauth {
                Some(provider) => format!("Not signed in at {}, so nothing syncs.", provider.name()),
                None => "No password saved, so nothing syncs.".into(),
            }),
            Status::Offline => Some(format!(
                "Can't reach {}. Working offline; changes will sync when it's back.",
                self.account.host
            )),
            Status::Untrusted => Some(format!(
                "Can't verify the certificate of {}, so nothing syncs.",
                self.account.host
            )),
            Status::LoginRefused => Some(match self.account.oauth {
                Some(provider) => format!(
                    "{} refused the sign-in. Sign in again to go on syncing.",
                    provider.name()
                ),
                None => "The server refused the password. Enter a new one to go on syncing.".into(),
            }),
            Status::Stopped(error) => Some(format!("Sync stopped: {error}")),
        }
    }
}

/// Asks a worker for a send round, answered once one that started after the asking is over.
type RoundAsked = oneshot::Sender<()>;

struct Worker {
    login: Login,
    wake: Arc<Notify>,
    send: Arc<Notify>,
    rounds: UnboundedSender<RoundAsked>,
    bodies: UnboundedSender<BodyRequest>,
    files: UnboundedSender<FileWanted>,
    inline: UnboundedSender<InlineWanted>,
    task: tokio::task::JoinHandle<()>,
}

/// An attachment to write to a file.
#[derive(Debug, Clone)]
pub struct Download {
    pub account: AccountId,
    pub message: MessageId,
    pub attachment: Attachment,
    pub to: PathBuf,
    /// Shared with whoever asked, to follow and stop it.
    pub transfer: Arc<Transfer>,
}

/// How far a [`Download`] got, and whether it was asked to stop.
#[derive(Debug, Default)]
pub struct Transfer {
    written: AtomicU64,
    cancelled: AtomicBool,
}

impl Transfer {
    /// Bytes written to the file so far.
    pub fn written(&self) -> u64 {
        self.written.load(Ordering::Relaxed)
    }

    /// Stops the download after the chunk on its way; the chosen file is left as it was.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    pub fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    fn wrote(&self, bytes: usize) {
        self.written.fetch_add(bytes as u64, Ordering::Relaxed);
    }
}

/// An attachment to write to a file, answered once it is written or failed.
type FileWanted = (Download, oneshot::Sender<Result<(), String>>);

/// Inline images of a message's body, by index, answered with those that downloaded.
type InlineWanted = (
    MessageId,
    Vec<(usize, Attachment)>,
    oneshot::Sender<Vec<(usize, Vec<u8>)>>,
);

impl Drop for Worker {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MailEvent {
    /// Messages, flags, mailboxes or an account's status changed.
    Changed,
    /// A body asked for with [`Mail::body`] arrived, or failed to.
    Body(MessageId),
    /// Sync stored new mail in an Inbox, or saw Inbox mail read, moved or deleted.
    Inbox(InboxChange),
    /// The server refused a change, which is undone at the next sync, a mailbox didn't sync, or
    /// a message wasn't sent: a sentence saying which and why.
    Problem(String),
    /// The SMTP server accepted a message.
    Sent,
    /// A message can't go now: it waits for the server to be back.
    Queued,
}

/// A message body, or why it isn't here yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BodyState {
    /// Stored: read it with [`Bodies::read`], off the UI thread.
    Downloaded,
    Fetching,
    /// Not downloaded, and the account is offline or doesn't sync.
    Offline,
    /// Over the size limit, so not downloaded until the user asks for it.
    TooLarge,
    Failed(String),
}

/// A body to download if it is at most `up_to` bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct BodyRequest {
    message: MessageId,
    up_to: u64,
}

impl From<BodyRequest> for MessageId {
    fn from(request: BodyRequest) -> Self {
        request.message
    }
}

enum Fetch {
    Pending,
    Offline,
    TooLarge,
    Failed(String),
}

enum Report {
    Sync(AccountId, SyncEvent),
    Stopped(AccountId, Status),
    Body(AccountId, MessageId, engine::Result<()>),
    Inbox(InboxChange),
    /// The junk filter moved new mail to Junk, or mail was filed under categories.
    Filtered,
    /// A newer request came in before the download started, so it never did.
    Skipped(MessageId),
    /// What became of the drafts a send round tried.
    Sending(AccountId, Vec<(u64, Sending)>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Sending {
    Sent,
    /// Still waiting to go: the server can't be reached or turned it away for now.
    Waiting,
    /// Back in the drafts: a sentence saying why.
    Failed(String),
}

/// Reads stored bodies on a store connection of its own, so the UI thread never decrypts and
/// inflates a large message. Clones share the connection, opened on first use.
#[derive(Clone)]
pub struct Bodies {
    database: PathBuf,
    key: Key,
    store: Arc<Mutex<Option<Store>>>,
}

impl Bodies {
    /// The raw message, if its body is stored. Waits on the database: call it off the UI thread.
    pub fn read(&self, message: MessageId) -> Result<Option<Vec<u8>>, String> {
        self.with_store(|store| store.body(message).map_err(|error| error.to_string()))
    }

    /// The message as the reader shows it, decrypted and checked with the keys in the store
    /// ([`openpgp::read`]), if its body is stored. Call it off the UI thread.
    pub fn open(&self, message: MessageId) -> Result<Option<Readable>, String> {
        self.with_store(|store| {
            let Some(raw) = store.body(message).map_err(|error| error.to_string())? else {
                return Ok(None);
            };
            let envelope = store
                .message(message)
                .map_err(|error| error.to_string())?
                .map_or_default(|stored| stored.envelope);
            Ok(Some(openpgp::read(
                raw,
                envelope.from.first(),
                envelope.date,
                store,
            )))
        })
    }

    /// A store connection of its own, for work that streams to a file and must not hold the
    /// shared one meanwhile.
    fn own_store(&self) -> Result<Store, String> {
        Store::open(&self.database, &self.key).map_err(|error| error.to_string())
    }

    fn with_store<T>(&self, work: impl FnOnce(&mut Store) -> Result<T, String>) -> Result<T, String> {
        let mut guard = self.store.lock().unwrap_or_else(PoisonError::into_inner);
        let store = match &mut *guard {
            Some(store) => store,
            None => guard.insert(Store::open(&self.database, &self.key).map_err(|error| error.to_string())?),
        };
        work(store)
    }
}

/// A message in the Drafts mailbox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InDrafts {
    /// The save of a draft kept here, which is the one to edit. While it is handed over to be
    /// sent (`sending`), [`Mail::unsend`] has to take it back first.
    Kept(Box<LocalDraft>),
    /// Written elsewhere: the message is all there is, saved on the server as this.
    Elsewhere(engine::SavedDraft),
}

/// The account a user is adding, checked by `AccountForm::validate`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewAccount {
    pub email: String,
    pub password: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    /// The SMTP server in the form; `None` for one named like the IMAP server.
    pub smtp: Option<SmtpServer>,
    /// Signs in with this provider's OAuth grant, whose refresh token `password` then holds.
    pub oauth: Option<Provider>,
}

/// The field of the account form a failed check concerns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountField {
    Email,
    Password,
    ImapHost,
    ImapPort,
    ImapSecurity,
    /// The IMAP server, whose certificate didn't pass the check.
    Certificate,
    SmtpHost,
    /// The SMTP server, which can't be reached for now: the account may be saved all the same.
    SmtpUnreachable,
    SmtpPort,
    SmtpUsername,
    /// The confirmation that untrusted servers were checked.
    Trust,
    /// The form as a whole, such as the keyring refusing the password.
    Form,
}

/// Why an account couldn't be checked or saved: one sentence for the user, under the field it
/// concerns, and what the OS or server said, shown only on request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountError {
    pub field: AccountField,
    pub message: String,
    pub detail: Option<String>,
}

impl AccountError {
    pub fn new(field: AccountField, message: impl Into<String>) -> Self {
        Self {
            field,
            message: message.into(),
            detail: None,
        }
    }
}

impl From<String> for AccountError {
    fn from(message: String) -> Self {
        Self::new(AccountField::Form, message)
    }
}

impl std::fmt::Display for AccountError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.detail {
            Some(detail) => write!(f, "{} ({detail})", self.message),
            None => f.write_str(&self.message),
        }
    }
}

pub struct Mail {
    profile: Profile,
    store: Store,
    settings: Settings,
    bodies: Bodies,
    accounts: Vec<AccountState>,
    fetches: HashMap<MessageId, Fetch>,
    announced_failures: HashSet<(AccountId, String)>,
    /// Drafts handed to a worker to send that it hasn't reported on yet.
    sending: HashSet<u64>,
    /// Drafts said to be waiting for the server, so a retry doesn't say it again.
    announced_waiting: HashSet<u64>,
    /// Removed accounts whose mail is still being deleted from the store.
    removing: HashSet<AccountId>,
    runtime: Option<Runtime>,
    reports: UnboundedSender<Report>,
    /// Every account's server search goes to this server instead, logged in as `ada` with the
    /// password `secret`, and logins are checked against it.
    #[cfg(test)]
    pub(crate) fake_imap: Option<engine::testing::FakeServer>,
    _listening: Task<()>,
    _quitting: Subscription,
    /// Wakes the snoozed mail next due.
    waking: Option<Task<()>>,
    /// The newest agent call seen, and the send an agent asks for that waits for the user.
    agent_log_end: u64,
    pending_send: Option<(AgentSend, LocalDraft)>,
    /// The files the waiting send carries, read off the UI thread.
    /// The files the waiting send carries, once all are read.
    pending_files: Option<Vec<ApprovalFile>>,
    loading_files: Option<Task<()>>,
    _watching_agents: Task<()>,
    _syncing: SyncLock,
}

impl EventEmitter<MailEvent> for Mail {}

impl Mail {
    /// Opens the profile's store and starts syncing every account that has a password. Fails
    /// while another process syncs the profile.
    pub fn open(profile: Profile, cx: &mut App) -> Result<Entity<Mail>, String> {
        let syncing = SyncLock::take(&profile.database, Holder::App).map_err(|error| error.to_string())?;
        let store = Store::open(&profile.database, &profile.key).map_err(|error| error.to_string())?;
        let settings = store.settings().map_err(|error| error.to_string())?;
        crate::settings::publish(&settings, cx);
        Ok(cx.new(|cx| {
            let (reports, mut incoming) = unbounded_channel();
            let listening = cx.spawn(async move |this, cx| {
                while let Some(report) = incoming.recv().await {
                    let mut batch = vec![report];
                    while let Ok(report) = incoming.try_recv() {
                        batch.push(report);
                    }
                    if this
                        .update(cx, |mail: &mut Mail, cx| mail.receive(batch, cx))
                        .is_err()
                    {
                        break;
                    }
                }
            });
            let bodies = Bodies {
                database: profile.database.clone(),
                key: profile.key.clone(),
                store: Arc::default(),
            };
            let watching = watch_agents(&profile, cx);
            let mut mail = Mail {
                profile,
                store,
                settings,
                bodies,
                accounts: Vec::new(),
                fetches: HashMap::new(),
                announced_failures: HashSet::new(),
                sending: HashSet::new(),
                announced_waiting: HashSet::new(),
                removing: HashSet::new(),
                runtime: None,
                reports,
                #[cfg(test)]
                fake_imap: None,
                _listening: listening,
                _quitting: cx.on_app_quit(|mail: &mut Mail, _| mail.send_held_now()),
                waking: None,
                agent_log_end: 0,
                pending_send: None,
                pending_files: None,
                loading_files: None,
                _watching_agents: watching,
                _syncing: syncing,
            };
            mail.load_accounts();
            if let Err(error) = mail.store.forget_trashed_drafts() {
                log::warn!("drafts moved to Trash weren't removed: {error}");
            }
            mail.fill_owed_snippets(cx);
            mail.save_owed_drafts(cx);
            mail.wake_snoozed(cx);
            mail.check_agents(cx);
            mail
        }))
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    pub fn bodies(&self) -> Bodies {
        self.bodies.clone()
    }

    #[cfg(any(test, feature = "driver"))]
    pub(crate) fn store_mut(&mut self) -> &mut Store {
        &mut self.store
    }

    pub fn accounts(&self) -> &[AccountState] {
        &self.accounts
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// Changes the settings, keeps them in the store and applies them at once. The change is
    /// made to the settings as the store holds them, so it keeps what another process saved there.
    pub fn change_settings(
        &mut self,
        change: impl FnOnce(&mut Settings),
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let settings = self
            .store
            .change_settings(change)
            .map_err(|error| error.to_string())?;
        if settings.max_body != self.settings.max_body {
            self.fetches.retain(|_, fetch| !matches!(fetch, Fetch::TooLarge));
        }
        if settings.categories != self.settings.categories {
            cx.emit(MailEvent::Changed);
        }
        self.settings = settings;
        crate::settings::publish(&self.settings, cx);
        cx.notify();
        Ok(())
    }

    /// Where the profile keeps its mail, as Settings shows it.
    pub fn database(&self) -> &Path {
        &self.profile.database
    }

    /// The IMAP server for `email`, looked up off the UI thread.
    pub fn autoconfig(&self, email: String, cx: &App) -> Task<Option<Found>> {
        let net = self.profile.autoconfig.clone();
        let (found, received) = async_channel::bounded(1);
        std::thread::spawn(move || drop(found.try_send(autoconfig::lookup(&email, net))));
        cx.background_spawn(async move { received.recv().await.ok().flatten() })
    }

    /// Whether this build can sign in with `provider` in the browser.
    pub fn signs_in_with(&self, provider: Provider) -> bool {
        (self.profile.oauth)(provider).is_some()
    }

    /// Signs in with `provider` in the system browser: opens its sign-in page for `email`, then
    /// waits off the UI thread for the redirect to come back to this machine and trades its code
    /// for the refresh token the account keeps in the keyring.
    pub fn sign_in_with_browser(
        &self,
        provider: Provider,
        email: &str,
        cx: &App,
    ) -> Task<Result<String, String>> {
        let Some(client) = (self.profile.oauth)(provider) else {
            return Task::ready(Err(format!(
                "This build of Merle can't sign in with {}.",
                provider.name()
            )));
        };
        let sign_in = match SignIn::start(client, email) {
            Ok(sign_in) => sign_in,
            Err(error) => return Task::ready(Err(error.to_string())),
        };
        cx.open_url(sign_in.url());
        let cancel = CancelOnDrop(sign_in.canceller());
        let (done, received) = async_channel::bounded(1);
        std::thread::spawn(move || drop(done.try_send(sign_in.finish(oauth::SIGN_IN_TIMEOUT))));
        cx.background_spawn(async move {
            let _cancel = cancel;
            let tokens = received.recv().await.map_err(|error| error.to_string())?;
            match tokens.map(|tokens| tokens.refresh_token) {
                Ok(Some(refresh_token)) => Ok(refresh_token),
                Ok(None) => Err(format!("{} gave no lasting sign-in.", provider.name())),
                Err(Error::Auth(detail)) => {
                    Err(format!("The sign-in with {} stopped: {detail}.", provider.name()))
                }
                Err(error) => Err(format!("The sign-in with {} stopped: {error}.", provider.name())),
            }
        })
    }

    /// How `account` signs in with `secret`: as its password, or as its OAuth refresh token.
    fn credential(&self, account: &Account, secret: String) -> Result<Credential, String> {
        let Some(provider) = account.oauth else {
            return Ok(Credential::Password(secret));
        };
        let client = (self.profile.oauth)(provider)
            .ok_or_else(|| format!("This build of Merle can't sign in with {}.", provider.name()))?;
        Ok(Credential::OAuth(Grant::new(client, secret)))
    }

    /// [`Mail::credential`] for the `secret` the keyring keeps for `account`, where a refresh
    /// token the provider rotates replaces it.
    fn saved_credential(&self, account: &Account, secret: String) -> Result<Credential, String> {
        let (passwords, host, username) = (
            self.profile.passwords.clone(),
            account.host.clone(),
            account.username.clone(),
        );
        Ok(match self.credential(account, secret)? {
            Credential::OAuth(grant) => Credential::OAuth(grant.kept_by(Arc::new(RotatedToken {
                passwords,
                host,
                username,
            }))),
            password => password,
        })
    }

    /// The public keys of the secret keys in the store.
    pub fn public_keys(&mut self) -> Result<Vec<PublicKey>, String> {
        openpgp::own_keys(&mut self.store)
    }

    /// Contacts' public keys, imported or collected from Autocrypt headers. There is one for every
    /// sender that offered a key, each read and checked, so they load off the UI thread on a store
    /// connection of their own.
    pub fn contact_keys(&self, cx: &App) -> Task<Result<Vec<ContactKey>, String>> {
        let (database, key) = (self.profile.database.clone(), self.profile.key.clone());
        cx.background_spawn(async move {
            let store = Store::open(&database, &key).map_err(|error| error.to_string())?;
            openpgp::contact_keys(&store)
        })
    }

    /// The key kept for a contact's `email`, armored.
    pub fn armored_contact_key(&self, email: &str) -> Result<String, String> {
        openpgp::armored_contact_key(&self.store, email)
    }

    /// What compose can do with the keys there are for mail from `from` to `recipients`.
    pub fn key_status(&mut self, from: &str, recipients: &[Address]) -> KeyStatus {
        openpgp::key_status(&mut self.store, from, recipients)
    }

    /// Looks up online the keys of `emails`, recipients just added without one: only when the
    /// setting allows, and each address at most once a day unless its lookup failed. Resolves to
    /// whether any was looked up.
    pub fn find_keys(&mut self, emails: Vec<String>, cx: &App) -> Task<bool> {
        if !self.settings.find_keys {
            return Task::ready(false);
        }
        let now = SystemTime::now();
        let due: Vec<String> = emails
            .into_iter()
            .filter(|email| {
                self.store
                    .claim_key_lookup(email, now)
                    .inspect_err(|error| log::warn!("can't record the key lookup of {email}: {error}"))
                    .unwrap_or(false)
            })
            .collect();
        if due.is_empty() {
            return Task::ready(false);
        }
        let finding = self.on_key_thread(cx, move |store, client| {
            for email in &due {
                if let Err(error) = openpgp::find_key(store, client, email) {
                    log::warn!("{error}");
                    if let Err(error) = store.release_key_lookup(email) {
                        log::warn!("can't forget the failed key lookup of {email}: {error}");
                    }
                }
            }
            Ok(String::new())
        });
        cx.background_spawn(async move { finding.await.is_ok() })
    }

    /// Looks up `email`'s key online now, as Settings' Find key asks: whatever the setting and
    /// however recently it was looked up. Says what came of it.
    pub fn find_key(&self, email: String, cx: &App) -> Task<Result<String, String>> {
        self.on_key_thread(cx, move |store, client| openpgp::find_key(store, client, &email))
    }

    /// Runs `lookup` on a thread of its own, with a store connection of its own: it waits on the
    /// network.
    fn on_key_thread(
        &self,
        cx: &App,
        lookup: impl FnOnce(&mut Store, &dyn mail_pgp::KeyClient) -> Result<String, String> + Send + 'static,
    ) -> Task<Result<String, String>> {
        let (database, key) = (self.profile.database.clone(), self.profile.key.clone());
        let client = self.profile.keys.clone();
        let (found, received) = async_channel::bounded(1);
        std::thread::spawn(move || {
            let result = Store::open(&database, &key)
                .map_err(|error| error.to_string())
                .and_then(|mut store| lookup(&mut store, &*client));
            drop(found.try_send(result));
        });
        cx.background_spawn(async move {
            received
                .recv()
                .await
                .unwrap_or_else(|_| Err("The key lookup stopped.".into()))
        })
    }

    /// Records what the user decided about the key kept for `email`.
    pub fn set_acceptance(&mut self, email: &str, acceptance: Acceptance) -> Result<(), String> {
        self.store
            .set_acceptance(email, acceptance)
            .map_err(|error| error.to_string())
    }

    /// Uses the key pending for `email` in place of the one kept, or drops it, as the user chose.
    pub fn decide_pending_key(&mut self, email: &str, use_it: bool) -> Result<(), String> {
        let decided = if use_it {
            self.store.use_pending_key(email)
        } else {
            self.store.dismiss_pending_key(email)
        };
        decided.map_err(|error| error.to_string())
    }

    /// Writes the secret key with `fingerprint` to the file `to`, armored and protected with
    /// `passphrase`, readable by the user alone. Protecting it runs the key's S2K, so it happens
    /// off the UI thread on a store connection of its own.
    pub fn export_secret_key(
        &self,
        fingerprint: Fingerprint,
        passphrase: String,
        to: PathBuf,
        cx: &App,
    ) -> Task<Result<(), String>> {
        let (database, key) = (self.profile.database.clone(), self.profile.key.clone());
        cx.background_spawn(async move {
            let mut store = Store::open(&database, &key).map_err(|error| error.to_string())?;
            let armored = mail_pgp::export_secret_key(&fingerprint, &passphrase, &Keys(&mut store))
                .map_err(|error| error.to_string())?;
            let mut file = staged(&to).map_err(|error| error.to_string())?;
            file.write_all(armored.as_bytes())
                .map_err(|error| error.to_string())?;
            put_in_place(file, &to).map_err(|error| error.to_string())
        })
    }

    /// Generates a key for `owner`, keeping its secret key in the store.
    pub fn generate_key(&mut self, owner: &Address) -> Result<PublicKey, String> {
        mail_pgp::generate_key(owner, &mut Keys(&mut self.store)).map_err(|error| error.to_string())
    }

    /// Imports an armored key: a contact's public key, or a secret key of the user's, kept in the
    /// store without its passphrase. Says whose it is.
    pub fn import_key(&self, armored: String, passphrase: String, cx: &App) -> Task<Result<String, String>> {
        if openpgp::holds_secret_key(&armored) {
            let importing = self.import_secret_key(armored, passphrase, cx);
            return cx.background_spawn(async move {
                let key = importing.await?;
                Ok(format!("Imported the key for {}.", key.emails().join(", ")))
            });
        }
        let (database, key) = (self.profile.database.clone(), self.profile.key.clone());
        cx.background_spawn(async move {
            let mut store = Store::open(&database, &key).map_err(|error| error.to_string())?;
            openpgp::import_public_key(&mut store, &armored)
        })
    }

    /// Imports a secret key of the user's, answering with its public key. Removing the passphrase
    /// runs the key's S2K, which can take seconds, so it happens off the UI thread on a store
    /// connection of its own.
    pub fn import_secret_key(
        &self,
        armored: String,
        passphrase: String,
        cx: &App,
    ) -> Task<Result<PublicKey, String>> {
        let (database, key) = (self.profile.database.clone(), self.profile.key.clone());
        cx.background_spawn(async move {
            let mut store = Store::open(&database, &key).map_err(|error| error.to_string())?;
            mail_pgp::import_secret_key(&armored, &passphrase, &mut Keys(&mut store)).map_err(|_| {
                "Couldn't import the key. Check its passphrase, and that it is an armored secret key."
                    .to_owned()
            })
        })
    }

    /// The user's S/MIME certificates and their correspondents'. One is kept for every sender
    /// whose signed mail checks out, so they load off the UI thread on a store connection of
    /// their own.
    pub fn smime_certificates(&self, cx: &App) -> Task<Result<smime::Certificates, String>> {
        let (database, key) = (self.profile.database.clone(), self.profile.key.clone());
        cx.background_spawn(async move {
            let store = Store::open(&database, &key).map_err(|error| error.to_string())?;
            smime::listed(&store)
        })
    }

    /// Imports the PKCS#12 file at `path`, keeping its private key in the store without its
    /// `password`. Opening it runs its key derivation, so it happens off the UI thread on a
    /// store connection of its own.
    pub fn import_pkcs12(&self, path: PathBuf, password: String, cx: &App) -> Task<Result<String, String>> {
        let (database, key) = (self.profile.database.clone(), self.profile.key.clone());
        cx.background_spawn(async move {
            let pkcs12 = std::fs::read(&path).map_err(|error| format!("Couldn't read the file: {error}."))?;
            let mut store = Store::open(&database, &key).map_err(|error| error.to_string())?;
            smime::import_pkcs12(&mut store, &pkcs12, &password)
        })
    }

    pub fn remove_smime_identity(&mut self, fingerprint: &str) -> Result<(), String> {
        self.store
            .remove_smime_identity(fingerprint)
            .map_err(|error| error.to_string())
    }

    pub fn remove_smime_certificate(&mut self, email: &str) -> Result<(), String> {
        self.store
            .remove_smime_certificate(email)
            .map_err(|error| error.to_string())
    }

    /// Unread messages in every account's Inbox, as the tray counts them.
    pub fn inbox_unread(&self) -> usize {
        self.accounts
            .iter()
            .flat_map(|state| {
                self.store
                    .mailboxes_with_unread(state.account.id)
                    .unwrap_or_default()
            })
            .filter(|(_, mailbox, _)| mailbox.role == Some(MailboxRole::Inbox))
            .map(|(_, _, unread)| unread)
            .sum()
    }

    /// Whether a sync, a body download, a send or an account's removal is under way.
    pub fn busy(&self) -> bool {
        self.accounts.iter().any(|state| state.status == Status::Syncing)
            || self.fetches.values().any(|fetch| matches!(fetch, Fetch::Pending))
            || !self.sending.is_empty()
            || !self.removing.is_empty()
    }

    /// Picks up accounts saved in the store since it was opened.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.load_accounts();
        cx.emit(MailEvent::Changed);
        cx.notify();
    }

    fn load_accounts(&mut self) {
        let Ok(accounts) = self.store.accounts() else {
            return;
        };
        for account in accounts {
            if self.accounts.iter().any(|state| state.account.id == account.id) {
                continue;
            }
            let id = account.id;
            let password = self.profile.passwords.get(&account.host, &account.username);
            let photo = self.store.account_photo(id).ok().flatten();
            self.accounts.push(AccountState {
                account,
                status: Status::NoPassword,
                progress: None,
                synced_at: None,
                failing_since: self.store.failing_since(id).ok().flatten(),
                photo: photo.and_then(|png| Photo::decode(&png)),
                worker: None,
            });
            match password {
                Ok(Some(password)) => self.start(self.accounts.len() - 1, password),
                Ok(None) => {}
                Err(error) => self.set_status(id, Status::Stopped(error.to_string())),
            }
        }
    }

    /// Starts syncing the account at `index`, which signs in with `secret`.
    fn start(&mut self, index: usize, secret: String) {
        let credential = self.saved_credential(&self.accounts[index].account, secret);
        let state = &mut self.accounts[index];
        let credential = match credential {
            Ok(credential) => credential,
            Err(error) => {
                let id = state.account.id;
                self.set_status(id, Status::Stopped(error));
                return;
            }
        };
        state.progress = None;
        let login = Login::new(&state.account, credential, self.profile.tls.clone());
        let submission = Submission {
            account: state.account.clone(),
            connect: self.profile.smtp,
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
            self.profile.database.clone(),
            self.profile.key.clone(),
            (wake.clone(), (send.clone(), asked)),
            (requests, (files_wanted, inline_wanted)),
            self.reports.clone(),
        );
        let task = self.runtime.get_or_insert_with(runtime).spawn(work);
        state.status = Status::Syncing;
        state.worker = Some(Worker {
            login,
            wake,
            send,
            rounds,
            bodies,
            files,
            inline,
            task,
        });
    }

    /// Applies `action` to the store at once and queues it for the server. [`Mail::undo`] takes
    /// it back with what this returns.
    pub fn queue(
        &mut self,
        account: AccountId,
        action: &Action,
        cx: &mut Context<Self>,
    ) -> Result<Undo, String> {
        let undo = self
            .store
            .queue(account, action)
            .map_err(|error| error.to_string())?;
        if matches!(action, Action::Junk { .. }) {
            let bodies = self.bodies();
            cx.background_spawn(async move {
                let learned = bodies
                    .with_store(|store| store.learn_junk_marks(account).map_err(|error| error.to_string()));
                if let Err(error) = learned {
                    log::warn!("the junk filter didn't learn from a mark yet: {error}");
                }
            })
            .detach();
        }
        self.changed(account, cx);
        Ok(undo)
    }

    /// Moves `messages` from Drafts to `trash`, which is made when `None`, with the drafts kept here
    /// that they are the saves of, except `open`, the one being written. [`Mail::undo`] brings both
    /// back, unless Trash was still to be made.
    pub fn trash_drafts(
        &mut self,
        account: AccountId,
        messages: &Messages,
        trash: Option<&str>,
        open: Option<u64>,
        cx: &mut Context<Self>,
    ) -> Result<Undo, String> {
        let undo = self
            .store
            .trash_drafts(account, messages, trash, open)
            .map_err(|error| error.to_string())?;
        self.changed(account, cx);
        Ok(undo)
    }

    /// Whether a worker has `draft` and will report on it with [`MailEvent::Sent`], `Queued` or
    /// `Problem`; without one it just waits in the store.
    pub fn is_sending(&self, draft: u64) -> bool {
        self.sending.contains(&draft)
    }

    /// Takes back a change made with [`Mail::queue`] or [`Mail::trash_drafts`], on the server too
    /// if it got there.
    pub fn undo(&mut self, undo: &Undo, cx: &mut Context<Self>) -> Result<(), String> {
        self.store.undo(undo).map_err(|error| error.to_string())?;
        self.save_drafts_back_from_trash(cx);
        self.changed(undo.account, cx);
        Ok(())
    }

    /// Wakes `account`'s worker to replay the queue, and tells the UI.
    fn changed(&mut self, account: AccountId, cx: &mut Context<Self>) {
        if let Some(worker) = self.worker(account) {
            worker.wake.notify_one();
        }
        cx.emit(MailEvent::Changed);
        cx.notify();
    }

    /// A few known addresses or names starting with `prefix`, the most written to first.
    pub fn suggest(&self, prefix: &str) -> Vec<Address> {
        self.store.suggest(prefix, SUGGESTIONS).unwrap_or_default()
    }

    /// Stops suggesting `email` until it is written to again.
    pub fn forget_contact(&mut self, email: &str) -> Result<(), String> {
        self.store
            .forget_contact(email)
            .map_err(|error| error.to_string())
    }

    /// An id for a new draft, above any the store tracks.
    pub fn new_draft_id(&mut self) -> u64 {
        self.store.next_draft_id()
    }

    /// The draft of `account` still being written that answers `answers` that way, or its newest
    /// new message for `None`.
    pub fn draft_for(
        &self,
        account: AccountId,
        answers: Option<(MessageId, engine::Answer)>,
    ) -> Option<LocalDraft> {
        self.store.draft_for(account, answers).ok().flatten()
    }

    /// What the copy at `key` is, when it is in its account's Drafts mailbox.
    pub fn in_drafts(&self, key: engine::MailKey) -> Option<InDrafts> {
        let engine::MailKey {
            account,
            mailbox,
            uid,
        } = key;
        let mailbox = self
            .store
            .mailboxes(account)
            .ok()?
            .into_iter()
            .find_map(|(id, found)| (id == mailbox).then_some(found))?;
        if mailbox.purpose() != Some(MailboxRole::Drafts) {
            return None;
        }
        let uid_validity = mailbox.sync?.uid_validity;
        let kept = self
            .store
            .draft_saved_as(account, uid_validity, uid)
            .ok()
            .flatten();
        Some(match kept {
            Some(draft) => InDrafts::Kept(Box::new(draft)),
            None => InDrafts::Elsewhere(engine::SavedDraft { uid_validity, uid }),
        })
    }

    /// Takes over `draft`, written from `copy` in the Drafts mailbox: keeps it here, and its
    /// next save to the server replaces `copy`.
    pub fn adopt_draft(&mut self, draft: &LocalDraft, copy: engine::SavedDraft) -> Result<(), String> {
        self.store
            .adopt_draft(draft, copy)
            .map_err(|error| error.to_string())
    }

    /// Keeps `draft` in the store, in place of its earlier version.
    pub fn keep_draft(&mut self, draft: &LocalDraft) -> Result<(), String> {
        self.store.put_draft(draft).map_err(|error| error.to_string())
    }

    /// Saves `draft` to the account's Drafts mailbox in place of its earlier saves, once it is
    /// built off the UI thread, unless it was sent, discarded or set to be encrypted meanwhile. A
    /// draft to be encrypted stays on this computer, and the saves made before it was are deleted.
    pub fn save_draft_to_server(&mut self, draft: LocalDraft, cx: &mut Context<Self>) {
        self.queue_draft_for_server(draft, cx).detach();
    }

    /// `save_draft_to_server`, as a task that is done once the save is queued; dropping it
    /// cancels the save.
    pub fn queue_draft_for_server(&mut self, draft: LocalDraft, cx: &mut Context<Self>) -> Task<()> {
        // ponytail: kept local rather than saved in the clear; encrypt it to the sender to sync it.
        if draft.encrypt {
            self.delete_saved_draft(draft.account, draft.id, cx);
            return Task::ready(());
        }
        let Some(account) = self.account(draft.account).cloned() else {
            return Task::ready(());
        };
        let (database, key) = (self.profile.database.clone(), self.profile.key.clone());
        let building = cx.background_spawn(async move {
            let store = draft
                .attachments
                .iter()
                .any(|file| file.kept.is_some())
                .then(|| Store::open(&database, &key))
                .transpose();
            let message = store
                .map_err(|error| error.to_string())
                .and_then(|store| outgoing(&account.identities, &draft, store.as_ref()))
                .map(|built| build_message(&built));
            (draft, message)
        });
        cx.spawn(async move |this, cx| {
            let (draft, message) = building.await;
            this.update(cx, |mail, cx| {
                let still_written = mail.store.draft_state(draft.id).ok().flatten() == Some((false, false));
                let save = Action::AppendDraft {
                    draft: draft.id,
                    message: message?,
                    replaces: Vec::new(),
                };
                if still_written {
                    mail.queue(draft.account, &save, cx)?;
                    mail.store
                        .draft_queued_for_server(&draft)
                        .map_err(|error| error.to_string())?;
                }
                Ok::<_, String>(())
            })
            .ok()
            .and_then(Result::err)
            .inspect(|error| log::warn!("draft {} wasn't saved to the server: {error}", draft.id));
        })
    }

    /// Fills, off the UI thread and on a connection of its own so the reader never waits for it,
    /// the snippets of bodies stored before messages had one; then lists them. It pauses after
    /// each batch to let the UI thread's writes in.
    fn fill_owed_snippets(&self, cx: &mut Context<Self>) {
        if !self.store.owes_snippets().unwrap_or(false) {
            return;
        }
        let bodies = self.bodies.clone();
        let timers = cx.background_executor().clone();
        let filling = cx.background_spawn(async move {
            let mut filled = false;
            let mut store = match bodies.own_store() {
                Ok(store) => store,
                Err(error) => {
                    log::warn!("snippets of older mail weren't filled: {error}");
                    return filled;
                }
            };
            loop {
                match store.fill_owed_snippets(SNIPPETS_PER_BATCH) {
                    Ok(count) => {
                        filled |= count > 0;
                        if count < SNIPPETS_PER_BATCH {
                            return filled;
                        }
                    }
                    Err(error) => {
                        log::warn!("snippets of older mail weren't filled: {error}");
                        return filled;
                    }
                }
                timers.timer(SNIPPETS_PAUSE).await;
            }
        });
        cx.spawn(async move |this, cx| {
            if filling.await {
                this.update(cx, |_, cx| cx.emit(MailEvent::Changed)).ok();
            }
        })
        .detach();
    }

    /// Saves to the server the drafts kept since their last save there was queued, as when the
    /// app quit or stopped before it could queue one.
    fn save_owed_drafts(&mut self, cx: &mut Context<Self>) {
        self.save_drafts(self.store.drafts_owed(), cx);
    }

    /// Saves to the server the drafts back from Trash whose save the move there dropped. It leaves
    /// out the draft being written, which the compose pane saves once the typing pauses.
    fn save_drafts_back_from_trash(&mut self, cx: &mut Context<Self>) {
        self.save_drafts(self.store.drafts_owed_since_trash(), cx);
    }

    fn save_drafts(&mut self, owed: mail_store::Result<Vec<LocalDraft>>, cx: &mut Context<Self>) {
        match owed {
            Ok(owed) => {
                for draft in owed {
                    self.save_draft_to_server(draft, cx);
                }
            }
            Err(error) => log::warn!("drafts owed to the server weren't read: {error}"),
        }
    }

    /// Drops `draft` from the store and deletes its saves from the Drafts mailbox.
    pub fn discard_draft(&mut self, account: AccountId, draft: u64, cx: &mut Context<Self>) {
        if let Err(error) = self.store.remove_draft(draft) {
            log::warn!("draft {draft} wasn't removed: {error}");
        }
        self.delete_saved_draft(account, draft, cx);
    }

    /// Hands `draft` over to its account's worker to send once the undo-send window is over, and
    /// returns how long that is: until then [`Mail::unsend`] takes it back.
    pub fn send(&mut self, mut draft: LocalDraft, cx: &mut Context<Self>) -> Result<Duration, String> {
        draft.sending = false;
        self.keep_draft(&draft)?;
        let hold = Duration::from_secs(
            self.store
                .undo_send_seconds()
                .unwrap_or(mail_store::UNDO_SEND_SECONDS)
                .into(),
        );
        self.store
            .hand_over(draft.id, Some(SystemTime::now() + hold))
            .map_err(|error| error.to_string())?;
        if let Some(worker) = self.worker(draft.account) {
            worker.send.notify_one();
            self.sending.insert(draft.id);
        }
        cx.notify();
        Ok(hold)
    }

    /// Hands `draft` over to its account's worker to send at `at`. Until then it is among the
    /// store's scheduled drafts and [`Mail::unsend`] takes it back; quitting doesn't send it early.
    pub fn schedule(
        &mut self,
        mut draft: LocalDraft,
        at: SystemTime,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        draft.sending = false;
        self.keep_draft(&draft)?;
        self.store
            .schedule(draft.id, at)
            .map_err(|error| error.to_string())?;
        if let Some(worker) = self.worker(draft.account) {
            worker.send.notify_one();
        }
        cx.emit(MailEvent::Changed);
        cx.notify();
        Ok(())
    }

    /// Moves `messages` of `account` to `category`, and returns where they were for
    /// [`Mail::undo_category_move`].
    pub fn move_to_category(
        &mut self,
        account: AccountId,
        messages: &[MessageId],
        category: Category,
        cx: &mut Context<Self>,
    ) -> Result<Vec<FormerCategory>, String> {
        let former = self
            .store
            .move_to_category(messages, category)
            .map_err(|error| error.to_string())?;
        self.changed(account, cx);
        Ok(former)
    }

    /// Takes back a move [`Mail::move_to_category`] made.
    pub fn undo_category_move(
        &mut self,
        account: AccountId,
        former: &[FormerCategory],
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        self.store
            .undo_category_move(former)
            .map_err(|error| error.to_string())?;
        self.changed(account, cx);
        Ok(())
    }

    /// Files the mail that comes from `email` from now on under `category`, or with `None` as any
    /// other. Returns what it was set to before.
    pub fn always_file(
        &mut self,
        email: &str,
        category: Option<Category>,
    ) -> Result<Option<Category>, String> {
        self.store
            .always_file(email, category)
            .map_err(|error| error.to_string())
    }

    /// Snoozes `thread`'s messages in `mailbox`, of `account`, until `until`, when they come back
    /// unread; snoozing again moves the time.
    pub fn snooze(
        &mut self,
        account: AccountId,
        mailbox: MailboxId,
        thread: ThreadId,
        until: SystemTime,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        self.store
            .snooze(mailbox, thread, until)
            .map_err(|error| error.to_string())?;
        self.changed(account, cx);
        self.wake_snoozed_later(cx);
        Ok(())
    }

    /// Brings `thread`'s snoozed messages in `mailbox`, of `account`, back now.
    pub fn unsnooze(
        &mut self,
        account: AccountId,
        mailbox: MailboxId,
        thread: ThreadId,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        self.store
            .unsnooze(mailbox, thread)
            .map_err(|error| error.to_string())?;
        self.changed(account, cx);
        self.wake_snoozed_later(cx);
        Ok(())
    }

    /// Brings back the snoozed mail that is due, overdue mail too, and waits for the next.
    fn wake_snoozed(&mut self, cx: &mut Context<Self>) {
        match self.store.wake_snoozed(SystemTime::now()) {
            Ok(accounts) => {
                for account in accounts {
                    self.changed(account, cx);
                }
            }
            Err(error) => log::warn!("snoozed mail wasn't brought back: {error}"),
        }
        self.wake_snoozed_later(cx);
    }

    /// Wakes the snoozed mail when the next is due.
    fn wake_snoozed_later(&mut self, cx: &mut Context<Self>) {
        let next = self.store.next_wake().ok().flatten();
        self.waking = next.map(|at| {
            let wait = wait_for(at);
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                this.update(cx, Mail::wake_snoozed).ok();
            })
        });
    }

    /// Picks up what agents did over MCP since the last look, as [`Mail::apply_agents`] does.
    pub(crate) fn check_agents(&mut self, cx: &mut Context<Self>) {
        let seen = (
            self.agent_log_end,
            self.pending_send.as_ref().map(|(send, _)| send.id),
        );
        if let Some(activity) = agent_activity(&self.store, seen) {
            self.apply_agents(activity, cx);
        }
    }

    /// Takes in what agents did over MCP: a send that waits for the user's approval, and drafts
    /// queued for the server, for the workers to save.
    fn apply_agents(&mut self, activity: AgentActivity, cx: &mut Context<Self>) {
        let same_send = activity.waiting == self.pending_send.as_ref().map(|(send, _)| send.id);
        if same_send && activity.end == self.agent_log_end {
            return;
        }
        self.agent_log_end = activity.end;
        if !same_send {
            self.pending_send = activity.pending;
            self.load_pending_files(cx);
        }
        for state in &self.accounts {
            if let Some(worker) = &state.worker {
                worker.wake.notify_one();
            }
        }
        cx.emit(MailEvent::Changed);
        cx.notify();
    }

    /// The send an agent asks for that waits for the user, with its message.
    pub fn pending_agent_send(&self) -> Option<&(AgentSend, LocalDraft)> {
        self.pending_send.as_ref()
    }

    /// Every file the waiting send carries, or `None` while they are still being read.
    pub(crate) fn pending_agent_files(&self) -> Option<&[ApprovalFile]> {
        self.pending_files.as_deref()
    }

    /// Lists the files of the waiting send once they are read on a store connection of its own,
    /// off the UI thread.
    fn load_pending_files(&mut self, cx: &mut Context<Self>) {
        self.show_pending_files(None, cx);
        self.loading_files = None;
        let Some((send, draft)) = &self.pending_send else {
            return;
        };
        if !carries_files(draft) {
            self.pending_files = Some(Vec::new());
            return;
        }
        let (send, draft) = (send.id, draft.clone());
        let (database, key) = (self.profile.database.clone(), self.profile.key.clone());
        let reading = cx.background_spawn(async move {
            Store::open(&database, &key).map(|store| approval_files(&store, &draft))
        });
        self.loading_files = Some(cx.spawn(async move |this, cx| {
            let read = reading.await;
            this.update(cx, |mail, cx| {
                mail.loading_files = None;
                if let Ok(files) = read
                    && mail.pending_send.as_ref().map(|(asked, _)| asked.id) == Some(send)
                {
                    mail.show_pending_files(Some(files), cx);
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    /// Shows `files` in place of the files listed before, whose thumbnails it frees.
    fn show_pending_files(&mut self, files: Option<Vec<ApprovalFile>>, cx: &mut Context<Self>) {
        let shown = std::mem::replace(&mut self.pending_files, files);
        for preview in shown.into_iter().flatten().filter_map(|file| file.preview) {
            cx.drop_image(preview, None);
        }
    }

    /// How `draft` would be signed and encrypted, and with which keys: the approval card's lines.
    pub fn protection_lines(&self, draft: &LocalDraft) -> Vec<(&'static str, String)> {
        crate::openpgp::protection_lines(&self.store, draft)
    }

    /// Sends the message of agent send `send`, as the user approved it: handed over as
    /// [`Mail::send`] does, so it waits out the undo-send window. Its draft and that window.
    pub fn approve_agent_send(
        &mut self,
        send: u64,
        cx: &mut Context<Self>,
    ) -> Result<(u64, Duration), String> {
        let asked = self
            .store
            .agent_send(send)
            .map_err(|error| error.to_string())?
            .ok_or("the agent's send is gone")?;
        let draft = self
            .store
            .draft(asked.draft)
            .map_err(|error| error.to_string())?
            .ok_or("the agent's message is gone")?;
        let listed = self
            .pending_send
            .as_ref()
            .is_some_and(|(shown, _)| shown.id == send)
            && self.pending_files.is_some();
        if !listed {
            return Err("its attachments are still being read".into());
        }
        if !self
            .store
            .decide_agent_send(send, true)
            .map_err(|error| error.to_string())?
        {
            return Err("it was decided already".into());
        }
        self.pending_send = self.store.pending_agent_send().ok().flatten();
        self.load_pending_files(cx);
        let id = draft.id;
        let hold = self.send(draft, cx)?;
        cx.emit(MailEvent::Changed);
        Ok((id, hold))
    }

    /// Drops the message of agent send `send`, and tells the agent it was rejected.
    pub fn reject_agent_send(&mut self, send: u64, cx: &mut Context<Self>) -> Result<(), String> {
        self.store
            .decide_agent_send(send, false)
            .map_err(|error| error.to_string())?;
        self.pending_send = self.store.pending_agent_send().ok().flatten();
        self.load_pending_files(cx);
        cx.emit(MailEvent::Changed);
        cx.notify();
        Ok(())
    }

    /// Loads remote content in mail from `sender` from now on, or with `load` false blocks it.
    pub fn set_loads_remote_content(&mut self, sender: &str, load: bool) -> Result<(), String> {
        self.store
            .set_loads_remote_content(sender, load)
            .map_err(|error| error.to_string())
    }

    /// Holds mail sent from now on for `seconds` before it goes, 5 to 30.
    pub fn set_undo_send(&mut self, seconds: u32) -> Result<(), String> {
        self.store
            .set_undo_send_seconds(seconds)
            .map_err(|error| error.to_string())
    }

    /// Takes `draft` back from being sent, while its undo-send window lasts: the draft to write
    /// on, or `None` once it is on its way.
    pub fn unsend(&mut self, draft: u64, cx: &mut Context<Self>) -> Result<Option<LocalDraft>, String> {
        if !self.store.unsend(draft).map_err(|error| error.to_string())? {
            return Ok(None);
        }
        self.sending.remove(&draft);
        cx.notify();
        self.store.draft(draft).map_err(|error| error.to_string())
    }

    /// Cancels the scheduled `draft` of `account` and discards it, unless it is on its way:
    /// whether it was.
    pub fn delete_scheduled(
        &mut self,
        account: AccountId,
        draft: u64,
        cx: &mut Context<Self>,
    ) -> Result<bool, String> {
        let unsent = self.unsend(draft, cx)?.is_some();
        if unsent {
            self.discard_draft(account, draft, cx);
        }
        Ok(unsent)
    }

    /// Sends at once the mail waiting out its undo-send window, as quitting asks. The future
    /// waits up to [`QUIT_SEND`] for each account's worker to finish a send round with it,
    /// blocking: GPUI polls it only once it has dropped the windows.
    pub(crate) fn send_held_now(&mut self) -> impl Future<Output = ()> + use<> {
        let held = self.store.send_held_now().is_ok_and(|held| held > 0);
        let rounds: Vec<_> = self
            .accounts
            .iter()
            .filter_map(|state| state.worker.as_ref())
            .filter(|_| held)
            .filter_map(|worker| {
                let (done, round) = oneshot::channel();
                worker.rounds.send(done).ok()?;
                worker.send.notify_one();
                Some(round)
            })
            .collect();
        let runtime = self.runtime.as_ref().map(|runtime| runtime.handle().clone());
        async move {
            if let Some(runtime) = runtime.filter(|_| !rounds.is_empty()) {
                runtime.block_on(wait_for_rounds(rounds, QUIT_SEND));
            }
        }
    }

    /// Cancels the saves of `draft` to the Drafts mailbox still queued and queues deleting the
    /// ones made.
    fn delete_saved_draft(&mut self, account: AccountId, draft: u64, cx: &mut Context<Self>) {
        if let Err(error) = self.store.delete_draft_saves(account, draft) {
            log::warn!("the saves of draft {draft} weren't deleted: {error}");
        }
        if let Some(worker) = self.worker(account) {
            worker.wake.notify_one();
        }
        cx.emit(MailEvent::Changed);
    }

    fn account(&self, account: AccountId) -> Option<&Account> {
        let state = self.accounts.iter().find(|state| state.account.id == account)?;
        Some(&state.account)
    }

    /// Whether `message`'s body is stored, asking `account`'s worker to download it when it isn't.
    pub fn body(&mut self, account: AccountId, message: MessageId) -> BodyState {
        self.request_body(account, message, self.settings.max_body)
    }

    /// As [`Mail::body`] for a message over the size limit, which downloads whatever its size.
    pub fn download_anyway(&mut self, account: AccountId, message: MessageId) -> BodyState {
        self.fetches.remove(&message);
        self.request_body(account, message, u64::MAX)
    }

    fn request_body(&mut self, account: AccountId, message: MessageId, up_to: u64) -> BodyState {
        let stored = self.store.message(message).ok().flatten();
        if stored.is_some_and(|stored| stored.body_fetched) {
            return BodyState::Downloaded;
        }
        match self.fetches.get(&message) {
            Some(Fetch::Pending) => return BodyState::Fetching,
            Some(Fetch::Offline) => return BodyState::Offline,
            Some(Fetch::TooLarge) => return BodyState::TooLarge,
            Some(Fetch::Failed(error)) => return BodyState::Failed(error.clone()),
            None => {}
        }
        let online = self.online(account);
        let Some(worker) = self.worker(account).filter(|_| online) else {
            return BodyState::Offline;
        };
        if worker.bodies.send(BodyRequest { message, up_to }).is_err() {
            return BodyState::Offline;
        }
        self.fetches.insert(message, Fetch::Pending);
        BodyState::Fetching
    }

    /// Writes `download`'s attachment to its file off the UI thread: decoded from the stored
    /// message when that holds it, otherwise from the copy kept when it last downloaded, or
    /// streamed from the server.
    pub fn download(&self, download: Download, cx: &mut Context<Self>) -> Task<Result<(), String>> {
        let bodies = self.bodies();
        let worker = self
            .online_worker(download.account)
            .map(|worker| worker.files.clone());
        cx.background_spawn(async move {
            if download.attachment.stored {
                let raw = bodies
                    .open(download.message)?
                    .ok_or("the downloaded copy is missing")?
                    .raw;
                let content = mail_mime::part_content(&raw, &download.attachment.part)
                    .ok_or("the downloaded copy doesn't hold it")?;
                let mut file = staged(&download.to).map_err(|error| error.to_string())?;
                file.write_all(&content).map_err(|error| error.to_string())?;
                put_in_place(file, &download.to).map_err(|error| error.to_string())?;
                download.transfer.wrote(content.len());
                return Ok(());
            }
            let mut own = bodies.own_store()?;
            if write_kept(&mut own, &download).map_err(|error| error.to_string())? {
                return Ok(());
            }
            drop(own);
            let worker = worker.ok_or("you're offline")?;
            let (done, answer) = oneshot::channel();
            worker
                .send((download, done))
                .map_err(|_| "the connection closed")?;
            answer
                .await
                .unwrap_or_else(|_| Err("the connection closed".into()))
        })
    }

    /// The inline `images` of `message`, by index, kept when they last downloaded or that
    /// download from `account`'s server.
    pub fn fetch_inline(
        &self,
        account: AccountId,
        message: MessageId,
        images: Vec<(usize, Attachment)>,
        cx: &mut Context<Self>,
    ) -> Task<Vec<(usize, Vec<u8>)>> {
        let bodies = self.bodies();
        let worker = self.online_worker(account).map(|worker| worker.inline.clone());
        cx.background_spawn(async move {
            let (mut fetched, mut left) = (Vec::new(), Vec::new());
            for (index, attachment) in images {
                match bodies.with_store(|store| Ok(kept(store, message, &attachment.part))) {
                    Ok(Some(image)) => fetched.push((index, image)),
                    _ => left.push((index, attachment)),
                }
            }
            if let Some(worker) = worker.filter(|_| !left.is_empty()) {
                let (done, answer) = oneshot::channel();
                if worker.send((message, left, done)).is_ok() {
                    fetched.extend(answer.await.unwrap_or_default());
                }
            }
            fetched
        })
    }

    fn online_worker(&self, account: AccountId) -> Option<&Worker> {
        self.worker(account).filter(|_| self.online(account))
    }

    /// Forgets that the body of `message` failed to download, and asks for it again.
    pub fn retry(&mut self, account: AccountId, message: MessageId) -> BodyState {
        self.fetches.remove(&message);
        self.body(account, message)
    }

    /// Wakes `account`'s sync to connect again now rather than after its pause, and shows it
    /// connecting. After a network failure the worker skips the rest of the pause. A sync that
    /// stopped starts afresh with the saved password.
    pub fn retry_sync(&mut self, account: AccountId, cx: &mut Context<Self>) {
        let stopped = self
            .accounts
            .iter()
            .position(|state| state.account.id == account && matches!(state.status, Status::Stopped(_)));
        if let Some(index) = stopped {
            let Account { host, username, .. } = &self.accounts[index].account;
            match self.profile.passwords.get(host, username) {
                Ok(Some(password)) => self.start(index, password),
                Ok(None) => self.set_status(account, Status::NoPassword),
                Err(error) => self.set_status(account, Status::Stopped(error.to_string())),
            }
            cx.emit(MailEvent::Changed);
            cx.notify();
            return;
        }
        let Some(worker) = self.worker(account) else {
            return;
        };
        worker.wake.notify_one();
        self.set_status(account, Status::Syncing);
        cx.emit(MailEvent::Changed);
        cx.notify();
    }

    /// The next page of `search`, `account`'s "Search on server", on a connection of its own.
    pub fn search_server(&mut self, account: AccountId, search: ServerSearch, cx: &App) -> Task<ServerPage> {
        #[cfg(test)]
        if let Some(server) = self.fake_imap.clone() {
            let connecting = async move {
                let mut imap = server.session();
                imap.login("ada", "secret").await?;
                Ok(imap)
            };
            let page = self
                .runtime
                .get_or_insert_with(runtime)
                .block_on(next_page(search, connecting));
            return Task::ready(Some(page));
        }
        let login = self
            .worker(account)
            .filter(|_| self.online(account))
            .map(|worker| worker.login.clone());
        let Some(login) = login else {
            let offline = Error::Network("the account is offline".into());
            return Task::ready(Some((search, Err(offline))));
        };
        let page = self
            .runtime
            .get_or_insert_with(runtime)
            .spawn(next_page(search, async move { login.connect().await }));
        cx.background_spawn(async move { page.await.ok() })
    }

    /// Whether `account` syncs: its server was reached and may be again.
    pub fn online(&self, account: AccountId) -> bool {
        self.accounts
            .iter()
            .find(|state| state.account.id == account)
            .is_some_and(|state| matches!(state.status, Status::Syncing | Status::UpToDate))
    }

    fn worker(&self, account: AccountId) -> Option<&Worker> {
        self.accounts
            .iter()
            .find(|state| state.account.id == account)?
            .worker
            .as_ref()
    }

    /// Logs in to check the account and keeps its password in the keyring, both off the UI
    /// thread, then saves the account and starts syncing it. An account with the same login is
    /// updated in place, so adding it again fixes its password.
    pub fn add_account(&mut self, new: NewAccount, cx: &mut Context<Self>) -> Task<Result<(), AccountError>> {
        self.add(new, false, cx)
    }

    /// Adds `new`, or saves it over `editing`, without signing in to its SMTP server, which the
    /// user was told is out of reach.
    pub fn save_anyway(
        &mut self,
        editing: Option<AccountId>,
        new: NewAccount,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), AccountError>> {
        match editing {
            Some(account) => self.edit(account, new, true, cx),
            None => self.add(new, true, cx),
        }
    }

    fn add(
        &mut self,
        new: NewAccount,
        smtp_anyway: bool,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), AccountError>> {
        let account = Account {
            id: self.next_account_id(),
            name: None,
            protocol: engine::Protocol::Imap,
            host: new.host.clone(),
            port: new.port,
            tls: TlsMode::Implicit,
            username: new.username.clone(),
            smtp: smtp_server(&new),
            identities: Identities::new(Identity {
                name: None,
                email: new.email.clone(),
                reply_to: None,
                signature: String::new(),
            }),
            oauth: new.oauth,
        };
        self.check_and_save(account, new.password, smtp_anyway, None, cx)
    }

    /// Checks and saves `account` with what the user changed. An empty password keeps the saved
    /// one while the account signs in the same way, so a refresh token never goes out as a
    /// password; the password under a login the account no longer uses leaves the keyring.
    pub fn edit_account(
        &mut self,
        account: AccountId,
        edited: NewAccount,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), AccountError>> {
        self.edit(account, edited, false, cx)
    }

    fn edit(
        &mut self,
        account: AccountId,
        edited: NewAccount,
        smtp_anyway: bool,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), AccountError>> {
        let Some(previous) = self.account(account).cloned() else {
            return Task::ready(Err(String::from("The account was removed.").into()));
        };
        let smtp = smtp_server(&edited);
        let password = match edited.password.is_empty() {
            true if previous.oauth != edited.oauth => Ok(None),
            true => self.profile.passwords.get(&previous.host, &previous.username),
            false => Ok(Some(edited.password)),
        };
        let password = match password {
            Ok(Some(password)) => password,
            Ok(None) => {
                return Task::ready(Err(AccountError::new(
                    AccountField::Password,
                    "Enter the app password.",
                )));
            }
            Err(error) => return Task::ready(Err(error.to_string().into())),
        };
        let default = previous.identities.default_identity();
        let mut identities = Identities::new(Identity {
            email: edited.email,
            ..default.clone()
        });
        for identity in previous.identities.all() {
            if identity != default {
                identities.add(identity);
            }
        }
        let account = Account {
            id: account,
            name: None,
            protocol: engine::Protocol::Imap,
            smtp,
            host: edited.host,
            port: edited.port,
            tls: TlsMode::Implicit,
            username: edited.username,
            identities,
            oauth: edited.oauth,
        };
        self.check_and_save(account, password, smtp_anyway, Some(previous), cx)
    }

    fn check_and_save(
        &mut self,
        account: Account,
        password: String,
        smtp_anyway: bool,
        previous: Option<Account>,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), AccountError>> {
        let credential = match self.credential(&account, password) {
            Ok(credential) => credential,
            Err(error) => return Task::ready(Err(error.into())),
        };
        let login = Login::new(&account, credential, self.profile.tls.clone());
        let logging_in = self.log_in(login.clone(), smtp_anyway);
        let passwords = self.profile.passwords.clone();
        let moved = previous
            .as_ref()
            .is_some_and(|previous| !same_login(previous, &account));
        let checked = account.clone();
        let check = self.runtime.get_or_insert_with(runtime).spawn(async move {
            logging_in.await?;
            let secret = login.credential.secret();
            let keep = move || -> Result<String, PasswordError> {
                passwords.set(&login.account.host, &login.account.username, &secret)?;
                match previous {
                    Some(previous) if !same_login(&previous, &checked) => {
                        passwords.delete(&previous.host, &previous.username)?;
                    }
                    _ => {}
                }
                Ok(secret)
            };
            tokio::task::spawn_blocking(keep)
                .await
                .map_err(|error| error.to_string())?
                .map_err(|error| AccountError::from(error.to_string()))
        });
        cx.spawn(async move |this, cx| {
            let password = check.await.map_err(|error| error.to_string())??;
            let closed = |_| "The window closed.".to_owned();
            if moved
                && let Some(mut worker) = this.update(cx, |mail, _| mail.stop(account.id)).map_err(closed)?
            {
                worker.task.abort();
                (&mut worker.task).await.ok();
            }
            this.update(cx, |mail, cx| mail.save_account(account, password, cx))
                .map_err(closed)?
                .map_err(AccountError::from)
        })
    }

    /// Calls `account` `name`, or by its address when `name` is blank. Sync goes on as it was.
    pub fn rename_account(
        &mut self,
        account: AccountId,
        name: &str,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let state = self
            .accounts
            .iter_mut()
            .find(|state| state.account.id == account)
            .ok_or("The account was removed.")?;
        let mut renamed = state.account.clone();
        renamed.name = Some(name.trim().to_owned()).filter(|name| !name.is_empty());
        self.store
            .save_account(&renamed)
            .map_err(|error| error.to_string())?;
        state.account = renamed;
        cx.emit(MailEvent::Changed);
        cx.notify();
        Ok(())
    }

    /// Shows `account` with the picture at `path`, read and scaled down off the UI thread.
    pub fn choose_photo(
        &self,
        account: AccountId,
        path: PathBuf,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), String>> {
        let store = self.bodies();
        let reading = cx.background_spawn(async move {
            let png = photo::read(&path)?;
            store.with_store(|store| {
                store
                    .set_account_photo(account, Some(&png))
                    .map_err(|error| error.to_string())
            })?;
            Ok::<_, String>(Photo::decode(&png))
        });
        cx.spawn(async move |this, cx| {
            let photo = reading.await?;
            this.update(cx, |mail, cx| mail.show_photo(account, photo, cx))
                .ok();
            Ok(())
        })
    }

    pub fn remove_photo(&mut self, account: AccountId, cx: &mut Context<Self>) -> Result<(), String> {
        self.store
            .set_account_photo(account, None)
            .map_err(|error| error.to_string())?;
        self.show_photo(account, None, cx);
        Ok(())
    }

    fn show_photo(&mut self, account: AccountId, photo: Option<Photo>, cx: &mut Context<Self>) {
        let Some(state) = self.accounts.iter_mut().find(|state| state.account.id == account) else {
            return;
        };
        if let Some(old) = std::mem::replace(&mut state.photo, photo) {
            old.drop_images(cx);
        }
        cx.emit(MailEvent::Changed);
        cx.notify();
    }

    /// Takes `account`'s worker away, for its caller to wait until it stops.
    fn stop(&mut self, account: AccountId) -> Option<Worker> {
        self.accounts
            .iter_mut()
            .find(|state| state.account.id == account)?
            .worker
            .take()
    }

    /// Logs in to `account`'s servers with its saved password, off the UI thread, and logs out
    /// again.
    pub fn test_account(&mut self, account: AccountId, cx: &App) -> Task<Result<(), String>> {
        let Some(account) = self.account(account).cloned() else {
            return Task::ready(Err("The account was removed.".into()));
        };
        let password = match self.profile.passwords.get(&account.host, &account.username) {
            Ok(Some(password)) => password,
            Ok(None) => return Task::ready(Err("No password saved. Edit the account to enter it.".into())),
            Err(error) => return Task::ready(Err(error.to_string())),
        };
        let credential = match self.saved_credential(&account, password) {
            Ok(credential) => credential,
            Err(error) => return Task::ready(Err(error)),
        };
        let login = Login::new(&account, credential, self.profile.tls.clone());
        let logging_in = self.log_in(login, false);
        let checking = self.runtime.get_or_insert_with(runtime).spawn(logging_in);
        cx.background_spawn(async move {
            checking
                .await
                .map_err(|error| error.to_string())?
                .map_err(|error| error.to_string())
        })
    }

    /// Stops syncing `account` and takes it away at once, then removes it with all its mail
    /// from the store, on a connection of its own as that can take a while, and its password
    /// from the keyring. A failure is announced as a problem.
    pub fn remove_account(&mut self, account: AccountId, cx: &mut Context<Self>) -> Task<()> {
        let Some(index) = self.accounts.iter().position(|state| state.account.id == account) else {
            return Task::ready(());
        };
        let AccountState {
            account: removed,
            photo,
            ..
        } = self.accounts.remove(index);
        if let Some(photo) = photo {
            photo.drop_images(cx);
        }
        self.removing.insert(account);
        self.settings.agents.forget(account);
        self.settings.junk.forget(account);
        crate::settings::publish(&self.settings, cx);
        cx.emit(MailEvent::Changed);
        cx.notify();
        let (database, key) = (self.profile.database.clone(), self.profile.key.clone());
        let passwords = self.profile.passwords.clone();
        let email = removed.identities.default_identity().email;
        let removing = self.runtime.get_or_insert_with(runtime).spawn_blocking(move || {
            Store::open(&database, &key)?.remove_account(account)?;
            if let Err(error) = passwords.delete(&removed.host, &removed.username) {
                log::warn!("{error}");
            }
            Ok::<_, mail_store::Error>(())
        });
        cx.spawn(async move |this, cx| {
            let removed = match removing.await {
                Ok(removed) => removed.map_err(|error| error.to_string()),
                Err(error) => Err(error.to_string()),
            };
            this.update(cx, |mail, cx| {
                mail.removing.remove(&account);
                if let Err(error) = removed {
                    cx.emit(MailEvent::Problem(format!(
                        "Couldn't delete the mail of {email}: {error}"
                    )));
                }
                cx.emit(MailEvent::Changed);
                cx.notify();
            })
            .ok();
        })
    }

    /// Logs in to the account's IMAP server with `login` and out again, then to its SMTP server
    /// unless it is saved `smtp_anyway`, explaining a refusal.
    fn log_in(
        &self,
        login: Login,
        smtp_anyway: bool,
    ) -> impl Future<Output = Result<(), AccountError>> + Send + 'static {
        #[cfg(test)]
        let fake = self.fake_imap.clone();
        let submission = self.profile.smtp;
        async move {
            let account = &login.account;
            let imap = async {
                #[cfg(test)]
                if let Some(server) = fake {
                    let mut imap = server.session();
                    let secret = match &login.credential {
                        Credential::Password(password) => password.clone(),
                        Credential::OAuth(grant) => grant.access_token()?,
                    };
                    return imap.login(&account.username, &secret).await;
                }
                login.connect().await.map(drop)
            };
            imap.await.map_err(|error| explain(&error, account))?;
            if smtp_anyway {
                return Ok(());
            }
            let smtp = async { submission(&account.smtp, &login.credential)?.sign_in().await };
            answer_within(imap::CONNECT_TIMEOUT, smtp)
                .await
                .map_err(|error| explain_smtp(&error, account))
        }
    }

    /// Past every account's id, including those still being removed or whose removal failed,
    /// whose rows a new account must not share.
    fn next_account_id(&self) -> AccountId {
        let stored = self.store.accounts().unwrap_or_default();
        let ids = self.accounts.iter().map(|state| state.account.id.0);
        let ids = ids.chain(stored.iter().map(|account| account.id.0));
        let last = ids.chain(self.removing.iter().map(|id| id.0)).max();
        AccountId(last.unwrap_or(0) + 1)
    }

    fn save_account(
        &mut self,
        mut account: Account,
        password: String,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let existing = self
            .accounts
            .iter()
            .position(|state| state.account.id == account.id)
            .or_else(|| {
                self.accounts
                    .iter()
                    .position(|state| same_login(&state.account, &account))
            });
        if let Some(index) = existing {
            account.id = self.accounts[index].account.id;
            account.name = self.accounts[index].account.name.clone();
            if !same_login(&self.accounts[index].account, &account) {
                self.store
                    .forget_server(account.id)
                    .map_err(|error| error.to_string())?;
            }
        }
        self.store
            .save_account(&account)
            .map_err(|error| error.to_string())?;
        let index = match existing {
            Some(index) => {
                self.set_failing_since(account.id, None);
                self.accounts[index].account = account;
                self.accounts[index].worker = None;
                self.fetches.retain(|_, fetch| !matches!(fetch, Fetch::Pending));
                index
            }
            None => {
                match self.store.settings() {
                    Ok(settings) => {
                        self.settings = settings;
                        crate::settings::publish(&self.settings, cx);
                    }
                    Err(error) => log::warn!("reading the settings: {error}"),
                }
                self.accounts.push(AccountState {
                    account,
                    status: Status::NoPassword,
                    progress: None,
                    synced_at: None,
                    failing_since: None,
                    photo: None,
                    worker: None,
                });
                self.accounts.len() - 1
            }
        };
        self.start(index, password);
        cx.emit(MailEvent::Changed);
        cx.notify();
        Ok(())
    }

    fn receive(&mut self, reports: Vec<Report>, cx: &mut Context<Self>) {
        let mut changed = false;
        for report in reports {
            match report {
                Report::Sync(account, event) => {
                    changed = true;
                    let mut progress = None;
                    let status = match event {
                        SyncEvent::Progress { mailbox, done, total } => {
                            progress = Some(SyncProgress { mailbox, done, total });
                            Status::Syncing
                        }
                        SyncEvent::Watching => Status::UpToDate,
                        SyncEvent::Retrying {
                            error: Error::Certificate(_),
                            ..
                        } => Status::Untrusted,
                        SyncEvent::Retrying { .. } => Status::Offline,
                        SyncEvent::Refused { action, error, .. } => {
                            cx.emit(MailEvent::Problem(refusal(&action, &error)));
                            continue;
                        }
                        SyncEvent::Failed { mailbox, error } => {
                            if self.announced_failures.insert((account, mailbox.clone())) {
                                let email = self.email(account).unwrap_or_default();
                                let problem = format!("Couldn't sync {mailbox} for {email}: {error}");
                                cx.emit(MailEvent::Problem(problem));
                            }
                            continue;
                        }
                        SyncEvent::TooLarge { .. } => continue,
                    };
                    let caught_up = status == Status::UpToDate;
                    if caught_up {
                        self.fetches.retain(|_, fetch| !matches!(fetch, Fetch::Offline));
                        self.save_drafts_back_from_trash(cx);
                    }
                    self.set_status(account, status);
                    if progress.is_some() {
                        self.set_failing_since(account, None);
                    }
                    if let Some(state) = self.accounts.iter_mut().find(|state| state.account.id == account) {
                        if let Some(progress) = progress {
                            state.progress = Some(progress);
                        }
                        if caught_up {
                            state.synced_at = Some(SystemTime::now());
                        }
                    }
                }
                Report::Stopped(account, status) => {
                    changed = true;
                    self.set_status(account, status);
                }
                Report::Body(account, message, result) => {
                    match result {
                        Ok(()) => self.fetches.remove(&message),
                        Err(Error::Network(_)) if !self.online(account) => {
                            self.fetches.insert(message, Fetch::Offline)
                        }
                        Err(Error::TooLarge) => self.fetches.insert(message, Fetch::TooLarge),
                        Err(error) => self.fetches.insert(message, Fetch::Failed(error.to_string())),
                    };
                    cx.emit(MailEvent::Body(message));
                }
                Report::Skipped(message) => {
                    self.fetches.remove(&message);
                    cx.emit(MailEvent::Body(message));
                }
                Report::Inbox(change) => cx.emit(MailEvent::Inbox(change)),
                Report::Filtered => changed = true,
                Report::Sending(account, outcomes) => {
                    changed = true;
                    for (draft, outcome) in outcomes {
                        self.sent_or_not(account, draft, outcome, cx);
                    }
                }
            }
        }
        if changed {
            cx.emit(MailEvent::Changed);
        }
        cx.notify();
    }

    fn sent_or_not(&mut self, account: AccountId, draft: u64, outcome: Sending, cx: &mut Context<Self>) {
        self.sending.remove(&draft);
        match outcome {
            Sending::Sent => {
                self.announced_waiting.remove(&draft);
                self.delete_saved_draft(account, draft, cx);
                cx.emit(MailEvent::Sent);
            }
            Sending::Waiting => {
                if self.announced_waiting.insert(draft) {
                    cx.emit(MailEvent::Queued);
                }
            }
            Sending::Failed(problem) => {
                self.announced_waiting.remove(&draft);
                if let Ok(Some(back)) = self.store.draft(draft) {
                    self.save_draft_to_server(back, cx);
                }
                cx.emit(MailEvent::Problem(problem));
            }
        }
    }

    fn email(&self, account: AccountId) -> Option<String> {
        let state = self.accounts.iter().find(|state| state.account.id == account)?;
        Some(state.email())
    }

    pub(crate) fn set_status(&mut self, account: AccountId, status: Status) {
        if let Some(state) = self.accounts.iter_mut().find(|state| state.account.id == account) {
            if status != Status::Syncing {
                state.progress = None;
            }
            let since = match status {
                Status::UpToDate => None,
                Status::Syncing | Status::NoPassword => state.failing_since,
                Status::Offline | Status::Untrusted | Status::LoginRefused | Status::Stopped(_) => {
                    state.failing_since.or_else(|| Some(SystemTime::now()))
                }
            };
            state.status = status;
            self.set_failing_since(account, since);
        }
    }

    /// Keeps when `account`'s trouble started, for the next run too.
    pub(crate) fn set_failing_since(&mut self, account: AccountId, since: Option<SystemTime>) {
        if let Some(state) = self.accounts.iter_mut().find(|state| state.account.id == account)
            && state.failing_since != since
        {
            state.failing_since = since;
            if let Err(error) = self.store.set_failing_since(account, since) {
                log::warn!("can't save since when an account fails: {error}");
            }
        }
    }

    #[cfg(any(test, feature = "driver"))]
    pub(crate) fn report_sync(&mut self, account: AccountId, event: SyncEvent, cx: &mut Context<Self>) {
        self.receive(vec![Report::Sync(account, event)], cx);
    }

    #[cfg(test)]
    pub(crate) fn report_body(
        &mut self,
        account: AccountId,
        message: MessageId,
        result: engine::Result<()>,
        cx: &mut Context<Self>,
    ) {
        self.receive(vec![Report::Body(account, message, result)], cx);
    }
}

fn refusal(action: &Action, error: &Error) -> String {
    let count = |messages: usize| match messages {
        1 => "1 message".to_owned(),
        count => format!("{count} messages"),
    };
    let asked = match action {
        Action::Move { messages, to } => format!("move {} to {to}", count(messages.uids.len())),
        Action::MoveBack { message_ids, to, .. } => {
            format!("move {} back to {to}", count(message_ids.len()))
        }
        Action::Delete { messages } => format!("delete {} for good", count(messages.uids.len())),
        Action::Trash { messages } => format!("move {} to Trash", count(messages.uids.len())),
        Action::Archive { messages } => format!("archive {}", count(messages.uids.len())),
        Action::Junk { messages, junk } => {
            let kind = if *junk { "junk" } else { "not junk" };
            format!("mark {} as {kind}", count(messages.uids.len()))
        }
        Action::Flag {
            messages,
            mode,
            flags,
        } => {
            let messages = count(messages.uids.len());
            match (mode, flags.seen, flags.flagged) {
                (StoreMode::Add, true, false) => format!("mark {messages} as read"),
                (StoreMode::Remove, true, false) => format!("mark {messages} as unread"),
                (StoreMode::Add, false, true) => format!("flag {messages}"),
                (StoreMode::Remove, false, true) => format!("unflag {messages}"),
                _ => format!("change the flags of {messages}"),
            }
        }
        Action::AppendDraft { .. } => "save a draft".to_owned(),
        Action::CreateMailbox { name } => format!("create the folder {name}"),
        Action::RenameMailbox { from, to } => format!("rename the folder {from} to {to}"),
        Action::DeleteMailbox { name } => format!("delete the folder {name}"),
    };
    format!("The server refused to {asked}: {error}")
}

fn same_login(one: &Account, other: &Account) -> bool {
    one.host.eq_ignore_ascii_case(&other.host) && one.username == other.username
}

/// Where `new` submits mail: the server in the form, else one named like the IMAP server.
fn smtp_server(new: &NewAccount) -> SmtpServer {
    new.smtp
        .clone()
        .unwrap_or_else(|| SmtpServer::named_like(&new.host, &new.username))
}

/// One worker thread: the UI never waits on it, and mail is I/O bound.
fn runtime() -> Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .thread_name("mail-sync")
        .enable_all()
        .build()
        .expect("start the mail runtime")
}

fn explain(error: &Error, account: &Account) -> AccountError {
    let (field, message, detail) = match (error, account.oauth) {
        (Error::Auth(_), Some(provider)) => (
            AccountField::Form,
            format!("{} refused the sign-in. Sign in again.", provider.name()),
            None,
        ),
        (Error::Auth(_), None) => (
            AccountField::Password,
            "The server refused the login. Check the username and app password.".to_owned(),
            None,
        ),
        (Error::Network(detail), _) => (
            AccountField::ImapHost,
            format!(
                "Can't reach {}:{}. Check the server and port.",
                account.host, account.port
            ),
            Some(detail.clone()),
        ),
        (Error::Certificate(detail), _) => (
            AccountField::Certificate,
            format!(
                "{} can't prove who it is: its certificate didn't pass the check, so Merle stopped before \
                 signing in.",
                account.host
            ),
            Some(detail.clone()),
        ),
        (other, _) => (
            AccountField::ImapHost,
            format!("{} answered in a way Merle doesn't understand.", account.host),
            Some(other.to_string()),
        ),
    };
    AccountError {
        field,
        message,
        detail,
    }
}

/// Why `account`'s SMTP server can't be used, though its IMAP server took the same credential.
fn explain_smtp(error: &Error, account: &Account) -> AccountError {
    let SmtpServer { host, port, .. } = &account.smtp;
    let (field, message, detail) = match error {
        Error::Auth(detail) => {
            let then = match account.oauth {
                Some(_) => "then sign in again",
                None => "and that the app password may send mail",
            };
            (
                AccountField::SmtpUsername,
                format!("{host} refused the login for sending mail. Check the SMTP username, {then}."),
                detail.clone(),
            )
        }
        Error::Network(detail) => (
            AccountField::SmtpUnreachable,
            format!("Can't reach {host}:{port}, so mail can't be sent for now. Check the server and port."),
            detail.clone(),
        ),
        Error::Busy { reason, .. } | Error::TooManyConnections(reason) | Error::Deferred(reason) => (
            AccountField::SmtpUnreachable,
            format!("{host}:{port} is busy, so mail can't be sent for now. Try again in a few minutes."),
            reason.clone(),
        ),
        other => (
            AccountField::SmtpHost,
            format!("Merle can't sign in securely at {host}:{port}. Check the server, port and security."),
            other.to_string(),
        ),
    };
    AccountError {
        field,
        message,
        detail: Some(detail),
    }
}

/// Ends the browser sign-in's wait, and so closes its loopback port, when the task waiting on it
/// is dropped: cancelled, or its window closed.
struct CancelOnDrop(oauth::CancelSignIn);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

/// Saves a refresh token the provider rotated in the keyring, where the old one was.
struct RotatedToken {
    passwords: Passwords,
    host: String,
    username: String,
}

impl oauth::RefreshKeeper for RotatedToken {
    fn keep(&self, refresh_token: String) {
        if let Err(error) = self.passwords.set(&self.host, &self.username, &refresh_token) {
            log::warn!("{error}");
        }
    }
}

#[derive(Clone)]
struct Login {
    account: Account,
    credential: Credential,
    tls: Arc<ClientConfig>,
}

impl Login {
    fn new(account: &Account, credential: Credential, tls: Arc<ClientConfig>) -> Login {
        Login {
            account: account.clone(),
            credential,
            tls,
        }
    }

    async fn connect(&self) -> engine::Result<Session> {
        imap::sign_in(
            &self.account,
            &self.credential,
            self.tls.clone(),
            imap::CONNECT_TIMEOUT,
        )
        .await
    }
}

/// `work`, or a network error once `limit` has passed without it finishing: a connection cut
/// without either end noticing stays silent forever.
async fn answer_within<T>(
    limit: Duration,
    work: impl Future<Output = engine::Result<T>>,
) -> engine::Result<T> {
    tokio::time::timeout(limit, work)
        .await
        .unwrap_or_else(|_| Err(no_answer(limit)))
}

/// `work`, or a network error once `limit` has passed since it started or `answered` was last
/// notified: a long download keeps going as long as its chunks keep coming.
async fn answer_while_answering<T>(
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

async fn next_page<S: ImapSession>(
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

/// Passes on what sync changed in the Inbox, once the junk filter has judged the mail that
/// arrived and moved the junk among it, which is left out: junk raises no notification. Mail that
/// can't be judged now, as when offline, is passed on and judged when more arrives. What an
/// earlier run of the app left is judged before any change.
async fn filter_inbox<S: ImapSession, C: Future<Output = engine::Result<S>>>(
    account: AccountId,
    connect: impl Fn() -> C,
    (database, key): (&Path, &Key),
    mut changes: UnboundedReceiver<InboxChange>,
    wake: &Notify,
    reports: &UnboundedSender<Report>,
) {
    let mut store = None;
    let mut change = None;
    loop {
        let mut moved = Vec::new();
        if !matches!(change, Some(InboxChange::Gone(_))) {
            let judging = async {
                let store = opened(&mut store, database, key)?;
                if store.junk_wanted(account)?.is_empty() {
                    return Ok(());
                }
                filter_junk(&mut connect().await?, store, account, &mut moved).await
            };
            if let Err(error) = answer_within(FILTER_TIMEOUT, judging).await {
                log::warn!("new mail wasn't checked for junk: {error}");
            }
        }
        if !moved.is_empty() {
            wake.notify_one();
            drop(reports.send(Report::Filtered));
        }
        if let Some(change) = change.and_then(|change| still_in_inbox(change, store.as_ref())) {
            drop(reports.send(Report::Inbox(change)));
        }
        change = changes.recv().await;
        if change.is_none() {
            return;
        }
    }
}

/// `change` without the arrivals `store` no longer has where they arrived; `None` when nothing is
/// left of it. The filter may have moved one while an earlier change was judged.
fn still_in_inbox(change: InboxChange, store: Option<&Store>) -> Option<InboxChange> {
    match change {
        InboxChange::Arrived(mut mail) => {
            if let Some(store) = store {
                mail.retain(|mail| !matches!(store.message_at(mail.key.mailbox, mail.key.uid), Ok(None)));
            }
            (!mail.is_empty()).then_some(InboxChange::Arrived(mail))
        }
        gone @ InboxChange::Gone(_) => Some(gone),
    }
}

/// Files the mail in the Inbox under categories whenever sync says some may be `due`, the mail
/// stored before there were any too. Mail that can't be filed now, as when offline, stays due, and
/// what was filed before that is reported all the same. A round that files nothing wakes nobody:
/// a sync woken while offline fails, says mail may be due and would start the next round at once.
async fn file_inbox(
    account: AccountId,
    login: &Login,
    (database, key): (&Path, &Key),
    due: &Notify,
    wake: &Notify,
    reports: &UnboundedSender<Report>,
) {
    let mut store = None;
    loop {
        let filing =
            async { file_due(account, login, opened(&mut store, database, key)?, wake, reports).await };
        if let Err(error) = filing.await {
            log::warn!("mail wasn't filed under a category yet: {error}");
        }
        due.notified().await;
    }
}

async fn file_due(
    account: AccountId,
    login: &Login,
    store: &mut Store,
    wake: &Notify,
    reports: &UnboundedSender<Report>,
) -> engine::Result<()> {
    let mut session = None;
    loop {
        let batch = store.file_due(account, FILED_PER_BATCH)?;
        if batch == Filed::default() {
            return Ok(());
        }
        let mut fetched = Ok(());
        if !batch.lacking.is_empty() {
            let fetching = async {
                let imap = match &mut session {
                    Some(imap) => imap,
                    None => session.insert(login.connect().await?),
                };
                file_lacking(imap, store, batch.lacking).await
            };
            fetched = answer_within(FILTER_TIMEOUT, fetching).await;
        }
        if batch.filed > 0 || fetched.is_ok() {
            if store.next_action(account)?.is_some() {
                wake.notify_one();
            }
            drop(reports.send(Report::Filtered));
        }
        fetched?;
        tokio::time::sleep(SNIPPETS_PAUSE).await;
    }
}

async fn download_files(
    login: &Login,
    (database, key): (&Path, &Key),
    mut files: UnboundedReceiver<FileWanted>,
) {
    let mut store = None;
    while let Some((download, done)) = files.recv().await {
        let result = if download.transfer.cancelled() {
            Err(cancelled())
        } else {
            match opened(&mut store, database, key) {
                Ok(store) => match login.connect().await {
                    Ok(mut imap) => stream_to_file(&mut imap, store, (database, key), &download).await,
                    Err(error) => Err(error),
                },
                Err(error) => Err(error.into()),
            }
        };
        drop(done.send(result.map_err(|error| error.to_string())));
    }
}

/// Inline images on a queue of their own, so they don't wait for a large file to download.
async fn download_inline_images(
    login: &Login,
    (database, key): (&Path, &Key),
    mut wanted: UnboundedReceiver<InlineWanted>,
) {
    let mut store = None;
    while let Some((message, images, done)) = wanted.recv().await {
        if done.is_closed() {
            continue;
        }
        let fetched = match (opened(&mut store, database, key), login.connect().await) {
            (Ok(store), Ok(mut imap)) => download_inline(&mut imap, store, message, images, &done).await,
            _ => Vec::new(),
        };
        drop(done.send(fetched));
    }
}

fn opened<'a>(store: &'a mut Option<Store>, database: &Path, key: &Key) -> mail_store::Result<&'a mut Store> {
    match store {
        Some(store) => Ok(store),
        None => Ok(store.insert(Store::open(database, key)?)),
    }
}

fn cancelled() -> Error {
    Error::Network("stopped".into())
}

#[allow(clippy::needless_pass_by_value)] // guard: used as a `map_err` callback, which hands the error over
fn unwritten(error: std::io::Error) -> Error {
    Error::Store(error.to_string())
}

/// A file beside `to` to write a download to, removed when dropped: a download that fails or is
/// stopped leaves whatever `to` held before.
fn staged(to: &Path) -> engine::Result<NamedTempFile> {
    NamedTempFile::new_in(folder_of(to)).map_err(unwritten)
}

fn folder_of(to: &Path) -> &Path {
    to.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

fn put_in_place(file: NamedTempFile, to: &Path) -> engine::Result<()> {
    file.persist(to).map(drop).map_err(|error| unwritten(error.error))
}

/// Writes the copy of `download`'s attachment kept when it last downloaded to its file; false,
/// with the file untouched, when none is kept.
fn write_kept(store: &mut Store, download: &Download) -> engine::Result<bool> {
    let mut file = staged(&download.to)?;
    let found = store.cached_part(download.message, &download.attachment.part, |chunk| {
        if download.transfer.cancelled() {
            return Err(cancelled());
        }
        file.write_all(chunk).map_err(unwritten)?;
        download.transfer.wrote(chunk.len());
        Ok(())
    })?;
    if found {
        put_in_place(file, &download.to)?;
    }
    Ok(found)
}

/// The kept `part` of `message`, if any.
fn kept(store: &mut Store, message: MessageId, part: &[u32]) -> Option<Vec<u8>> {
    let mut content = Vec::new();
    let found = store.cached_part(message, part, |chunk| {
        content.extend_from_slice(chunk);
        Ok::<_, Error>(())
    });
    found.unwrap_or(false).then_some(content)
}

/// Streams `download`'s attachment from the server to its file, untouched if that fails, and
/// then keeps a copy of what it streamed.
async fn stream_to_file(
    imap: &mut impl ImapSession,
    store: &mut Store,
    (database, key): (&Path, &Key),
    download: &Download,
) -> engine::Result<()> {
    stream_then_keep(imap, store, download, |copy| {
        drop(keep(database, key, download, copy));
    })
    .await
}

/// Writes `bytes` to `file`. When that fails, as on a full disk, drops the `spare` copy, whose
/// space that frees, and carries on from where it stopped.
fn write_over_spare<T>(
    file: &mut impl Write,
    mut bytes: &[u8],
    spare: &mut Option<T>,
) -> std::io::Result<()> {
    while !bytes.is_empty() {
        match file.write(bytes) {
            Ok(0) => return Err(std::io::ErrorKind::WriteZero.into()),
            Ok(written) => bytes = &bytes[written..],
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) => {
                spare.take().ok_or(error)?;
            }
        }
    }
    Ok(())
}

/// [`stream_to_file`] with the way to keep the copy given: once the file is in place it gets
/// the bytes streamed, from an unnamed file of their own beside it, unless they are more than
/// the store keeps. The saved file is never read back: the user may change it at once.
async fn stream_then_keep(
    imap: &mut impl ImapSession,
    store: &mut Store,
    download: &Download,
    keep: impl FnOnce(std::fs::File),
) -> engine::Result<()> {
    let mut file = staged(&download.to)?;
    let mut copy = tempfile::tempfile_in(folder_of(&download.to)).ok();
    let transfer = &download.transfer;
    let write = |decoded: &[u8]| {
        write_over_spare(&mut file, decoded, &mut copy).map_err(unwritten)?;
        transfer.wrote(decoded.len());
        if transfer.written() > mail_store::KEPT_PARTS_LIMIT
            || copy.as_mut().is_some_and(|copy| copy.write_all(decoded).is_err())
        {
            copy = None;
        }
        Ok(())
    };
    let streamed = stream_part(
        imap,
        store,
        download.message,
        &download.attachment,
        transfer,
        write,
    )
    .await;
    streamed?;
    put_in_place(file, &download.to)?;
    if let Some(mut copy) = copy
        && copy.rewind().is_ok()
    {
        keep(copy);
    }
    Ok(())
}

/// Starts keeping `copy`, the attachment `download` wrote, on a thread of its own: copying
/// hundreds of MiB into the database would hold up sync and sending.
fn keep(
    database: &Path,
    key: &Key,
    download: &Download,
    copy: impl std::io::Read + Send + 'static,
) -> tokio::task::JoinHandle<Result<(), String>> {
    let (database, key) = (database.to_owned(), key.clone());
    let (message, part) = (download.message, download.attachment.part.clone());
    tokio::task::spawn_blocking(move || {
        Store::open(&database, &key)
            .and_then(|mut store| store.cache_part(message, &part, std::io::BufReader::new(copy)))
            .map_err(|error| error.to_string())
            .inspect_err(|error| log::warn!("a downloaded attachment wasn't kept: {error}"))
    })
}

/// The inline `images` of `message`, by index, that download: until one fails or nobody waits
/// for them any more.
async fn download_inline(
    imap: &mut impl ImapSession,
    store: &mut Store,
    message: MessageId,
    images: Vec<(usize, Attachment)>,
    done: &oneshot::Sender<Vec<(usize, Vec<u8>)>>,
) -> Vec<(usize, Vec<u8>)> {
    let mut fetched = Vec::new();
    for (index, attachment) in images {
        if done.is_closed() {
            break;
        }
        let mut image = Vec::new();
        let keep = |decoded: &[u8]| {
            image.extend_from_slice(decoded);
            Ok(())
        };
        let streamed = stream_part(imap, store, message, &attachment, &Transfer::default(), keep).await;
        if streamed.is_err() {
            break;
        }
        if let Err(error) = store.cache_part(message, &attachment.part, image.as_slice()) {
            log::warn!("an inline image wasn't kept: {error}");
        }
        fetched.push((index, image));
    }
    fetched
}

/// Streams `attachment` of `message` to `write` a chunk at a time, decoded on the way unless the
/// server did, until it is done or `transfer` is cancelled.
async fn stream_part(
    imap: &mut impl ImapSession,
    store: &mut Store,
    message: MessageId,
    attachment: &Attachment,
    transfer: &Transfer,
    mut write: impl FnMut(&[u8]) -> engine::Result<()>,
) -> engine::Result<()> {
    let mut decoder = None;
    let mut decoded = Vec::new();
    let answered = Notify::new();
    let streaming = fetch_part(imap, store, message, &attachment.part, |chunk, bytes| {
        answered.notify_one();
        if transfer.cancelled() {
            return Err(cancelled());
        }
        let encoding = match bytes {
            PartBytes::Encoded => attachment.encoding,
            PartBytes::Decoded => TransferEncoding::Plain,
        };
        decoded.clear();
        decoder
            .get_or_insert_with(|| TransferDecoder::new(encoding))
            .decode(chunk, &mut decoded);
        write(&decoded)
    });
    answer_while_answering(CHUNK_TIMEOUT, &answered, streaming).await
}

/// Where and how an account submits mail.
struct Submission {
    account: Account,
    connect: fn(&SmtpServer, &Credential) -> engine::Result<Smtp>,
}

/// Sends the account's drafts handed over to be sent, each time it is woken, once the undo-send
/// window of each is over and, while some wait for the server, every [`SEND_RETRY`]. Each round
/// answers the requests for one in `asked` that came before it started.
async fn send_drafts(
    login: &Login,
    submission: &Submission,
    database: &Path,
    key: &Key,
    (wake, mut asked): (&Notify, UnboundedReceiver<RoundAsked>),
    reports: &UnboundedSender<Report>,
) {
    let account = submission.account.id;
    let mut store = None;
    let mut sender = Sender::default();
    loop {
        if store.is_none() {
            store = Store::open(database, key)
                .inspect_err(|error| log::warn!("the outbox can't open the store: {error}"))
                .ok();
        }
        let answers: Vec<_> = std::iter::from_fn(|| asked.try_recv().ok()).collect();
        let outcomes = match &mut store {
            Some(store) => sender.round(store, login, submission).await,
            None => Vec::new(),
        };
        for answer in answers {
            let _ = answer.send(());
        }
        let waiting = !sender.sent_copies.is_empty()
            || outcomes.iter().any(|(_, outcome)| *outcome == Sending::Waiting);
        if !outcomes.is_empty() {
            drop(reports.send(Report::Sending(account, outcomes)));
        }
        let held = store
            .as_ref()
            .and_then(|store| store.next_send_at(account).ok().flatten())
            .map(wait_for);
        let retry = waiting.then_some(SEND_RETRY);
        match held.into_iter().chain(retry).min() {
            Some(wait) => drop(tokio::time::timeout(wait, wake.notified()).await),
            None => wake.notified().await,
        }
    }
}

/// Waits until each of `rounds` is answered, or its worker gone, for at most `limit`.
async fn wait_for_rounds(rounds: Vec<oneshot::Receiver<()>>, limit: Duration) {
    let all = async {
        for round in rounds {
            drop(round.await);
        }
    };
    drop(tokio::time::timeout(limit, all).await);
}

#[derive(Default)]
struct Sender {
    /// Drafts handed over that went out or wait to, whose recipients are counted already.
    waiting: HashMap<u64, Waiting>,
    /// Sent mail whose copy in Sent is still due.
    sent_copies: Vec<Outbox>,
}

/// A draft built once, so every try sends the same message with the same Message-ID.
struct Waiting {
    message: Outgoing,
    /// Rounds that reached the server without it being sent.
    tries: u32,
}

impl Sender {
    async fn round(
        &mut self,
        store: &mut Store,
        login: &Login,
        submission: &Submission,
    ) -> Vec<(u64, Sending)> {
        let account = submission.account.id;
        let mut uncertain: Vec<_> = store
            .uncertain_drafts(account)
            .unwrap_or_default()
            .into_iter()
            .map(|draft| (draft.id, maybe_sent(store, draft)))
            .collect();
        let drafts = store
            .take_drafts_due(account, SystemTime::now())
            .unwrap_or_default();
        if drafts.is_empty() && self.sent_copies.is_empty() {
            return uncertain;
        }
        let handed_over: HashSet<u64> = drafts.iter().map(|draft| draft.id).collect();
        let outcomes = match login.connect().await {
            Err(error @ Error::Auth(_)) => failed_all(store, drafts, &error),
            Err(_) => self.wait(store, submission, drafts),
            Ok(mut imap) => match (submission.connect)(&submission.account.smtp, &login.credential) {
                Ok(mut smtp) => {
                    self.deliver(store, submission, &mut imap, &mut smtp, drafts)
                        .await
                }
                Err(error) => failed_all(store, drafts, &error),
            },
        };
        self.waiting.retain(|draft, _| {
            handed_over.contains(draft)
                && !outcomes
                    .iter()
                    .any(|(id, outcome)| id == draft && *outcome != Sending::Waiting)
        });
        uncertain.extend(outcomes);
        uncertain
    }

    /// Keeps `drafts` waiting while the server can't be reached, counting their recipients.
    fn wait(
        &mut self,
        store: &mut Store,
        submission: &Submission,
        drafts: Vec<LocalDraft>,
    ) -> Vec<(u64, Sending)> {
        drafts
            .into_iter()
            .map(|draft| {
                let outcome = match self.message(store, submission, &draft) {
                    Ok(message) => {
                        self.counted(store, &draft, message);
                        Sending::Waiting
                    }
                    Err(problem) => not_sent(store, draft.clone(), &problem),
                };
                (draft.id, outcome)
            })
            .collect()
    }

    /// Sends `drafts` in order until one has to wait, once the Sent copies still due are made.
    /// A draft still waiting after [`SEND_TRIES`] goes back to the drafts.
    async fn deliver(
        &mut self,
        store: &mut Store,
        submission: &Submission,
        imap: &mut impl ImapSession,
        smtp: &mut impl Transport,
        drafts: Vec<LocalDraft>,
    ) -> Vec<(u64, Sending)> {
        for copies in &mut self.sent_copies {
            drop(copies.flush(imap, smtp).await);
        }
        self.sent_copies.retain(|copies| !copies.is_empty());
        let server = &submission.account.smtp;
        let mut outcomes = Vec::new();
        for draft in drafts {
            let message = match self.message(store, submission, &draft) {
                Ok(message) => message,
                Err(problem) => {
                    outcomes.push((draft.id, not_sent(store, draft, &problem)));
                    continue;
                }
            };
            let mut outbox = Outbox::new(server_saves_sent(&server.host));
            let mut uncertain = |_: &Outgoing| {
                if let Err(error) = store.set_uncertain(draft.id, true) {
                    log::warn!("draft {} may be sent twice after a crash: {error}", draft.id);
                }
            };
            let sent = outbox.send(imap, smtp, message.clone(), &mut uncertain).await;
            let outcome = match sent {
                Ok(Delivery::Sent) => Sending::Sent,
                Ok(Delivery::Queued | Delivery::Held(_)) => Sending::Waiting,
                Err(Error::Uncertain(_)) => maybe_sent(store, draft.clone()),
                Err(error) => not_sent(store, draft.clone(), &error.to_string()),
            };
            let outcome = match outcome {
                Sending::Waiting => {
                    if let Err(error) = store.set_uncertain(draft.id, false) {
                        log::warn!("draft {} won't be sent again: {error}", draft.id);
                    }
                    let waiting = self.counted(store, &draft, message);
                    waiting.tries += 1;
                    if waiting.tries < SEND_TRIES {
                        Sending::Waiting
                    } else {
                        let problem = format!(
                            "{}:{} didn't take it after {SEND_TRIES} tries",
                            server.host, server.port
                        );
                        not_sent(store, draft.clone(), &problem)
                    }
                }
                Sending::Sent => {
                    self.counted(store, &draft, message);
                    if let Err(error) = store.remove_draft(draft.id) {
                        log::warn!("sent draft {} stays in the store: {error}", draft.id);
                    }
                    if !outbox.is_empty() {
                        self.sent_copies.push(outbox);
                    }
                    Sending::Sent
                }
                failed => failed,
            };
            let stop = outcome == Sending::Waiting;
            outcomes.push((draft.id, outcome));
            if stop {
                break;
            }
        }
        outcomes
    }

    /// The message `draft` goes out as: the one built for it before, or built now.
    fn message(
        &self,
        store: &mut Store,
        submission: &Submission,
        draft: &LocalDraft,
    ) -> Result<Outgoing, String> {
        if let Some(waiting) = self.waiting.get(&draft.id) {
            return Ok(waiting.message.clone());
        }
        let built = outgoing(&submission.account.identities, draft, Some(&*store))?;
        Ok(Outgoing {
            from: built.from.email.clone(),
            recipients: draft
                .recipients()
                .into_iter()
                .map(|address| address.email)
                .collect(),
            message: openpgp::outgoing(store, &built, draft)?,
        })
    }

    /// The entry of `draft`, sent or waiting as `message`, counting its recipients the first time.
    fn counted(&mut self, store: &mut Store, draft: &LocalDraft, message: Outgoing) -> &mut Waiting {
        self.waiting.entry(draft.id).or_insert_with(|| {
            let message_id = engine::message_id(&message.message).unwrap_or_default();
            if let Err(error) = store.record_sent(&message_id, &draft.recipients(), SystemTime::now()) {
                log::warn!("the recipients of draft {} weren't counted: {error}", draft.id);
            }
            Waiting { message, tries: 0 }
        })
    }
}

/// Puts `draft` back among the drafts being written, as not sent because of `problem`. An
/// agent's send of it is given back to the agents' limits.
fn not_sent(store: &mut Store, draft: LocalDraft, problem: &str) -> Sending {
    if let Err(error) = store.give_back_agent_send(draft.id) {
        log::warn!("agent send of draft {} stays counted: {error}", draft.id);
    }
    let subject = back_in_drafts(store, draft);
    Sending::Failed(format!(
        "Couldn't send {subject}: {problem}. It's in your drafts."
    ))
}

/// Puts `draft` back among the drafts being written, as possibly sent: the SMTP server had the
/// whole message when the connection or its answer was lost, so it isn't sent again by itself.
fn maybe_sent(store: &mut Store, draft: LocalDraft) -> Sending {
    let subject = back_in_drafts(store, draft);
    let mut letters = subject.chars();
    let subject: String = letters
        .next()
        .into_iter()
        .flat_map(char::to_uppercase)
        .chain(letters)
        .collect();
    Sending::Failed(format!(
        "{subject} may have gone out: the server didn't confirm it. Check Sent before sending it again; it's in your drafts."
    ))
}

/// Puts `draft` back among the drafts being written, and names it.
fn back_in_drafts(store: &mut Store, mut draft: LocalDraft) -> String {
    draft.sending = false;
    if let Err(error) = store.put_draft(&draft) {
        log::warn!("draft {} stays handed over: {error}", draft.id);
    }
    match draft.subject.trim() {
        "" => "the message".to_owned(),
        subject => format!("\u{201c}{subject}\u{201d}"),
    }
}

fn failed_all(store: &mut Store, drafts: Vec<LocalDraft>, error: &Error) -> Vec<(u64, Sending)> {
    let problem = error.to_string();
    drafts
        .into_iter()
        .map(|draft| (draft.id, not_sent(store, draft, &problem)))
        .collect()
}

/// What agents did over MCP, as the watcher sees it: the newest logged call, and the send that
/// waits for the user with its message, if any.
struct AgentActivity {
    end: u64,
    waiting: Option<u64>,
    pending: Option<(AgentSend, LocalDraft)>,
}

/// What changed since `seen` (the newest logged call and the send waiting), or `None`. The
/// waiting send's message is loaded only when the send is a different one.
fn agent_activity(store: &Store, seen: (u64, Option<u64>)) -> Option<AgentActivity> {
    let end = store.agent_log_end().unwrap_or(seen.0);
    let waiting = store.pending_agent_send_id().ok().flatten();
    if (end, waiting) == seen {
        return None;
    }
    let pending = waiting
        .filter(|&send| Some(send) != seen.1)
        .and_then(|_| store.pending_agent_send().ok().flatten());
    Some(AgentActivity {
        end,
        waiting,
        pending,
    })
}

/// Looks for agent activity every [`AGENT_CHECK`] on a store connection of its own, off the UI
/// thread, and applies what it finds.
fn watch_agents(profile: &Profile, cx: &mut Context<Mail>) -> Task<()> {
    let (database, key) = (profile.database.clone(), profile.key.clone());
    let (found, changes) = async_channel::bounded(1);
    let polling = cx.background_spawn({
        let timers = cx.background_executor().clone();
        async move {
            let Ok(store) = Store::open(&database, &key) else {
                return;
            };
            let mut seen = (0, None);
            loop {
                timers.timer(AGENT_CHECK).await;
                if let Some(activity) = agent_activity(&store, seen) {
                    seen = (activity.end, activity.waiting);
                    if found.send(activity).await.is_err() {
                        return;
                    }
                }
            }
        }
    });
    cx.spawn(async move |this, cx| {
        let _polling = polling;
        while let Ok(activity) = changes.recv().await {
            if this
                .update(cx, |mail, cx| mail.apply_agents(activity, cx))
                .is_err()
            {
                break;
            }
        }
    })
}

/// `draft` as the mime crate builds it, from the identity it is sent as, with its files read:
/// those `store` keeps from it, the rest from the disk.
fn outgoing(identities: &Identities, draft: &LocalDraft, store: Option<&Store>) -> Result<Draft, String> {
    let kept = |id| match store {
        Some(store) => store.read_kept_file(id),
        None => Err(std::io::ErrorKind::NotFound.into()),
    };
    let files = mail_mime::read_attachments(&draft.attachments, kept).map_err(|error| error.to_string())?;
    Ok(Draft::from_local(draft, identities, files))
}

/// Where an account stands once `watch_inbox` gave up with `error`.
fn stopped(error: &Error, pacing: &Pacing) -> Status {
    if pacing.needs_password() {
        Status::LoginRefused
    } else {
        Status::Stopped(error.to_string())
    }
}

async fn fetch_bodies(
    account: AccountId,
    login: &Login,
    database: &Path,
    key: &Key,
    mut requests: UnboundedReceiver<BodyRequest>,
    reports: &UnboundedSender<Report>,
) {
    let mut store = None;
    let mut session = None;
    while let Some(first) = requests.recv().await {
        let (BodyRequest { message, up_to }, skipped) = newest(first, &mut requests);
        for message in skipped {
            drop(reports.send(Report::Skipped(message)));
        }
        let result = fetch(login, database, key, &mut store, &mut session, message, up_to).await;
        drop(reports.send(Report::Body(account, message, result)));
    }
}

fn newest<R: Copy + Into<MessageId>>(first: R, requests: &mut UnboundedReceiver<R>) -> (R, Vec<MessageId>) {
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
    session: &mut Option<(Session, Instant)>,
    message: MessageId,
    up_to: u64,
) -> engine::Result<()> {
    let store = match store {
        Some(store) => store,
        None => store.insert(Store::open(database, key)?),
    };
    let kept = session
        .take()
        .filter(|(_, used)| used.elapsed() < IDLE_CONNECTION);
    if let Some((imap, _)) = kept {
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
    session: &mut Option<(Session, Instant)>,
    message: MessageId,
    up_to: u64,
) -> engine::Result<()> {
    let result = answer_within(BODY_TIMEOUT, fetch_body_up_to(&mut imap, store, message, up_to))
        .await
        .map(drop);
    if !matches!(result, Err(Error::Network(_))) {
        *session = Some((imap, Instant::now()));
    }
    result
}

#[cfg(test)]
pub(crate) mod tests {
    use std::cell::{Cell, RefCell};
    use std::collections::VecDeque;
    use std::rc::Rc;

    use engine::testing::{FakeServer, FakeSession, TokenEndpoint};
    use engine::{DEFAULT_MAX_BODY, UidValidity};
    use gpui_kit::TestAppContext;

    use super::*;

    pub(crate) fn summary(uid: u32, envelope: engine::Envelope) -> engine::MessageSummary {
        engine::MessageSummary {
            uid: engine::Uid::new(uid).unwrap(),
            flags: engine::Flags::default(),
            envelope,
            modseq: None,
        }
    }

    /// A file on a disk with room for `room` bytes, and for as many again once `spare` is dropped.
    struct FullDisk {
        written: Vec<u8>,
        room: usize,
        spare: std::rc::Weak<()>,
    }

    impl Write for FullDisk {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            let room = if self.spare.strong_count() == 0 {
                2 * self.room
            } else {
                self.room
            };
            let fits = bytes.len().min(room - self.written.len());
            if fits == 0 {
                return Err(std::io::ErrorKind::StorageFull.into());
            }
            self.written.extend_from_slice(&bytes[..fits]);
            Ok(fits)
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// What [`filter_inbox`] reports of a good message and one the trusted server calls junk that
    /// arrive after the first sync: the subjects announced, how often it reported mail filtered, and
    /// whether it woke the replay, with what Junk then holds.
    fn filtered(online: bool) -> (Vec<String>, usize, bool, usize) {
        let (_directory, profile, mut store, submission) = handed_over();
        let account = submission.account.id;
        let mut settings = store.settings().unwrap();
        settings.junk.trust_server(account, true);
        store.save_settings(&settings).unwrap();
        let server = FakeServer::new("demo1@example.org", "secret");
        server.add_mailbox("Junk", Some(MailboxRole::Junk));
        let connect = async || -> engine::Result<FakeSession> {
            let mut imap = server.session();
            imap.login("demo1@example.org", "secret").await?;
            Ok(imap)
        };
        let (changes, changed) = unbounded_channel();
        let (reports, mut reported) = unbounded_channel();
        let wake = Notify::new();
        let woken = runtime().block_on(async {
            let mut imap = connect().await.unwrap();
            let mut store = InboxChanges::new(store, |change| drop(changes.send(change)));
            engine::sync_account(&mut imap, &mut store, account, |_| {})
                .await
                .unwrap();
            for (subject, spam) in [("Lunch", "NO"), ("Won", "YES")] {
                let raw = format!(
                    "X-Spam-Flag: {spam}\r\nFrom: <erin@example.net>\r\nSubject: {subject}\r\n\
                     Message-ID: <{subject}@example.net>\r\n\r\nHello\r\n"
                );
                server.deliver("INBOX", raw.as_bytes()).unwrap();
            }
            engine::sync_account(&mut imap, &mut store, account, |_| {})
                .await
                .unwrap();
            drop(store);
            drop(changes);
            filter_inbox(
                account,
                async || match online {
                    true => connect().await,
                    false => Err(Error::Network("offline".into())),
                },
                (&profile.database, &profile.key),
                changed,
                &wake,
                &reports,
            )
            .await;
            tokio::time::timeout(Duration::ZERO, wake.notified())
                .await
                .is_ok()
        });
        drop(reports);
        let (mut announced, mut filtered) = (Vec::new(), 0);
        while let Some(report) = reported.blocking_recv() {
            match report {
                Report::Inbox(InboxChange::Arrived(mail)) => {
                    announced.extend(mail.into_iter().filter_map(|mail| mail.subject));
                }
                Report::Filtered => filtered += 1,
                _ => {}
            }
        }
        let store = Store::open(&profile.database, &profile.key).unwrap();
        let junk = store
            .mailboxes(account)
            .unwrap()
            .into_iter()
            .find(|(_, mailbox)| mailbox.role == Some(MailboxRole::Junk))
            .map(|(id, _)| store.threads(id).unwrap().len());
        (announced, filtered, woken, junk.unwrap())
    }

    #[test]
    fn filter_inbox_moves_junk_wakes_the_replay_and_reports_only_good_mail() {
        assert_eq!(filtered(true), (vec!["Lunch".to_owned()], 1, true, 1));
    }

    #[test]
    fn filter_inbox_passes_mail_on_when_it_cannot_connect() {
        assert_eq!(
            filtered(false),
            (vec!["Lunch".to_owned(), "Won".to_owned()], 0, false, 0)
        );
    }

    pub(crate) fn local_draft(
        account: AccountId,
        from: &str,
        attachments: Vec<engine::AttachedFile>,
    ) -> LocalDraft {
        let from = Address {
            name: None,
            email: from.into(),
        };
        LocalDraft {
            to: vec![Address {
                name: None,
                email: "grace@example.org".into(),
            }],
            subject: "Notes".into(),
            text: "Here they are.".into(),
            plain: true,
            attachments,
            ..LocalDraft::new(41, account, from)
        }
    }

    /// `inner`, read only once `open` lets it or 30 s have gone by: it holds up what keeps it.
    struct Gated<R> {
        open: Option<std::sync::mpsc::Receiver<()>>,
        inner: R,
    }

    impl<R: std::io::Read> std::io::Read for Gated<R> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if let Some(open) = self.open.take() {
                let _ = open.recv_timeout(Duration::from_secs(30));
            }
            self.inner.read(buf)
        }
    }

    /// Answers each message with the next of its answers, then takes them all, keeping the
    /// messages it was given.
    #[derive(Default)]
    struct FakeSmtp {
        answers: VecDeque<engine::Result<()>>,
        given: Vec<Vec<u8>>,
    }

    impl Transport for FakeSmtp {
        async fn send(
            &mut self,
            message: &engine::Outgoing,
            point_of_no_return: &mut (dyn FnMut() + Send),
        ) -> engine::Result<()> {
            self.given.push(message.message.clone());
            let answer = self.answers.pop_front().unwrap_or(Ok(()));
            if matches!(answer, Ok(()) | Err(Error::Uncertain(_))) {
                point_of_no_return();
            }
            answer
        }
    }

    /// What became of the [`handed_over`] draft in a round for each of `answers` from the SMTP
    /// server, the store afterwards, and the Message-IDs the server was given.
    fn delivered(answers: Vec<engine::Result<()>>) -> (tempfile::TempDir, Store, Vec<Sending>, Vec<String>) {
        let (directory, _profile, store, submission) = handed_over();
        let (directory, store, outcomes, given) = delivered_by(directory, store, &submission, answers);
        let ids = given
            .iter()
            .map(|message| engine::message_id(message).unwrap_or_default())
            .collect();
        (directory, store, outcomes, ids)
    }

    /// [`delivered`], submitting as `submission` says, with the messages the server was given.
    fn delivered_by(
        directory: tempfile::TempDir,
        mut store: Store,
        submission: &Submission,
        answers: Vec<engine::Result<()>>,
    ) -> (tempfile::TempDir, Store, Vec<Sending>, Vec<Vec<u8>>) {
        let server = engine::testing::FakeServer::new("demo1@example.org", "secret");
        server.add_mailbox("Sent", Some(MailboxRole::Sent));
        let rounds = answers.len();
        let mut smtp = FakeSmtp {
            answers: answers.into(),
            ..FakeSmtp::default()
        };
        let mut sender = Sender::default();
        let outcomes = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(async {
                let mut imap = server.session();
                imap.login("demo1@example.org", "secret").await.unwrap();
                let mut outcomes = Vec::new();
                for _ in 0..rounds {
                    let drafts = store.drafts_to_send(submission.account.id).unwrap();
                    let round = sender
                        .deliver(&mut store, submission, &mut imap, &mut smtp, drafts)
                        .await;
                    outcomes.extend(round.into_iter().map(|(_, outcome)| outcome));
                }
                outcomes
            });
        (directory, store, outcomes, smtp.given)
    }

    #[test]
    fn an_agent_kept_attachment_is_sent_byte_for_byte() {
        let (directory, _profile, mut store, submission) = handed_over();
        let data: Vec<u8> = b"%PDF-1.7\n"
            .iter()
            .copied()
            .chain((0..=255).cycle().take(3 << 20))
            .collect();
        let mut draft = store.draft(41).unwrap().unwrap();
        draft.attachments = vec![engine::AttachedFile {
            path: String::new(),
            name: "q1.pdf".into(),
            size: data.len() as u64,
            kept: Some(store.keep_file("application/pdf", data.as_slice()).unwrap()),
        }];
        store.put_draft(&draft).unwrap();
        let (_directory, _store, outcomes, given) = delivered_by(directory, store, &submission, vec![Ok(())]);
        let sent = mail_mime::parse(&given[0]);
        let files: Vec<_> = sent
            .attachments
            .iter()
            .map(|file| {
                (
                    file.name.clone(),
                    mail_mime::part_content(&given[0], &file.part) == Some(data.clone()),
                )
            })
            .collect();
        assert_eq!(
            (outcomes, files),
            (vec![Sending::Sent], vec![(Some("q1.pdf".to_owned()), true)])
        );
    }

    #[test]
    fn sync_progress_reads_with_grouped_counts() {
        let progress = |mailbox: &str, done, total| {
            SyncProgress {
                mailbox: mailbox.into(),
                done,
                total,
            }
            .line()
        };
        assert_eq!(
            [
                progress("INBOX", 3120, 5040),
                progress("Lists/Rust", 7, 999),
                progress("Archive", 0, 1_250_000),
            ],
            [
                "Fetching Inbox · 3,120 of 5,040",
                "Fetching Lists/Rust · 7 of 999",
                "Fetching Archive · 0 of 1,250,000",
            ]
        );
    }

    #[test]
    fn sync_progress_reads_as_headers_with_grouped_counts() {
        let progress = |mailbox: &str, done, total| {
            let progress = SyncProgress {
                mailbox: mailbox.into(),
                done,
                total,
            };
            (progress.headers_line(), progress.percent())
        };
        assert_eq!(
            [
                progress("INBOX", 3120, 5040),
                progress("Archive", 0, 1_250_000),
                progress("Sent", 12, 12),
                progress("Empty", 0, 0),
            ],
            [
                ("Inbox · 3,120 of 5,040 headers".to_owned(), 61.9),
                ("Archive · 0 of 1,250,000 headers".to_owned(), 0.),
                ("Sent · 12 of 12 headers".to_owned(), 100.),
                ("Empty · 0 of 0 headers".to_owned(), 100.),
            ]
        );
    }

    fn open(cx: &mut TestAppContext) -> (tempfile::TempDir, Entity<Mail>) {
        let directory = tempfile::tempdir().unwrap();
        let profile = Profile::scratch(directory.path());
        let mail = cx.update(|cx| Mail::open(profile, cx)).unwrap();
        (directory, mail)
    }

    #[gpui_kit::test]
    async fn a_profile_the_server_syncs_is_not_opened_and_says_who_has_it(cx: &mut TestAppContext) {
        let directory = tempfile::tempdir().unwrap();
        let profile = Profile::scratch(directory.path());
        let database = profile.database.clone();
        let _server = SyncLock::take(&database, Holder::Server).unwrap();
        let refused = cx.update(|cx| Mail::open(profile, cx)).err();
        let said = format!(
            "this profile is open in Merle server (pid {}). Stop it or use another profile.",
            std::process::id()
        );
        assert_eq!((refused, database.exists()), (Some(said), false));
    }

    /// [`open`] in a build whose OAuth clients all trade their tokens at `endpoint`.
    fn open_signing_in_at(
        cx: &mut TestAppContext,
        endpoint: &TokenEndpoint,
    ) -> (tempfile::TempDir, Entity<Mail>) {
        let directory = tempfile::tempdir().unwrap();
        let mut profile = Profile::scratch(directory.path());
        let client = engine::testing::test_client(endpoint);
        profile.oauth = Arc::new(move |_| Some(client.clone()));
        let mail = cx.update(|cx| Mail::open(profile, cx)).unwrap();
        (directory, mail)
    }

    /// A demo account with a send an agent asks for, seen by the app.
    fn asked(cx: &mut TestAppContext) -> (tempfile::TempDir, Entity<Mail>, u64) {
        let (directory, mail) = open(cx);
        let send = mail.update(cx, |mail, cx| {
            crate::demo::seed(mail.store_mut(), 3).unwrap();
            mail.reload(cx);
            let send = crate::agents::ask_for_demo_send(mail.store_mut()).unwrap();
            mail.check_agents(cx);
            send
        });
        (directory, mail, send)
    }

    #[gpui_kit::test]
    async fn approving_an_agent_send_sends_it_with_undo(cx: &mut TestAppContext) {
        let (_directory, mail, send) = asked(cx);
        let shown = cx.update(|cx| mail.read(cx).pending_agent_send().map(|(send, _)| send.id));
        let (draft, window) = mail
            .update(cx, |mail, cx| mail.approve_agent_send(send, cx))
            .unwrap();
        let (state, handed_over, pending) = cx.update(|cx| {
            let mail = mail.read(cx);
            (
                mail.store().agent_send(send).unwrap().map(|send| send.state),
                mail.store().draft_state(draft).unwrap(),
                mail.pending_agent_send().is_some(),
            )
        });
        let undone = mail.update(cx, |mail, cx| mail.unsend(draft, cx)).unwrap();
        assert_eq!(
            (
                shown,
                state,
                handed_over,
                pending,
                window,
                undone.map(|draft| draft.subject)
            ),
            (
                Some(send),
                Some(mail_store::AgentSendState::Approved),
                Some((true, false)),
                false,
                Duration::from_secs(mail_store::UNDO_SEND_SECONDS.into()),
                Some("Notes from Tuesday".to_owned())
            )
        );
    }

    #[gpui_kit::test]
    async fn an_agent_sends_files_are_read_off_the_ui_thread_before_it_can_be_approved(
        cx: &mut TestAppContext,
    ) {
        let (_directory, mail) = open(cx);
        let send = mail.update(cx, |mail, cx| {
            crate::demo::seed(mail.store_mut(), 3).unwrap();
            mail.reload(cx);
            let send = crate::agents::ask_for_demo_send(mail.store_mut()).unwrap();
            let store = mail.store_mut();
            let asked = store.agent_send(send).unwrap().unwrap();
            let mut draft = store.draft(asked.draft).unwrap().unwrap();
            draft.attachments = vec![engine::AttachedFile {
                path: String::new(),
                name: "notes.pdf".into(),
                size: 8,
                kept: Some(store.keep_file("application/pdf", &b"%PDF-1.7"[..]).unwrap()),
            }];
            store.put_draft(&draft).unwrap();
            mail.check_agents(cx);
            send
        });
        let listed = |cx: &mut TestAppContext| {
            cx.update(|cx| {
                let files = mail.read(cx).pending_agent_files().unwrap_or_default();
                files.iter().map(|file| file.name.clone()).collect::<Vec<_>>()
            })
        };
        let at_once = listed(cx);
        let approved_early = mail
            .update(cx, |mail, cx| mail.approve_agent_send(send, cx))
            .is_ok();
        cx.run_until_parked();
        assert_eq!(
            (at_once, approved_early, listed(cx)),
            (Vec::<String>::new(), false, vec!["notes.pdf".to_owned()])
        );
    }

    /// A demo account with a send an agent asks for whose HTML shows a chart inline, with a PDF
    /// attached too if `attached`, seen by the app and its files read.
    fn asked_with_a_chart(cx: &mut TestAppContext, attached: bool) -> (tempfile::TempDir, Entity<Mail>, u64) {
        let (directory, mail) = open(cx);
        let send = mail.update(cx, |mail, cx| {
            crate::demo::seed(mail.store_mut(), 3).unwrap();
            mail.reload(cx);
            let send = crate::agents::ask_for_demo_send(mail.store_mut()).unwrap();
            let store = mail.store_mut();
            let asked = store.agent_send(send).unwrap().unwrap();
            let mut draft = store.draft(asked.draft).unwrap().unwrap();
            draft.written_html = r#"<p>Notes</p><img src="cid:chart@x">"#.into();
            draft.inline = vec![engine::InlineImage {
                content_id: "chart@x".into(),
                name: "chart.png".into(),
                content_type: "image/png".into(),
                data: b"png".as_slice().into(),
            }];
            if attached {
                draft.attachments = vec![engine::AttachedFile {
                    path: String::new(),
                    name: "notes.pdf".into(),
                    size: 8,
                    kept: Some(store.keep_file("application/pdf", &b"%PDF-1.7"[..]).unwrap()),
                }];
            }
            store.put_draft(&draft).unwrap();
            mail.check_agents(cx);
            send
        });
        cx.run_until_parked();
        (directory, mail, send)
    }

    fn listed_files(mail: &Entity<Mail>, cx: &mut TestAppContext) -> Option<Vec<String>> {
        cx.update(|cx| {
            let files = mail.read(cx).pending_agent_files()?;
            Some(files.iter().map(|file| file.name.clone()).collect())
        })
    }

    #[gpui_kit::test]
    async fn an_agent_send_with_a_file_and_an_inline_image_can_be_approved(cx: &mut TestAppContext) {
        let (_directory, mail, send) = asked_with_a_chart(cx, true);
        let listed = listed_files(&mail, cx);
        let approved = mail.update(cx, |mail, cx| mail.approve_agent_send(send, cx));
        assert_eq!(
            (listed, approved.map(|_| ())),
            (Some(vec!["notes.pdf".into(), "chart.png".into()]), Ok(()))
        );
    }

    #[gpui_kit::test]
    async fn an_agent_send_with_only_an_inline_image_lists_it(cx: &mut TestAppContext) {
        let (_directory, mail, _) = asked_with_a_chart(cx, false);
        assert_eq!(listed_files(&mail, cx), Some(vec!["chart.png".into()]));
    }

    #[gpui_kit::test]
    async fn another_agent_call_keeps_the_waiting_sends_files_listed(cx: &mut TestAppContext) {
        let (_directory, mail) = open(cx);
        mail.update(cx, |mail, cx| {
            crate::demo::seed(mail.store_mut(), 3).unwrap();
            mail.reload(cx);
            let send = crate::agents::ask_for_demo_send(mail.store_mut()).unwrap();
            let store = mail.store_mut();
            let asked = store.agent_send(send).unwrap().unwrap();
            let mut draft = store.draft(asked.draft).unwrap().unwrap();
            draft.attachments = vec![engine::AttachedFile {
                path: String::new(),
                name: "notes.pdf".into(),
                size: 8,
                kept: Some(store.keep_file("application/pdf", &b"%PDF-1.7"[..]).unwrap()),
            }];
            store.put_draft(&draft).unwrap();
            mail.check_agents(cx);
        });
        cx.run_until_parked();
        let (listed, reading) = mail.update(cx, |mail, cx| {
            let end = mail.agent_log_end;
            mail.store_mut()
                .log_agent_call(&mail_store::AgentCall {
                    at: SystemTime::now(),
                    client: Some("claude-code".into()),
                    tool: "search".into(),
                    arguments: r#"{"query":"notes"}"#.into(),
                    outcome: "ok".into(),
                    account: None,
                    draft: None,
                    message_id: None,
                    send: None,
                    uid: None,
                })
                .unwrap();
            mail.check_agents(cx);
            assert_ne!(mail.agent_log_end, end);
            let files = mail.pending_agent_files().unwrap_or_default();
            (
                files.iter().map(|file| file.name.clone()).collect::<Vec<_>>(),
                mail.loading_files.is_some(),
            )
        });
        assert_eq!((listed, reading), (vec!["notes.pdf".to_owned()], false));
    }

    #[gpui_kit::test]
    async fn the_agent_watch_loads_the_pending_message_only_when_it_changes(cx: &mut TestAppContext) {
        let (_directory, mail, send) = asked(cx);
        let (unchanged, logged, changed) = cx.update(|cx| {
            let store = mail.read(cx).store();
            let end = store.agent_log_end().unwrap();
            let unchanged = agent_activity(store, (end, Some(send))).is_none();
            let logged = agent_activity(store, (end - 1, Some(send)))
                .is_some_and(|activity| activity.pending.is_none());
            let changed = agent_activity(store, (end, None)).and_then(|activity| activity.pending);
            (
                unchanged,
                logged,
                changed.map(|(asked, draft)| (asked.id, draft.subject)),
            )
        });
        assert_eq!(
            (unchanged, logged, changed),
            (true, true, Some((send, "Notes from Tuesday".to_owned())))
        );
    }

    #[test]
    fn a_send_that_fails_is_given_back() {
        let directory = tempfile::tempdir().unwrap();
        let profile = Profile::scratch(directory.path());
        let mut store = Store::open(&profile.database, &profile.key).unwrap();
        crate::demo::seed(&mut store, 3).unwrap();
        let send = crate::agents::ask_for_demo_send(&mut store).unwrap();
        store.decide_agent_send(send, true).unwrap();
        let asked = store.agent_send(send).unwrap().unwrap();
        let draft = store.draft(asked.draft).unwrap().unwrap();
        not_sent(&mut store, draft, "the server said no");
        assert_eq!(
            store.agent_send(send).unwrap().map(|send| send.state),
            Some(mail_store::AgentSendState::Returned)
        );
    }

    #[gpui_kit::test]
    async fn rejecting_an_agent_send_tells_the_agent(cx: &mut TestAppContext) {
        let (_directory, mail, send) = asked(cx);
        mail.update(cx, |mail, cx| mail.reject_agent_send(send, cx))
            .unwrap();
        let (state, pending) = cx.update(|cx| {
            let mail = mail.read(cx);
            (
                mail.store().agent_send(send).unwrap().map(|send| send.state),
                mail.pending_agent_send().is_some(),
            )
        });
        assert_eq!(
            (state, pending),
            (Some(mail_store::AgentSendState::Rejected), false)
        );
    }

    #[gpui_kit::test]
    async fn an_account_without_a_password_does_not_sync(cx: &mut TestAppContext) {
        let (_directory, mail) = open(cx);
        mail.update(cx, |mail, cx| {
            crate::demo::seed(mail.store_mut(), 3).unwrap();
            mail.reload(cx);
        });
        let statuses: Vec<_> = cx.update(|cx| {
            mail.read(cx)
                .accounts()
                .iter()
                .map(|state| state.status.clone())
                .collect()
        });
        assert_eq!(statuses, [Status::NoPassword]);
    }

    #[gpui_kit::test]
    async fn a_body_that_is_not_stored_is_offline_without_a_worker(cx: &mut TestAppContext) {
        let (_directory, mail) = open(cx);
        let state = mail.update(cx, |mail, cx| {
            let account = crate::demo::seed(mail.store_mut(), 0).unwrap();
            mail.reload(cx);
            mail.body(account, MessageId(999))
        });
        assert_eq!(state, BodyState::Offline);
    }

    #[gpui_kit::test]
    async fn a_stored_body_is_read_on_a_connection_of_its_own(cx: &mut TestAppContext) {
        let (_directory, mail) = open(cx);
        let (state, read) = mail.update(cx, |mail, cx| {
            let account = crate::demo::seed(mail.store_mut(), 1).unwrap();
            mail.reload(cx);
            (mail.body(account, MessageId(1)), mail.bodies().read(MessageId(1)))
        });
        let text = read.unwrap().map(|raw| mail_mime::parse(&raw).plain_text());
        assert_eq!(
            (state, text.as_deref().map(str::trim)),
            (BodyState::Downloaded, Some(crate::demo::BODIES[0]))
        );
    }

    #[gpui_kit::test]
    async fn owed_snippets_fill_in_the_background_after_the_mail_opens(cx: &mut TestAppContext) {
        let directory = tempfile::tempdir().unwrap();
        let profile = Profile::scratch(directory.path());
        let mut store = Store::open(&profile.database, &profile.key).unwrap();
        crate::demo::seed(&mut store, SNIPPETS_PER_BATCH + 10).unwrap();
        store.forget_snippets().unwrap();
        drop(store);
        let snippets = |mail: &Mail| {
            let store = mail.store();
            let mailboxes = store.mailboxes(mail.accounts()[0].account.id).unwrap();
            let (inbox, _) = mailboxes
                .into_iter()
                .find(|(_, mailbox)| mailbox.role == Some(engine::MailboxRole::Inbox))
                .unwrap();
            let threads = store.threads(inbox).unwrap();
            let rows = store.thread_rows(inbox, &threads).unwrap();
            rows.iter().filter(|row| !row.snippet.is_empty()).count()
        };
        let mail = cx.update(|cx| Mail::open(profile, cx)).unwrap();
        let at_open = cx.update(|cx| snippets(mail.read(cx)));
        cx.run_until_parked();
        let (one_batch, owing) = cx.update(|cx| {
            (
                snippets(mail.read(cx)),
                mail.read(cx).store().owes_snippets().unwrap(),
            )
        });
        cx.executor().advance_clock(SNIPPETS_PAUSE);
        cx.run_until_parked();
        let (after, still_owing) = cx.update(|cx| {
            (
                snippets(mail.read(cx)),
                mail.read(cx).store().owes_snippets().unwrap(),
            )
        });
        assert_eq!((at_open, owing, still_owing), (0, true, false));
        assert!(
            0 < one_batch && one_batch < after,
            "{one_batch} rows after a batch, {after} after the last"
        );
    }

    const WITH_ATTACHMENT: &[u8] = b"Subject: Agenda\r\nMIME-Version: 1.0\r\n\
        Content-Type: multipart/mixed; boundary=\"m\"\r\n\r\n\
        --m\r\nContent-Type: text/plain\r\n\r\nSee attached.\r\n\
        --m\r\nContent-Type: text/csv; name=\"agenda.csv\"\r\nContent-Transfer-Encoding: base64\r\n\r\n\
        dGltZSx0b3BpYwo5OjAwLHN0YW5kdXAK\r\n--m--\r\n";

    /// Asks `mail` to write the attachment of [`WITH_ATTACHMENT`] to `to`, `kept` as downloaded
    /// before.
    fn download(
        mail: &Entity<Mail>,
        attachment: Attachment,
        kept: Option<&[u8]>,
        to: PathBuf,
        cx: &mut TestAppContext,
    ) -> Task<Result<(), String>> {
        mail.update(cx, |mail, cx| {
            let account = crate::demo::seed(mail.store_mut(), 1).unwrap();
            mail.store_mut().save_body(MessageId(1), WITH_ATTACHMENT).unwrap();
            if let Some(kept) = kept {
                mail.store_mut()
                    .cache_part(MessageId(1), &attachment.part, kept)
                    .unwrap();
            }
            mail.reload(cx);
            let download = Download {
                account,
                message: MessageId(1),
                attachment,
                to,
                transfer: Arc::default(),
            };
            mail.download(download, cx)
        })
    }

    fn left_on_the_server() -> Attachment {
        let mut attachment = mail_mime::parse(WITH_ATTACHMENT).attachments.remove(0);
        attachment.stored = false;
        attachment
    }

    #[gpui_kit::test]
    async fn an_attachment_the_stored_message_holds_is_written_from_it_decoded(cx: &mut TestAppContext) {
        let (directory, mail) = open(cx);
        let attachment = mail_mime::parse(WITH_ATTACHMENT).attachments.remove(0);
        let to = directory.path().join("agenda.csv");
        download(&mail, attachment, None, to.clone(), cx).await.unwrap();
        assert_eq!(std::fs::read(to).unwrap(), b"time,topic\n9:00,standup\n");
    }

    #[gpui_kit::test]
    async fn a_kept_attachment_is_written_within_a_bounded_wait_while_the_body_store_is_held(
        cx: &mut TestAppContext,
    ) {
        let (directory, mail) = open(cx);
        let to = directory.path().join("agenda.csv");
        let kept = &b"time,topic\n"[..];
        let bodies = mail.update(cx, |mail, _| mail.bodies());
        let (locked, held) = std::sync::mpsc::channel::<()>();
        let (release, releasing) = std::sync::mpsc::channel::<()>();
        let holder = std::thread::spawn(move || {
            bodies
                .with_store(|_| {
                    locked.send(()).unwrap();
                    let waited = releasing.recv_timeout(Duration::from_secs(10));
                    Ok(waited == Err(std::sync::mpsc::RecvTimeoutError::Timeout))
                })
                .unwrap()
        });
        held.recv().unwrap();
        let written = download(&mail, left_on_the_server(), Some(kept), to.clone(), cx).await;
        let _ = release.send(());
        let timed_out = holder.join().unwrap();
        assert!(!timed_out, "the download waited for the body store");
        assert_eq!((written, std::fs::read(to).unwrap()), (Ok(()), kept.to_vec()));
    }

    #[gpui_kit::test]
    async fn an_attachment_left_on_the_server_is_not_downloaded_offline(cx: &mut TestAppContext) {
        let (directory, mail) = open(cx);
        let to = directory.path().join("agenda.csv");
        let result = download(&mail, left_on_the_server(), None, to.clone(), cx).await;
        assert_eq!((result, to.exists()), (Err("you're offline".to_owned()), false));
    }

    #[gpui_kit::test]
    async fn only_inline_images_downloaded_before_are_shown_offline(cx: &mut TestAppContext) {
        let (_directory, mail) = open(cx);
        let kept = left_on_the_server();
        let other = Attachment {
            part: vec![3],
            ..kept.clone()
        };
        let fetching = mail.update(cx, |mail, cx| {
            let account = crate::demo::seed(mail.store_mut(), 1).unwrap();
            mail.store_mut()
                .cache_part(MessageId(1), &kept.part, &b"png"[..])
                .unwrap();
            mail.fetch_inline(account, MessageId(1), vec![(0, kept), (1, other)], cx)
        });
        assert_eq!(fetching.await, [(0, b"png".to_vec())]);
    }

    /// About 1.1 MiB of PDF in base64: two chunks to stream.
    fn with_large_attachment() -> Vec<u8> {
        let line = "QVRUQUNIRURBVFRBQ0hFREFUVEFDSEVEQVRUQUNIRURBVFRBQ0hFREFUVEFDSEVEQVRUQUNIRUQK\r\n";
        format!(
            "Subject: Report\r\nMIME-Version: 1.0\r\n\
             Content-Type: multipart/mixed; boundary=\"m\"\r\n\r\n\
             --m\r\nContent-Type: text/plain\r\n\r\nSee attached.\r\n\
             --m\r\nContent-Type: application/pdf; name=\"report.pdf\"\r\n\
             Content-Transfer-Encoding: base64\r\n\r\n{}--m--\r\n",
            line.repeat(20_000)
        )
        .into_bytes()
    }

    const TWO_IMAGES: &[u8] = b"Subject: Logos\r\nMIME-Version: 1.0\r\n\
        Content-Type: multipart/mixed; boundary=\"m\"\r\n\r\n\
        --m\r\nContent-Type: text/plain\r\n\r\nHi.\r\n\
        --m\r\nContent-Type: image/png; name=\"1.png\"\r\nContent-Transfer-Encoding: base64\r\n\r\n\
        bG9nbzE=\r\n\
        --m\r\nContent-Type: image/png; name=\"2.png\"\r\nContent-Transfer-Encoding: base64\r\n\r\n\
        bG9nbzI=\r\n--m--\r\n";

    #[test]
    fn new_mail_is_filed_in_the_background_and_reported() {
        let list = b"List-Id: <users.lists.example>\r\nFrom: <ann@lists.example>\r\nSubject: Hi\r\n\r\nHi";
        let (_directory, profile, mut store, server, _) = synced_with(list);
        let account = store.accounts().unwrap().remove(0);
        let message = synced_over_demo_mail(&server, &mut store, account.id);
        let login = Login::new(&account, Credential::Password("secret".into()), profile.tls);
        let (reports, mut reported) = unbounded_channel();
        runtime()
            .block_on(file_due(account.id, &login, &mut store, &Notify::new(), &reports))
            .unwrap();
        assert_eq!(
            (
                store.category(message).unwrap(),
                matches!(reported.try_recv(), Ok(Report::Filtered))
            ),
            (Some(Category::Forums), true)
        );
    }

    #[test]
    fn mail_filed_before_the_connection_failed_is_reported_and_its_keyword_sent() {
        let (_directory, mut store, message, login) = offline_with_one_message_to_fetch();
        let round = filing_round(&mut store, &login);
        assert_eq!(
            (round, store.category(message).unwrap()),
            (
                Round {
                    failed: true,
                    reported: true,
                    woken: true
                },
                Some(Category::Forums)
            )
        );
    }

    #[test]
    fn a_round_that_files_nothing_wakes_no_sync_though_an_action_is_queued() {
        let (_directory, mut store, _, login) = offline_with_one_message_to_fetch();
        filing_round(&mut store, &login);
        let account = store.accounts().unwrap().remove(0).id;
        assert!(store.next_action(account).unwrap().is_some());
        assert_eq!(
            filing_round(&mut store, &login),
            Round {
                failed: true,
                reported: false,
                woken: false
            }
        );
    }

    #[derive(Debug, PartialEq)]
    struct Round {
        failed: bool,
        reported: bool,
        woken: bool,
    }

    fn filing_round(store: &mut Store, login: &Login) -> Round {
        let account = store.accounts().unwrap().remove(0).id;
        let (reports, mut reported) = unbounded_channel();
        let wake = Notify::new();
        runtime().block_on(async {
            Round {
                failed: file_due(account, login, store, &wake, &reports).await.is_err(),
                reported: matches!(reported.try_recv(), Ok(Report::Filtered)),
                woken: tokio::time::timeout(Duration::ZERO, wake.notified())
                    .await
                    .is_ok(),
            }
        })
    }

    /// A store that writes categories to the server, whose Inbox holds the returned message, ready
    /// to file, and one that needs its body fetched first, with a login no server answers.
    fn offline_with_one_message_to_fetch() -> (tempfile::TempDir, Store, MessageId, Login) {
        let list = b"List-Id: <users.lists.example>\r\nFrom: <ann@lists.example>\r\nSubject: Hi\r\n\r\nHi";
        let (directory, profile, mut store, server, _) = synced_with(list);
        let mut settings = store.settings().unwrap();
        settings.categories.on_server = true;
        store.save_settings(&settings).unwrap();
        let mut account = store.accounts().unwrap().remove(0);
        let message = synced_over_demo_mail(&server, &mut store, account.id);
        server
            .deliver(
                "INBOX",
                b"From: <bob@example.org>\r\nSubject: Lunch\r\n\r\nLunch?",
            )
            .unwrap();
        first_synced(&server, &mut store, account.id);
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        account.host = "127.0.0.1".into();
        account.port = closed.local_addr().unwrap().port();
        let login = Login::new(&account, Credential::Password("secret".into()), profile.tls);
        (directory, store, message, login)
    }

    /// [`first_synced`], dropping the demo mail stored at the same UIDs, which sync would keep.
    fn synced_over_demo_mail(server: &FakeServer, store: &mut Store, account: AccountId) -> MessageId {
        server.change_uid_validity("INBOX").unwrap();
        first_synced(server, store, account)
    }

    /// A profile's store synced with a server whose Inbox holds only `raw`, and its message id.
    fn synced_with(raw: &[u8]) -> (tempfile::TempDir, crate::Profile, Store, FakeServer, MessageId) {
        let (directory, profile, mut store, submission) = handed_over();
        let server = FakeServer::new("demo1@example.org", "secret");
        server.deliver("INBOX", raw).unwrap();
        let message = first_synced(&server, &mut store, submission.account.id);
        (directory, profile, store, server, message)
    }

    /// Syncs `account` with `server`; the message at UID 1 of its Inbox.
    fn first_synced(server: &FakeServer, store: &mut Store, account: AccountId) -> MessageId {
        on_server(server, async |imap| {
            engine::sync_account(imap, store, account, |_| {}).await
        })
        .unwrap();
        let (inbox, _) = store
            .mailboxes(account)
            .unwrap()
            .into_iter()
            .find(|(_, mailbox)| mailbox.name == "INBOX")
            .unwrap();
        store
            .message_at(inbox, engine::Uid::new(1).unwrap())
            .unwrap()
            .unwrap()
            .id
    }

    fn on_server<T>(server: &FakeServer, work: impl AsyncFnOnce(&mut FakeSession) -> T) -> T {
        runtime().block_on(async {
            let mut imap = server.session();
            imap.login("demo1@example.org", "secret").await.unwrap();
            work(&mut imap).await
        })
    }

    fn report_download(
        directory: &tempfile::TempDir,
        account: AccountId,
        message: MessageId,
        raw: &[u8],
    ) -> Download {
        let mut attachment = mail_mime::parse(raw).attachments.remove(0);
        attachment.stored = false;
        Download {
            account,
            message,
            attachment,
            to: directory.path().join("report.pdf"),
            transfer: Arc::default(),
        }
    }

    #[test]
    fn an_attachment_streams_decoded_to_its_file_and_is_kept_for_the_next_time() {
        let raw = with_large_attachment();
        let (directory, profile, mut store, server, message) = synced_with(&raw);
        let download = report_download(&directory, AccountId(1), message, &raw);
        let keys = (profile.database.as_path(), &profile.key);
        on_server(&server, async |imap| {
            stream_to_file(imap, &mut store, keys, &download).await
        })
        .unwrap();
        let again = Download {
            to: directory.path().join("again.pdf"),
            transfer: Arc::default(),
            ..download.clone()
        };
        let expected = mail_mime::part_content(&raw, &download.attachment.part).unwrap();
        assert!(expected.len() > 1 << 20);
        assert!(std::fs::read(&download.to).unwrap() == expected);
        assert_eq!(download.transfer.written(), expected.len() as u64);
        assert!(write_kept(&mut store, &again).unwrap());
        assert!(std::fs::read(&again.to).unwrap() == expected);
    }

    #[test]
    fn a_download_is_finished_without_waiting_for_the_kept_copy_of_what_it_streamed() {
        let raw = with_large_attachment();
        let (directory, profile, mut store, server, message) = synced_with(&raw);
        let download = report_download(&directory, AccountId(1), message, &raw);
        let (release, gate) = std::sync::mpsc::channel::<()>();
        let runtime = runtime();
        let mut keeping = None;
        let result = runtime.block_on(async {
            let mut imap = server.session();
            imap.login("demo1@example.org", "secret").await.unwrap();
            stream_then_keep(&mut imap, &mut store, &download, |copy| {
                let gated = Gated {
                    open: Some(gate),
                    inner: copy,
                };
                keeping = Some(keep(&profile.database, &profile.key, &download, gated));
            })
            .await
        });
        let keeping = keeping.expect("the download hands its copy over to keep");
        let held_up = !keeping.is_finished();
        let written = std::fs::read(&download.to).unwrap();
        std::fs::write(&download.to, b"changed once saved").unwrap();
        release.send(()).unwrap();
        let kept_it = runtime.block_on(keeping).unwrap();
        let expected = mail_mime::part_content(&raw, &download.attachment.part).unwrap();
        assert_eq!(
            (result, written == expected, held_up, kept_it),
            (Ok(()), true, true, Ok(()))
        );
        assert!(kept(&mut store, message, &download.attachment.part) == Some(expected));
    }

    #[test]
    fn a_full_disk_gives_up_the_kept_copy_before_the_download() {
        let written_with_room_for = |room| {
            let mut spare = Some(std::rc::Rc::new(()));
            let mut disk = FullDisk {
                written: Vec::new(),
                room,
                spare: spare.as_ref().map(std::rc::Rc::downgrade).unwrap(),
            };
            let result = write_over_spare(&mut disk, b"report", &mut spare);
            (
                result.map_err(|error| error.kind()),
                disk.written,
                spare.is_some(),
            )
        };
        assert_eq!(
            [6, 4, 2].map(written_with_room_for),
            [
                (Ok(()), b"report".to_vec(), true),
                (Ok(()), b"report".to_vec(), false),
                (Err(std::io::ErrorKind::StorageFull), b"repo".to_vec(), false),
            ]
        );
    }

    #[test]
    fn a_download_stopped_mid_stream_leaves_the_chosen_file_as_it_was_and_nothing_kept() {
        let raw = with_large_attachment();
        let (directory, profile, mut store, server, message) = synced_with(&raw);
        let download = report_download(&directory, AccountId(1), message, &raw);
        std::fs::write(&download.to, b"mine").unwrap();
        let (transfer, then) = (download.transfer.clone(), server.clone());
        server.after_next("fetch_part_chunk", move || {
            then.after_next("fetch_part_chunk", move || transfer.cancel());
        });
        let keys = (profile.database.as_path(), &profile.key);
        let result = on_server(&server, async |imap| {
            stream_to_file(imap, &mut store, keys, &download).await
        });
        assert_eq!(
            (
                result,
                download.transfer.written() > 0,
                std::fs::read(&download.to).unwrap()
            ),
            (Err(cancelled()), true, b"mine".to_vec())
        );
        assert_eq!(kept(&mut store, message, &download.attachment.part), None);
        assert_eq!(staged_entries(&directory), 0);
    }

    fn staged_entries(directory: &tempfile::TempDir) -> usize {
        std::fs::read_dir(directory.path())
            .unwrap()
            .filter(|entry| {
                entry
                    .as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".tmp")
            })
            .count()
    }

    #[test]
    fn a_download_that_fails_on_the_server_midway_leaves_the_chosen_file_as_it_was() {
        let raw = with_large_attachment();
        let (directory, profile, mut store, server, message) = synced_with(&raw);
        let download = report_download(&directory, AccountId(1), message, &raw);
        std::fs::write(&download.to, b"mine").unwrap();
        let then = server.clone();
        server.after_next("fetch_part_chunk", move || {
            then.fail_next("fetch_part_chunk", Error::Network("reset".into()));
        });
        let keys = (profile.database.as_path(), &profile.key);
        let result = on_server(&server, async |imap| {
            stream_to_file(imap, &mut store, keys, &download).await
        });
        assert_eq!(
            (
                result,
                download.transfer.written() > 0,
                std::fs::read(&download.to).unwrap(),
                staged_entries(&directory),
                kept(&mut store, message, &download.attachment.part),
            ),
            (
                Err(Error::Network("reset".into())),
                true,
                b"mine".to_vec(),
                0,
                None
            )
        );
    }

    #[test]
    fn a_download_from_a_renumbered_mailbox_leaves_the_chosen_file_as_it_was() {
        let raw = with_large_attachment();
        let (directory, profile, mut store, server, message) = synced_with(&raw);
        let download = report_download(&directory, AccountId(1), message, &raw);
        std::fs::write(&download.to, b"mine").unwrap();
        server.change_uid_validity("INBOX").unwrap();
        let keys = (profile.database.as_path(), &profile.key);
        let result = on_server(&server, async |imap| {
            stream_to_file(imap, &mut store, keys, &download).await
        });
        assert_eq!(
            (
                result,
                download.transfer.written(),
                std::fs::read(&download.to).unwrap(),
                staged_entries(&directory),
            ),
            (
                Err(Error::UidValidityChanged {
                    mailbox: "INBOX".into()
                }),
                0,
                b"mine".to_vec(),
                0
            )
        );
    }

    #[test]
    fn a_download_of_a_message_gone_from_the_server_leaves_the_chosen_file_as_it_was() {
        let raw = with_large_attachment();
        let (directory, profile, mut store, server, message) = synced_with(&raw);
        let download = report_download(&directory, AccountId(1), message, &raw);
        std::fs::write(&download.to, b"mine").unwrap();
        server.expunge("INBOX", engine::Uid::new(1).unwrap()).unwrap();
        let keys = (profile.database.as_path(), &profile.key);
        let result = on_server(&server, async |imap| {
            stream_to_file(imap, &mut store, keys, &download).await
        });
        assert_eq!(
            (
                result,
                std::fs::read(&download.to).unwrap(),
                staged_entries(&directory),
                kept(&mut store, message, &download.attachment.part),
            ),
            (Err(Error::Gone), b"mine".to_vec(), 0, None)
        );
    }

    #[test]
    fn a_download_that_cannot_open_the_store_leaves_the_chosen_file_as_it_was() {
        let (directory, profile, _store, submission) = handed_over();
        let to = directory.path().join("agenda.csv");
        std::fs::write(&to, b"mine").unwrap();
        let download = Download {
            account: submission.account.id,
            message: MessageId(1),
            attachment: left_on_the_server(),
            to: to.clone(),
            transfer: Arc::default(),
        };
        let (files, queued) = unbounded_channel();
        let (done, answer) = oneshot::channel();
        files.send((download, done)).unwrap();
        drop(files);
        let login = Login::new(
            &submission.account,
            Credential::Password("secret".into()),
            profile.tls.clone(),
        );
        let unopenable = directory.path().join("no-such-directory").join("mail.db");
        let keys = (unopenable.as_path(), &profile.key);
        let answer = runtime().block_on(async {
            download_files(&login, keys, queued).await;
            answer.await.unwrap()
        });
        assert_eq!(
            (
                answer.unwrap_err().starts_with("store: "),
                std::fs::read(&to).unwrap(),
                staged_entries(&directory)
            ),
            (true, b"mine".to_vec(), 0)
        );
    }

    #[test]
    fn a_download_that_cannot_reach_the_server_leaves_the_chosen_file_as_it_was() {
        let (directory, profile, _store, submission) = handed_over();
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let account = Account {
            host: "127.0.0.1".into(),
            port: closed.local_addr().unwrap().port(),
            ..submission.account
        };
        drop(closed);
        let to = directory.path().join("agenda.csv");
        std::fs::write(&to, b"mine").unwrap();
        let download = Download {
            account: account.id,
            message: MessageId(1),
            attachment: left_on_the_server(),
            to: to.clone(),
            transfer: Arc::default(),
        };
        let (files, queued) = unbounded_channel();
        let (done, answer) = oneshot::channel();
        files.send((download, done)).unwrap();
        drop(files);
        let login = Login::new(
            &account,
            Credential::Password("secret".into()),
            profile.tls.clone(),
        );
        let keys = (profile.database.as_path(), &profile.key);
        let answer = runtime().block_on(async {
            download_files(&login, keys, queued).await;
            answer.await.unwrap()
        });
        assert_eq!(
            (
                answer.unwrap_err().starts_with("network error"),
                std::fs::read(&to).unwrap(),
                staged_entries(&directory)
            ),
            (true, b"mine".to_vec(), 0)
        );
    }

    #[test]
    fn a_kept_copy_stopped_while_written_leaves_the_chosen_file_as_it_was() {
        let raw = with_large_attachment();
        let (directory, profile, mut store, server, message) = synced_with(&raw);
        let download = report_download(&directory, AccountId(1), message, &raw);
        let keys = (profile.database.as_path(), &profile.key);
        on_server(&server, async |imap| {
            stream_to_file(imap, &mut store, keys, &download).await
        })
        .unwrap();
        let again = Download {
            to: directory.path().join("again.pdf"),
            transfer: Arc::default(),
            ..download
        };
        std::fs::write(&again.to, b"mine").unwrap();
        again.transfer.cancel();
        assert_eq!(write_kept(&mut store, &again), Err(cancelled()));
        assert_eq!(std::fs::read(&again.to).unwrap(), b"mine");
    }

    #[test]
    fn a_download_stopped_while_queued_leaves_the_chosen_file_alone() {
        let (directory, profile, _store, submission) = handed_over();
        let to = directory.path().join("agenda.csv");
        std::fs::write(&to, b"mine").unwrap();
        let download = Download {
            account: submission.account.id,
            message: MessageId(1),
            attachment: left_on_the_server(),
            to: to.clone(),
            transfer: Arc::default(),
        };
        download.transfer.cancel();
        let (files, queued) = unbounded_channel();
        let (done, answer) = oneshot::channel();
        files.send((download, done)).unwrap();
        drop(files);
        let login = Login::new(
            &submission.account,
            Credential::Password("secret".into()),
            profile.tls.clone(),
        );
        let keys = (profile.database.as_path(), &profile.key);
        let answer = runtime().block_on(async {
            download_files(&login, keys, queued).await;
            answer.await.unwrap()
        });
        assert_eq!(
            (answer.is_err(), std::fs::read(&to).unwrap()),
            (true, b"mine".to_vec())
        );
    }

    fn images(raw: &[u8]) -> Vec<(usize, Attachment)> {
        mail_mime::parse(raw)
            .attachments
            .into_iter()
            .enumerate()
            .collect()
    }

    #[test]
    fn a_far_off_time_is_waited_for_a_little_at_a_time() {
        let tomorrow = SystemTime::now() + Duration::from_secs(9 * 3600);
        assert_eq!(wait_for(tomorrow), WAKE_CHECK);
        assert_eq!(
            wait_for(SystemTime::now() - Duration::from_secs(1)),
            Duration::ZERO
        );
    }

    #[test]
    fn inline_images_download_and_are_kept() {
        let (_directory, _profile, mut store, server, message) = synced_with(TWO_IMAGES);
        let (done, _answer) = oneshot::channel();
        let fetched = on_server(&server, async |imap| {
            download_inline(imap, &mut store, message, images(TWO_IMAGES), &done).await
        });
        assert_eq!(fetched, [(0, b"logo1".to_vec()), (1, b"logo2".to_vec())]);
        assert_eq!(kept(&mut store, message, &[3]), Some(b"logo2".to_vec()));
    }

    #[test]
    fn inline_images_nobody_waits_for_any_more_are_not_downloaded() {
        let (_directory, _profile, mut store, server, message) = synced_with(TWO_IMAGES);
        let (done, answer) = oneshot::channel();
        server.after_next("fetch_part_chunk", move || drop(answer));
        let fetched = on_server(&server, async |imap| {
            download_inline(imap, &mut store, message, images(TWO_IMAGES), &done).await
        });
        assert_eq!(fetched, [(0, b"logo1".to_vec())]);
    }

    #[test]
    fn inline_images_stop_at_the_first_that_fails() {
        let (_directory, _profile, mut store, server, message) = synced_with(TWO_IMAGES);
        server.fail_next("fetch_part_chunk", Error::Network("reset".into()));
        let (done, _answer) = oneshot::channel();
        let fetched = on_server(&server, async |imap| {
            download_inline(imap, &mut store, message, images(TWO_IMAGES), &done).await
        });
        assert_eq!(fetched, []);
    }

    /// An account on a server that takes the connection and never answers, so its worker
    /// reports nothing, from a thread the test scheduler doesn't run, until the server is
    /// dropped: drop the mail runtime before that.
    fn silent_account(server: &std::net::TcpListener) -> Account {
        let port = server.local_addr().unwrap().port();
        Account {
            id: AccountId(7),
            name: None,
            protocol: engine::Protocol::Imap,
            host: "127.0.0.1".into(),
            port,
            tls: TlsMode::Implicit,
            username: "ada".into(),
            smtp: SmtpServer::named_like("127.0.0.1", "ada"),
            identities: Identities::new(Identity {
                name: None,
                email: "ada@example.org".into(),
                reply_to: None,
                signature: String::new(),
            }),
            oauth: None,
        }
    }

    #[gpui_kit::test]
    async fn adding_an_account_again_updates_it_and_restarts_its_sync(cx: &mut TestAppContext) {
        let (_directory, mail) = open(cx);
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let account = silent_account(&server);
        let again = Account {
            id: AccountId(8),
            ..account.clone()
        };
        let (ids, restarted) = mail.update(cx, |mail, cx| {
            mail.save_account(account.clone(), "old".into(), cx).unwrap();
            mail.set_status(account.id, Status::LoginRefused);
            mail.save_account(again, "new".into(), cx).unwrap();
            let ids: Vec<_> = mail.store.accounts().unwrap().iter().map(|a| a.id).collect();
            let state = &mail.accounts()[0];
            (ids, (state.status.clone(), state.worker.is_some()))
        });
        assert_eq!(
            (ids, restarted, cx.update(|cx| mail.read(cx).accounts().len())),
            (vec![AccountId(7)], (Status::Syncing, true), 1)
        );
        mail.update(cx, |mail, _| mail.runtime = None);
        drop(server);
    }

    #[gpui_kit::test]
    async fn editing_or_adding_an_account_again_keeps_its_name(cx: &mut TestAppContext) {
        let (_directory, mail) = open(cx);
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let account = silent_account(&server);
        let names = mail.update(cx, |mail, cx| {
            mail.save_account(account.clone(), "secret".into(), cx).unwrap();
            mail.rename_account(account.id, "Personal", cx).unwrap();
            let names = |mail: &Mail| {
                let shown = mail.accounts()[0].account.name.clone();
                (shown, mail.store.accounts().unwrap()[0].name.clone())
            };
            mail.save_account(account.clone(), "secret".into(), cx).unwrap();
            let edited = names(mail);
            let again = Account {
                id: AccountId(8),
                ..account.clone()
            };
            mail.save_account(again, "secret".into(), cx).unwrap();
            (edited, names(mail))
        });
        let personal = (Some("Personal".to_owned()), Some("Personal".to_owned()));
        assert_eq!(names, (personal.clone(), personal));
        mail.update(cx, |mail, _| mail.runtime = None);
        drop(server);
    }

    #[gpui_kit::test]
    async fn saving_an_account_syncs_it_with_its_password_and_the_keyring_still_answers_none(
        cx: &mut TestAppContext,
    ) {
        let (_directory, mail) = open(cx);
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let account = silent_account(&server);
        let (started, kept) = mail.update(cx, |mail, cx| {
            mail.save_account(account.clone(), "secret".into(), cx).unwrap();
            let state = &mail.accounts()[0];
            let kept = mail.profile.passwords.get(&account.host, &account.username);
            ((state.status.clone(), state.worker.is_some()), kept)
        });
        assert_eq!((started, kept), ((Status::Syncing, true), Ok(None)));
        mail.update(cx, |mail, _| mail.runtime = None);
        drop(server);
    }

    #[gpui_kit::test]
    async fn retrying_sync_wakes_the_worker_and_shows_it_connecting(cx: &mut TestAppContext) {
        let (_directory, mail) = open(cx);
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let account = silent_account(&server);
        let (status, woken) = mail.update(cx, |mail, cx| {
            mail.save_account(account.clone(), "secret".into(), cx).unwrap();
            mail.set_status(account.id, Status::Offline);
            mail.retry_sync(account.id, cx);
            let wake = mail.worker(account.id).unwrap().wake.clone();
            let mut notified = std::pin::pin!(wake.notified());
            let mut waker = std::task::Context::from_waker(std::task::Waker::noop());
            let woken = notified.as_mut().poll(&mut waker).is_ready();
            (mail.accounts()[0].status.clone(), woken)
        });
        assert_eq!((status, woken), (Status::Syncing, true));
        mail.update(cx, |mail, _| mail.runtime = None);
        drop(server);
    }

    #[gpui_kit::test]
    async fn a_keyring_that_fails_to_answer_is_named_on_load_test_and_edit_not_taken_for_no_password(
        cx: &mut TestAppContext,
    ) {
        let (_directory, mail) = open(cx);
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let account = silent_account(&server);
        let (status, testing, editing) = mail.update(cx, |mail, cx| {
            let passwords = mail.profile.passwords.clone();
            passwords.set(&account.host, &account.username, "secret").unwrap();
            mail.store.save_account(&account).unwrap();
            passwords.fail_next(&account.host, &account.username);
            mail.reload(cx);
            let status = mail.accounts()[0].status.clone();
            passwords.fail_next(&account.host, &account.username);
            let testing = mail.test_account(account.id, cx);
            passwords.fail_next(&account.host, &account.username);
            let editing = mail.edit_account(account.id, edited(&account, "ada", ""), cx);
            (status, testing, editing)
        });
        let failed = "The keyring didn't read the password: Platform failure: locked".to_owned();
        assert_eq!(
            (status, testing.await, editing.await),
            (
                Status::Stopped(failed.clone()),
                Err(failed.clone()),
                Err(failed.into())
            )
        );
        drop(server);
    }

    /// Edits the [`silent_account`] saved with the password `secret`, with an INBOX and a
    /// delete queued for it, the login checked against a server that takes only `accepts`; what
    /// the edit answered, the keyring's passwords for `ada` and `grace` afterwards, and whether
    /// the INBOX and the delete are still stored.
    async fn edit(
        cx: &mut TestAppContext,
        accepts: (&str, &str),
        edit: impl FnOnce(&Account) -> NewAccount,
    ) -> (Result<(), String>, Option<String>, Option<String>, bool) {
        cx.executor().allow_parking();
        let (_directory, mail) = open(cx);
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let account = silent_account(&server);
        let editing = mail.update(cx, |mail, cx| {
            mail.profile
                .passwords
                .set(&account.host, &account.username, "secret")
                .unwrap();
            mail.save_account(account.clone(), "secret".into(), cx).unwrap();
            let inbox = engine::Mailbox {
                name: "INBOX".into(),
                delimiter: None,
                role: Some(MailboxRole::Inbox),
                spare_role: None,
                sync: Some(engine::SyncState {
                    uid_validity: engine::UidValidity::new(1).unwrap(),
                    uid_next: engine::Uid::new(2).unwrap(),
                    message_count: 1,
                    highest_modseq: None,
                }),
            };
            mail.store.save_mailbox(account.id, &inbox).unwrap();
            let delete = engine::Action::Delete {
                messages: engine::Messages {
                    mailbox: "INBOX".into(),
                    uid_validity: engine::UidValidity::new(1).unwrap(),
                    uids: vec![engine::Uid::new(1).unwrap()],
                },
            };
            mail.store.queue(account.id, &delete).unwrap();
            mail.fake_imap = Some(engine::testing::FakeServer::new(accepts.0, accepts.1));
            mail.edit_account(account.id, edit(&account), cx)
        });
        let edited = editing.await.map_err(|error| error.message);
        let kept = mail.update(cx, |mail, _| {
            mail.runtime = None;
            let passwords = &mail.profile.passwords;
            let synced = !mail.store.mailboxes(account.id).unwrap().is_empty()
                && mail.store.next_action(account.id).unwrap().is_some();
            (
                passwords.get(&account.host, "ada").unwrap(),
                passwords.get(&account.host, "grace").unwrap(),
                synced,
            )
        });
        drop(server);
        (edited, kept.0, kept.1, kept.2)
    }

    #[gpui_kit::test]
    async fn an_edit_without_a_password_logs_in_with_the_saved_one_and_keeps_it(cx: &mut TestAppContext) {
        let edited = edit(cx, ("ada", "secret"), |account| edited(account, "ada", "")).await;
        assert_eq!(edited, (Ok(()), Some("secret".into()), None, true));
    }

    #[gpui_kit::test]
    async fn an_edit_to_another_login_moves_its_password_and_forgets_the_old_servers_mail(
        cx: &mut TestAppContext,
    ) {
        let edited = edit(cx, ("grace", "new"), |account| edited(account, "grace", "new")).await;
        assert_eq!(edited, (Ok(()), None, Some("new".into()), false));
    }

    #[gpui_kit::test]
    async fn an_edit_the_server_refuses_changes_nothing(cx: &mut TestAppContext) {
        let edited = edit(cx, ("grace", "new"), |account| edited(account, "grace", "wrong")).await;
        assert_eq!(
            edited,
            (
                Err("The server refused the login. Check the username and app password.".into()),
                Some("secret".into()),
                None,
                true
            )
        );
    }

    #[gpui_kit::test]
    async fn an_added_account_submits_to_the_smtp_server_autoconfig_found(cx: &mut TestAppContext) {
        let smtp = saved_smtp(cx, None, |account| NewAccount {
            smtp: Some(office365()),
            ..edited(account, "ada", "secret")
        })
        .await;
        assert_eq!(smtp, office365());
    }

    #[gpui_kit::test]
    async fn adding_editing_and_testing_an_account_sign_in_to_its_smtp_server_and_send_nothing(
        cx: &mut TestAppContext,
    ) {
        cx.executor().allow_parking();
        let (_directory, mail) = open(cx);
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let account = silent_account(&server);
        let (takes, seen) = crate::fake_smtp::serve(crate::fake_smtp::SIGNED_IN);
        let (refuses, _) = crate::fake_smtp::serve("535 5.7.8 not for sending");
        let submitting_to = |port| NewAccount {
            smtp: Some(SmtpServer { port, ..office365() }),
            ..edited(&account, "ada", "secret")
        };
        let mut sessions = Vec::new();
        let mut signed_in = || {
            let commands: Vec<String> = seen.try_iter().collect();
            sessions.push(
                commands
                    .iter()
                    .filter_map(|c| c.split(' ').next())
                    .collect::<Vec<_>>()
                    .join(" "),
            );
        };
        let adding = mail.update(cx, |mail, cx| {
            mail.fake_imap = Some(FakeServer::new("ada", "secret"));
            mail.add_account(submitting_to(takes), cx)
        });
        adding.await.unwrap();
        signed_in();
        let id = cx.update(|cx| mail.read(cx).accounts()[0].account.id);
        let editing = mail.update(cx, |mail, cx| mail.edit_account(id, submitting_to(takes), cx));
        editing.await.unwrap();
        signed_in();
        let testing = mail.update(cx, |mail, cx| mail.test_account(id, cx));
        testing.await.unwrap();
        signed_in();
        let refusing = mail.update(cx, |mail, cx| mail.edit_account(id, submitting_to(refuses), cx));
        let refused = refusing.await.map_err(|error| error.field);
        let saved = mail.update(cx, |mail, _| {
            mail.runtime = None;
            mail.store.accounts().unwrap()[0].smtp.port
        });
        drop(server);
        assert_eq!(
            (sessions, refused, saved),
            (
                vec!["EHLO AUTH QUIT".to_owned(); 3],
                Err(AccountField::SmtpUsername),
                takes
            )
        );
    }

    #[gpui_kit::test]
    async fn a_restart_clears_the_previous_syncs_progress(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let (_directory, mail) = open(cx);
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let account = silent_account(&server);
        let adding = mail.update(cx, |mail, cx| {
            mail.fake_imap = Some(FakeServer::new("ada", "secret"));
            mail.add_account(
                NewAccount {
                    password: "secret".into(),
                    ..edited(&account, "ada", "")
                },
                cx,
            )
        });
        adding.await.unwrap();
        let after = mail.update(cx, |mail, _| {
            mail.accounts[0].progress = Some(SyncProgress {
                mailbox: "INBOX".into(),
                done: 3,
                total: 9,
            });
            mail.start(0, "secret".into());
            let after = mail.accounts[0].progress.clone();
            mail.runtime = None;
            after
        });
        drop(server);
        assert_eq!(after, None);
    }

    #[gpui_kit::test]
    async fn an_oauth_accounts_refresh_token_is_what_the_keyring_answers_with(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let endpoint = TokenEndpoint::start(vec![(
            200,
            TokenEndpoint::tokens("secret", Some("refresh-2"), 3600),
        )]);
        let (_directory, mail) = open_signing_in_at(cx, &endpoint);
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let account = silent_account(&server);
        let adding = mail.update(cx, |mail, cx| {
            mail.fake_imap = Some(FakeServer::new("ada", "secret"));
            let new = NewAccount {
                password: "refresh-1".into(),
                oauth: Some(Provider::Google),
                ..edited(&account, "ada", "")
            };
            mail.add_account(new, cx)
        });
        let added = adding.await;
        let kept = mail.update(cx, |mail, _| {
            mail.runtime = None;
            let saved: Vec<_> = mail
                .store
                .accounts()
                .unwrap()
                .iter()
                .map(|account| account.oauth)
                .collect();
            (mail.profile.passwords.get(&account.host, "ada"), saved)
        });
        drop(server);
        let first = endpoint
            .requests()
            .first()
            .and_then(|form| TokenEndpoint::field(form, "refresh_token"));
        assert_eq!(
            (added, kept, first),
            (
                Ok(()),
                (Ok(Some("refresh-2".to_owned())), vec![Some(Provider::Google)]),
                Some("refresh-1".to_owned())
            )
        );
    }

    #[gpui_kit::test]
    async fn a_revoked_oauth_grant_stops_syncing_until_the_user_signs_in_again(cx: &mut TestAppContext) {
        if !fixture::start() {
            return;
        }
        cx.executor().allow_parking();
        let endpoint = TokenEndpoint::start(vec![
            (400, r#"{"error":"invalid_grant"}"#.into()),
            (400, r#"{"error":"invalid_grant"}"#.into()),
        ]);
        let directory = tempfile::tempdir().unwrap();
        let mut profile = Profile::scratch(directory.path());
        let client = engine::testing::test_client(&endpoint);
        profile.oauth = Arc::new(move |_| Some(client.clone()));
        profile.tls = fixture::tls_config();
        let mail = cx.update(|cx| Mail::open(profile, cx)).unwrap();
        let (id, testing) = mail.update(cx, |mail, cx| {
            let id = crate::demo::seed(mail.store_mut(), 3).unwrap();
            let account = Account {
                oauth: Some(Provider::Google),
                host: fixture::HOST.into(),
                port: fixture::IMAPS_PORT,
                tls: engine::TlsMode::Implicit,
                ..mail.store.accounts().unwrap()[0].clone()
            };
            mail.store.save_account(&account).unwrap();
            mail.profile
                .passwords
                .set(&account.host, &account.username, "revoked")
                .unwrap();
            mail.fake_imap = Some(FakeServer::new(&account.username, "secret"));
            mail.reload(cx);
            (id, mail.test_account(id, cx))
        });
        let tested = testing.await;
        let mut status = None;
        for _ in 0..1000 {
            cx.run_until_parked();
            status = cx.update(|cx| mail.read(cx).accounts().first().map(|state| state.status.clone()));
            if status == Some(Status::LoginRefused) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let (line, kept) = mail.update(cx, |mail, _| {
            mail.runtime = None;
            let kept = !mail.store.mailboxes(id).unwrap().is_empty();
            (mail.accounts()[0].status_line(), kept)
        });
        assert_eq!(
            (tested, status, line, kept),
            (
                Err("Google refused the sign-in. Sign in again.".to_owned()),
                Some(Status::LoginRefused),
                Some("Google refused the sign-in. Sign in again to go on syncing.".to_owned()),
                true
            )
        );
    }

    #[gpui_kit::test]
    async fn an_oauth_account_moved_to_a_password_server_asks_for_a_password_and_keeps_its_refresh_token_saved(
        cx: &mut TestAppContext,
    ) {
        cx.executor().allow_parking();
        let (_directory, mail) = open(cx);
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let account = Account {
            oauth: Some(Provider::Google),
            ..silent_account(&server)
        };
        let editing = mail.update(cx, |mail, cx| {
            mail.profile
                .passwords
                .set(&account.host, "ada", "refresh-1")
                .unwrap();
            mail.save_account(account.clone(), "refresh-1".into(), cx)
                .unwrap();
            mail.fake_imap = Some(FakeServer::new("ada", "refresh-1"));
            let moved = NewAccount {
                host: "imap.example.org".into(),
                ..edited(&account, "ada", "")
            };
            mail.edit_account(account.id, moved, cx)
        });
        let answered = editing.await;
        let kept = mail.update(cx, |mail, _| {
            mail.runtime = None;
            let oauth = mail.store.accounts().unwrap()[0].oauth;
            (mail.profile.passwords.get(&account.host, "ada"), oauth)
        });
        drop(server);
        assert_eq!(
            (answered, kept),
            (
                Err(AccountError::new(
                    AccountField::Password,
                    "Enter the app password."
                )),
                (Ok(Some("refresh-1".to_owned())), Some(Provider::Google))
            )
        );
    }

    fn edited(account: &Account, username: &str, password: &str) -> NewAccount {
        NewAccount {
            email: "ada@example.org".into(),
            password: password.into(),
            host: account.host.clone(),
            port: account.port,
            username: username.into(),
            smtp: None,
            oauth: None,
        }
    }

    fn office365() -> SmtpServer {
        SmtpServer {
            host: "smtp.office365.com".into(),
            port: 587,
            tls: TlsMode::StartTls,
            username: "ada".into(),
        }
    }

    /// The SMTP server saved for the account `submitted` adds, or edits once the
    /// [`silent_account`] is saved submitting to `saved`; logins are checked against a server
    /// that takes only `ada` with `secret`.
    async fn saved_smtp(
        cx: &mut TestAppContext,
        saved: Option<SmtpServer>,
        submitted: impl FnOnce(&Account) -> NewAccount,
    ) -> SmtpServer {
        cx.executor().allow_parking();
        let (_directory, mail) = open(cx);
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let account = silent_account(&server);
        let submitting = mail.update(cx, |mail, cx| {
            mail.fake_imap = Some(engine::testing::FakeServer::new("ada", "secret"));
            let new = submitted(&account);
            match saved {
                Some(smtp) => {
                    let account = Account { smtp, ..account };
                    mail.save_account(account.clone(), "secret".into(), cx).unwrap();
                    mail.edit_account(account.id, new, cx)
                }
                None => mail.add_account(new, cx),
            }
        });
        submitting.await.unwrap();
        let smtp = mail.update(cx, |mail, _| {
            mail.runtime = None;
            mail.store.accounts().unwrap()[0].smtp.clone()
        });
        drop(server);
        smtp
    }

    #[gpui_kit::test]
    async fn an_edit_submits_the_smtp_server_in_the_form(cx: &mut TestAppContext) {
        let typed = SmtpServer {
            host: "out.example.net".into(),
            ..office365()
        };
        let in_form = typed.clone();
        let smtp = saved_smtp(cx, Some(office365()), move |account| NewAccount {
            smtp: Some(in_form),
            ..edited(account, "ada", "secret")
        })
        .await;
        assert_eq!(smtp, typed);
    }

    #[test]
    fn the_smtp_server_is_named_like_the_imap_server_only_when_the_form_has_none() {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let account = silent_account(&server);
        let new = |smtp: Option<SmtpServer>| NewAccount {
            host: "imap.example.org".into(),
            smtp,
            ..edited(&account, "ada", "")
        };
        assert_eq!(
            [smtp_server(&new(Some(office365()))), smtp_server(&new(None))],
            [office365(), SmtpServer::named_like("imap.example.org", "ada")]
        );
    }

    #[gpui_kit::test]
    async fn a_removed_account_leaves_at_once_with_its_mail_and_the_keyring_answers_none(
        cx: &mut TestAppContext,
    ) {
        cx.executor().allow_parking();
        let (_directory, mail) = open(cx);
        let (removed, removing) = mail.update(cx, |mail, cx| {
            let removed = crate::demo::seed(&mut mail.store, 3).unwrap();
            mail.reload(cx);
            let account = mail.account(removed).unwrap().clone();
            mail.profile
                .passwords
                .set(&account.host, &account.username, "secret")
                .unwrap();
            (account, mail.remove_account(removed, cx))
        });
        let at_once = cx.update(|cx| {
            let mail = mail.read(cx);
            (
                mail.accounts().len(),
                mail.busy(),
                mail.next_account_id() == removed.id,
            )
        });
        removing.await;
        let after = mail.update(cx, |mail, _| {
            (
                mail.store.accounts().unwrap().len(),
                mail.store.message(MessageId(1)).unwrap().is_some(),
                mail.profile.passwords.get(&removed.host, &removed.username),
                mail.busy(),
            )
        });
        assert_eq!((at_once, after), ((0, true, false), (0, false, Ok(None), false)));
    }

    #[gpui_kit::test]
    async fn an_account_whose_mail_could_not_be_removed_keeps_its_id_and_the_keyring_its_password(
        cx: &mut TestAppContext,
    ) {
        cx.executor().allow_parking();
        let (directory, mail) = open(cx);
        let (removed, removing) = mail.update(cx, |mail, cx| {
            let removed = crate::demo::seed(&mut mail.store, 3).unwrap();
            mail.reload(cx);
            let account = mail.account(removed).unwrap().clone();
            mail.profile
                .passwords
                .set(&account.host, &account.username, "secret")
                .unwrap();
            mail.profile.database = directory.path().join("missing").join("mail.db");
            (account, mail.remove_account(removed, cx))
        });
        removing.await;
        let after = mail.update(cx, |mail, _| {
            (
                mail.next_account_id() == removed.id,
                mail.profile.passwords.get(&removed.host, &removed.username),
                mail.busy(),
            )
        });
        assert_eq!(after, (false, Ok(Some("secret".into())), false));
    }

    fn online_account(mail: &mut Mail) -> AccountId {
        let account = crate::demo::seed(&mut mail.store, 0).unwrap();
        mail.load_accounts();
        mail.set_status(account, Status::UpToDate);
        account
    }

    #[gpui_kit::test]
    async fn a_lost_connection_while_online_is_a_failure_to_retry(cx: &mut TestAppContext) {
        let (_directory, mail) = open(cx);
        let states = mail.update(cx, |mail, cx| {
            let account = online_account(mail);
            let lost = || Err(Error::Network("connection reset".into()));
            mail.report_body(account, MessageId(998), lost(), cx);
            let online = mail.body(account, MessageId(998));
            mail.set_status(account, Status::Offline);
            mail.report_body(account, MessageId(999), lost(), cx);
            (online, mail.body(account, MessageId(999)))
        });
        assert_eq!(
            states,
            (
                BodyState::Failed("network error: connection reset".into()),
                BodyState::Offline
            )
        );
    }

    #[gpui_kit::test]
    async fn a_body_over_the_size_limit_waits_for_the_user(cx: &mut TestAppContext) {
        let (_directory, mail) = open(cx);
        let state = mail.update(cx, |mail, cx| {
            let account = online_account(mail);
            mail.report_body(account, MessageId(997), Err(Error::TooLarge), cx);
            mail.body(account, MessageId(997))
        });
        assert_eq!(state, BodyState::TooLarge);
    }

    #[gpui_kit::test]
    async fn a_new_size_limit_asks_again_for_a_body_that_was_too_large(cx: &mut TestAppContext) {
        let (_directory, mail) = open(cx);
        let state = mail.update(cx, |mail, cx| {
            let account = online_account(mail);
            mail.report_body(account, MessageId(997), Err(Error::TooLarge), cx);
            mail.change_settings(|settings| settings.max_body = u64::MAX, cx)
                .unwrap();
            mail.body(account, MessageId(997))
        });
        assert_ne!(state, BodyState::TooLarge);
    }

    #[gpui_kit::test]
    async fn a_settings_change_keeps_agent_tools_another_process_switched(cx: &mut TestAppContext) {
        use engine::AgentTool::{Flag, Trash};
        let (_directory, mail) = open(cx);
        let tools = mail.update(cx, |mail, cx| {
            let account = online_account(mail);
            mail.change_settings(
                |settings| {
                    settings.agents.enabled = true;
                    settings.agents.allow_tool(account, Trash, true);
                },
                cx,
            )
            .unwrap();
            let mut other = Store::open(&mail.profile.database, &mail.profile.key).unwrap();
            let mut switched = other.settings().unwrap();
            switched.agents.allow_tool(account, Trash, false);
            switched.agents.allow_tool(account, Flag, true);
            other.save_settings(&switched).unwrap();
            mail.change_settings(|settings| settings.density = engine::Density::Compact, cx)
                .unwrap();
            let stored = other.settings().unwrap().agents;
            [
                stored.allows_tool(account, Trash),
                stored.allows_tool(account, Flag),
                mail.settings().agents.allows_tool(account, Trash),
                mail.settings().agents.allows_tool(account, Flag),
            ]
        });
        assert_eq!(tools, [false, true, false, true]);
    }

    #[gpui_kit::test]
    async fn an_account_added_while_agent_access_is_on_is_hidden_in_the_settings_at_once(
        cx: &mut TestAppContext,
    ) {
        let (_directory, mail) = open(cx);
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let added = silent_account(&server);
        let shown = mail.update(cx, |mail, cx| {
            let account = online_account(mail);
            mail.change_settings(|settings| settings.agents.enabled = true, cx)
                .unwrap();
            mail.save_account(added.clone(), "secret".into(), cx).unwrap();
            let at_once = [account, added.id].map(|id| mail.settings().agents.sees_account(id));
            mail.change_settings(|settings| settings.density = engine::Density::Compact, cx)
                .unwrap();
            mail.runtime = None;
            let stored = mail.store.settings().unwrap().agents;
            (at_once, [account, added.id].map(|id| stored.sees_account(id)))
        });
        drop(server);
        assert_eq!(shown, ([true, false], [true, false]));
    }

    #[gpui_kit::test]
    async fn a_skipped_download_is_no_longer_pending_and_is_announced(cx: &mut TestAppContext) {
        let (_directory, mail) = open(cx);
        let heard = Rc::new(Cell::new(None));
        cx.update(|cx| {
            let heard = heard.clone();
            cx.subscribe(&mail, move |_, event: &MailEvent, _| {
                heard.set(Some(event.clone()));
            })
            .detach();
        });
        let busy = mail.update(cx, |mail, cx| {
            mail.fetches.insert(MessageId(3), Fetch::Pending);
            mail.receive(vec![Report::Skipped(MessageId(3))], cx);
            mail.busy()
        });
        assert_eq!((busy, heard.take()), (false, Some(MailEvent::Body(MessageId(3)))));
    }

    #[gpui_kit::test]
    async fn the_tray_counts_the_unread_mail_of_inboxes_only(cx: &mut TestAppContext) {
        let (_directory, mail) = open(cx);
        let unread = mail.update(cx, |mail, cx| {
            let account = crate::demo::seed(mail.store_mut(), 3).unwrap();
            let mailboxes = mail.store.mailboxes(account).unwrap();
            let (archive, _) = mailboxes
                .iter()
                .find(|(_, mailbox)| mailbox.role == Some(MailboxRole::Archive))
                .unwrap();
            let unread = engine::MessageSummary {
                uid: engine::Uid::new(1).unwrap(),
                flags: engine::Flags::default(),
                envelope: engine::Envelope::default(),
                modseq: None,
            };
            mail.store.add_messages(*archive, &[unread]).unwrap();
            mail.reload(cx);
            mail.inbox_unread()
        });
        let newsletters = crate::demo::NEWSLETTERS.len();
        assert_eq!(unread, newsletters + 1);
    }

    #[gpui_kit::test]
    async fn what_sync_changed_in_an_inbox_is_announced(cx: &mut TestAppContext) {
        let (_directory, mail) = open(cx);
        let heard = Rc::new(Cell::new(None));
        cx.update(|cx| {
            let heard = heard.clone();
            cx.subscribe(&mail, move |_, event: &MailEvent, _| {
                heard.set(Some(event.clone()));
            })
            .detach();
        });
        let gone = InboxChange::Gone(vec![engine::MailKey {
            account: AccountId(1),
            mailbox: engine::MailboxId(1),
            uid: engine::Uid::new(4).unwrap(),
        }]);
        mail.update(cx, |mail, cx| mail.receive(vec![Report::Inbox(gone.clone())], cx));
        assert_eq!(heard.take(), Some(MailEvent::Inbox(gone)));
    }

    #[gpui_kit::test]
    async fn a_refused_change_and_each_mailbox_that_does_not_sync_are_announced_once(
        cx: &mut TestAppContext,
    ) {
        let (_directory, mail) = open(cx);
        let heard = Rc::new(RefCell::new(Vec::new()));
        cx.update(|cx| {
            let heard = heard.clone();
            cx.subscribe(&mail, move |_, event: &MailEvent, _| {
                if let MailEvent::Problem(problem) = event {
                    heard.borrow_mut().push(problem.clone());
                }
            })
            .detach();
        });
        let to_trash = Action::Move {
            messages: messages(1),
            to: "Trash".into(),
        };
        let error = Error::Protocol("NO [OVERQUOTA] mailbox is full".into());
        let refused = SyncEvent::Refused {
            summary: to_trash.refusal(&error),
            action: to_trash,
            error,
        };
        let failed = || SyncEvent::Failed {
            mailbox: "Archive".into(),
            error: Error::Protocol("NO no such mailbox".into()),
        };
        mail.update(cx, |mail, cx| {
            let account = online_account(mail);
            let reports = [refused, failed(), failed()].map(|event| Report::Sync(account, event));
            mail.receive(reports.into(), cx);
        });
        assert_eq!(
            heard.take(),
            [
                "The server refused to move 1 message to Trash: protocol error: NO [OVERQUOTA] mailbox is full",
                "Couldn't sync Archive for demo1@example.org: protocol error: NO no such mailbox",
            ]
        );
    }

    fn messages(count: u32) -> Messages {
        Messages {
            mailbox: "INBOX".into(),
            uid_validity: engine::UidValidity::new(1).unwrap(),
            uids: (1..=count).map(|uid| engine::Uid::new(uid).unwrap()).collect(),
        }
    }

    #[test]
    fn a_refused_flag_change_says_what_it_would_have_done() {
        let error = Error::Protocol("NO".into());
        let flag = |mode, flags| Action::Flag {
            messages: messages(2),
            mode,
            flags,
        };
        let seen = engine::Flags {
            seen: true,
            ..engine::Flags::default()
        };
        let flagged = engine::Flags {
            flagged: true,
            ..engine::Flags::default()
        };
        assert_eq!(
            [
                refusal(&flag(StoreMode::Remove, seen), &error),
                refusal(&flag(StoreMode::Add, flagged), &error),
            ],
            [
                "The server refused to mark 2 messages as unread: protocol error: NO",
                "The server refused to flag 2 messages: protocol error: NO",
            ]
        );
    }

    #[test]
    fn only_the_newest_waiting_request_is_downloaded() {
        let (send, mut requests) = unbounded_channel();
        for message in [2, 3, 4] {
            send.send(MessageId(message)).unwrap();
        }
        assert_eq!(
            newest(MessageId(1), &mut requests),
            (MessageId(4), vec![MessageId(1), MessageId(2), MessageId(3)])
        );
    }

    #[test]
    fn the_newest_request_keeps_its_size_limit() {
        let (send, mut requests) = unbounded_channel();
        let request = |message, up_to| BodyRequest {
            message: MessageId(message),
            up_to,
        };
        send.send(request(2, u64::MAX)).unwrap();
        assert_eq!(
            newest(request(1, DEFAULT_MAX_BODY), &mut requests),
            (request(2, u64::MAX), vec![MessageId(1)])
        );
    }

    #[test]
    fn a_download_with_no_answer_fails_as_a_network_error() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        let silent = std::future::pending::<engine::Result<()>>();
        let result = runtime.block_on(answer_within(Duration::from_millis(10), silent));
        assert!(matches!(result, Err(Error::Network(_))), "{result:?}");
    }

    #[test]
    fn a_download_runs_past_its_limit_while_chunks_keep_coming() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        let answered = Notify::new();
        let chunks = async {
            for _ in 0..20 {
                tokio::time::sleep(Duration::from_millis(10)).await;
                answered.notify_one();
            }
            Ok(())
        };
        let limit = Duration::from_millis(100);
        let result = runtime.block_on(answer_while_answering(limit, &answered, chunks));
        assert!(result.is_ok(), "{result:?}");
        let stalled = std::future::pending::<engine::Result<()>>();
        let result = runtime.block_on(answer_while_answering(limit, &answered, stalled));
        assert!(matches!(result, Err(Error::Network(_))), "{result:?}");
    }

    #[test]
    fn a_refused_login_is_explained_without_the_server_text() {
        let account = Account {
            id: AccountId(1),
            name: None,
            protocol: engine::Protocol::Imap,
            host: "imap.example.org".into(),
            port: 993,
            tls: TlsMode::Implicit,
            username: "ada".into(),
            smtp: SmtpServer::named_like("imap.example.org", "ada"),
            identities: Identities::new(Identity {
                name: None,
                email: "ada@example.org".into(),
                reply_to: None,
                signature: String::new(),
            }),
            oauth: None,
        };
        assert_eq!(
            explain(&Error::Auth("NO [AUTHENTICATIONFAILED]".into()), &account),
            AccountError::new(
                AccountField::Password,
                "The server refused the login. Check the username and app password."
            )
        );
    }

    #[test]
    fn an_unreachable_server_keeps_the_os_detail_apart() {
        let account = Account {
            id: AccountId(1),
            name: None,
            protocol: engine::Protocol::Imap,
            host: "imap.example.org".into(),
            port: 993,
            tls: TlsMode::Implicit,
            username: "ada".into(),
            smtp: SmtpServer::named_like("imap.example.org", "ada"),
            identities: Identities::new(Identity {
                name: None,
                email: "ada@example.org".into(),
                reply_to: None,
                signature: String::new(),
            }),
            oauth: None,
        };
        assert_eq!(
            explain(
                &Error::Network("Connection refused (os error 111)".into()),
                &account
            ),
            AccountError {
                field: AccountField::ImapHost,
                message: "Can't reach imap.example.org:993. Check the server and port.".into(),
                detail: Some("Connection refused (os error 111)".into()),
            }
        );
    }

    #[test]
    fn an_smtp_failure_names_the_server_and_what_to_check() {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let account = Account {
            smtp: office365(),
            ..silent_account(&server)
        };
        let google = Account {
            oauth: Some(Provider::Google),
            ..account.clone()
        };
        let busy = Error::Busy {
            reason: "421 4.7.0 later".into(),
            wait: None,
        };
        let told = [
            (Error::Auth("535 no".into()), &account),
            (Error::Auth("535 no".into()), &google),
            (Error::Network("refused".into()), &account),
            (busy, &account),
            (Error::Protocol("no TLS".into()), &account),
        ]
        .map(|(error, account)| {
            let AccountError { field, message, .. } = explain_smtp(&error, account);
            (field, message)
        });
        assert_eq!(
            told,
            [
                (
                    AccountField::SmtpUsername,
                    "smtp.office365.com refused the login for sending mail. Check the SMTP username, and that \
                     the app password may send mail."
                        .to_owned()
                ),
                (
                    AccountField::SmtpUsername,
                    "smtp.office365.com refused the login for sending mail. Check the SMTP username, then sign \
                     in again."
                        .to_owned()
                ),
                (
                    AccountField::SmtpUnreachable,
                    "Can't reach smtp.office365.com:587, so mail can't be sent for now. Check the server and \
                     port."
                        .to_owned()
                ),
                (
                    AccountField::SmtpUnreachable,
                    "smtp.office365.com:587 is busy, so mail can't be sent for now. Try again in a few minutes."
                        .to_owned()
                ),
                (
                    AccountField::SmtpHost,
                    "Merle can't sign in securely at smtp.office365.com:587. Check the server, port and \
                     security."
                        .to_owned()
                ),
            ]
        );
    }

    #[test]
    fn an_unexpected_server_answer_names_merle() {
        let account = Account {
            id: AccountId(1),
            name: None,
            protocol: engine::Protocol::Imap,
            host: "imap.example.org".into(),
            port: 993,
            tls: TlsMode::Implicit,
            username: "ada".into(),
            smtp: SmtpServer::named_like("imap.example.org", "ada"),
            identities: Identities::new(Identity {
                name: None,
                email: "ada@example.org".into(),
                reply_to: None,
                signature: String::new(),
            }),
            oauth: None,
        };
        let other = explain(&Error::Store("odd".into()), &account).to_string();
        assert!(
            other.contains("Merle") && !other.contains(concat!("rust", "-mail")),
            "{other}"
        );
    }

    #[test]
    fn sync_stopped_by_a_refused_password_asks_for_the_password_again() {
        let refused = Error::Auth("NO [AUTHENTICATIONFAILED]".into());
        let mut pacing = Pacing::default();
        pacing.failed(&refused, std::time::Instant::now());
        let other = Error::Store("disk full".into());
        assert_eq!(
            [stopped(&refused, &pacing), stopped(&other, &Pacing::default())],
            [Status::LoginRefused, Status::Stopped("store: disk full".into())]
        );
    }

    fn person(email: &str) -> Address {
        Address {
            name: None,
            email: email.into(),
        }
    }

    /// A store with a draft to tess@ and Bcc bea@ handed over to be sent, and how to submit it.
    fn handed_over() -> (tempfile::TempDir, crate::Profile, Store, Submission) {
        let directory = tempfile::tempdir().unwrap();
        let profile = crate::Profile::scratch(directory.path());
        let mut store = Store::open(&profile.database, &profile.key).unwrap();
        let account = crate::demo::seed(&mut store, 0).unwrap();
        let account = store
            .accounts()
            .unwrap()
            .into_iter()
            .find(|found| found.id == account)
            .unwrap();
        let draft = LocalDraft {
            to: vec![person("tess@example.net")],
            bcc: vec![person("bea@example.net")],
            sending: true,
            ..local_draft(account.id, "demo1@example.org", Vec::new())
        };
        store.put_draft(&draft).unwrap();
        let submission = Submission {
            account,
            connect: Smtp::new,
        };
        (directory, profile, store, submission)
    }

    /// Whether the draft is still in the store and handed over, and who is suggested.
    fn afterwards(store: &Store) -> (Option<bool>, Vec<String>) {
        let draft = store.draft(41).unwrap().map(|draft| draft.sending);
        let suggested = ["tess", "bea"]
            .into_iter()
            .flat_map(|prefix| store.suggest(prefix, 1).unwrap())
            .map(|address| address.email)
            .collect();
        (draft, suggested)
    }

    #[test]
    fn sent_mail_leaves_the_drafts_and_its_recipients_bcc_included_are_suggested() {
        let (_directory, store, outcomes, _) = delivered(vec![Ok(())]);
        assert_eq!(
            (outcomes, afterwards(&store)),
            (
                vec![Sending::Sent],
                (None, vec!["tess@example.net".into(), "bea@example.net".into()])
            )
        );
    }

    #[test]
    fn refused_mail_goes_back_to_the_drafts_and_suggests_nobody() {
        let refused = Err(Error::Rejected("550 no such user".into()));
        let (_directory, store, outcomes, _) = delivered(vec![refused]);
        assert_eq!(
            (outcomes, afterwards(&store)),
            (
                vec![Sending::Failed(
                    "Couldn't send \u{201c}Notes\u{201d}: rejected: 550 no such user. It's in your drafts."
                        .into()
                )],
                (Some(false), Vec::new())
            )
        );
    }

    const MAYBE_SENT: &str = "\u{201c}Notes\u{201d} may have gone out: the server didn't confirm it. \
        Check Sent before sending it again; it's in your drafts.";

    #[test]
    fn mail_whose_answer_was_lost_goes_back_to_the_drafts_and_is_not_sent_again() {
        let lost = Err(Error::Uncertain("connection reset".into()));
        let (_directory, store, outcomes, given) = delivered(vec![lost, Ok(())]);
        assert_eq!(
            (outcomes, given.len(), afterwards(&store).0),
            (vec![Sending::Failed(MAYBE_SENT.into())], 1, Some(false))
        );
    }

    #[test]
    fn mail_the_sender_stopped_on_after_its_data_ended_is_reported_and_not_sent_again() {
        let (_directory, profile, mut store, submission) = handed_over();
        store
            .take_drafts_due(submission.account.id, SystemTime::now())
            .unwrap();
        store.set_uncertain(41, true).unwrap();
        let login = Login::new(
            &submission.account,
            Credential::Password("secret".into()),
            profile.tls,
        );
        let outcomes = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(Sender::default().round(&mut store, &login, &submission));
        assert_eq!(
            (outcomes, afterwards(&store).0),
            (vec![(41, Sending::Failed(MAYBE_SENT.into()))], Some(false))
        );
    }

    #[test]
    fn quitting_stops_waiting_once_a_worker_without_a_store_ends_its_round_or_a_worker_is_gone() {
        let (directory, profile, _store, submission) = handed_over();
        let login = Login::new(
            &submission.account,
            Credential::Password("secret".into()),
            profile.tls.clone(),
        );
        let wake = Notify::new();
        let (reports, _heard) = unbounded_channel();
        let (rounds, asked) = unbounded_channel();
        let (done, round) = oneshot::channel();
        rounds.send(done).unwrap();
        let (gone, never) = oneshot::channel();
        drop(gone);
        let no_store = directory.path().join("missing").join("mail.db");
        let waited = runtime().block_on(async {
            let started = Instant::now();
            tokio::select! {
                () = send_drafts(&login, &submission, &no_store, &profile.key, (&wake, asked), &reports) => {
                    unreachable!("the sender runs until dropped")
                }
                () = wait_for_rounds(vec![round, never], QUIT_SEND) => started.elapsed(),
            }
        });
        assert!(waited < Duration::from_secs(5), "{waited:?}");
    }

    #[test]
    fn mail_goes_to_the_accounts_stored_smtp_server() {
        let (directory, _profile, mut store, submission) = handed_over();
        let account = Account {
            smtp: SmtpServer {
                host: "outgoing.example.net".into(),
                port: 2525,
                tls: TlsMode::StartTls,
                username: "demo1".into(),
            },
            ..submission.account
        };
        store.save_account(&account).unwrap();
        let account = store
            .accounts()
            .unwrap()
            .into_iter()
            .find(|found| found.id == account.id);
        let submission = Submission {
            account: account.unwrap(),
            ..submission
        };
        let deferred = Err(Error::Deferred("452 too many recipients".into()));
        let (_directory, _store, outcomes, _) =
            delivered_by(directory, store, &submission, vec![deferred; SEND_TRIES as usize]);
        assert_eq!(
            outcomes.last(),
            Some(&Sending::Failed(
                "Couldn't send \u{201c}Notes\u{201d}: outgoing.example.net:2525 didn't take it after 5 \
                 tries. It's in your drafts."
                    .into()
            ))
        );
    }

    #[test]
    fn mail_the_smtp_server_keeps_not_taking_waits_counted_then_goes_back_to_the_drafts() {
        let deferred = Err(Error::Deferred("452 too many recipients".into()));
        let (_directory, store, outcomes, _) = delivered(vec![deferred; SEND_TRIES as usize]);
        let mut expected = vec![Sending::Waiting; SEND_TRIES as usize - 1];
        expected.push(Sending::Failed(
            "Couldn't send \u{201c}Notes\u{201d}: smtp.example.org:465 didn't take it after 5 tries. \
             It's in your drafts."
                .into(),
        ));
        assert_eq!(
            (outcomes, afterwards(&store)),
            (
                expected,
                (
                    Some(false),
                    vec!["tess@example.net".into(), "bea@example.net".into()]
                )
            )
        );
    }

    #[test]
    fn mail_sent_after_waiting_goes_out_as_the_message_whose_recipients_were_counted() {
        let deferred = Err(Error::Deferred("451 try again later".into()));
        let (_directory, mut store, outcomes, given) = delivered(vec![deferred, Ok(())]);
        let counted_again = store.record_sent(&given[1], &[person("late@example.net")], SystemTime::now());
        assert_eq!(
            (
                outcomes,
                given[0] == given[1],
                counted_again.is_ok(),
                store.suggest("late", 1).unwrap()
            ),
            (vec![Sending::Waiting, Sending::Sent], true, true, Vec::new())
        );
    }

    #[test]
    fn mail_sent_while_the_server_is_out_of_reach_waits_with_its_recipients_suggested() {
        let (_directory, profile, mut store, submission) = handed_over();
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = closed.local_addr().unwrap().port();
        drop(closed);
        let unreachable = Account {
            host: "127.0.0.1".into(),
            port,
            ..submission.account.clone()
        };
        let login = Login::new(&unreachable, Credential::Password("secret".into()), profile.tls);
        let mut sender = Sender::default();
        let outcomes = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(sender.round(&mut store, &login, &submission));
        assert_eq!(
            (outcomes, afterwards(&store)),
            (
                vec![(41, Sending::Waiting)],
                (
                    Some(true),
                    vec!["tess@example.net".into(), "bea@example.net".into()]
                )
            )
        );
    }

    #[gpui_kit::test]
    async fn mail_from_an_account_that_does_not_sync_waits_handed_over(cx: &mut TestAppContext) {
        let (_directory, mail) = open(cx);
        let heard = Rc::new(RefCell::new(Vec::new()));
        cx.update(|cx| {
            let heard = heard.clone();
            cx.subscribe(&mail, move |_, event: &MailEvent, _| {
                if let MailEvent::Problem(problem) = event {
                    heard.borrow_mut().push(problem.clone());
                }
            })
            .detach();
        });
        let waiting = mail.update(cx, |mail, cx| {
            let account = crate::demo::seed(mail.store_mut(), 0).unwrap();
            mail.reload(cx);
            mail.send(local_draft(account, "demo1@example.org", Vec::new()), cx)
                .unwrap();
            let waiting = mail.store.drafts_to_send(account).unwrap();
            (waiting.len(), mail.draft_for(account, None), mail.busy())
        });
        assert_eq!(waiting, (1, None, false));
        assert!(heard.take().is_empty());
    }

    #[gpui_kit::test]
    async fn mail_unsent_in_its_window_is_back_in_the_drafts(cx: &mut TestAppContext) {
        let (_directory, mail) = open(cx);
        let back = mail.update(cx, |mail, cx| {
            let account = crate::demo::seed(mail.store_mut(), 0).unwrap();
            mail.reload(cx);
            let draft = local_draft(account, "demo1@example.org", Vec::new());
            let window = mail.send(draft.clone(), cx).unwrap();
            let unsent = mail.unsend(draft.id, cx).unwrap().map(|draft| draft.id);
            let again = mail.unsend(draft.id, cx).unwrap();
            let resumed = mail.draft_for(account, None).map(|draft| draft.id);
            (window, unsent, again, resumed)
        });
        assert_eq!(back, (Duration::from_secs(10), Some(41), None, Some(41)));
    }

    #[gpui_kit::test]
    async fn a_refused_send_appends_the_draft_to_the_servers_drafts(cx: &mut TestAppContext) {
        let (_directory, mail) = open(cx);
        let (account, draft) = mail.update(cx, |mail, cx| {
            let account = crate::demo::seed(mail.store_mut(), 0).unwrap();
            mail.reload(cx);
            let draft = local_draft(account, "demo1@example.org", Vec::new());
            mail.keep_draft(&draft).unwrap();
            mail.sent_or_not(account, draft.id, Sending::Failed("refused".into()), cx);
            (account, draft.id)
        });
        cx.run_until_parked();
        let queued = mail.update(cx, |mail, _| {
            mail.store.next_action(account).unwrap().map(
                |queued| matches!(queued.action, Action::AppendDraft { draft: saved, .. } if saved == draft),
            )
        });
        assert_eq!(queued, Some(true));
    }

    #[gpui_kit::test]
    async fn a_message_in_drafts_is_the_draft_kept_here_or_one_written_elsewhere(cx: &mut TestAppContext) {
        let (_directory, mail) = open(cx);
        let found = mail.update(cx, |mail, cx| {
            let account = crate::demo::seed(mail.store_mut(), 0).unwrap();
            mail.reload(cx);
            let drafts = mail
                .store
                .mailboxes(account)
                .unwrap()
                .into_iter()
                .find(|(_, mailbox)| mailbox.role == Some(MailboxRole::Drafts))
                .map(|(id, _)| id)
                .unwrap();
            let summary = |uid| summary(uid, engine::Envelope::default());
            mail.store
                .add_messages(drafts, &[summary(1), summary(2)])
                .unwrap();
            let draft = local_draft(account, "demo1@example.org", Vec::new());
            mail.keep_draft(&draft).unwrap();
            let saved = engine::SavedDraft {
                uid_validity: UidValidity::new(1).unwrap(),
                uid: engine::Uid::new(1).unwrap(),
            };
            mail.store.draft_saved(account, 0, draft.id, &[saved]).unwrap();
            let key = |uid| engine::MailKey {
                account,
                mailbox: drafts,
                uid: engine::Uid::new(uid).unwrap(),
            };
            let kept = mail.in_drafts(key(1));
            let elsewhere = mail.in_drafts(key(2));
            (draft, kept, elsewhere)
        });
        let (draft, kept, elsewhere) = found;
        assert_eq!(
            (kept, elsewhere),
            (
                Some(InDrafts::Kept(Box::new(draft))),
                Some(InDrafts::Elsewhere(engine::SavedDraft {
                    uid_validity: UidValidity::new(1).unwrap(),
                    uid: engine::Uid::new(2).unwrap(),
                }))
            )
        );
    }

    #[gpui_kit::test]
    async fn a_draft_kept_but_not_queued_for_the_server_is_saved_there_after_a_restart(
        cx: &mut TestAppContext,
    ) {
        let (directory, mail) = open(cx);
        let account = mail.update(cx, |mail, cx| {
            let account = crate::demo::seed(mail.store_mut(), 0).unwrap();
            mail.reload(cx);
            mail.keep_draft(&local_draft(account, "demo1@example.org", Vec::new()))
                .unwrap();
            account
        });
        cx.update(|_| drop(mail));
        cx.run_until_parked();
        let restarted = cx
            .update(|cx| Mail::open(Profile::scratch(directory.path()), cx))
            .unwrap();
        cx.run_until_parked();
        let queued = restarted.update(cx, |mail, _| {
            mail.store
                .next_action(account)
                .unwrap()
                .map(|queued| matches!(queued.action, Action::AppendDraft { draft: 41, .. }))
        });
        assert_eq!(queued, Some(true));
    }

    #[gpui_kit::test]
    async fn a_save_dropped_by_moving_its_draft_to_trash_is_queued_once_the_undone_copy_is_back(
        cx: &mut TestAppContext,
    ) {
        let (_directory, mail) = open(cx);
        let server = FakeServer::new("demo1@example.org", "secret");
        server.add_mailbox("Drafts", Some(MailboxRole::Drafts));
        server.add_mailbox("Trash", Some(MailboxRole::Trash));
        let save = |mail: &mut Mail, account, subject: &str| {
            let draft = LocalDraft {
                subject: subject.into(),
                ..local_draft(account, "demo1@example.org", Vec::new())
            };
            mail.keep_draft(&draft).unwrap();
            let message = format!("Message-ID: <{subject}@example.org>\r\nSubject: {subject}\r\n\r\nHi\r\n");
            let save = Action::AppendDraft {
                draft: draft.id,
                message: message.into_bytes(),
                replaces: Vec::new(),
            };
            mail.store.queue(account, &save).unwrap();
            mail.store.draft_queued_for_server(&draft).unwrap();
        };
        let replay = |mail: &mut Mail, account| {
            on_server(&server, async |imap| {
                engine::replay(imap, &mut mail.store, account).await;
            });
        };
        let sync = |mail: &mut Mail, account| {
            on_server(&server, async |imap| {
                engine::sync_account(imap, &mut mail.store, account, |_| {}).await
            })
            .unwrap();
        };
        let queued = |mail: &Mail, account| {
            let next = mail.store.next_action(account).unwrap();
            next.map(|next| matches!(next.action, Action::AppendDraft { draft: 41, .. }))
        };
        let account = mail.update(cx, |mail, cx| {
            let account = crate::demo::seed(mail.store_mut(), 0).unwrap();
            mail.reload(cx);
            sync(mail, account);
            save(mail, account, "first");
            replay(mail, account);
            sync(mail, account);
            save(mail, account, "second");
            let copy = Messages {
                mailbox: "Drafts".into(),
                uid_validity: UidValidity::new(1).unwrap(),
                uids: vec![engine::Uid::new(1).unwrap()],
            };
            let undo = mail
                .trash_drafts(account, &copy, Some("Trash"), None, cx)
                .unwrap();
            replay(mail, account);
            mail.undo(&undo, cx).unwrap();
            account
        });
        cx.run_until_parked();
        let undone = mail.update(cx, |mail, cx| {
            let undone = queued(mail, account);
            replay(mail, account);
            sync(mail, account);
            mail.report_sync(account, SyncEvent::Watching, cx);
            undone
        });
        cx.run_until_parked();
        let caught_up = mail.update(cx, |mail, _| queued(mail, account));
        assert_eq!((undone, caught_up), (Some(false), Some(true)));
    }

    #[gpui_kit::test]
    async fn quitting_ends_every_undo_send_window(cx: &mut TestAppContext) {
        let (_directory, mail) = open(cx);
        let due = mail.update(cx, |mail, cx| {
            let account = crate::demo::seed(mail.store_mut(), 0).unwrap();
            mail.reload(cx);
            mail.send(local_draft(account, "demo1@example.org", Vec::new()), cx)
                .unwrap();
            let mut draft = local_draft(account, "demo1@example.org", Vec::new());
            draft.id = 42;
            mail.store.set_undo_send_seconds(5).unwrap();
            let window = mail.send(draft, cx).unwrap();
            let held = mail.store.next_send_at(account).unwrap().is_some();
            drop(mail.send_held_now());
            (window, held, mail.store.next_send_at(account).unwrap())
        });
        assert_eq!(due, (Duration::from_secs(5), true, None));
    }

    #[gpui_kit::test]
    async fn a_draft_turned_encrypted_has_its_plaintext_saves_deleted_from_the_server(
        cx: &mut TestAppContext,
    ) {
        let (_directory, mail) = open(cx);
        let next = mail.update(cx, |mail, cx| {
            let account = crate::demo::seed(mail.store_mut(), 0).unwrap();
            mail.reload(cx);
            let draft = local_draft(account, "demo1@example.org", Vec::new());
            mail.keep_draft(&draft).unwrap();
            let saved = engine::SavedDraft {
                uid_validity: UidValidity::new(1).unwrap(),
                uid: engine::Uid::new(7).unwrap(),
            };
            let save = Action::AppendDraft {
                draft: draft.id,
                message: b"Subject: plaintext\r\n\r\nHi".to_vec(),
                replaces: vec![saved],
            };
            mail.store.queue(account, &save).unwrap();
            let encrypted = LocalDraft {
                encrypt: true,
                ..draft
            };
            mail.save_draft_to_server(encrypted, cx);
            mail.store
                .next_action(account)
                .unwrap()
                .map(|queued| queued.action)
        });
        assert_eq!(
            next,
            Some(Action::Delete {
                messages: Messages {
                    mailbox: "Drafts".into(),
                    uid_validity: UidValidity::new(1).unwrap(),
                    uids: vec![engine::Uid::new(7).unwrap()],
                }
            })
        );
    }

    #[gpui_kit::test]
    async fn a_plaintext_save_built_while_the_draft_turned_encrypted_is_not_queued(cx: &mut TestAppContext) {
        let (_directory, mail) = open(cx);
        let account = mail.update(cx, |mail, cx| {
            let account = crate::demo::seed(mail.store_mut(), 0).unwrap();
            mail.reload(cx);
            let draft = local_draft(account, "demo1@example.org", Vec::new());
            mail.keep_draft(&draft).unwrap();
            let saved = engine::SavedDraft {
                uid_validity: UidValidity::new(1).unwrap(),
                uid: engine::Uid::new(7).unwrap(),
            };
            let save = Action::AppendDraft {
                draft: draft.id,
                message: b"Subject: plaintext\r\n\r\nHi".to_vec(),
                replaces: vec![saved],
            };
            mail.store.queue(account, &save).unwrap();
            mail.save_draft_to_server(draft.clone(), cx);
            let encrypted = LocalDraft {
                encrypt: true,
                ..draft
            };
            mail.keep_draft(&encrypted).unwrap();
            mail.save_draft_to_server(encrypted, cx);
            account
        });
        cx.run_until_parked();
        let queued = mail.update(cx, |mail, _| {
            let mut queued = Vec::new();
            while let Some(next) = mail.store.next_action(account).unwrap() {
                mail.store.dequeue(next.id).unwrap();
                queued.push(next.action);
            }
            queued
        });
        assert_eq!(
            queued,
            vec![Action::Delete {
                messages: Messages {
                    mailbox: "Drafts".into(),
                    uid_validity: UidValidity::new(1).unwrap(),
                    uids: vec![engine::Uid::new(7).unwrap()],
                }
            }]
        );
    }

    #[gpui_kit::test]
    async fn an_exported_secret_key_is_readable_by_the_user_alone(cx: &mut TestAppContext) {
        let (directory, mail) = open(cx);
        let to = directory.path().join("secret-key.asc");
        let exporting = mail.update(cx, |mail, cx| {
            let owner = Address {
                name: None,
                email: "ada@example.org".into(),
            };
            let key = mail.generate_key(&owner).unwrap();
            mail.export_secret_key(key.fingerprint(), "correct horse".into(), to.clone(), cx)
        });
        exporting.await.unwrap();
        let armored = std::fs::read_to_string(&to).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&to).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        assert!(armored.starts_with("-----BEGIN PGP PRIVATE KEY BLOCK-----"));
    }

    #[gpui_kit::test]
    async fn mail_scheduled_for_later_is_listed_and_quitting_leaves_it_to_its_time(cx: &mut TestAppContext) {
        let (_directory, mail) = open(cx);
        let scheduled = mail.update(cx, |mail, cx| {
            let account = crate::demo::seed(mail.store_mut(), 0).unwrap();
            mail.reload(cx);
            let at = SystemTime::now() + Duration::from_secs(60 * 60);
            mail.schedule(local_draft(account, "demo1@example.org", Vec::new()), at, cx)
                .unwrap();
            drop(mail.send_held_now());
            let listed: Vec<u64> = mail
                .store
                .scheduled_drafts()
                .unwrap()
                .into_iter()
                .map(|(draft, _)| draft.id)
                .collect();
            (
                listed,
                mail.store.next_send_at(account).unwrap().is_some(),
                mail.busy(),
            )
        });
        assert_eq!(scheduled, (vec![41], true, false));
    }

    #[gpui_kit::test]
    async fn snoozed_mail_that_came_due_while_closed_is_back_unread_at_launch(cx: &mut TestAppContext) {
        let directory = tempfile::tempdir().unwrap();
        let profile = Profile::scratch(directory.path());
        let mut store = Store::open(&profile.database, &profile.key).unwrap();
        let account = crate::demo::seed(&mut store, 3).unwrap();
        let (inbox, _) = store
            .mailboxes(account)
            .unwrap()
            .into_iter()
            .find(|(_, mailbox)| mailbox.role == Some(MailboxRole::Inbox))
            .unwrap();
        let read_all = Action::Flag {
            messages: Messages {
                mailbox: "INBOX".into(),
                uid_validity: UidValidity::new(1).unwrap(),
                uids: store.uids(inbox).unwrap(),
            },
            mode: StoreMode::Add,
            flags: engine::Flags {
                seen: true,
                ..engine::Flags::default()
            },
        };
        store.queue(account, &read_all).unwrap();
        let thread = store.threads(inbox).unwrap()[0];
        let while_closed = SystemTime::now() - Duration::from_secs(60);
        store.snooze(inbox, thread, while_closed).unwrap();
        let listed_while_snoozed = store.threads(inbox).unwrap().contains(&thread);
        drop(store);
        let mail = cx.update(|cx| Mail::open(profile, cx)).unwrap();
        let back = cx.update(|cx| {
            let store = mail.read(cx).store();
            let row = store.thread_rows(inbox, &[thread]).unwrap();
            (store.snoozed().unwrap().len(), row.first().map(|row| row.unread))
        });
        assert_eq!((listed_while_snoozed, back), (false, (0, Some(true))));
    }

    #[gpui_kit::test]
    async fn a_discarded_draft_is_no_longer_resumed(cx: &mut TestAppContext) {
        let (_directory, mail) = open(cx);
        let resumed = mail.update(cx, |mail, cx| {
            let account = crate::demo::seed(mail.store_mut(), 0).unwrap();
            mail.reload(cx);
            let draft = local_draft(account, "demo1@example.org", Vec::new());
            mail.keep_draft(&draft).unwrap();
            let kept = mail.draft_for(account, None).map(|kept| kept.id);
            mail.discard_draft(account, draft.id, cx);
            (kept, mail.draft_for(account, None))
        });
        assert_eq!(resumed, (Some(41), None));
    }
}
