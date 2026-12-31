//! The open profile: its store, and for each account with a saved password a [`Worker`] on a
//! background runtime. The UI reads the store directly, except for bodies ([`Bodies`]), and hears
//! about changes as [`MailEvent`]s.

use std::collections::{HashMap, HashSet};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::{Duration, Instant, SystemTime};

#[cfg(test)]
use engine::ImapSession as _;
use engine::autoconfig::{self, Found};
use engine::oauth::{self, Grant, SignIn};
use engine::{
    Acceptance, Account, AccountId, Action, Address, Attendance, Category, Credential, Error, IconNumber,
    Identities, Identity, InboxChange, InlineImage, LocalDraft, Mailbox, MailboxId, MailboxRole, MessageId,
    Messages, Protocol, Provider, RuleRun, Secret, ServerHit, ServerSearch, Settings, SyncEvent, ThreadId,
    TlsMode, UidValidity, Undo, Wake, is_valid_email,
};
use gpui_kit::{
    App, AppContext as _, Context, Entity, EventEmitter, FutureExt as _, SharedString, Subscription, Task,
};
use image::RgbaImage;
use mail_mime::{Attachment, Invitation};
use mail_pgp::{Fingerprint, PublicKey};
use mail_service::homebase::Kept;
use mail_service::meeting;
use mail_service::openpgp::{claim_lookups, find_claimed, find_key};
use mail_service::{
    BATCH_PAUSE, Login, Report, Sending, Stopped, Worker, draft_save, kept, put_in_place, run_rules_now,
    runtime, staged, wait_for, wait_for_rounds, write_kept,
};
pub use mail_service::{Download, Status, Transfer};
use mail_smtp::SmtpServer;
use mail_store::{
    AgentSend, FormerCategory, FoundMail, Holder, ImportReport, Key, Meeting, PasswordError, Store, SyncLock,
};
use tokio::runtime::Runtime;
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

use crate::agents::{ActivityPage, ApprovalFile, activity, approval_files, carries_files};
use crate::components::initial;
use crate::compose::NewFiles;
use crate::correspondents::{KeptKeys, correspondents};
use crate::format;
use crate::inbox::role_name;
use crate::memory;
use crate::openpgp::{self, KeyStatus, Keys, Protection, Readable};
use crate::photo::{self, Photo};
use crate::profile::Profile;
use crate::reasons::{self, Said, said};
use crate::sender_photos::SenderPhotos;
use crate::smime;

pub(crate) mod address_book;
mod google_photo;
pub(crate) mod homebase;
mod on_gravatar;
mod tabs;

use address_book::ContactsSync;
use google_photo::Ask;
use on_gravatar::OnGravatar;
pub(crate) use tabs::TabsHold;

const SUGGESTIONS: usize = 8;
/// How long an opened mailbox counts as just synced, so opening it again asks for nothing.
const OPENED_AGAIN: Duration = Duration::from_secs(5);
/// How long quitting waits for mail sent in its undo window to go.
const QUIT_SEND: Duration = Duration::from_secs(30);
/// How many older bodies [`Mail::read_older_bodies`] parses between its writes to the store.
const BODIES_PER_BATCH: usize = 50;
/// How often the store is checked for what agents did over MCP, which runs in its own process:
/// every [`AGENT_CHECK`] for [`AGENT_AWAKE`] after the last activity seen, else every
/// [`AGENT_IDLE_CHECK`].
const AGENT_CHECK: Duration = Duration::from_secs(1);
const AGENT_IDLE_CHECK: Duration = Duration::from_secs(10);
const AGENT_AWAKE: Duration = Duration::from_secs(5 * 60);
/// The time between two [`MailEvent::Changed`] for what sync and filing report, each of which lists
/// the mail shown again.
pub(crate) const REPORTS_APART: Duration = Duration::from_millis(400);

/// A page of a server search, with the search to go on with, or `None` if the mail runtime
/// stopped before it answered.
pub type ServerPage = Option<(ServerSearch, engine::Result<Vec<ServerHit>>)>;

/// How far the fetch under way has got, as the last [`SyncEvent::Progress`] or
/// [`SyncEvent::HistoryProgress`] said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncProgress {
    pub mailbox: String,
    pub done: usize,
    pub total: usize,
}

impl SyncProgress {
    /// "Fetching Inbox · 3,120 of 5,040".
    pub fn line(&self) -> String {
        text!(
            "sync.fetching",
            mailbox = self.mailbox_name(),
            done = format::number(self.done),
            total = format::number(self.total)
        )
        .into()
    }

    /// "3,120 of 5,040, you can start reading", over the mail that is already here.
    pub(crate) fn readable(&self) -> String {
        text!(
            "sync.readable",
            done = format::number(self.done),
            total = format::number(self.total)
        )
        .into()
    }

    /// "2,000 of 5,040, getting Archive first", while the sync fetches `other`.
    pub(crate) fn waiting_for(&self, other: &str) -> String {
        text!(
            "sync.other_first",
            done = format::number(self.done),
            total = format::number(self.total),
            other = other
        )
        .into()
    }

    /// "Inbox · 3,120 of 5,040", while the sync rests before the last of it.
    pub fn counts(&self) -> String {
        text!(
            "sync.counts",
            mailbox = self.mailbox_name(),
            done = format::number(self.done),
            total = format::number(self.total)
        )
        .into()
    }

    /// "Inbox · 3,120 of 5,040 · you can start reading now", as the first sync says it.
    pub fn first_line(&self) -> String {
        text!(
            "sync.first",
            mailbox = self.mailbox_name(),
            done = format::number(self.done),
            total = format::number(self.total)
        )
        .into()
    }

    /// "3,120 of 5,040 messages in Inbox are here", as the page of an added account says it.
    pub fn arrived_line(&self) -> String {
        plural!(
            "sync.arrived",
            self.total,
            done = format::number(self.done),
            mailbox = self.mailbox_name()
        )
        .into()
    }

    /// How much of the fetch is stored, from 0 to 100 in tenths, as a progress bar takes it.
    pub fn percent(&self) -> f32 {
        let permille = match self.total {
            0 => 1000,
            total => self.done.min(total).saturating_mul(1000) / total,
        };
        f32::from(u16::try_from(permille).unwrap_or(1000)) / 10.
    }

    fn mailbox_name(&self) -> SharedString {
        match self.mailbox.eq_ignore_ascii_case("INBOX") {
            true => role_name(MailboxRole::Inbox),
            false => self.mailbox.as_str().into(),
        }
    }
}

/// How far reading another app's mail is, and whether the user wants it to stop.
#[derive(Debug, Default)]
pub(crate) struct ImportProgress {
    messages: AtomicUsize,
    cancelled: AtomicBool,
}

impl ImportProgress {
    pub(crate) fn messages(&self) -> usize {
        self.messages.load(Ordering::Relaxed)
    }

    pub(crate) fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    pub(crate) fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    fn reached(&self, messages: usize) {
        self.messages.store(messages, Ordering::Relaxed);
    }
}

pub struct AccountState {
    pub account: Account,
    pub status: Status,
    /// Kept while the account syncs, from its last progress report.
    pub progress: Option<SyncProgress>,
    /// The furthest count of each mailbox that had mail left to fetch since the sync last caught up,
    /// and the UIDs it counts.
    furthest: HashMap<MailboxId, (UidValidity, SyncProgress)>,
    /// The count of a mailbox that still had older mail to fetch when the sync last caught up, as
    /// after the server turned a batch away: of the last one fetched, if it is short.
    pub(crate) left: Option<SyncProgress>,
    /// Looking for new mail because the user asked, until the sync catches up or fails.
    checking: bool,
    /// When its sync last caught up with the server, since the app started.
    pub synced_at: Option<SystemTime>,
    /// When its sync first failed after it last worked, in this run or an earlier one.
    pub failing_since: Option<SystemTime>,
    pub photo: Option<Photo>,
    pub(crate) photo_from_google: bool,
    /// The user said no thanks to the offer of a photo.
    photo_declined: bool,
    /// The user went to Google to change the photo there and hasn't come back yet.
    photo_changing: bool,
    /// What gravatar.com last answered for the account; [`AccountState::on_gravatar`] says whether it holds.
    gravatar: Option<OnGravatar>,
    worker: Option<Worker>,
    /// Waiting for the keyring to give the password that starts its stopped sync again.
    restarting: bool,
    /// The mailboxes the worker was asked for in the last [`OPENED_AGAIN`], and when.
    opened: HashMap<String, Instant>,
}

impl AccountState {
    /// The further of `here` and the count of `mailbox` kept before, which it keeps until it is full.
    fn furthest(&mut self, mailbox: MailboxId, uids: UidValidity, here: SyncProgress) -> SyncProgress {
        let furthest = match self.furthest.remove(&mailbox) {
            Some((counts, kept)) if counts == uids && kept.percent() > here.percent() => kept,
            _ => here,
        };
        if furthest.done < furthest.total {
            self.furthest.insert(mailbox, (uids, furthest.clone()));
        }
        furthest
    }

    /// The letter the people written to see, while a photo is still to be offered.
    pub(crate) fn photo_offer(&self) -> Option<SharedString> {
        (self.photo.is_none() && !self.photo_declined).then(|| initial(&self.seen_as()))
    }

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

    /// The name others see on the account's mail, or its address when it goes out without one.
    pub(crate) fn seen_as(&self) -> String {
        let sender = self.account.identities.default_identity();
        sender
            .name
            .filter(|name| !name.is_empty())
            .unwrap_or(sender.email)
    }

    /// How far a fetch is, or that a check the user asked for is under way.
    pub fn sync_line(&self) -> Option<String> {
        if self.status != Status::Syncing {
            return None;
        }
        let checking = || self.checking.then(|| text!("sync.checking").into());
        self.progress.as_ref().map(SyncProgress::line).or_else(checking)
    }

    /// A short sentence on the sync, or `None` when it is up to date.
    pub fn status_line(&self) -> Option<String> {
        match &self.status {
            Status::UpToDate => None,
            Status::Syncing => Some(
                self.sync_line()
                    .unwrap_or_else(|| text!("sync.connecting", host = self.account.host).into()),
            ),
            Status::NoPassword => Some(match self.account.oauth {
                Some(provider) => text!("sync.not_signed_in", provider = provider.name()).into(),
                None => text!("sync.no_password").into(),
            }),
            Status::Offline => Some(text!("sync.offline", host = self.account.host).into()),
            Status::InUse => Some(text!("sync.in_use", host = self.account.host).into()),
            Status::Untrusted => Some(text!("sync.untrusted", host = self.account.host).into()),
            Status::LoginRefused => Some(match self.account.oauth {
                Some(provider) => text!("sync.sign_in_refused", provider = provider.name()).into(),
                None => text!("sync.password_refused").into(),
            }),
            Status::Stopped(error) => Some(text!("sync.stopped", why = said(error)).into()),
        }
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
    /// The server refused a change, which is undone at the next sync, or a mailbox didn't sync: a
    /// sentence saying which and why.
    Problem(String),
    /// [`Mail::run_rules`] ended: what the rules did, and why they didn't get to all of the mail.
    RulesRan(RuleRun, Option<String>),
    /// The address book changed, or how it stands with its sync did.
    Contacts,
    /// The SMTP server accepted the message written as this draft.
    Sent(u64),
    /// This draft can't go now: it waits for the server to be back.
    Queued(u64),
    /// This draft wasn't sent: a sentence saying why.
    NotSent(u64, String),
    /// A lookup of recipients' keys online ended: there may be new ones in the store.
    KeysLookedUp,
    /// Files for this draft wait in [`Mail::files_waiting`] for the editor it has now.
    FilesWaiting(u64),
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

enum Fetch {
    Pending,
    Offline,
    TooLarge,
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
        self.with_store(|store| store.body(message)).map_err(said)
    }

    /// The message as the reader shows it, decrypted and checked with the keys in the store
    /// ([`openpgp::read`]), if its body is stored. Call it off the UI thread.
    pub fn open(&self, message: MessageId) -> Result<Option<Readable>, String> {
        self.with_store(|store| {
            let Some(raw) = store.body(message)? else {
                return Ok(None);
            };
            let envelope = store.message(message)?.map_or_default(|stored| stored.envelope);
            Ok(Some(openpgp::read(
                raw,
                envelope.from.first(),
                envelope.date,
                store,
            )))
        })
        .map_err(said)
    }

    /// A store connection of its own, for work that streams to a file and must not hold the
    /// shared one meanwhile.
    fn own_store(&self) -> mail_store::Result<Store> {
        Store::open(&self.database, &self.key)
    }

    /// Frees the pages the shared connection caches. Waits on what reads there: call it off the UI
    /// thread.
    fn release_page_cache(&self) {
        let guard = self.store.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(store) = &*guard {
            release_page_cache(store);
        }
    }

    pub(crate) fn with_store<T>(
        &self,
        work: impl FnOnce(&mut Store) -> mail_store::Result<T>,
    ) -> mail_store::Result<T> {
        let mut guard = self.store.lock().unwrap_or_else(PoisonError::into_inner);
        let store = match &mut *guard {
            Some(store) => store,
            None => guard.insert(Store::open(&self.database, &self.key)?),
        };
        work(store)
    }
}

fn release_page_cache(store: &Store) {
    if let Err(error) = store.release_page_cache() {
        log::warn!("the store kept its page cache: {error}");
    }
}

/// A message in the Drafts mailbox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InDrafts {
    /// The save of a draft kept here, which is the one to edit. While it is handed over to be
    /// sent (`sending`), [`Mail::unsend`] has to take it back first. Its images are left out.
    Kept(Box<LocalDraft>),
    /// Written elsewhere: the message is all there is, saved on the server as this.
    Elsewhere(engine::SavedDraft),
}

/// The account a user is adding, checked by `AccountForm::validate`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewAccount {
    pub email: String,
    pub password: String,
    pub protocol: Protocol,
    pub host: String,
    pub port: u16,
    pub tls: TlsMode,
    pub username: String,
    /// The SMTP server in the form; `None` for one named like the incoming server.
    pub smtp: Option<SmtpServer>,
    /// Signs in with this provider's OAuth grant, whose refresh token `password` then holds.
    pub oauth: Option<Provider>,
}

/// The field of the account form a failed check concerns. The IMAP fields are those of a POP3
/// server too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountField {
    Email,
    Password,
    ImapHost,
    ImapPort,
    ImapSecurity,
    /// The incoming server, whose certificate didn't pass the check.
    Certificate,
    SmtpHost,
    /// The SMTP server, which can't be reached for now: the account may be saved all the same.
    SmtpUnreachable,
    SmtpPort,
    SmtpUsername,
    /// The confirmation that untrusted servers were checked.
    Trust,
    /// The name of a Homebase identity.
    Identity,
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

impl Said for AccountError {
    fn said(&self) -> String {
        self.to_string()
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

/// Why a change to an account wasn't kept.
#[derive(Debug, thiserror::Error)]
pub enum NotKept {
    #[error("The account was removed.")]
    Removed,
    #[error("Enter an email address, such as name@example.org.")]
    NoAddress,
    #[error("The account already sends from {0}.")]
    AlreadySends(String),
    #[error("The account no longer sends from {0}.")]
    NoLongerSends(String),
    #[error("An account needs an address to send from.")]
    LastIdentity,
    #[error(transparent)]
    Store(#[from] mail_store::Error),
}

pub struct Mail {
    pub(crate) profile: Profile,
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
    /// Closed as each app password of a removed account has been revoked, or couldn't be.
    revoking: Vec<mpsc::Receiver<()>>,
    /// New tabs taken back, until each is deleted or couldn't be.
    discarding: Vec<Category>,
    /// Rules running on a folder.
    ruling: Option<Task<()>>,
    runtime: Option<Runtime>,
    reports: UnboundedSender<Report>,
    /// Every account's server search goes to this server instead, logged in as `ada` with the
    /// password `secret`, and logins are checked against it.
    #[cfg(test)]
    pub(crate) fake_imap: Option<engine::testing::FakeServer>,
    _listening: Task<()>,
    /// Runs for [`REPORTS_APART`] after a report was announced.
    announced_report: Option<Task<()>>,
    /// Whether more was reported meanwhile.
    owes_report: bool,
    _quitting: Subscription,
    /// Wakes the snoozed mail next due.
    waking: Option<Task<()>>,
    /// Gives memory back once the mail is quiet.
    giving_back: Option<Task<()>>,
    /// A window closed to the tray and the program's code wasn't handed back for it yet.
    pub(crate) code_unused: bool,
    /// When a window was last used.
    used_at: Instant,
    /// Gives memory and the program's code back once the open window has rested.
    resting: Option<Task<()>>,
    /// Held by each key import while it runs.
    importing: Arc<()>,
    /// The newest agent call seen, and the send an agent asks for that waits for the user.
    agent_log_end: u64,
    pending_send: Option<(AgentSend, LocalDraft)>,
    /// The files the waiting send carries, once all are read.
    pending_files: Option<Vec<ApprovalFile>>,
    /// How the waiting send would be signed and encrypted, read along with its files.
    pending_protection: Vec<Protection>,
    loading_files: Option<Task<()>>,
    /// Makes the agent watcher check now.
    look_for_agents: async_channel::Sender<()>,
    _watching_agents: Task<()>,
    pub(crate) sender_photos: SenderPhotos,
    contacts: ContactsSync,
    /// Files that came for a draft once the editor that asked for them was gone.
    pub(crate) files_waiting: HashMap<u64, Vec<NewFiles>>,
    _syncing: SyncLock,
}

impl EventEmitter<MailEvent> for Mail {}

impl Mail {
    /// Opens the profile's store and starts syncing every account that has a password. Fails
    /// while another process syncs the profile.
    pub fn open(profile: Profile, cx: &mut App) -> Result<Entity<Mail>, String> {
        let syncing = SyncLock::take(&profile.database, Holder::App).map_err(said)?;
        let store = Store::open_with_large_cache(&profile.database, &profile.key).map_err(said)?;
        let settings = store.settings().map_err(said)?;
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
            let (look_for_agents, asked_to_look) = async_channel::bounded(1);
            let watching = watch_agents(&profile, asked_to_look, cx);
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
                revoking: Vec::new(),
                discarding: Vec::new(),
                ruling: None,
                runtime: None,
                reports,
                #[cfg(test)]
                fake_imap: None,
                _listening: listening,
                _quitting: cx.on_app_quit(|mail: &mut Mail, _| {
                    let (sending, revoking) = (mail.send_held_now(), mail.finish_revoking());
                    let discarding = mail.finish_discarding();
                    async move {
                        discarding.await;
                        sending.await;
                        revoking.await;
                    }
                }),
                waking: None,
                giving_back: None,
                code_unused: false,
                used_at: cx.background_executor().now(),
                resting: None,
                importing: Arc::default(),
                announced_report: None,
                owes_report: false,
                agent_log_end: 0,
                pending_send: None,
                pending_files: None,
                pending_protection: Vec::new(),
                loading_files: None,
                look_for_agents,
                _watching_agents: watching,
                sender_photos: SenderPhotos::default(),
                contacts: ContactsSync::default(),
                files_waiting: HashMap::new(),
                _syncing: syncing,
            };
            mail.load_accounts();
            mail.refresh_google_photos(SystemTime::now(), cx);
            mail.sync_contacts(cx);
            if let Err(error) = mail.store.forget_trashed_drafts() {
                log::warn!("drafts moved to Trash weren't removed: {error}");
            }
            mail.read_older_bodies(cx);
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
    ) -> mail_store::Result<()> {
        let settings = self.store.change_settings(change)?;
        if settings.max_body != self.settings.max_body {
            self.fetches.retain(|_, fetch| !matches!(fetch, Fetch::TooLarge));
        }
        if settings.categories != self.settings.categories
            || settings.icon_number != self.settings.icon_number
            || settings.load_pictures != self.settings.load_pictures
            || settings.language != self.settings.language
        {
            cx.emit(MailEvent::Changed);
        }
        if settings.sender_photos != self.settings.sender_photos {
            self.forget_sender_photos(cx);
        }
        self.settings = settings;
        crate::settings::publish(&self.settings, cx);
        cx.notify();
        Ok(())
    }

    /// Whether whose photos show is still to be asked. From now on it isn't.
    pub(crate) fn take_sender_photos_question(&mut self) -> bool {
        self.store.take_sender_photos_question().unwrap_or_else(|error| {
            log::warn!("can't tell whether senders' photos were asked about: {error}");
            false
        })
    }

    /// Adds `word` to the user's own dictionary.
    pub(crate) fn add_own_word(&mut self, word: &str, cx: &mut Context<Self>) {
        if let Err(error) = self.store.add_own_word(word) {
            let problem = text!("spelling.not_added", word = word, error = error);
            cx.emit(MailEvent::Problem(problem.into()));
        }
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
            return Task::ready(Err(text!(
                "sign_in.not_in_this_build",
                provider = provider.name()
            )
            .into()));
        };
        let sign_in = match SignIn::start(client, email) {
            Ok(sign_in) => sign_in,
            Err(error) => return Task::ready(Err(said(error))),
        };
        cx.open_url(sign_in.url());
        let cancel = CancelOnDrop(sign_in.canceller());
        let (done, received) = async_channel::bounded(1);
        std::thread::spawn(move || drop(done.try_send(sign_in.finish(oauth::SIGN_IN_TIMEOUT))));
        cx.background_spawn(async move {
            let _cancel = cancel;
            let grant = received.recv().await.map_err(said)?;
            match grant {
                Ok(grant) => Ok(grant.refresh_token().expose().to_owned()),
                Err(error) => Err(text!(
                    "sign_in.stopped",
                    provider = provider.name(),
                    detail = said(error)
                )
                .into()),
            }
        })
    }

    /// How `account` signs in with `secret`: as its password, or as its OAuth refresh token.
    fn credential(&self, account: &Account, secret: Secret) -> Result<Credential, Stopped> {
        let Some(provider) = account.oauth else {
            return Ok(Credential::Password(secret));
        };
        let client = (self.profile.oauth)(provider).ok_or(Stopped::NoSignIn(provider))?;
        Ok(Credential::OAuth(Grant::new(client, secret)))
    }

    /// [`Mail::credential`] for the `secret` the keyring keeps for `account`, where a refresh
    /// token the provider rotates replaces it.
    fn saved_credential(&self, account: &Account, secret: Secret) -> Result<Credential, Stopped> {
        Ok(match self.credential(account, secret)? {
            Credential::OAuth(grant) => {
                Credential::OAuth(self.profile.passwords.clone().keep_rotated(account, grant))
            }
            password => password,
        })
    }

    /// The public keys of the secret keys in the store.
    pub fn public_keys(&mut self) -> Result<Vec<PublicKey>, mail_pgp::Error> {
        openpgp::own_keys(&self.store)
    }

    /// The user's S/MIME certificates, and everyone whose key or certificate is kept. There is one for
    /// every sender that offered it, each read and checked, so they load off the UI thread on a store
    /// connection of their own.
    pub(crate) fn kept_keys(&self, cx: &App) -> Task<Result<KeptKeys, String>> {
        let (database, key) = (self.profile.database.clone(), self.profile.key.clone());
        cx.background_spawn(async move {
            let mut store = Store::open(&database, &key).map_err(said)?;
            Ok(KeptKeys {
                own: smime::own_certificates(&store)?,
                others: correspondents(&mut store)?,
            })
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
        let due = claim_lookups(&mut self.store, emails, SystemTime::now());
        if due.is_empty() {
            return Task::ready(false);
        }
        let finding = self.on_key_thread(cx, move |store, client| {
            find_claimed(store, client, &due);
            Ok(String::new())
        });
        cx.background_spawn(async move { finding.await.is_ok() })
    }

    /// Looks up `email`'s key online now, as Settings' `Look for a key` asks: whatever the setting and
    /// however recently it was looked up. Says what came of it.
    pub fn find_key(&self, email: String, cx: &App) -> Task<Result<String, String>> {
        self.on_key_thread(cx, move |store, client| {
            find_key(store, client, &email).map(said).map_err(said)
        })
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
                .map_err(said)
                .and_then(|mut store| lookup(&mut store, &*client));
            drop(found.try_send(result));
        });
        cx.background_spawn(async move {
            received
                .recv()
                .await
                .unwrap_or_else(|_| Err(text!("keys.lookup_stopped").into()))
        })
    }

    /// [`openpgp::set_acceptance`].
    pub fn set_acceptance(
        &mut self,
        email: &str,
        shown: &Fingerprint,
        acceptance: Acceptance,
    ) -> Result<(), String> {
        openpgp::set_acceptance(&mut self.store, email, shown, acceptance)
    }

    /// [`openpgp::decide_pending_key`].
    pub fn decide_pending_key(
        &mut self,
        email: &str,
        shown: &Fingerprint,
        use_it: bool,
    ) -> Result<(), String> {
        openpgp::decide_pending_key(&mut self.store, email, shown, use_it)
    }

    pub fn remove_contact_key(&mut self, email: &str) -> Result<(), String> {
        self.store.remove_public_key(email).map_err(said)
    }

    /// When the last backup of the secret key with `fingerprint` was written.
    pub fn key_backup(&self, fingerprint: &Fingerprint) -> Option<SystemTime> {
        let backup = self
            .store
            .key_backup(&fingerprint.0)
            .inspect_err(|error| log::warn!("a key's backup date can't be read: {error}"));
        Some(backup.ok()??.at)
    }

    /// Makes the user's key with `fingerprint` expire at `until`, or never. Mail that uses another key
    /// goes on using that one. The key signs itself again, so off the UI thread on a store connection
    /// of its own.
    pub fn set_key_expiry(
        &self,
        fingerprint: Fingerprint,
        until: Option<SystemTime>,
        cx: &App,
    ) -> Task<Result<(), String>> {
        let (database, key) = (self.profile.database.clone(), self.profile.key.clone());
        cx.background_spawn(async move {
            let mut store = Store::open(&database, &key).map_err(said)?;
            let own = openpgp::own_keys(&store).map_err(said)?;
            if !openpgp::mail_uses(&own, &fingerprint, SystemTime::now()) {
                store.put_secret_key_last(&fingerprint.0).map_err(said)?;
            }
            mail_pgp::set_expiry(&fingerprint, until, &mut Keys(&mut store))
                .map(drop)
                .map_err(said)
        })
    }

    /// Has mail use the user's key with `fingerprint` before the others for the same address.
    pub fn put_key_first(&mut self, fingerprint: &Fingerprint) -> Result<(), String> {
        self.store.put_secret_key_first(&fingerprint.0).map_err(said)
    }

    /// [`openpgp::back_up`], off the UI thread on a store connection of its own.
    pub fn export_secret_key(
        &self,
        fingerprint: Fingerprint,
        passphrase: String,
        to: PathBuf,
        cx: &App,
    ) -> Task<Result<(), String>> {
        let (database, key) = (self.profile.database.clone(), self.profile.key.clone());
        cx.background_spawn(async move {
            let mut store = Store::open(&database, &key).map_err(said)?;
            openpgp::back_up(&mut store, &fingerprint, &passphrase, &to)
        })
    }

    /// Generates a key for `owner`, keeping its secret key in the store. Their mail uses it from now
    /// on, even when an older key that can't be used is extended later.
    pub fn generate_key(&mut self, owner: &Address) -> Result<PublicKey, String> {
        let key = mail_pgp::generate_key(owner, &mut Keys(&mut self.store)).map_err(said)?;
        self.put_key_first(&key.fingerprint())?;
        Ok(key)
    }

    /// Imports an armored key: a contact's public key, or a secret key of the user's, kept in the
    /// store without its passphrase. Says whose it is.
    pub fn import_key(&self, armored: String, passphrase: String, cx: &App) -> Task<Result<String, String>> {
        if openpgp::holds_secret_key(&armored) {
            let importing = self.import_secret_key(armored, passphrase, cx);
            return cx.background_spawn(async move {
                let key = importing.await?;
                Ok(text!("keys.imported", addresses = key.emails().join(", ")).into())
            });
        }
        let (database, key) = (self.profile.database.clone(), self.profile.key.clone());
        let importing = self.importing.clone();
        cx.background_spawn(async move {
            let _importing = importing;
            let mut store = Store::open(&database, &key).map_err(said)?;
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
        let importing = self.importing.clone();
        cx.background_spawn(async move {
            let _importing = importing;
            let mut store = Store::open(&database, &key).map_err(said)?;
            mail_pgp::import_secret_key(&armored, &passphrase, &mut Keys(&mut store))
                .map_err(|_| text!("keys.secret_not_imported").into())
        })
    }

    /// Counts the mail another app keeps in `paths`. `None` once `progress` is cancelled.
    pub(crate) fn find_mail(
        &self,
        paths: Vec<PathBuf>,
        progress: Arc<ImportProgress>,
        cx: &App,
    ) -> Task<Option<FoundMail>> {
        let importing = self.importing.clone();
        cx.background_spawn(async move {
            let _importing = importing;
            mail_store::find_mail(&paths, &progress.cancelled, |count| progress.reached(count))
        })
    }

    /// Imports `found` on a store connection of its own. Call [`Mail::imported`] once it is done.
    pub(crate) fn import_mail(
        &self,
        found: Arc<FoundMail>,
        progress: Arc<ImportProgress>,
        cx: &App,
    ) -> Task<Result<ImportReport, String>> {
        let (database, key) = (self.profile.database.clone(), self.profile.key.clone());
        let importing = self.importing.clone();
        cx.background_spawn(async move {
            let _importing = importing;
            Store::open(&database, &key)
                .and_then(|mut store| {
                    store.import(&found, &progress.cancelled, |count| progress.reached(count))
                })
                .map_err(said)
        })
    }

    /// Shows what [`Mail::import_mail`] brought.
    pub(crate) fn imported(&mut self, cx: &mut Context<Self>) {
        cx.emit(MailEvent::Changed);
        cx.notify();
        self.give_memory_back_soon(cx);
    }

    /// Imports the PKCS#12 file at `path`, keeping its private key in the store without its
    /// `password`. Opening it runs its key derivation, so it happens off the UI thread on a
    /// store connection of its own.
    pub fn import_pkcs12(&self, path: PathBuf, password: String, cx: &App) -> Task<Result<String, String>> {
        let (database, key) = (self.profile.database.clone(), self.profile.key.clone());
        let importing = self.importing.clone();
        cx.background_spawn(async move {
            let _importing = importing;
            let pkcs12 = std::fs::read(&path)
                .map_err(|error| text!("smime.file_unread", error = error).to_string())?;
            let mut store = Store::open(&database, &key).map_err(said)?;
            smime::import_pkcs12(&mut store, &pkcs12, &password)
        })
    }

    pub fn remove_smime_identity(&mut self, fingerprint: &str) -> Result<(), String> {
        self.store.remove_smime_identity(fingerprint).map_err(said)
    }

    pub fn remove_smime_certificate(&mut self, email: &str) -> Result<(), String> {
        self.store.remove_smime_certificate(email).map_err(said)
    }

    /// The number on the app's icon: the unread messages in every account's Inbox, or only those
    /// listed in Primary, as the user chose. `None` when they want no number.
    pub fn icon_number(&self) -> Option<usize> {
        let filed = match self.settings.icon_number {
            IconNumber::None => return None,
            IconNumber::All => None,
            IconNumber::Primary => Some(self.settings.categories.listed_in(Category::Primary)),
        };
        let unread: usize = self
            .accounts
            .iter()
            .flat_map(|state| {
                self.store
                    .mailboxes_with_unread(state.account.id)
                    .unwrap_or_default()
            })
            .filter(|(_, mailbox, _)| mailbox.role == Some(MailboxRole::Inbox))
            .map(|(id, _, unread)| {
                filed
                    .as_deref()
                    .map_or(unread, |filed| self.unread_filed(id, filed))
            })
            .sum();
        Some(unread)
    }

    /// How many unread messages `mailbox` has under any of `categories`.
    pub(crate) fn unread_filed(&self, mailbox: MailboxId, categories: &[Category]) -> usize {
        categories
            .iter()
            .filter_map(|&category| self.store.unread_uids_filed(mailbox, category).ok())
            .map(|uids| uids.len())
            .sum()
    }

    /// Whether a sync, a body download, a send or an account's removal is under way, or something
    /// reported isn't announced yet.
    pub fn busy(&self) -> bool {
        self.accounts.iter().any(|state| state.status == Status::Syncing)
            || self.fetches.values().any(|fetch| matches!(fetch, Fetch::Pending))
            || !self.sending.is_empty()
            || !self.removing.is_empty()
            || self.ruling.is_some()
            || self.owes_report
    }

    /// A key import's hold on the mail until it is done, so that nothing counts it as at rest.
    #[cfg(test)]
    pub(crate) fn importing(&self) -> Arc<()> {
        self.importing.clone()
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
            let photo = photo.and_then(|png| Photo::decode(&png));
            let gravatar = self.store.gravatar_answer(id).ok().flatten();
            self.accounts.push(AccountState {
                account,
                status: Status::NoPassword,
                progress: None,
                furthest: HashMap::new(),
                left: None,
                checking: false,
                synced_at: None,
                failing_since: self.store.failing_since(id).ok().flatten(),
                photo_from_google: photo.is_some() && !self.photo_is_chosen(id),
                photo_changing: false,
                photo_declined: self.store.photo_offer_declined(id).unwrap_or(false),
                gravatar: gravatar.map(OnGravatar::kept),
                photo,
                worker: None,
                restarting: false,
                opened: HashMap::new(),
            });
            match password {
                Ok(Some(password)) => self.start(self.accounts.len() - 1, password),
                Ok(None) => {}
                Err(error) => self.set_status(id, Status::Stopped(error.into())),
            }
        }
    }

    /// Starts syncing the account at `index`, which signs in with `secret`.
    fn start(&mut self, index: usize, secret: Secret) {
        let credential = self.saved_credential(&self.accounts[index].account, secret);
        let state = &mut self.accounts[index];
        state.restarting = false;
        let credential = match credential {
            Ok(credential) => credential,
            Err(error) => {
                let id = state.account.id;
                self.set_status(id, Status::Stopped(error));
                return;
            }
        };
        state.progress = None;
        state.checking = false;
        state.opened.clear();
        state.status = Status::Syncing;
        state.worker = Some(Worker::start(
            self.runtime.get_or_insert_with(runtime),
            Login::new(&state.account, credential, self.profile.tls.clone()),
            self.profile.smtp,
            (self.profile.database.clone(), self.profile.key.clone()),
            self.reports.clone(),
        ));
    }

    /// Applies `action` to the store at once and queues it for the server. [`Mail::undo`] takes
    /// it back with what this returns.
    pub fn queue(
        &mut self,
        account: AccountId,
        action: &Action,
        cx: &mut Context<Self>,
    ) -> mail_store::Result<Undo> {
        let undo = self.store.queue(account, action)?;
        if matches!(action, Action::Junk { .. }) {
            let bodies = self.bodies();
            cx.background_spawn(async move {
                let learned = bodies.with_store(|store| store.learn_junk_marks(account));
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
            .map_err(said)?;
        self.changed(account, cx);
        Ok(undo)
    }

    /// Whether a worker has `draft` and will report on it with [`MailEvent::Sent`], `Queued` or
    /// `NotSent`; without one it just waits in the store.
    pub fn is_sending(&self, draft: u64) -> bool {
        self.sending.contains(&draft)
    }

    /// Takes back a change made with [`Mail::queue`] or [`Mail::trash_drafts`], on the server too
    /// if it got there.
    pub fn undo(&mut self, undo: &Undo, cx: &mut Context<Self>) -> Result<(), String> {
        self.store.undo(undo).map_err(said)?;
        self.save_drafts_back_from_trash(cx);
        self.changed(undo.account, cx);
        Ok(())
    }

    /// Applies `change` to the rules in the store.
    pub fn change_rules(
        &mut self,
        change: impl FnOnce(&mut Store) -> mail_store::Result<()>,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        change(&mut self.store).map_err(said)?;
        cx.notify();
        Ok(())
    }

    pub fn running_rules(&self) -> bool {
        self.ruling.is_some()
    }

    /// Runs the rules of `account` on the mail in `folder`, off the UI thread and unless some run
    /// already. [`MailEvent::RulesRan`] says what they did.
    pub fn run_rules(&mut self, account: AccountId, folder: MailboxId, cx: &mut Context<Self>) {
        if self.ruling.is_some() {
            return;
        }
        let login = self.worker(account).map(|worker| worker.login().clone());
        let (database, key) = (self.profile.database.clone(), self.profile.key.clone());
        let running = async move { run_rules_now(login, (&database, &key), account, folder).await };
        let runtime = self.runtime.get_or_insert_with(runtime);
        #[cfg(test)]
        let running = std::future::ready(Ok::<_, tokio::task::JoinError>(runtime.block_on(running)));
        #[cfg(not(test))]
        let running = runtime.spawn(running);
        self.ruling = Some(cx.spawn(async move |this, cx| {
            let (run, stopped) = match running.await {
                Ok((run, ended)) => (run, ended.err().map(said)),
                Err(error) => (RuleRun::default(), Some(said(error))),
            };
            this.update(cx, |mail, cx| {
                mail.ruling = None;
                mail.changed(account, cx);
                cx.emit(MailEvent::RulesRan(run, stopped));
            })
            .ok();
        }));
        cx.notify();
    }

    /// Takes back what a run of the rules did, off the UI thread: it may be a whole folder's mail.
    pub fn undo_rules(&mut self, undos: Vec<Undo>, cx: &mut Context<Self>) -> Task<Result<(), String>> {
        let accounts: HashSet<AccountId> = undos.iter().map(|undo| undo.account).collect();
        let bodies = self.bodies();
        let undoing = cx.background_spawn(async move {
            bodies
                .with_store(|store| {
                    let undone = undos.iter().map(|undo| store.undo(undo));
                    undone.fold(Ok(()), Result::and)
                })
                .map_err(said)
        });
        cx.spawn(async move |this, cx| {
            let undone = undoing.await;
            this.update(cx, |mail, cx| {
                mail.save_drafts_back_from_trash(cx);
                for account in accounts {
                    mail.changed(account, cx);
                }
            })
            .ok();
            undone
        })
    }

    /// Wakes `account`'s worker to replay the queue, and tells the UI.
    fn changed(&mut self, account: AccountId, cx: &mut Context<Self>) {
        if let Some(worker) = self.worker(account) {
            worker.wake();
        }
        cx.emit(MailEvent::Changed);
        cx.notify();
    }

    /// A few known addresses or names starting with `prefix`, the most written to first.
    pub fn suggest(&self, prefix: &str) -> Vec<Address> {
        self.store.suggest(prefix, SUGGESTIONS).unwrap_or_default()
    }

    /// Stops suggesting `email` until it is written to again.
    pub fn forget_contact(&mut self, email: &str) -> mail_store::Result<()> {
        self.store.forget_contact(email)
    }

    /// An id for a new draft, above any the store tracks.
    pub fn new_draft_id(&mut self) -> u64 {
        self.store.next_draft_id()
    }

    /// The draft of `account` still being written that answers `answers` that way, or its newest
    /// new message for `None`, without its images: [`Mail::draft_images`] reads them.
    pub fn draft_for(
        &self,
        account: AccountId,
        answers: Option<(MessageId, engine::Answer)>,
    ) -> Option<LocalDraft> {
        self.store.draft_for(account, answers).ok().flatten()
    }

    /// The images of draft `id`, read off the UI thread, or `None` when it has none.
    pub(crate) fn draft_images(&self, id: u64, cx: &App) -> Option<Task<Result<Vec<InlineImage>, String>>> {
        // Can't tell: read them, which says why.
        let has = self.store.has_draft_images(id).unwrap_or(true);
        has.then(|| self.on_own_store(cx, move |store| store.draft_images(id)))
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
        self.store.adopt_draft(draft, copy).map_err(said)
    }

    /// Does `work` off the UI thread, on a store connection of its own.
    pub(crate) fn on_own_store<T: Send + 'static>(
        &self,
        cx: &App,
        work: impl FnOnce(&mut Store) -> mail_store::Result<T> + Send + 'static,
    ) -> Task<Result<T, String>> {
        let bodies = self.bodies.clone();
        cx.background_spawn(async move {
            let mut store = bodies.own_store().map_err(said)?;
            work(&mut store).map_err(said)
        })
    }

    /// Keeps `draft` in the store, in place of its earlier version.
    pub fn keep_draft(&mut self, draft: &LocalDraft) -> Result<(), String> {
        self.store.put_draft(draft).map_err(said)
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
        self.queue_draft(draft, false, cx)
    }

    /// [`Mail::queue_draft_for_server`], for a `draft` whose images are still to be read when `without_images`.
    fn queue_draft(
        &mut self,
        mut draft: LocalDraft,
        without_images: bool,
        cx: &mut Context<Self>,
    ) -> Task<()> {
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
            let keeps_files = draft.attachments.iter().any(|file| file.kept.is_some());
            let store = (without_images || keeps_files)
                .then(|| Store::open(&database, &key))
                .transpose()
                .and_then(|store| {
                    if let Some(store) = store.as_ref().filter(|_| without_images) {
                        draft.inline = store.draft_images(draft.id)?;
                    }
                    Ok(store)
                });
            let save = store.map_err(|error| error.to_string()).and_then(|store| {
                draft_save(&account.identities, &draft, store.as_ref())
                    .map_err(|error| format!("one of its files can't be read ({})", error.source))
            });
            (draft, save)
        });
        cx.spawn(async move |this, cx| {
            let (draft, save) = building.await;
            this.update(cx, |mail, cx| {
                let still_written = mail.store.draft_state(draft.id).ok().flatten() == Some((false, false));
                let save = save?;
                if still_written {
                    mail.queue(draft.account, &save, cx)
                        .and_then(|_| mail.store.draft_queued_for_server(&draft))
                        .map_err(|error| error.to_string())?;
                }
                Ok::<_, String>(())
            })
            .ok()
            .and_then(Result::err)
            .inspect(|error| log::warn!("draft {} wasn't saved to the server: {error}", draft.id));
        })
    }

    /// Reads, off the UI thread and on a connection of its own so the reader never waits for it, what bodies stored by
    /// older versions still owe: the meetings they invite to, then their snippets. Then it shows them. It pauses after
    /// each batch to let the UI thread's writes in.
    fn read_older_bodies(&self, cx: &mut Context<Self>) {
        let owes = [self.store.owes_meetings(), self.store.owes_snippets()];
        if !owes.into_iter().any(|owes| owes.unwrap_or(false)) {
            return;
        }
        let bodies = self.bodies.clone();
        let timers = cx.background_executor().clone();
        let filling = cx.background_spawn(async move {
            let mut filled = false;
            let mut store = match bodies.own_store() {
                Ok(store) => store,
                Err(error) => {
                    log::warn!("older mail wasn't read: {error}");
                    return filled;
                }
            };
            for read in [Store::note_owed_meetings, Store::fill_owed_snippets] {
                loop {
                    match read(&mut store, BODIES_PER_BATCH) {
                        Ok(count) => {
                            filled |= count > 0;
                            if count < BODIES_PER_BATCH {
                                break;
                            }
                        }
                        Err(error) => {
                            log::warn!("older mail wasn't read: {error}");
                            break;
                        }
                    }
                    timers.timer(BATCH_PAUSE).await;
                }
            }
            filled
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

    fn save_drafts(&mut self, owed: mail_store::Result<Vec<u64>>, cx: &mut Context<Self>) {
        let drafts = owed.and_then(|owed| {
            let drafts = owed.into_iter().map(|id| self.store.draft_without_images(id));
            drafts.collect::<mail_store::Result<Vec<_>>>()
        });
        match drafts {
            Ok(drafts) => {
                for draft in drafts.into_iter().flatten() {
                    self.queue_draft(draft, true, cx).detach();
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
        self.files_waiting.remove(&draft);
        self.delete_saved_draft(account, draft, cx);
    }

    /// Has the editor draft `draft` has now, or the next one, take `files`.
    pub(crate) fn bring_files(&mut self, draft: u64, files: NewFiles, cx: &mut Context<Self>) {
        self.files_waiting.entry(draft).or_default().push(files);
        cx.emit(MailEvent::FilesWaiting(draft));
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
            .map_err(said)?;
        if let Some(worker) = self.worker(draft.account) {
            worker.send_due();
            self.sending.insert(draft.id);
        }
        cx.emit(MailEvent::Changed);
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
        self.store.schedule(draft.id, at).map_err(said)?;
        if let Some(worker) = self.worker(draft.account) {
            worker.send_due();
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
        let former = self.store.move_to_category(messages, category).map_err(said)?;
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
        self.store.undo_category_move(former).map_err(said)?;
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
        self.store.always_file(email, category).map_err(said)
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
        self.store.snooze(mailbox, thread, until).map_err(said)?;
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
        self.store.unsnooze(mailbox, thread).map_err(said)?;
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

    /// Gives memory back as [`Mail::give_memory_back`] does, once nothing was reported or asked for
    /// here for [`memory::QUIET`].
    pub(crate) fn give_memory_back_soon(&mut self, cx: &mut Context<Self>) {
        self.giving_back = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(memory::QUIET).await;
            this.update(cx, |mail, cx| {
                if cx.windows().is_empty() {
                    mail.forget_sender_photos(cx);
                }
                let code_unused = std::mem::take(&mut mail.code_unused)
                    && cx.windows().is_empty()
                    && !matches!(cx.try_global(), Some(crate::MainWindow::Opening(_)));
                mail.give_memory_back(code_unused, cx);
                mail.giving_back = None;
            })
            .ok();
        }));
    }

    /// Gives the pages the stores cache and the memory freed so far back to the system, and the
    /// program's code when it is unused.
    pub(crate) fn give_memory_back(&self, code_unused: bool, cx: &Context<Self>) {
        release_page_cache(&self.store);
        let bodies = self.bodies();
        cx.background_spawn(async move {
            bodies.release_page_cache();
            memory::give_back();
            if code_unused {
                memory::give_code_back();
            }
        })
        .detach();
    }

    /// Someone used the window, or it opened: once nobody has for [`memory::REST`] and the mail is
    /// quiet, memory and the program's code are given back, once until the window is used again.
    pub(crate) fn window_used(&mut self, cx: &mut Context<Self>) {
        self.used_at = cx.background_executor().now();
        if self.resting.is_some() {
            return;
        }
        self.resting = Some(cx.spawn(async move |this, cx| {
            let mut wait = memory::REST;
            loop {
                cx.background_executor().timer(wait).await;
                match this.update(cx, Mail::rest) {
                    Ok(Some(longer)) => wait = longer,
                    _ => break,
                }
            }
        }));
    }

    /// Gives memory and the code back if the window has rested and the mail is quiet, or else says when
    /// to ask again.
    fn rest(&mut self, cx: &mut Context<Self>) -> Option<Duration> {
        let unused = cx
            .background_executor()
            .now()
            .saturating_duration_since(self.used_at);
        if unused < memory::REST {
            return Some(memory::REST - unused);
        }
        if !self.at_rest() {
            return Some(memory::QUIET);
        }
        self.resting = None;
        // With no window left, closing it gave them back.
        if !cx.windows().is_empty() {
            self.give_memory_back(true, cx);
        }
        None
    }

    /// Whether no sync, send or import is under way, and nothing was reported for [`memory::QUIET`].
    pub(crate) fn at_rest(&self) -> bool {
        let reported_lately = self.giving_back.is_some();
        let importing = Arc::strong_count(&self.importing) > 1;
        // A scheduled or held draft comes due without passing through `sending`.
        let going_out = self.accounts.iter().any(|state| {
            state.worker.is_some()
                && self
                    .store
                    .any_draft_going_out(state.account.id, SystemTime::now())
                    .unwrap_or_default()
        });
        !(self.busy() || reported_lately || importing || going_out)
    }

    /// Has the agent watcher check at once, rather than when it next would.
    pub(crate) fn look_for_agents(&self) {
        let _ = self.look_for_agents.try_send(());
    }

    /// What tells that the agents' activity log or the send that waits has changed.
    pub(crate) fn agent_stamp(&self) -> (u64, Option<u64>) {
        (
            self.agent_log_end,
            self.pending_send.as_ref().map(|(send, _)| send.id),
        )
    }

    /// Reads [`activity`](crate::agents::activity) off the UI thread, on a store connection of its
    /// own.
    pub(crate) fn read_agent_activity(
        &self,
        before: Option<u64>,
        limit: usize,
        cx: &App,
    ) -> Task<mail_store::Result<ActivityPage>> {
        let (database, key) = (self.profile.database.clone(), self.profile.key.clone());
        cx.background_spawn(async move { activity(&Store::open(&database, &key)?, before, limit) })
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
                worker.wake();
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

    /// How the waiting send would be signed and encrypted, empty while that is still being read.
    pub(crate) fn pending_agent_protection(&self) -> &[Protection] {
        &self.pending_protection
    }

    /// Lists the files of the waiting send, and how it would be protected, once they are read on
    /// a store connection of its own, off the UI thread.
    fn load_pending_files(&mut self, cx: &mut Context<Self>) {
        self.show_pending_files(None, Vec::new(), cx);
        self.loading_files = None;
        let Some((send, draft)) = &self.pending_send else {
            return;
        };
        if !carries_files(draft) && !draft.sign && !draft.encrypt {
            let protection = openpgp::protections(&self.store, draft);
            self.show_pending_files(Some(Vec::new()), protection, cx);
            return;
        }
        let (send, draft) = (send.id, draft.clone());
        let (database, key) = (self.profile.database.clone(), self.profile.key.clone());
        let reading = cx.background_spawn(async move {
            Store::open(&database, &key).map(|store| {
                let protection = openpgp::protections(&store, &draft);
                (approval_files(&store, &draft), protection)
            })
        });
        self.loading_files = Some(cx.spawn(async move |this, cx| {
            let read = reading.await;
            this.update(cx, |mail, cx| {
                mail.loading_files = None;
                if let Ok((files, protection)) = read
                    && mail.pending_send.as_ref().map(|(asked, _)| asked.id) == Some(send)
                {
                    mail.show_pending_files(Some(files), protection, cx);
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    /// Shows `files` in place of the files listed before, whose thumbnails it frees, with the
    /// send's `protection`.
    fn show_pending_files(
        &mut self,
        files: Option<Vec<ApprovalFile>>,
        protection: Vec<Protection>,
        cx: &mut Context<Self>,
    ) {
        self.pending_protection = protection;
        let shown = std::mem::replace(&mut self.pending_files, files);
        for preview in shown.into_iter().flatten().filter_map(|file| file.preview) {
            cx.drop_image(preview, None);
        }
    }

    /// Sends the message of agent send `send`, as the user approved it: handed over as
    /// [`Mail::send`] does, so it waits out the undo-send window. Its draft and that window.
    /// Refused, with the new lines shown, when the keys no longer match what the card says.
    pub fn approve_agent_send(
        &mut self,
        send: u64,
        cx: &mut Context<Self>,
    ) -> Result<(u64, Duration), String> {
        let asked = self
            .store
            .agent_send(send)
            .map_err(said)?
            .ok_or(text!("approve.send_gone"))?;
        let draft = self
            .store
            .draft(asked.draft)
            .map_err(said)?
            .ok_or(text!("approve.message_gone"))?;
        let listed = self
            .pending_send
            .as_ref()
            .is_some_and(|(shown, _)| shown.id == send)
            && self.pending_files.is_some();
        if !listed {
            return Err(text!("approve.being_read").into());
        }
        let protection = openpgp::protections(&self.store, &draft);
        if protection != self.pending_protection {
            self.pending_protection = protection;
            cx.notify();
            return Err(text!("approve.keys_changed").into());
        }
        if !self.store.decide_agent_send(send, true).map_err(said)? {
            return Err(text!("approve.decided").into());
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
        self.store.decide_agent_send(send, false).map_err(said)?;
        self.pending_send = self.store.pending_agent_send().ok().flatten();
        self.load_pending_files(cx);
        cx.emit(MailEvent::Changed);
        cx.notify();
        Ok(())
    }

    /// Loads remote content in mail from `sender` from now on, or with `load` false blocks it.
    pub fn set_loads_remote_content(&mut self, sender: &str, load: bool) -> Result<(), String> {
        self.store.set_loads_remote_content(sender, load).map_err(said)
    }

    /// Holds mail sent from now on for `seconds` before it goes, 5 to 30.
    pub fn set_undo_send(&mut self, seconds: u32) -> Result<(), String> {
        self.store.set_undo_send_seconds(seconds).map_err(said)
    }

    /// What is known of the meeting that `invitation`, which message `id` holds, is to.
    pub(crate) fn meeting(&self, id: MessageId, invitation: &Invitation) -> Meeting {
        self.store
            .meeting(id, invitation)
            .inspect_err(|error| log::warn!("what became of a meeting can't be read: {error}"))
            .unwrap_or_default()
    }

    /// Notes what `invitation` says of its meeting, as it was only read now that message `id` was opened.
    pub(crate) fn note_meeting(&mut self, id: MessageId, invitation: &Invitation) {
        if let Err(error) = self.store.note_meeting(id, invitation) {
            log::warn!("a meeting wasn't noted: {error}");
        }
    }

    /// Sends the user's `answer` to the `invitation` message `id` of `account` holds, `encrypted` if it was. Gives the
    /// draft that says it, and how long it waits to be taken back.
    pub(crate) fn answer_invitation(
        &mut self,
        account: AccountId,
        (id, invitation): (MessageId, &Invitation),
        encrypted: bool,
        answer: Attendance,
        cx: &mut Context<Self>,
    ) -> Result<(u64, Duration), String> {
        let identities = self
            .identities(account)
            .ok_or(text!("meeting.refused.account_gone"))?
            .clone();
        let of = (account, &identities);
        let draft =
            meeting::answer(&mut self.store, of, (id, invitation), encrypted, answer).map_err(said)?;
        let draft_id = draft.id;
        Ok((draft_id, self.send(draft, cx)?))
    }

    /// Takes `draft` back from being sent, until the sender has it: the draft to write on, without its
    /// images, or `None` once it is on its way.
    pub fn unsend(&mut self, draft: u64, cx: &mut Context<Self>) -> Result<Option<LocalDraft>, String> {
        if !self.store.unsend(draft).map_err(said)? {
            return Ok(None);
        }
        self.sending.remove(&draft);
        self.announced_waiting.remove(&draft);
        cx.emit(MailEvent::Changed);
        cx.notify();
        self.store.draft_without_images(draft).map_err(said)
    }

    /// Cancels the scheduled or waiting `draft` of `account` and discards it, unless it is on its
    /// way: whether it did.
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
            .filter_map(Worker::send_round)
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
            worker.wake();
        }
        cx.emit(MailEvent::Changed);
    }

    /// The identities `account` sends as.
    pub fn identities(&self, account: AccountId) -> Option<&Identities> {
        Some(&self.account(account)?.identities)
    }

    /// Whether `account` has a name only this computer sees.
    pub(crate) fn named_here(&self, account: AccountId) -> bool {
        self.account(account)
            .is_some_and(|account| account.name.is_some())
    }

    pub(crate) fn account(&self, account: AccountId) -> Option<&Account> {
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
        if !worker.fetch_body(message, up_to) {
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
        let downloads = self.online_worker(download.account).map(Worker::downloads);
        cx.background_spawn(async move {
            if download.attachment.stored {
                let raw = bodies
                    .open(download.message)?
                    .ok_or(text!("reader.copy_missing"))?
                    .raw;
                let content = mail_mime::part_content(&raw, &download.attachment.part)
                    .ok_or(text!("attachment.not_in_copy"))?;
                let mut file = staged(&download.to).map_err(said)?;
                file.write_all(&content).map_err(said)?;
                put_in_place(file, &download.to).map_err(said)?;
                download.transfer.wrote(content.len());
                return Ok(());
            }
            let mut own = bodies.own_store().map_err(said)?;
            if write_kept(&mut own, &download).map_err(said)? {
                return Ok(());
            }
            drop(own);
            downloads
                .ok_or(text!("attachment.offline"))?
                .file(download)
                .await
                .ok_or(text!("attachment.connection_closed"))?
                .map_err(said)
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
        let downloads = self.online_worker(account).map(Worker::downloads);
        cx.background_spawn(async move {
            let (mut fetched, mut left) = (Vec::new(), Vec::new());
            for (index, attachment) in images {
                match bodies.with_store(|store| Ok(kept(store, message, &attachment.part))) {
                    Ok(Some(image)) => fetched.push((index, image)),
                    _ => left.push((index, attachment)),
                }
            }
            if let Some(downloads) = downloads.filter(|_| !left.is_empty()) {
                fetched.extend(downloads.inline(message, left).await);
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
        let wake = match self.is_pop3(account) {
            true => Wake::Everything,
            false => Wake::Replay,
        };
        self.sync_now(account, wake, cx);
    }

    /// Has every account look for new mail in all its mailboxes now, and says so in
    /// [`AccountState::sync_line`]. Connects again as [`Mail::retry_sync`] does.
    pub fn check_mail(&mut self, cx: &mut Context<Self>) {
        let accounts: Vec<_> = self.accounts.iter().map(|state| state.account.id).collect();
        for account in accounts {
            self.sync_now(account, Wake::Everything, cx);
            self.show_checking(account);
        }
    }

    fn show_checking(&mut self, account: AccountId) {
        if let Some(state) = self.accounts.iter_mut().find(|state| state.account.id == account) {
            state.checking = state.status == Status::Syncing;
        }
    }

    /// Has `account`'s sync bring `mailbox` up to date now that the user opened it, unless it was
    /// opened in the last [`OPENED_AGAIN`]. The Inbox is always live.
    pub fn sync_opened(&mut self, account: AccountId, mailbox: &str, cx: &App) {
        let state = self.accounts.iter_mut().find(|state| state.account.id == account);
        let Some(state) = state.filter(|_| !mailbox.eq_ignore_ascii_case("INBOX")) else {
            return;
        };
        let Some(worker) = &state.worker else {
            return;
        };
        let now = cx.background_executor().now();
        state
            .opened
            .retain(|_, at| now.duration_since(*at) < OPENED_AGAIN);
        if !state.opened.contains_key(mailbox) {
            state.opened.insert(mailbox.to_owned(), now);
            worker.ask(Wake::Mailbox(mailbox.to_owned()));
        }
    }

    fn sync_now(&mut self, account: AccountId, wake: Wake, cx: &mut Context<Self>) {
        let Some(index) = self.accounts.iter().position(|state| state.account.id == account) else {
            return;
        };
        let state = &self.accounts[index];
        if state.restarting {
            return;
        }
        match (&state.status, &state.worker) {
            (Status::Stopped(_), _) => self.restart(index, cx),
            // Its sync ended, and only a new sign-in starts another.
            (Status::LoginRefused, _) | (_, None) => return,
            (_, Some(worker)) => {
                worker.ask(wake);
                self.set_status(account, Status::Syncing);
            }
        }
        cx.emit(MailEvent::Changed);
        cx.notify();
    }

    /// Starts the stopped account at `index` again once the keyring, read off the UI thread, gives
    /// its password. Until then it shows as syncing and another try does nothing; its old worker,
    /// which still sends and downloads, stays unless the new one replaces it.
    fn restart(&mut self, index: usize, cx: &mut Context<Self>) {
        let state = &mut self.accounts[index];
        state.restarting = true;
        let id = state.account.id;
        let (host, username) = (state.account.host.clone(), state.account.username.clone());
        let passwords = self.profile.passwords.clone();
        self.set_status(id, Status::Syncing);
        let reading = cx.background_spawn(async move { passwords.get(&host, &username) });
        cx.spawn(async move |this, cx| {
            let password = reading.await;
            this.update(cx, |this, cx| {
                let Some(index) = this
                    .accounts
                    .iter()
                    .position(|state| state.account.id == id && state.restarting)
                else {
                    return;
                };
                this.accounts[index].restarting = false;
                match password {
                    Ok(Some(password)) => {
                        let checking = this.accounts[index].checking;
                        this.start(index, password);
                        if checking {
                            this.show_checking(id);
                        }
                    }
                    Ok(None) => this.set_status(id, Status::NoPassword),
                    Err(error) => this.set_status(id, Status::Stopped(error.into())),
                }
                cx.emit(MailEvent::Changed);
                cx.notify();
            })
        })
        .detach();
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
                .block_on(mail_service::next_page(search, connecting));
            return Task::ready(Some(page));
        }
        let login = self
            .worker(account)
            .filter(|_| self.online(account))
            .map(|worker| worker.login().clone());
        let Some(login) = login else {
            let offline = Error::Network(text!("search.offline").into());
            return Task::ready(Some((search, Err(offline))));
        };
        let page = self
            .runtime
            .get_or_insert_with(runtime)
            .spawn(async move { login.next_page(search).await });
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
            protocol: new.protocol,
            host: new.host.clone(),
            port: new.port,
            tls: new.tls,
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
        let mut accounts = self.accounts.iter().map(|state| &state.account);
        if let Some(there) = accounts.find(|there| there.same_login(&account))
            && (there.protocol == Protocol::Imap) != (account.protocol == Protocol::Imap)
        {
            let (there, new) = (protocol_name(there), protocol_name(&account));
            let message = text!("setup.other_protocol", there = there, new = new).to_string();
            return Task::ready(Err(message.into()));
        }
        self.check_and_save(account, new.password.into(), smtp_anyway, None, true, cx)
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
            return Task::ready(Err(said(NotKept::Removed).into()));
        };
        let smtp = smtp_server(&edited);
        let signed_in = !edited.password.is_empty();
        let password = match edited.password.is_empty() {
            true if previous.oauth != edited.oauth => Ok(None),
            true => self.profile.passwords.get(&previous.host, &previous.username),
            false => Ok(Some(edited.password.into())),
        };
        let password = match password {
            Ok(Some(password)) => password,
            Ok(None) => {
                return Task::ready(Err(AccountError::new(
                    AccountField::Password,
                    text!("setup.error.password"),
                )));
            }
            Err(error) => return Task::ready(Err(said(error).into())),
        };
        let mut identities = previous.identities.clone();
        if !move_default(&mut identities, edited.email) {
            return Task::ready(Err(AccountError::new(
                AccountField::Email,
                text!("identities.used"),
            )));
        }
        let account = Account {
            id: account,
            name: None,
            protocol: previous.protocol,
            smtp,
            host: edited.host,
            port: edited.port,
            tls: edited.tls,
            username: edited.username,
            identities,
            oauth: edited.oauth,
        };
        self.check_and_save(account, password, smtp_anyway, Some(previous), signed_in, cx)
    }

    /// Saves `account` once its servers take `password`. After a new sign-in (`signed_in`), Google is
    /// asked for its photo and name.
    fn check_and_save(
        &mut self,
        account: Account,
        password: Secret,
        smtp_anyway: bool,
        previous: Option<Account>,
        signed_in: bool,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), AccountError>> {
        let credential = match self.credential(&account, password) {
            Ok(credential) => credential,
            Err(error) => return Task::ready(Err(said(error).into())),
        };
        let login = Login::new(&account, credential, self.profile.tls.clone());
        let logging_in = self.log_in(login.clone(), smtp_anyway);
        let passwords = self.profile.passwords.clone();
        let moved = previous
            .as_ref()
            .is_some_and(|previous| !previous.same_login(&account));
        let editing = previous.is_some();
        let keep = move || -> Result<Secret, PasswordError> {
            let left = previous.filter(|_| moved);
            let homebase = match &left {
                Some(left) => Kept::of(&passwords, left)?,
                None => None,
            };
            let secret = login.credential.secret();
            passwords.set(&login.account.host, &login.account.username, secret.expose())?;
            if let Some(homebase) = &homebase {
                homebase.keep(&passwords, &login.account)?;
            }
            // Last, so that a keyring which fails to answer leaves the login of before whole.
            if let Some(left) = left {
                passwords.delete(&left.host, &left.username)?;
                if homebase.is_some()
                    && let Err(error) = Kept::forget(&passwords, &left)
                {
                    log::warn!("a Homebase login stays under the account's login of before: {error}");
                }
            }
            Ok(secret)
        };
        let check = self.runtime.get_or_insert_with(runtime).spawn(logging_in);
        let cancel = AbortOnDrop(check.abort_handle());
        cx.spawn(async move |this, cx| {
            let _cancel = cancel;
            check.await.map_err(said)??;
            let closed = |_| text!("setup.window_closed").to_string();
            // Leaving through Settings detaches the check, and the account can be removed there.
            let keeping = this
                .update(cx, |mail, _| {
                    (!editing || mail.account(account.id).is_some())
                        .then(|| mail.runtime.get_or_insert_with(runtime).spawn_blocking(keep))
                })
                .map_err(closed)?
                .ok_or_else(|| said(NotKept::Removed))?;
            let password = keeping.await.map_err(said)?.map_err(said)?;
            if moved && let Some(worker) = this.update(cx, |mail, _| mail.stop(account.id)).map_err(closed)? {
                worker.stop().await;
            }
            this.update(cx, |mail, cx| {
                let account = mail.save_account(account, password, cx)?;
                if signed_in {
                    mail.ask_google(account, Ask::SignedIn, cx);
                }
                Ok(())
            })
            .map_err(closed)?
        })
    }

    /// Has `account` send its mail as `name`, or as its address when `name` is blank. A name only this
    /// computer saw goes, so the address tells accounts apart that send as the same person. Sync goes on
    /// as it was.
    pub fn rename_account(
        &mut self,
        account: AccountId,
        name: &str,
        cx: &mut Context<Self>,
    ) -> Result<(), NotKept> {
        self.change_account(
            account,
            |account| {
                let name = Some(name.trim().to_owned()).filter(|name| !name.is_empty());
                let mut identity = account.identities.default_identity();
                let email = identity.email.clone();
                identity.name = name;
                account.identities.replace(&email, identity);
                account.name = None;
                Ok(())
            },
            cx,
        )
    }

    /// Saves `identity` as one of `account`'s, in the place of the one with the address `replacing`
    /// when given.
    pub fn save_identity(
        &mut self,
        account: AccountId,
        replacing: Option<&str>,
        identity: Identity,
        cx: &mut Context<Self>,
    ) -> Result<(), NotKept> {
        let email = identity.email.clone();
        if !is_valid_email(&email) {
            return Err(NotKept::NoAddress);
        }
        self.change_account(
            account,
            |account| {
                let saved = match replacing {
                    Some(replaced) => account.identities.replace(replaced, identity),
                    None => account.identities.add(identity),
                };
                saved.then_some(()).ok_or(NotKept::AlreadySends(email))
            },
            cx,
        )
    }

    /// Makes the identity with the address `email` the one `account` starts new messages with.
    pub fn set_default_identity(
        &mut self,
        account: AccountId,
        email: &str,
        cx: &mut Context<Self>,
    ) -> Result<(), NotKept> {
        self.change_account(
            account,
            |account| {
                let set = account.identities.set_default(email);
                set.then_some(())
                    .ok_or_else(|| NotKept::NoLongerSends(email.to_owned()))
            },
            cx,
        )
    }

    /// Removes `account`'s identity with the address `email`; its last one stays.
    pub fn remove_identity(
        &mut self,
        account: AccountId,
        email: &str,
        cx: &mut Context<Self>,
    ) -> Result<(), NotKept> {
        self.change_account(
            account,
            |account| {
                let removed = account.identities.remove(email);
                removed.then_some(()).ok_or(NotKept::LastIdentity)
            },
            cx,
        )
    }

    /// Keeps `change` to `account` in the store. Its sync goes on as it was.
    fn change_account(
        &mut self,
        account: AccountId,
        change: impl FnOnce(&mut Account) -> Result<(), NotKept>,
        cx: &mut Context<Self>,
    ) -> Result<(), NotKept> {
        let state = self
            .accounts
            .iter_mut()
            .find(|state| state.account.id == account)
            .ok_or(NotKept::Removed)?;
        let mut changed = state.account.clone();
        change(&mut changed)?;
        self.store.save_account(&changed)?;
        state.account = changed;
        cx.emit(MailEvent::Changed);
        cx.notify();
        Ok(())
    }

    /// Keeps `square` as `account`'s photo, off the UI thread, and shows the account with it.
    pub(crate) fn choose_photo(
        &self,
        account: AccountId,
        square: RgbaImage,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), String>> {
        let store = self.bodies();
        let keeping = cx.background_spawn(async move {
            let png = photo::encode(&square)?;
            store
                .with_store(|store| store.set_account_photo(account, Some(&png)))
                .map_err(said)?;
            Ok::<_, String>(Photo::decode(&png))
        });
        cx.spawn(async move |this, cx| {
            let photo = keeping.await?;
            this.update(cx, |mail, cx| mail.show_photo(account, photo, cx))
                .ok();
            Ok(())
        })
    }

    pub fn remove_photo(&mut self, account: AccountId, cx: &mut Context<Self>) -> Result<(), String> {
        self.store.set_account_photo(account, None).map_err(said)?;
        self.show_photo(account, None, cx);
        Ok(())
    }

    /// Stops offering a photo for `account`, for good.
    pub(crate) fn decline_photo(&mut self, account: AccountId, cx: &mut Context<Self>) -> Result<(), String> {
        self.store.decline_photo_offer(account).map_err(said)?;
        if let Some(state) = self.accounts.iter_mut().find(|state| state.account.id == account) {
            state.photo_declined = true;
        }
        cx.emit(MailEvent::Changed);
        cx.notify();
        Ok(())
    }

    fn show_photo(&mut self, account: AccountId, photo: Option<Photo>, cx: &mut Context<Self>) {
        let from_google = photo.is_some() && !self.photo_is_chosen(account);
        let Some(state) = self.accounts.iter_mut().find(|state| state.account.id == account) else {
            return;
        };
        state.photo_from_google = from_google;
        let email = state.email();
        if let Some(old) = std::mem::replace(&mut state.photo, photo) {
            old.drop_images(cx);
        }
        self.look_again(&email, cx);
        cx.emit(MailEvent::Changed);
        cx.notify();
    }

    /// Takes `account`'s worker away, for its caller to wait until it stops.
    fn stop(&mut self, account: AccountId) -> Option<Worker> {
        let state = self
            .accounts
            .iter_mut()
            .find(|state| state.account.id == account)?;
        state.restarting = false;
        state.worker.take()
    }

    /// Logs in to `account`'s servers with its saved password, off the UI thread, and logs out
    /// again.
    pub fn test_account(&mut self, account: AccountId, cx: &App) -> Task<Result<(), String>> {
        let Some(account) = self.account(account).cloned() else {
            return Task::ready(Err(said(NotKept::Removed)));
        };
        let password = match self.profile.passwords.get(&account.host, &account.username) {
            Ok(Some(password)) => password,
            Ok(None) => return Task::ready(Err(text!("accounts.no_password").into())),
            Err(error) => return Task::ready(Err(said(error))),
        };
        let credential = match self.saved_credential(&account, password) {
            Ok(credential) => credential,
            Err(error) => return Task::ready(Err(said(error))),
        };
        let login = Login::new(&account, credential, self.profile.tls.clone());
        let logging_in = self.log_in(login, false);
        let checking = self.runtime.get_or_insert_with(runtime).spawn(logging_in);
        cx.background_spawn(async move { checking.await.map_err(said)?.map_err(said) })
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
            gravatar,
            ..
        } = self.accounts.remove(index);
        for photo in [photo, gravatar.and_then(|answered| answered.photo)]
            .into_iter()
            .flatten()
        {
            photo.drop_images(cx);
        }
        self.removing.insert(account);
        self.settings.agents.forget(account);
        self.settings.junk.forget(account);
        crate::settings::publish(&self.settings, cx);
        crate::desktop::account_removed(account, cx);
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
            Ok::<_, mail_store::Error>(homebase::Left::take(&passwords, &removed))
        });
        cx.spawn(async move |this, cx| {
            let removed = match removing.await {
                Ok(removed) => removed.map_err(said),
                Err(error) => Err(said(error)),
            };
            this.update(cx, |mail, cx| {
                mail.removing.remove(&account);
                mail.contacts_sync_ended(account, cx);
                match removed {
                    Ok(left) => mail.leave_homebase(email, left, cx),
                    Err(error) => cx.emit(MailEvent::Problem(
                        text!("accounts.not_deleted", email = email, error = error).into(),
                    )),
                }
                cx.emit(MailEvent::Changed);
                cx.notify();
            })
            .ok();
        })
    }

    /// Logs in to the account's incoming server with `login` and out again, then to its SMTP server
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
            let incoming = async {
                #[cfg(test)]
                if let Some(server) = fake {
                    let mut imap = server.session();
                    let secret = match &login.credential {
                        Credential::Password(password) => password.clone(),
                        Credential::OAuth(grant) => grant.access_token()?,
                    };
                    return imap.login(&account.username, secret.expose()).await;
                }
                login.check().await
            };
            incoming.await.map_err(|error| explain(&error, account))?;
            if smtp_anyway {
                return Ok(());
            }
            login
                .check_smtp(submission)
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
        password: Secret,
        cx: &mut Context<Self>,
    ) -> Result<AccountId, String> {
        let existing = self
            .accounts
            .iter()
            .position(|state| state.account.id == account.id)
            .or_else(|| {
                self.accounts
                    .iter()
                    .position(|state| state.account.same_login(&account))
            });
        if let Some(index) = existing {
            if account.id != self.accounts[index].account.id {
                let email = account.identities.default_identity().email;
                account.identities = self.accounts[index].account.identities.clone();
                move_default(&mut account.identities, email);
            }
            account.id = self.accounts[index].account.id;
            account.name = self.accounts[index].account.name.clone();
            account.protocol = self.accounts[index].account.protocol;
            let store_mirrors_server = account.protocol == Protocol::Imap;
            if store_mirrors_server && !self.accounts[index].account.same_login(&account) {
                self.store.forget_server(account.id).map_err(said)?;
            }
            // Another user's maildrop may give new mail the UIDLs of mail downloaded from this one.
            if !store_mirrors_server && self.accounts[index].account.username != account.username {
                self.store
                    .downloads(account.id)
                    .and_then(|known| {
                        let uidls: Vec<_> = known.into_iter().map(|download| download.uidl).collect();
                        self.store.forget_downloads(account.id, &uidls)
                    })
                    .map_err(said)?;
            }
        }
        self.store.save_account(&account).map_err(said)?;
        let id = account.id;
        let index = match existing {
            Some(index) => {
                self.set_failing_since(account.id, None);
                self.accounts[index].account = account;
                self.accounts[index].worker = None;
                self.fetches.retain(|_, fetch| !matches!(fetch, Fetch::Pending));
                if self.syncs_contacts().contains(&id) {
                    self.contacts_password_given(id);
                    self.sync_contacts_of(id, cx);
                } else {
                    self.contacts_sync_ended(id, cx);
                }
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
                    furthest: HashMap::new(),
                    left: None,
                    checking: false,
                    synced_at: None,
                    failing_since: None,
                    photo: None,
                    photo_from_google: false,
                    photo_changing: false,
                    photo_declined: false,
                    gravatar: None,
                    worker: None,
                    restarting: false,
                    opened: HashMap::new(),
                });
                self.accounts.len() - 1
            }
        };
        self.start(index, password);
        cx.emit(MailEvent::Changed);
        cx.notify();
        Ok(id)
    }

    pub(crate) fn receive(&mut self, reports: Vec<Report>, cx: &mut Context<Self>) {
        let mut changed = false;
        let mut reported = false;
        let mut in_step = false;
        for report in reports {
            match report {
                Report::Sync(account, event) => {
                    reported = true;
                    let mut progress = None;
                    let status = Status::after(&event, self.is_pop3(account));
                    match event {
                        SyncEvent::Progress { mailbox, done, total }
                        | SyncEvent::HistoryProgress {
                            mailbox,
                            stored: done,
                            total,
                        } => {
                            progress = Some(self.counted(account, SyncProgress { mailbox, done, total }));
                        }
                        SyncEvent::Live => self.set_failing_since(account, None),
                        SyncEvent::Watching | SyncEvent::Retrying { .. } => {}
                        SyncEvent::Refused { action, error } => {
                            cx.emit(MailEvent::Problem(reasons::refused(&action, &error).into()));
                            continue;
                        }
                        SyncEvent::Failed { mailbox, error } => {
                            if self.announced_failures.insert((account, mailbox.clone())) {
                                let email = self.email(account).unwrap_or_default();
                                let problem =
                                    text!("sync.failed", mailbox = mailbox, email = email, why = said(error));
                                cx.emit(MailEvent::Problem(problem.into()));
                            }
                            continue;
                        }
                        SyncEvent::TooLarge { uidl, size } => {
                            if self.announced_failures.insert((account, uidl)) {
                                let email = self.email(account).unwrap_or_default();
                                let size = format::format_size(size);
                                let problem = text!("sync.too_large", size = size, email = email);
                                cx.emit(MailEvent::Problem(problem.into()));
                            }
                            continue;
                        }
                    }
                    let Some(status) = status else { continue };
                    let caught_up = status == Status::UpToDate;
                    in_step |= caught_up;
                    if caught_up {
                        self.fetches.retain(|_, fetch| !matches!(fetch, Fetch::Offline));
                        self.save_drafts_back_from_trash(cx);
                    }
                    let left = caught_up.then(|| self.left(account)).flatten();
                    self.set_status(account, status);
                    if progress.is_some() {
                        self.set_failing_since(account, None);
                    }
                    if let Some(state) = self.accounts.iter_mut().find(|state| state.account.id == account) {
                        if let Some(progress) = progress {
                            state.progress = Some(progress);
                        }
                        if caught_up {
                            let short = |id| matches!(self.store.history_below(id), Ok(Some(_)));
                            state.furthest.retain(|id, _| short(*id));
                            state.left = left;
                            state.synced_at = Some(SystemTime::now());
                        }
                    }
                }
                Report::Checking(account) => {
                    reported = true;
                    self.set_status(account, Status::Syncing);
                    self.show_checking(account);
                }
                Report::Stopped(account, status) => {
                    reported = true;
                    self.set_status(account, status);
                }
                Report::Body(account, message, result) => {
                    match result {
                        Ok(()) => self.fetches.remove(&message),
                        Err(Error::Network(_)) if !self.online(account) => {
                            self.fetches.insert(message, Fetch::Offline)
                        }
                        Err(Error::TooLarge) => self.fetches.insert(message, Fetch::TooLarge),
                        Err(error) => self.fetches.insert(message, Fetch::Failed(said(error))),
                    };
                    cx.emit(MailEvent::Body(message));
                }
                Report::Skipped(message) => {
                    self.fetches.remove(&message);
                    cx.emit(MailEvent::Body(message));
                }
                Report::Inbox(change) => cx.emit(MailEvent::Inbox(change)),
                Report::Filtered => {
                    reported = true;
                    self.sender_photos.look_for_missing();
                }
                Report::Delivering => changed = true,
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
        } else if reported {
            self.announce_report(cx);
        }
        if in_step || self.giving_back.is_some() {
            self.give_memory_back_soon(cx);
        }
        cx.notify();
    }

    /// Says that the mail changed, now or [`REPORTS_APART`] after it was last said here.
    fn announce_report(&mut self, cx: &mut Context<Self>) {
        if self.announced_report.is_some() {
            self.owes_report = true;
            return;
        }
        cx.emit(MailEvent::Changed);
        self.announced_report = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(REPORTS_APART).await;
            this.update(cx, |mail, cx| {
                mail.announced_report = None;
                if std::mem::take(&mut mail.owes_report) {
                    mail.announce_report(cx);
                }
            })
            .ok();
        }));
    }

    /// `reported` as part of its mailbox's [`Mail::history`]: all of it once none is left, until the
    /// sync has caught up. A POP3 session reports only what was missing when it began, so what is
    /// still missing counts on top of what the store holds.
    fn counted(&mut self, account: AccountId, reported: SyncProgress) -> SyncProgress {
        let mailboxes = self.store.mailboxes(account).unwrap_or_default();
        let mut mailboxes = mailboxes.iter();
        let Some((id, mailbox)) = mailboxes.find(|(_, mailbox)| mailbox.name == reported.mailbox) else {
            return reported;
        };
        if let Some(count) = self.history(account, *id, mailbox, Some(&reported)) {
            return count;
        }
        let pop3 = self.is_pop3(account);
        let state = self.accounts.iter_mut().find(|state| state.account.id == account);
        let (Some(state), Some(sync)) = (state, mailbox.sync) else {
            return reported;
        };
        if pop3 {
            let done = self.store.message_count(*id).unwrap_or_default();
            let here = SyncProgress {
                done,
                total: done + reported.total.saturating_sub(reported.done),
                ..reported
            };
            return state.furthest(*id, sync.uid_validity, here);
        }
        match state.furthest.get(id) {
            Some((counts, kept)) if *counts == sync.uid_validity => SyncProgress {
                done: kept.total,
                ..kept.clone()
            },
            _ => reported,
        }
    }

    /// The [`Mail::history`] of the mailbox of `account` fetched last, else of the Inbox, else of any
    /// that has a count.
    fn left(&mut self, account: AccountId) -> Option<SyncProgress> {
        let state = self.accounts.iter().find(|state| state.account.id == account)?;
        let last = state.progress.as_ref().or(state.left.as_ref());
        let last = last.map(|progress| progress.mailbox.clone());
        let mut mailboxes = self.store.mailboxes(account).unwrap_or_default();
        mailboxes.sort_by_key(|(_, mailbox)| {
            let fetched_last = last.as_ref() == Some(&mailbox.name);
            (!fetched_last, mailbox.role != Some(MailboxRole::Inbox))
        });
        let mut counts = mailboxes
            .iter()
            .filter_map(|(id, mailbox)| self.history(account, *id, mailbox, None));
        counts.find(|count| count.total > 0)
    }

    /// How much of `mailbox` is here while sync has older mail of it left to fetch. A total of 0
    /// means the server hasn't said how much it holds.
    ///
    /// Sync reports new mail on its own, so the mailbox's count is the larger of what is `reported`
    /// and what the store holds. It never goes back, even when mail is deleted meanwhile, unless it
    /// was full: then the server holds more than it had said.
    pub(crate) fn history(
        &mut self,
        account: AccountId,
        id: MailboxId,
        mailbox: &Mailbox,
        reported: Option<&SyncProgress>,
    ) -> Option<SyncProgress> {
        let state = self
            .accounts
            .iter_mut()
            .find(|state| state.account.id == account)?;
        let left = matches!(self.store.history_below(id), Ok(Some(_)));
        let sync = mailbox.sync.filter(|_| left)?;
        let stored = self.store.message_count(id).unwrap_or_default();
        let on_server = usize::try_from(sync.message_count).unwrap_or(usize::MAX);
        let (done, total) = reported.map_or((0, 0), |reported| (reported.done, reported.total));
        let total = total.max(on_server);
        let here = SyncProgress {
            mailbox: mailbox.name.clone(),
            done: done.max(stored).min(total),
            total,
        };
        Some(state.furthest(id, sync.uid_validity, here))
    }

    pub(crate) fn sent_or_not(
        &mut self,
        account: AccountId,
        draft: u64,
        outcome: Sending,
        cx: &mut Context<Self>,
    ) {
        self.sending.remove(&draft);
        let problem = match outcome {
            Sending::Sent => {
                self.announced_waiting.remove(&draft);
                self.delete_saved_draft(account, draft, cx);
                cx.emit(MailEvent::Sent(draft));
                return;
            }
            Sending::Waiting => {
                if self.announced_waiting.insert(draft) {
                    cx.emit(MailEvent::Queued(draft));
                }
                return;
            }
            Sending::Failed { subject, why } => reasons::not_sent(&subject, &why),
            Sending::Unconfirmed { subject } => reasons::maybe_sent(&subject),
        };
        self.announced_waiting.remove(&draft);
        if let Ok(Some(back)) = self.store.draft_without_images(draft) {
            self.queue_draft(back, true, cx).detach();
        }
        cx.emit(MailEvent::NotSent(draft, problem.into()));
    }

    fn is_pop3(&self, account: AccountId) -> bool {
        self.account(account)
            .is_some_and(|account| account.protocol != Protocol::Imap)
    }

    fn email(&self, account: AccountId) -> Option<String> {
        let state = self.accounts.iter().find(|state| state.account.id == account)?;
        Some(state.email())
    }

    pub(crate) fn set_status(&mut self, account: AccountId, status: Status) {
        if let Some(state) = self.accounts.iter_mut().find(|state| state.account.id == account) {
            if status != Status::Syncing {
                state.progress = None;
                state.checking = false;
            }
            let since = status.failing_since(state.failing_since);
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

    /// Syncs the first account with `server`, which never answers, so what is asked of the sync
    /// stays there for [`Mail::asked`].
    #[cfg(test)]
    pub(crate) fn sync_with(&mut self, server: &std::net::TcpListener) -> AccountId {
        let account = &mut self.accounts[0].account;
        account.host = "127.0.0.1".into();
        account.port = server.local_addr().unwrap().port();
        self.start(0, "secret".into());
        self.accounts[0].account.id
    }

    /// Takes what `account`'s sync was asked to do.
    #[cfg(test)]
    pub(crate) fn asked(&self, account: AccountId) -> Vec<Wake> {
        self.worker(account).unwrap().asked()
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

/// Gives the default identity the address `email`: `false`, changing nothing, when another has it.
fn move_default(identities: &mut Identities, email: String) -> bool {
    let default = identities.default_identity();
    let from = default.email.clone();
    identities.replace(&from, Identity { email, ..default })
}

fn protocol_name(account: &Account) -> &'static str {
    match account.protocol {
        Protocol::Imap => "IMAP",
        Protocol::Pop3 { .. } => "POP3",
    }
}

/// Where `new` submits mail: the server in the form, else one named like the incoming server.
/// The address the browser sign-in is asked for: `username` when it is one, else `email`.
pub(crate) fn login_hint<'a>(username: &'a str, email: &'a str) -> &'a str {
    if username.contains('@') { username } else { email }
}

fn smtp_server(new: &NewAccount) -> SmtpServer {
    new.smtp
        .clone()
        .unwrap_or_else(|| SmtpServer::named_like(&new.host, &new.username))
}

fn explain(error: &Error, account: &Account) -> AccountError {
    let (field, message, detail) = match (error, account.oauth) {
        (Error::Auth(_), Some(provider)) => (
            AccountField::Form,
            text!("login.sign_in_refused", provider = provider.name()),
            None,
        ),
        (Error::Auth(reason), None) => (
            AccountField::Password,
            text!("login.password_refused"),
            // Without response codes, a POP3 server says only here that the mailbox is in use.
            (account.protocol != Protocol::Imap).then(|| reason.clone()),
        ),
        (Error::Busy { reason, .. } | Error::TooManyConnections(reason), _)
            if account.protocol != Protocol::Imap =>
        {
            (
                AccountField::Form,
                text!("login.in_use", host = account.host),
                Some(reason.clone()),
            )
        }
        (Error::Network(detail), _) => (
            AccountField::ImapHost,
            text!("login.unreachable", host = account.host, port = account.port),
            Some(detail.clone()),
        ),
        (Error::Certificate(detail), _) => (
            AccountField::Certificate,
            text!("login.untrusted", host = account.host),
            Some(detail.clone()),
        ),
        (other, _) => (
            AccountField::ImapHost,
            text!("login.not_understood", host = account.host),
            Some(said(other)),
        ),
    };
    AccountError {
        field,
        message: message.into(),
        detail,
    }
}

/// Why `account`'s SMTP server can't be used, though its incoming server took the same credential.
fn explain_smtp(error: &Error, account: &Account) -> AccountError {
    let SmtpServer { host, port, .. } = &account.smtp;
    let (field, message, detail) = match error {
        Error::Auth(detail) => {
            let message = match account.oauth {
                Some(_) => text!("login.smtp_sign_in_refused", host = host),
                None => text!("login.smtp_password_refused", host = host),
            };
            (AccountField::SmtpUsername, message, detail.clone())
        }
        Error::Network(detail) => (
            AccountField::SmtpUnreachable,
            text!("login.smtp_unreachable", host = host, port = port),
            detail.clone(),
        ),
        Error::Busy { reason, .. } | Error::TooManyConnections(reason) | Error::Deferred(reason) => (
            AccountField::SmtpUnreachable,
            text!("login.smtp_busy", host = host, port = port),
            reason.clone(),
        ),
        other => (
            AccountField::SmtpHost,
            text!("login.smtp_insecure", host = host, port = port),
            said(other),
        ),
    };
    AccountError {
        field,
        message: message.into(),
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

/// Ends an account check, before it writes to the keyring, when the task waiting on it is dropped.
struct AbortOnDrop(tokio::task::AbortHandle);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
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

/// Looks for agent activity on a store connection of its own, off the UI thread, and applies what
/// it finds: often while an agent is at work, seldom otherwise, and at once when `asked_to_look`.
fn watch_agents(
    profile: &Profile,
    asked_to_look: async_channel::Receiver<()>,
    cx: &mut Context<Mail>,
) -> Task<()> {
    let (database, key) = (profile.database.clone(), profile.key.clone());
    let (found, changes) = async_channel::bounded(1);
    let polling = cx.background_spawn({
        let timers = cx.background_executor().clone();
        async move {
            let Ok(store) = Store::open(&database, &key) else {
                return;
            };
            let mut seen = (0, None);
            let mut active_at = None;
            let mut only_history = true;
            loop {
                #[cfg(test)]
                tests::AGENT_CHECKS.with(|checks| checks.set(checks.get() + 1));
                if let Some(activity) = agent_activity(&store, seen) {
                    seen = (activity.end, activity.waiting);
                    if !only_history || activity.waiting.is_some() {
                        active_at = Some(timers.now());
                    }
                    if found.send(activity).await.is_err() {
                        return;
                    }
                }
                only_history = false;
                let awake = active_at.is_some_and(|at| timers.now().duration_since(at) < AGENT_AWAKE);
                let wait = if awake { AGENT_CHECK } else { AGENT_IDLE_CHECK };
                let asked = asked_to_look.recv().with_timeout(wait, &timers).await;
                if let Ok(Err(async_channel::RecvError)) = asked {
                    return;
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

#[cfg(test)]
pub(crate) mod tests {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    use engine::UidValidity;
    use engine::testing::{FakeServer, TokenEndpoint};
    use gpui_kit::{TestAppContext, WindowOptions};

    use super::*;
    use crate::texts::tests::{in_russian, in_the_test_language, is_put_together};
    use engine::StoreMode;

    thread_local! {
        /// How often the agent watcher has looked, on the test executor's one thread.
        pub(super) static AGENT_CHECKS: Cell<usize> = const { Cell::new(0) };
    }

    pub(crate) fn summary(uid: u32, envelope: engine::Envelope) -> engine::MessageSummary {
        engine::MessageSummary {
            uid: engine::Uid::new(uid).unwrap(),
            flags: engine::Flags::default(),
            envelope,
            modseq: None,
        }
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

    /// `draft`, whose text shows an image.
    pub(crate) fn with_an_image(draft: LocalDraft) -> LocalDraft {
        LocalDraft {
            text: engine::Document::image("logo@x", "logo.png"),
            plain: false,
            inline: vec![InlineImage {
                content_id: "logo@x".into(),
                name: "logo.png".into(),
                content_type: "image/png".into(),
                data: b"png".as_slice().into(),
            }],
            ..draft
        }
    }

    fn progress_of(done: usize, total: usize) -> SyncProgress {
        SyncProgress {
            mailbox: "Archive".into(),
            done,
            total,
        }
    }

    #[test]
    fn no_line_on_a_sync_is_put_together() {
        in_the_test_language();
        let progress = progress_of(20, 25);
        for line in [
            progress.line(),
            progress.counts(),
            progress.first_line(),
            progress.readable(),
            progress.waiting_for("Sent"),
            progress.arrived_line(),
        ] {
            assert!(!is_put_together(&line), "{line}");
        }
    }

    #[test]
    fn how_much_mail_is_here_takes_the_form_of_the_total() {
        in_russian();
        assert_eq!(
            [21, 22, 25].map(|total| progress_of(20, total).arrived_line()),
            [
                "20 из 21 письма уже в папке «Archive»",
                "20 из 22 писем уже в папке «Archive»",
                "20 из 25 писем уже в папке «Archive»",
            ]
        );
    }

    #[test]
    fn sync_progress_reads_with_grouped_counts_and_a_percent() {
        let read = [(3120, 5040), (7, 999), (0, 1_250_000), (12, 12), (0, 0)].map(|(done, total)| {
            let progress = SyncProgress {
                mailbox: "INBOX".into(),
                done,
                total,
            };
            (progress.counts(), progress.percent())
        });
        assert_eq!(
            read,
            [
                ("Inbox · 3,120 of 5,040".to_owned(), 61.9),
                ("Inbox · 7 of 999".to_owned(), 0.7),
                ("Inbox · 0 of 1,250,000".to_owned(), 0.),
                ("Inbox · 12 of 12".to_owned(), 100.),
                ("Inbox · 0 of 0".to_owned(), 100.),
            ]
        );
    }

    #[gpui_kit::test]
    fn a_folders_count_never_goes_back(cx: &mut TestAppContext) {
        let (_directory, mail) = open(cx);
        let counts = mail.update(cx, |mail, cx| {
            let account = crate::demo::seed(mail.store_mut(), 15).unwrap();
            mail.reload(cx);
            let mailboxes = mail.store.mailboxes(account).unwrap();
            let is_inbox = |(_, mailbox): &(MailboxId, Mailbox)| mailbox.name == "INBOX";
            let (id, mut inbox) = mailboxes.into_iter().find(is_inbox).unwrap();
            let left = |mail: &mut Mail, below| {
                engine::LocalStore::set_history_below(&mut mail.store, id, below).unwrap();
            };
            left(mail, engine::Uid::new(1));
            let full = mail.history(account, id, &inbox, None).unwrap();
            assert_eq!((full.done, full.total), (20, 20));
            if let Some(sync) = &mut inbox.sync {
                sync.message_count = 40;
            }
            mail.store.save_mailbox(account, &inbox).unwrap();
            let reported = |mail: &mut Mail, cx: &mut Context<Mail>, done, total| {
                let mailbox = "INBOX".to_owned();
                mail.report_sync(account, SyncEvent::Progress { mailbox, done, total }, cx);
                let progress = mail.accounts[0].progress.clone().unwrap();
                (progress.done, progress.total)
            };
            let taken_up_again = reported(mail, cx, 1, 21);
            let further = reported(mail, cx, 30, 40);
            let new_mail = reported(mail, cx, 1, 1);
            mail.accounts[0].progress = None;
            let restarted = reported(mail, cx, 2, 10);
            let shown = mail.history(account, id, &inbox, None).unwrap();
            left(mail, None);
            let gone = mail.history(account, id, &inbox, None).is_none();
            assert!(gone, "no history is left");
            let last_of_what_was_missing = reported(mail, cx, 9, 10);
            mail.report_sync(account, SyncEvent::Watching, cx);
            let later_mail = reported(mail, cx, 1, 2);
            [
                taken_up_again,
                further,
                new_mail,
                restarted,
                (shown.done, shown.total),
                last_of_what_was_missing,
                later_mail,
            ]
        });
        let part = (30, 40);
        assert_eq!(counts, [(20, 40), part, part, part, part, (40, 40), (1, 2)]);
    }

    #[gpui_kit::test]
    fn an_account_back_online_syncs_while_its_older_mail_arrives(cx: &mut TestAppContext) {
        let (_directory, mail) = open(cx);
        let (states, counted) = mail.update(cx, |mail, cx| {
            let account = crate::demo::seed(mail.store_mut(), 15).unwrap();
            mail.reload(cx);
            let lost = SyncEvent::Retrying {
                after: Duration::from_secs(1),
                error: Error::Network("reset".into()),
            };
            let older = SyncEvent::HistoryProgress {
                mailbox: "INBOX".into(),
                stored: 12_000,
                total: 80_000,
            };
            let states = [lost, SyncEvent::Live, older].map(|event| {
                mail.report_sync(account, event, cx);
                let state = &mail.accounts[0];
                (state.status.clone(), state.failing_since.is_some())
            });
            (states, mail.accounts[0].progress.as_ref().map(SyncProgress::line))
        });
        assert_eq!(
            states,
            [
                (Status::Offline, true),
                (Status::Syncing, false),
                (Status::Syncing, false)
            ]
        );
        assert_eq!(counted.as_deref(), Some("Fetching Inbox · 12,000 of 80,000"));
    }

    #[gpui_kit::test]
    fn a_pop3_inboxs_count_never_goes_back_between_sessions(cx: &mut TestAppContext) {
        let (_directory, mail) = open(cx);
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let account = pop3(silent_account(&server));
        let counts = mail.update(cx, |mail, cx| {
            mail.store.save_account(&account).unwrap();
            mail.reload(cx);
            let mut number = 0;
            let mut stored = |mail: &mut Mail, messages| {
                for _ in 0..messages {
                    number += 1;
                    let listed = engine::Listed {
                        number,
                        uidl: number.to_string(),
                        size: 20,
                    };
                    let raw = b"Subject: Hello\r\n\r\nHello\r\n";
                    mail.store.save_download(account.id, &listed, raw).unwrap();
                }
            };
            let reported = |mail: &mut Mail, cx: &mut Context<Mail>, done, total| {
                let mailbox = "INBOX".to_owned();
                mail.report_sync(account.id, SyncEvent::Progress { mailbox, done, total }, cx);
                let progress = mail.accounts[0].progress.clone().unwrap();
                (progress.done, progress.total)
            };
            stored(mail, 5);
            let first_session = reported(mail, cx, 5, 20);
            stored(mail, 1);
            let second_session = reported(mail, cx, 1, 15);
            let more_arrived = reported(mail, cx, 0, 30);
            stored(mail, 14);
            let last_session = reported(mail, cx, 14, 14);
            mail.report_sync(account.id, SyncEvent::Watching, cx);
            stored(mail, 1);
            let later_mail = reported(mail, cx, 1, 1);
            [
                first_session,
                second_session,
                more_arrived,
                last_session,
                later_mail,
            ]
        });
        assert_eq!(counts, [(5, 20), (6, 20), (6, 20), (20, 20), (21, 21)]);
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

    /// Moves the test clock on `seconds`, one at a time, so every timer due on the way fires.
    fn wait_seconds(cx: &mut TestAppContext, seconds: u64) {
        for _ in 0..seconds {
            cx.executor().advance_clock(Duration::from_secs(1));
            cx.run_until_parked();
        }
    }

    fn checks_over(cx: &mut TestAppContext, seconds: u64) -> usize {
        let before = AGENT_CHECKS.get();
        wait_seconds(cx, seconds);
        AGENT_CHECKS.get() - before
    }

    fn log_call(mail: &Entity<Mail>, cx: &mut TestAppContext) -> u64 {
        mail.update(cx, |mail, _| {
            mail.store_mut()
                .log_agent_call(&mail_store::AgentCall {
                    at: SystemTime::now(),
                    client: Some("claude-code".into()),
                    grant: None,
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
            mail.store().agent_log_end().unwrap()
        })
    }

    #[gpui_kit::test]
    async fn the_agent_watch_checks_every_second_for_five_minutes_after_activity_else_every_ten(
        cx: &mut TestAppContext,
    ) {
        let (_directory, mail) = open(cx);
        cx.run_until_parked();
        let at_rest = checks_over(cx, 60);
        log_call(&mail, cx);
        wait_seconds(cx, 3 * 60);
        log_call(&mail, cx);
        // Seen here: the five minutes count from this check.
        wait_seconds(cx, 1);
        wait_seconds(cx, 4 * 60 + 49);
        let awake = checks_over(cx, 10);
        wait_seconds(cx, 2);
        let asleep = checks_over(cx, 60);
        assert_eq!((at_rest, awake, asleep), (6, 10, 6));
    }

    #[gpui_kit::test]
    async fn a_window_that_opens_or_becomes_active_looks_for_agents_at_once(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (_directory, mail) = open(cx);
        cx.run_until_parked();
        let asked = |cx: &mut TestAppContext| {
            mail.update(cx, |mail, _| {
                crate::agents::ask_for_demo_send(mail.store_mut()).unwrap()
            })
        };
        let shown = |cx: &mut TestAppContext| {
            cx.run_until_parked();
            cx.update(|cx| mail.read(cx).pending_agent_send().map(|(send, _)| send.id))
        };
        mail.update(cx, |mail, cx| {
            crate::demo::seed(mail.store_mut(), 3).unwrap();
            mail.reload(cx);
        });
        let first = asked(cx);
        let unseen = shown(cx);
        let shared = mail.clone();
        let (window, _inbox) = cx
            .update(|cx| {
                gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                    cx.new(|cx| crate::Inbox::new(shared, window, cx))
                })
            })
            .await
            .unwrap();
        let on_opening = shown(cx);
        let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
        visual.deactivate_window();
        mail.update(cx, |mail, cx| mail.reject_agent_send(first, cx))
            .unwrap();
        let second = asked(cx);
        let while_away = shown(cx);
        window
            .update(cx, |_, window, _| window.activate_window())
            .unwrap();
        assert_eq!(
            (unseen, on_opening, while_away, shown(cx)),
            (None, Some(first), None, Some(second))
        );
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

    /// A demo account with a send an agent asks for whose HTML shows a chart inline, with a PDF
    /// attached too if `attached`, seen by the app but its files not read yet.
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
        (directory, mail, send)
    }

    fn listed_files(mail: &Entity<Mail>, cx: &mut TestAppContext) -> Option<Vec<String>> {
        cx.update(|cx| {
            let files = mail.read(cx).pending_agent_files()?;
            Some(files.iter().map(|file| file.name.clone()).collect())
        })
    }

    #[gpui_kit::test]
    async fn an_agent_send_with_only_an_inline_image_lists_it(cx: &mut TestAppContext) {
        let (_directory, mail, _) = asked_with_a_chart(cx, false);
        cx.run_until_parked();
        assert_eq!(listed_files(&mail, cx), Some(vec!["chart.png".into()]));
    }

    #[gpui_kit::test]
    async fn an_agent_sends_files_are_read_off_the_ui_thread_before_it_can_be_approved(
        cx: &mut TestAppContext,
    ) {
        let (_directory, mail, send) = asked_with_a_chart(cx, true);
        let early = mail
            .update(cx, |mail, cx| mail.approve_agent_send(send, cx))
            .is_ok();
        assert_eq!(
            (listed_files(&mail, cx).unwrap_or_default(), early),
            (vec![], false)
        );

        cx.run_until_parked();
        let files = Some(vec!["notes.pdf".to_owned(), "chart.png".to_owned()]);
        assert_eq!(listed_files(&mail, cx), files);

        log_call(&mail, cx);
        let reading = mail.update(cx, |mail, cx| {
            let end = mail.agent_log_end;
            mail.check_agents(cx);
            assert_ne!(mail.agent_log_end, end);
            mail.loading_files.is_some()
        });
        assert_eq!(
            (listed_files(&mail, cx), reading),
            (files, false),
            "another agent call"
        );
        let approved = mail.update(cx, |mail, cx| mail.approve_agent_send(send, cx));
        assert_eq!(approved.map(|_| ()), Ok(()));
    }

    fn protection_lines(mail: &Entity<Mail>, cx: &mut TestAppContext) -> Vec<(SharedString, String)> {
        cx.update(|cx| {
            let protections = mail.read(cx).pending_agent_protection();
            protections.iter().map(Protection::line).collect()
        })
    }

    #[gpui_kit::test]
    async fn an_agent_send_can_be_approved_in_another_language_than_it_was_asked_in(cx: &mut TestAppContext) {
        let (_directory, mail, send) = asked(cx);
        let asked_in = protection_lines(&mail, cx);
        in_the_test_language();
        let shown = protection_lines(&mail, cx);
        let approved = mail.update(cx, |mail, cx| mail.approve_agent_send(send, cx).map(|_| ()));
        assert_eq!(
            (asked_in, shown, approved),
            (
                vec![("Protection".into(), "Not signed, not encrypted".to_owned())],
                vec![(
                    text!("approve.protection"),
                    text!("approve.unprotected").to_string()
                )],
                Ok(())
            )
        );
    }

    #[gpui_kit::test]
    async fn an_agent_sends_protection_lines_are_computed_once_off_the_ui_thread(cx: &mut TestAppContext) {
        let (_directory, mail) = open(cx);
        let send = mail.update(cx, |mail, cx| {
            crate::demo::seed(mail.store_mut(), 3).unwrap();
            mail.reload(cx);
            let send = crate::agents::ask_for_demo_send(mail.store_mut()).unwrap();
            let store = mail.store_mut();
            let asked = store.agent_send(send).unwrap().unwrap();
            let mut draft = store.draft(asked.draft).unwrap().unwrap();
            draft.sign = true;
            store.put_draft(&draft).unwrap();
            mail.check_agents(cx);
            send
        });
        let lines = |cx: &mut TestAppContext| protection_lines(&mail, cx);
        let early = mail.update(cx, |mail, cx| mail.approve_agent_send(send, cx).is_ok());
        assert_eq!((lines(cx), early), (Vec::new(), false));

        cx.run_until_parked();
        let read = vec![("Signed with".into(), "no key".to_owned())];
        assert_eq!(lines(cx), read);

        mail.update(cx, |mail, _| {
            let (_, draft) = mail.pending_agent_send().unwrap();
            let owner = draft.from.clone();
            mail.generate_key(&owner).unwrap();
        });
        log_call(&mail, cx);
        mail.update(cx, Mail::check_agents);
        cx.run_until_parked();
        assert_eq!(lines(cx), read, "read once for the send");

        let stale = mail.update(cx, |mail, cx| mail.approve_agent_send(send, cx).map(|_| ()));
        assert_eq!(stale, Err("its keys changed, check them again".to_owned()));
        assert_ne!(lines(cx), read, "the card shows the key it would sign with");
        let approved = mail.update(cx, |mail, cx| mail.approve_agent_send(send, cx).map(|_| ()));
        assert_eq!(approved, Ok(()));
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
        crate::demo::seed(&mut store, BODIES_PER_BATCH + 10).unwrap();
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
        cx.executor().advance_clock(BATCH_PAUSE);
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
    async fn adding_an_account_again_restarts_its_sync_and_keeps_its_name_and_identities(
        cx: &mut TestAppContext,
    ) {
        let (_directory, mail) = open(cx);
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let account = silent_account(&server);
        let work = Identity {
            name: Some("Ada".into()),
            email: "ada@work.example".into(),
            reply_to: None,
            signature: "Ada, at work".into(),
        };
        let again = Account {
            id: AccountId(8),
            ..account.clone()
        };
        let personal = Account {
            name: Some("Personal".into()),
            ..account.clone()
        };
        mail.update(cx, |mail, cx| {
            mail.save_account(personal, "old".into(), cx).unwrap();
            mail.save_identity(account.id, None, work.clone(), cx).unwrap();
            let edited = Account {
                name: None,
                ..mail.accounts[0].account.clone()
            };
            for (how, saved) in [("edited", edited), ("added again", again)] {
                mail.set_status(account.id, Status::LoginRefused);
                mail.accounts[0].progress = Some(SyncProgress {
                    mailbox: "INBOX".into(),
                    done: 3,
                    total: 9,
                });
                mail.save_account(saved, "new".into(), cx).unwrap();
                let stored = mail.store.accounts().unwrap();
                let ids: Vec<_> = stored.iter().map(|account| account.id).collect();
                assert_eq!((ids, mail.accounts.len()), (vec![account.id], 1), "{how}");
                let state = &mail.accounts[0];
                assert_eq!(
                    (state.status.clone(), state.worker.is_some(), &state.progress),
                    (Status::Syncing, true, &None),
                    "{how}"
                );
                let names = [&state.account.name, &stored[0].name].map(Option::as_deref);
                assert_eq!(names, [Some("Personal"); 2], "{how}");
                assert_eq!(
                    mail.store.identities(account.id).unwrap().all(),
                    [account.identities.default_identity(), work.clone()],
                    "{how}"
                );
            }
            mail.runtime = None;
        });
        drop(server);
    }

    #[gpui_kit::test]
    fn why_an_account_is_not_changed_is_told_in_the_language_in_use_and_logged_in_english(
        cx: &mut TestAppContext,
    ) {
        let (_directory, mail) = open(cx);
        in_the_test_language();
        let gone = AccountId(404);
        let identity = Identity {
            name: None,
            email: "ada@example.org".into(),
            reply_to: None,
            signature: String::new(),
        };
        let refused = mail.update(cx, |mail, cx| {
            [
                mail.rename_account(gone, "Ada", cx),
                mail.save_identity(gone, None, identity, cx),
                mail.set_default_identity(gone, "ada@example.org", cx),
                mail.remove_identity(gone, "ada@example.org", cx),
            ]
        });
        for refused in refused.map(Result::unwrap_err) {
            assert_eq!(refused.to_string(), "The account was removed.");
            assert_eq!(said(refused), text!("accounts.removed").to_string());
        }
        assert!(text!("accounts.removed").starts_with('['));
    }

    #[gpui_kit::test]
    async fn an_accounts_address_cannot_be_changed_to_one_of_its_others(cx: &mut TestAppContext) {
        let (_directory, mail) = open(cx);
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let account = silent_account(&server);
        let work = Identity {
            email: "ada@work.example".into(),
            ..account.identities.default_identity()
        };
        let editing = mail.update(cx, |mail, cx| {
            mail.save_account(account.clone(), "secret".into(), cx).unwrap();
            mail.save_identity(account.id, None, work, cx).unwrap();
            let edited = NewAccount {
                email: "Ada@work.example".into(),
                ..edited(&account, "ada", "secret")
            };
            mail.edit_account(account.id, edited, cx)
        });
        let refused = editing.await.map_err(|error| error.field);
        assert_eq!(refused, Err(AccountField::Email));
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
            let woken = mail.worker(account.id).unwrap().woken();
            (mail.accounts()[0].status.clone(), woken)
        });
        assert_eq!((status, woken), (Status::Syncing, true));
        mail.update(cx, |mail, _| mail.runtime = None);
        drop(server);
    }

    #[gpui_kit::test]
    async fn retrying_a_stopped_sync_reads_the_keyring_off_the_ui_thread(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let (_directory, mail) = open(cx);
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let account = silent_account(&server);
        let pressed = mail.update(cx, |mail, cx| {
            mail.save_account(account.clone(), "secret".into(), cx).unwrap();
            mail.set_status(
                account.id,
                Status::Stopped(Error::Store("disk full".into()).into()),
            );
            mail.profile
                .passwords
                .set(&account.host, &account.username, "secret")
                .unwrap();
            mail.profile.passwords.fail_next(&account.host, &account.username);
            mail.retry_sync(account.id, cx);
            mail.retry_sync(account.id, cx);
            let state = &mail.accounts()[0];
            (state.status.clone(), state.worker.is_some())
        });
        cx.run_until_parked();
        let failed = mail.read_with(cx, |mail, _| {
            let state = &mail.accounts()[0];
            (state.status.clone(), state.worker.is_some())
        });
        mail.update(cx, |mail, cx| {
            mail.check_mail(cx);
            mail.check_mail(cx);
        });
        cx.run_until_parked();
        let started = mail.read_with(cx, |mail, _| {
            let state = &mail.accounts()[0];
            (state.sync_line(), state.worker.is_some())
        });
        assert_eq!(
            (pressed, failed, started),
            (
                (Status::Syncing, true),
                (
                    Status::Stopped(PasswordError::Read("Platform failure: locked".into()).into()),
                    true
                ),
                (Some("Checking for new mail…".to_owned()), true)
            )
        );
        mail.update(cx, |mail, _| mail.runtime = None);
        drop(server);
    }

    #[gpui_kit::test]
    async fn an_account_removed_while_retry_reads_the_keyring_is_not_started(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let (_directory, mail) = open(cx);
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let account = silent_account(&server);
        let removing = mail.update(cx, |mail, cx| {
            mail.save_account(account.clone(), "secret".into(), cx).unwrap();
            mail.set_status(
                account.id,
                Status::Stopped(Error::Store("disk full".into()).into()),
            );
            mail.profile
                .passwords
                .set(&account.host, &account.username, "secret")
                .unwrap();
            mail.retry_sync(account.id, cx);
            mail.remove_account(account.id, cx)
        });
        removing.await;
        cx.run_until_parked();
        assert_eq!(mail.read_with(cx, |mail, _| mail.accounts().len()), 0);
        mail.update(cx, |mail, _| mail.runtime = None);
        drop(server);
    }

    #[gpui_kit::test]
    async fn an_opened_mailbox_is_synced_once_in_a_few_seconds_and_the_inbox_never(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let (_directory, mail) = open(cx);
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let account = silent_account(&server);
        mail.update(cx, |mail, cx| {
            mail.save_account(account.clone(), "secret".into(), cx).unwrap();
        });
        let opened = |cx: &mut TestAppContext, names: &[&str]| {
            mail.update(cx, |mail, cx| {
                for name in names {
                    mail.sync_opened(account.id, name, cx);
                }
                mail.asked(account.id)
            })
        };
        let first = opened(cx, &["Sent", "INBOX"]);
        let soon = opened(cx, &["Sent", "Junk"]);
        cx.executor().advance_clock(OPENED_AGAIN);
        let later = opened(cx, &["Sent"]);
        mail.update(cx, |mail, _| mail.runtime = None);
        drop(server);
        assert_eq!(
            [first, soon, later],
            ["Sent", "Junk", "Sent"].map(|name| vec![Wake::Mailbox(name.into())])
        );
    }

    #[gpui_kit::test]
    async fn checking_for_mail_asks_every_account_for_everything(cx: &mut TestAppContext) {
        let (_directory, mail) = open(cx);
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let accounts = [(7, "ada"), (8, "bob"), (9, "eve")].map(|(id, username)| Account {
            id: AccountId(id),
            username: username.into(),
            ..silent_account(&server)
        });
        let checked = mail.update(cx, |mail, cx| {
            for account in &accounts {
                mail.save_account(account.clone(), "secret".into(), cx).unwrap();
            }
            mail.set_status(AccountId(7), Status::UpToDate);
            mail.set_status(AccountId(8), Status::Offline);
            mail.set_status(AccountId(9), Status::LoginRefused);
            mail.check_mail(cx);
            let checked = mail.accounts().iter();
            checked
                .map(|state| (state.sync_line(), mail.asked(state.account.id)))
                .collect::<Vec<_>>()
        });
        mail.update(cx, |mail, _| mail.runtime = None);
        drop(server);
        let checking = (Some("Checking for new mail…".to_owned()), vec![Wake::Everything]);
        assert_eq!(checked, [checking.clone(), checking, (None, Vec::new())]);
    }

    #[gpui_kit::test]
    async fn a_check_shows_again_once_the_sync_gets_to_it(cx: &mut TestAppContext) {
        let (_directory, mail) = open(cx);
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let account = silent_account(&server);
        let lines = mail.update(cx, |mail, cx| {
            mail.save_account(account.clone(), "secret".into(), cx).unwrap();
            mail.check_mail(cx);
            mail.report_sync(account.id, SyncEvent::Watching, cx);
            let earlier_pass = mail.accounts()[0].sync_line();
            mail.receive(vec![Report::Checking(account.id)], cx);
            let its_own = mail.accounts()[0].sync_line();
            mail.report_sync(account.id, SyncEvent::Watching, cx);
            [earlier_pass, its_own, mail.accounts()[0].sync_line()]
        });
        mail.update(cx, |mail, _| mail.runtime = None);
        drop(server);
        assert_eq!(lines, [None, Some("Checking for new mail…".to_owned()), None]);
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
                Status::Stopped(PasswordError::Read("Platform failure: locked".into()).into()),
                Err(failed.clone()),
                Err(failed.into())
            )
        );
        drop(server);
    }

    fn exposed(secret: Option<Secret>) -> Option<String> {
        secret.map(|secret| secret.expose().to_owned())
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
                exposed(passwords.get(&account.host, "ada").unwrap()),
                exposed(passwords.get(&account.host, "grace").unwrap()),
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
                Err(text!("login.password_refused").into()),
                Some("secret".into()),
                None,
                true
            )
        );
    }

    #[gpui_kit::test]
    async fn a_cancelled_edit_ends_its_account_check_and_keeps_the_password(cx: &mut TestAppContext) {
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
            // Its worker goes, so the check's is the one connection to the server.
            mail.stop(account.id);
            mail.runtime = None;
            server.set_nonblocking(true).unwrap();
            while server.accept().is_ok() {}
            server.set_nonblocking(false).unwrap();
            mail.edit_account(account.id, edited(&account, "ada", "new"), cx)
        });
        let (mut checking, _) = server.accept().unwrap();
        drop(editing);
        cx.run_until_parked();
        checking.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let ended = std::io::Read::read_to_end(&mut checking, &mut Vec::new()).map_err(|error| error.kind());
        let kept = mail.update(cx, |mail, _| {
            mail.runtime = None;
            exposed(mail.profile.passwords.get(&account.host, "ada").unwrap())
        });
        drop(server);
        assert!(ended.is_ok(), "the check still waits for the server: {ended:?}");
        assert_eq!(kept, Some("secret".into()));
    }

    #[gpui_kit::test]
    async fn an_account_removed_while_its_edit_is_checked_stays_removed(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let (_directory, mail) = open(cx);
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let account = silent_account(&server);
        let (editing, removing) = mail.update(cx, |mail, cx| {
            mail.save_account(account.clone(), "secret".into(), cx).unwrap();
            mail.fake_imap = Some(engine::testing::FakeServer::new("ada", "new"));
            let editing = mail.edit_account(account.id, edited(&account, "ada", "new"), cx);
            (editing, mail.remove_account(account.id, cx))
        });
        removing.await;
        let edited = editing.await.map_err(|error| error.message);
        let (accounts, kept) = mail.update(cx, |mail, _| {
            mail.runtime = None;
            let kept = mail.profile.passwords.get(&account.host, "ada").unwrap();
            (mail.accounts().len(), exposed(kept))
        });
        drop(server);
        assert_eq!(edited, Err(said(NotKept::Removed)));
        assert_eq!((accounts, kept), (0, None));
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
        let (moved, seen_after_the_move) = crate::fake_smtp::serve(crate::fake_smtp::SIGNED_IN);
        let (refuses, _) = crate::fake_smtp::serve("535 5.7.8 not for sending");
        let submitting_to = |port| NewAccount {
            smtp: Some(SmtpServer { port, ..office365() }),
            ..edited(&account, "ada", "secret")
        };
        let mut sessions = Vec::new();
        let mut signed_in = |seen: &std::sync::mpsc::Receiver<String>| {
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
        signed_in(&seen);
        let id = cx.update(|cx| mail.read(cx).accounts()[0].account.id);
        let editing = mail.update(cx, |mail, cx| mail.edit_account(id, submitting_to(moved), cx));
        editing.await.unwrap();
        signed_in(&seen_after_the_move);
        let testing = mail.update(cx, |mail, cx| mail.test_account(id, cx));
        testing.await.unwrap();
        signed_in(&seen_after_the_move);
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
                moved
            )
        );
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
                (Ok(Some("refresh-2".into())), vec![Some(Provider::Google)]),
                Some("refresh-1".to_owned())
            )
        );
    }

    #[gpui_kit::test]
    async fn a_revoked_oauth_grant_stops_syncing_until_the_user_signs_in_again(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let refused = || (400, r#"{"error":"invalid_grant"}"#.into());
        let endpoint = TokenEndpoint::start(vec![refused(), refused()]);
        let (_directory, mail) = open_signing_in_at(cx, &endpoint);
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let (id, testing) = mail.update(cx, |mail, cx| {
            let id = crate::demo::seed(mail.store_mut(), 3).unwrap();
            let account = Account {
                id,
                oauth: Some(Provider::Google),
                ..silent_account(&server)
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
        let (line, kept) = mail.update(cx, |mail, cx| {
            mail.receive(vec![Report::Stopped(id, Status::LoginRefused)], cx);
            mail.runtime = None;
            let kept = !mail.store.mailboxes(id).unwrap().is_empty();
            (mail.accounts()[0].status_line(), kept)
        });
        drop(server);
        assert_eq!(
            (tested, line, kept),
            (
                Err("Google refused the sign-in. Sign in again.".to_owned()),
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
                (Ok(Some("refresh-1".into())), Some(Provider::Google))
            )
        );
    }

    fn edited(account: &Account, username: &str, password: &str) -> NewAccount {
        NewAccount {
            email: "ada@example.org".into(),
            password: password.into(),
            host: account.host.clone(),
            port: account.port,
            protocol: account.protocol,
            tls: account.tls,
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

    fn pop3(account: Account) -> Account {
        Account {
            protocol: Protocol::Pop3 {
                delete_after_days: Some(7),
            },
            ..account
        }
    }

    #[test]
    fn trouble_at_sign_in_names_what_to_check() {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let account = Account {
            host: "pop.example.org".into(),
            port: 995,
            ..pop3(silent_account(&server))
        };
        let explained = [
            Error::Auth("no such user or wrong password".into()),
            Error::Network("connection refused".into()),
            Error::Busy {
                reason: "[IN-USE] locked".into(),
                wait: None,
            },
        ]
        .map(|error| explain(&error, &account));
        let over_imap = Account {
            protocol: Protocol::Imap,
            ..account
        };
        let imap_refusal = explain(&Error::Auth("NO [AUTHENTICATIONFAILED]".into()), &over_imap);
        let unexpected = explain(&Error::Store("odd".into()), &over_imap).to_string();
        let said = |field, message: &str, detail: &str| AccountError {
            field,
            message: message.into(),
            detail: Some(detail.into()),
        };
        assert_eq!(
            explained,
            [
                said(
                    AccountField::Password,
                    "The server refused the login. Check the username and app password.",
                    "no such user or wrong password"
                ),
                said(
                    AccountField::ImapHost,
                    "Can't reach pop.example.org:995. Check the server and port.",
                    "connection refused"
                ),
                said(
                    AccountField::Form,
                    "The mailbox at pop.example.org is in use. Close other mail apps that read it, or try \
                     again in a few minutes.",
                    "[IN-USE] locked"
                ),
            ]
        );
        assert_eq!(
            imap_refusal,
            AccountError::new(AccountField::Password, text!("login.password_refused"))
        );
        assert!(
            unexpected.contains("Merle") && !unexpected.contains(concat!("rust", "-mail")),
            "{unexpected}"
        );
    }

    #[gpui_kit::test]
    async fn pop3_setup_saves_the_account_with_its_password_and_refuses_it_over_imap_too(
        cx: &mut TestAppContext,
    ) {
        cx.executor().allow_parking();
        let (_directory, mail) = open(cx);
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let account = silent_account(&server);
        let (takes, _seen) = crate::fake_smtp::serve(crate::fake_smtp::SIGNED_IN);
        let over_imap = NewAccount {
            smtp: Some(SmtpServer {
                port: takes,
                ..office365()
            }),
            ..edited(&account, "ada", "secret")
        };
        let over_pop3 = NewAccount {
            protocol: Protocol::Pop3 {
                delete_after_days: None,
            },
            tls: TlsMode::StartTls,
            ..over_imap.clone()
        };
        let adding = mail.update(cx, |mail, cx| {
            mail.fake_imap = Some(FakeServer::new("ada", "secret"));
            mail.add_account(over_pop3, cx)
        });
        adding.await.unwrap();
        let again = mail.update(cx, |mail, cx| mail.add_account(over_imap, cx));
        let refused = again.await.map_err(|error| error.message);
        let (saved, password) = mail.update(cx, |mail, _| {
            mail.runtime = None;
            let saved = mail.store.accounts().unwrap();
            let password = exposed(mail.profile.passwords.get(&account.host, "ada").unwrap());
            (saved, password)
        });
        drop(server);
        assert_eq!(
            (
                saved.iter().map(|a| (a.protocol, a.tls)).collect::<Vec<_>>(),
                password.as_deref(),
                refused
            ),
            (
                vec![(
                    Protocol::Pop3 {
                        delete_after_days: None
                    },
                    TlsMode::StartTls
                )],
                Some("secret"),
                Err("This account is already here over POP3. Remove it first to use IMAP.".to_owned())
            )
        );
    }

    #[gpui_kit::test]
    async fn pop3_setup_edited_to_another_login_keeps_the_mail_and_forgets_only_another_users_uidls(
        cx: &mut TestAppContext,
    ) {
        let (_directory, mail) = open(cx);
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let account = pop3(silent_account(&server));
        let (protocol, kept, known) = mail.update(cx, |mail, cx| {
            mail.save_account(account.clone(), "secret".into(), cx).unwrap();
            let listed = engine::Listed {
                number: 1,
                uidl: "first".into(),
                size: 20,
            };
            mail.store
                .save_download(account.id, &listed, b"Subject: Kept\r\n\r\nHi\r\n")
                .unwrap();
            let renamed = Account {
                host: "localhost".into(),
                ..account.clone()
            };
            let moved = Account {
                username: "grace".into(),
                ..renamed.clone()
            };
            let known = [renamed, moved].map(|edited| {
                mail.save_account(edited, "new".into(), cx).unwrap();
                mail.store.downloads(account.id).unwrap().len()
            });
            let mailboxes = mail.store.mailboxes(account.id).unwrap();
            let kept: usize = mailboxes
                .iter()
                .map(|(id, _)| mail.store.uids(*id).unwrap().len())
                .sum();
            mail.runtime = None;
            (mail.store.accounts().unwrap()[0].protocol, kept, known)
        });
        drop(server);
        assert_eq!((protocol, kept, known), (account.protocol, 1, [1, 0]));
    }

    const CONTACTS: &str = r#"<multistatus xmlns="DAV:" xmlns:C="urn:ietf:params:xml:ns:carddav"><response>
        <href>/book/</href><propstat><prop><resourcetype><collection/><C:addressbook/></resourcetype></prop>
        <status>HTTP/1.1 200 OK</status></propstat></response></multistatus>"#;

    /// Waits, in real time, for the contacts sync of `account` to be over.
    fn contacts_synced(mail: &Entity<Mail>, account: AccountId, cx: &mut TestAppContext) {
        for _ in 0..500 {
            cx.run_until_parked();
            if !cx.update(|cx| mail.read(cx).contacts_sync().running(account)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("the contacts sync never ended");
    }

    #[gpui_kit::test]
    async fn a_new_password_starts_the_contacts_sync_that_the_one_before_stopped(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let account = silent_account(&server);
        let id = account.id;
        for while_running in [false, true] {
            let (_directory, mail) = open(cx);
            let mut refused = false;
            let contacts =
                fixture::HttpServer::answering(move |_, _| match std::mem::replace(&mut refused, true) {
                    false => (401, Vec::new()),
                    true => (207, CONTACTS.into()),
                });
            let book = format!("{}/book/", contacts.base());
            mail.update(cx, |mail, cx| {
                mail.profile
                    .passwords
                    .set(&account.host, "ada", "secret")
                    .unwrap();
                mail.save_account(account.clone(), "secret".into(), cx).unwrap();
                mail.store.set_contacts_server(id, Some(&book)).unwrap();
                mail.sync_contacts(cx);
            });
            if !while_running {
                contacts_synced(&mail, id, cx);
                let failed = cx.update(|cx| mail.read(cx).contacts_sync().failed(id).cloned());
                assert_eq!(failed, Some(mail_service::contacts::Error::SignIn));
            }
            mail.update(cx, |mail, cx| {
                mail.save_account(account.clone(), "secret".into(), cx).unwrap();
                assert!(mail.contacts_sync().running(id), "while running: {while_running}");
            });
            contacts_synced(&mail, id, cx);
            mail.update(cx, |mail, _| {
                let sync = mail.contacts_sync();
                assert_eq!(sync.failed(id), None, "while running: {while_running}");
                assert!(sync.synced_at(id).is_some(), "while running: {while_running}");
                mail.runtime = None;
            });
        }
        drop(server);
    }

    #[gpui_kit::test]
    async fn the_contacts_server_of_before_is_asked_nothing_with_a_new_login(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let account = silent_account(&server);
        let elsewhere = Account {
            host: "localhost".into(),
            ..account.clone()
        };
        let oauth = Account {
            oauth: Some(Provider::Google),
            ..account.clone()
        };
        for (how, before, after) in [
            ("another host", account.clone(), elsewhere.clone()),
            ("another host over POP3", pop3(account.clone()), pop3(elsewhere)),
            ("OAuth", account, oauth),
        ] {
            let (_directory, mail) = open(cx);
            let contacts = fixture::HttpServer::start(vec![("/book/".into(), 207, CONTACTS.into())]);
            let id = before.id;
            let book = format!("{}/book/", contacts.base());
            mail.update(cx, |mail, cx| {
                let passwords = &mail.profile.passwords;
                for host in [&before.host, &after.host] {
                    passwords.set(host, "ada", "secret").unwrap();
                }
                mail.save_account(before, "secret".into(), cx).unwrap();
                mail.store.set_contacts_server(id, Some(&book)).unwrap();
                mail.sync_contacts(cx);
            });
            contacts_synced(&mail, id, cx);
            let asked = contacts.requested();
            assert!(!asked.is_empty(), "{how}: the sync was on");

            let kept = mail.update(cx, |mail, cx| {
                mail.save_account(after, "secret".into(), cx).unwrap();
                mail.sync_contacts(cx);
                mail.sync_contacts_of(id, cx);
                mail.store.contacts_server(id).unwrap()
            });
            contacts_synced(&mail, id, cx);
            assert_eq!((kept, contacts.requested()), (None, asked), "{how}");
            mail.update(cx, |mail, _| mail.runtime = None);
        }
        drop(server);
    }

    #[gpui_kit::test]
    async fn a_contacts_server_found_with_the_login_of_before_is_not_kept(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let (_directory, mail) = open(cx);
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let account = silent_account(&server);
        let contacts = fixture::HttpServer::start(vec![("/book/".into(), 207, CONTACTS.into())]);
        let starting = mail.update(cx, |mail, cx| {
            let passwords = &mail.profile.passwords;
            passwords.set(&account.host, "ada", "secret").unwrap();
            mail.save_account(account.clone(), "secret".into(), cx).unwrap();
            let starting = mail.start_contacts_sync(account.id, format!("{}/book/", contacts.base()), cx);
            let moved = Account {
                host: "localhost".into(),
                ..account.clone()
            };
            mail.save_account(moved, "new".into(), cx).unwrap();
            starting
        });
        assert_eq!(starting.await, Err(mail_service::contacts::Error::SignIn));
        let kept = mail.update(cx, |mail, _| {
            mail.runtime = None;
            mail.store.contacts_server(account.id).unwrap()
        });
        drop(server);
        assert_eq!((kept, contacts.requested().is_empty()), (None, false));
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
    async fn a_body_over_the_size_limit_waits_for_the_user_or_a_new_limit(cx: &mut TestAppContext) {
        let (_directory, mail) = open(cx);
        mail.update(cx, |mail, cx| {
            let account = online_account(mail);
            mail.report_body(account, MessageId(997), Err(Error::TooLarge), cx);
            assert_eq!(mail.body(account, MessageId(997)), BodyState::TooLarge);
            mail.change_settings(|settings| settings.max_body = u64::MAX, cx)
                .unwrap();
            assert_ne!(mail.body(account, MessageId(997)), BodyState::TooLarge);
        });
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
                    settings.agents.set_access(account, engine::AgentAccess::Read);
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
    async fn an_account_added_while_agent_access_is_on_is_closed_in_the_settings_at_once(
        cx: &mut TestAppContext,
    ) {
        let (_directory, mail) = open(cx);
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let added = silent_account(&server);
        let shown = mail.update(cx, |mail, cx| {
            let account = online_account(mail);
            mail.change_settings(
                |settings| {
                    settings.agents.enabled = true;
                    settings.agents.set_access(account, engine::AgentAccess::Read);
                },
                cx,
            )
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
            mail.icon_number()
        });
        let newsletters = crate::demo::NEWSLETTERS.len();
        assert_eq!(unread, Some(newsletters + 1));
    }

    #[gpui_kit::test]
    async fn a_refused_change_each_mailbox_that_does_not_sync_and_each_too_large_message_are_announced_once(
        cx: &mut TestAppContext,
    ) {
        let (_directory, mail) = open(cx);
        let heard = problems(&mail, cx);
        let to_trash = Action::Move {
            messages: messages(1),
            to: "Trash".into(),
        };
        let error = Error::Protocol("NO [OVERQUOTA] mailbox is full".into());
        let refused = SyncEvent::Refused {
            action: to_trash,
            error,
        };
        let failed = || SyncEvent::Failed {
            mailbox: "Archive".into(),
            error: Error::Protocol("NO no such mailbox".into()),
        };
        let too_large = || SyncEvent::TooLarge {
            uidl: "big".into(),
            size: 70_000_000,
        };
        mail.update(cx, |mail, cx| {
            let account = online_account(mail);
            let events = [refused, failed(), failed(), too_large(), too_large()];
            let reports = events.map(|event| Report::Sync(account, event));
            mail.receive(reports.into(), cx);
        });
        assert_eq!(
            heard.take(),
            [
                "Couldn't move 1 message to Trash: mailbox is over quota",
                "Couldn't sync Archive for demo1@example.org: protocol error: NO no such mailbox",
                "A message of 70.0 MB for demo1@example.org is too large to download, so it stays on the server.",
            ]
        );
    }

    /// Every problem `mail` announces from now on.
    fn problems(mail: &Entity<Mail>, cx: &mut TestAppContext) -> Rc<RefCell<Vec<String>>> {
        let heard = Rc::new(RefCell::new(Vec::new()));
        cx.update(|cx| {
            let heard = heard.clone();
            cx.subscribe(mail, move |_, event: &MailEvent, _| {
                if let MailEvent::Problem(problem) = event {
                    heard.borrow_mut().push(problem.clone());
                }
            })
            .detach();
        });
        heard
    }

    fn messages(count: u32) -> Messages {
        Messages {
            mailbox: "INBOX".into(),
            uid_validity: engine::UidValidity::new(1).unwrap(),
            uids: (1..=count).map(|uid| engine::Uid::new(uid).unwrap()).collect(),
        }
    }

    #[gpui_kit::test]
    async fn a_refused_flag_change_says_what_it_would_have_done(cx: &mut TestAppContext) {
        let (_directory, mail) = open(cx);
        let heard = problems(&mail, cx);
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
        let refused =
            [flag(StoreMode::Remove, seen), flag(StoreMode::Add, flagged)].map(|action| SyncEvent::Refused {
                action,
                error: Error::Protocol("NO".into()),
            });
        mail.update(cx, |mail, cx| {
            let account = online_account(mail);
            let reports = refused.map(|event| Report::Sync(account, event));
            mail.receive(reports.into(), cx);
        });
        assert_eq!(
            heard.take(),
            [
                "Couldn't mark 2 messages as unread: the server refused",
                "Couldn't star 2 messages: the server refused",
            ]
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
            mail.sent_or_not(
                account,
                draft.id,
                crate::reasons::tests::refused_by_the_server(),
                cx,
            );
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
            let draft = with_an_image(local_draft(account, "demo1@example.org", Vec::new()));
            mail.keep_draft(&draft).unwrap();
            account
        });
        cx.update(|_| drop(mail));
        cx.run_until_parked();
        let restarted = cx
            .update(|cx| Mail::open(Profile::scratch(directory.path()), cx))
            .unwrap();
        cx.run_until_parked();
        let queued = restarted.update(cx, |mail, _| {
            let queued = mail.store.next_action(account).unwrap()?;
            let Action::AppendDraft { draft, message, .. } = queued.action else {
                return None;
            };
            let message = String::from_utf8_lossy(&message).into_owned();
            Some((draft, message.contains("Content-ID: <logo@x>")))
        });
        assert_eq!(queued, Some((41, true)));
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
        let session = async || {
            let mut imap = server.session();
            imap.login("demo1@example.org", "secret").await.unwrap();
            imap
        };
        let replay = |mail: &mut Mail, account| {
            runtime().block_on(async {
                engine::replay(&mut session().await, &mut mail.store, account).await;
            });
        };
        let sync = |mail: &mut Mail, account| {
            let synced = runtime().block_on(async {
                engine::sync_account(&mut session().await, &mut mail.store, account, |_| {}).await
            });
            synced.unwrap();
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
    async fn an_unreadable_attachment_is_logged_without_its_name(cx: &mut TestAppContext) {
        let profile = tempfile::tempdir().unwrap();
        mail_service::diagnostics::start("merle", profile.path());
        let (_directory, mail) = open(cx);
        mail.update(cx, |mail, cx| {
            let account = crate::demo::seed(mail.store_mut(), 0).unwrap();
            mail.reload(cx);
            let gone = engine::AttachedFile {
                path: profile.path().join("gone").display().to_string(),
                name: "payslip-ravi.pdf".into(),
                size: 8,
                kept: None,
            };
            let draft = local_draft(account, "demo1@example.org", vec![gone]);
            mail.keep_draft(&draft).unwrap();
            mail.save_draft_to_server(draft, cx);
        });
        cx.run_until_parked();
        let log = std::fs::read_to_string(profile.path().join("logs/merle.log")).unwrap();
        assert!(
            log.contains("wasn't saved to the server") && !log.contains("payslip"),
            "{log}"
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
    async fn a_new_key_stays_in_use_when_the_one_it_replaced_is_extended(cx: &mut TestAppContext) {
        use mail_pgp::testing::{Subkey, TestKey};
        let ada = Address {
            name: None,
            email: "ada@example.org".into(),
        };
        for generated in [true, false] {
            let (_directory, mail) = open(cx);
            let (old, new, extending) = mail.update(cx, |mail, cx| {
                let old = TestKey::new(&[&ada.email])
                    .bind(Subkey::Encryption, 1, Some(10))
                    .save(&mut Keys(&mut mail.store))
                    .fingerprint();
                let new = match generated {
                    true => mail.generate_key(&ada).unwrap(),
                    false => TestKey::new(&[&ada.email]).save(&mut Keys(&mut mail.store)),
                };
                let extending = mail.set_key_expiry(old.clone(), None, cx);
                (old, new.fingerprint(), extending)
            });
            extending.await.unwrap();
            let keys = mail.update(cx, |mail, _| mail.public_keys()).unwrap();
            let now = SystemTime::now();
            let used = [mail_pgp::own_signing_key, mail_pgp::own_encryption_key]
                .map(|used| used(&keys, &ada.email, now).map(PublicKey::fingerprint));
            let usable = keys
                .iter()
                .any(|key| key.fingerprint() == old && key.encrypts_for(&ada.email, now));
            assert_eq!(
                (used, usable),
                ([Some(new.clone()), Some(new)], true),
                "generated: {generated}"
            );
        }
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
