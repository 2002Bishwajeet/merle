//! What the phone apps call: Merle's engine and store as plain records and one object, which UniFFI
//! turns into Swift and Kotlin (ADR-0005). Every call blocks, so the apps make them off their main
//! thread.

mod about;
mod accounts;
mod actions;
mod attachments;
mod check;
mod compose;
mod filing;
mod heard;
mod identities;
mod invitation;
mod keys;
mod notices;
mod own_keys;
mod paper;
mod protection;
mod reader;
mod rich;
mod rules;
#[cfg(feature = "sample")]
mod sample;
mod search;
mod sending;
mod servers;
mod session;
mod settings;
mod shared;
mod sync;
mod tabs;
mod templates;
#[cfg(all(test, feature = "sample"))]
mod testing;
mod their_keys;
mod unsubscribe;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::SystemTime;

use engine::{Account, AccountId, Address, Category, Mailbox, MailboxId, MailboxRole, ThreadId};
use filing::Allowed;
use mail_service::avatar;
use mail_store::{Key, Store, ThreadRow};
use zeroize::Zeroizing;

use crate::shared::Shared;

pub use about::{IncludedCode, included_code, report_details, source_link, third_party_notices};
pub use accounts::{AccountDetails, AccountRemoval};
pub use actions::{Chosen, ListAction, Undoable};
pub use attachments::{AttachedFile, FileDownload, FileKind};
pub use check::Checked;
pub use compose::{
    AnswerKind, Answered, Draft, DraftFields, DraftFile, DraftNote, DraftState, Recipient, RecipientKey,
    Suggestion, TypedPeople, Writing, typed_people,
};
pub use engine::{Accent, Appearance, Density, Matches, NotifyMail, NotifyShows, Operator, SenderPhotos};
pub use filing::{SnoozeTime, SnoozedThread, snooze_times};
pub use identities::SendingIdentity;
pub use invitation::{Invitation, InvitationAnswer, MeetingTime};
pub use notices::{MailNotice, NoticeEmail};
pub use own_keys::{KeyBackup, KeyDeletion, OwnKeyDetails, OwnKeyRow, OwnKeyState, OwnKeyStep};
pub use protection::{Fact, FactKind, KeyState, Protection, SenderKey, TrustTone};
pub use reader::{Body, Conversation, KeyDecision, MessageSummary, OpenedMessage, RemoteImages};
pub use rich::{Look, Mark, RichText, TextEdit, after_return, is_list, link_address, toggle_list};
pub use rules::{InboxRule, ListedRule, RuleCondition, RuleDeed, RulePart, RulesRun};
pub use search::{FoundEmail, FoundPlace, MailSearch, SearchResults};
pub use sending::{Leaving, ScheduledGroup};
pub use servers::{
    FormError, FoundServers, ServerForm, check_email, check_form, check_password, find_servers, server_form,
};
pub use session::{SyncNews, SyncWatcher, Syncing};
pub use settings::{
    AccountNotices, EncryptionSettings, Looks, NoticeSettings, ReadingSettings, undo_choices,
};
pub use sync::Servers;
pub use tabs::{MailRule, TabSettings};
pub use templates::{MessageTemplate, put_template};
pub use their_keys::{
    KeyToCompare, KeyToImport, NamedAddress, OtherKey, TheirKey, TheirKeyRow, TheirKeyState,
};
pub use unsubscribe::{UnsubscribeOffer, UnsubscribeWay};

uniffi::setup_scaffolding!("merle");

/// The most threads one page holds.
const LARGEST_PAGE: u32 = 200;

/// What went wrong. The apps get its words, as a sentence to show.
#[derive(Debug, thiserror::Error, uniffi::Error)]
#[uniffi(flat_error)]
pub enum MailError {
    /// The key doesn't open this store.
    #[error("The key on this phone doesn't open this mail store.")]
    WrongKey,
    #[error("The key on this phone has {length} bytes instead of 32.")]
    KeyLength { length: u64 },
    #[error("The mail store failed: {reason}.")]
    Store { reason: String },
    /// The email or conversation is no longer where the app last saw it.
    #[error("This email isn't here anymore.")]
    Gone,
    #[error("They sent a different key since. Compare the new one.")]
    KeyChanged,
    #[error("This phone no longer has the password of {email}.")]
    NoPassword { email: String },
    #[error("Microsoft wants its own sign-in page, which Merle can't open on a phone yet.")]
    NeedsBrowser,
    #[error("{host} refused this password. Make a new app password at your provider and type it here.")]
    SignInRefused { host: String },
    #[error("This phone is offline. Connect it and try again.")]
    Offline,
    #[error("Can't reach {host}:{port}. Check the server and port.")]
    Unreachable { host: String, port: u16 },
    #[error(
        "{host} can't prove who it is, so Merle didn't send it your password. Check the server's name, or ask your provider about its certificate."
    )]
    Untrusted { host: String },
    #[error("{host} couldn't do that: {reason}.")]
    Server { host: String, reason: String },
    #[error("This email is too large to download on a phone.")]
    TooLarge,
    #[error("Open this email once it has downloaded to answer it.")]
    NotHereYet,
    /// The message being written isn't ready to go: a sentence saying what to do.
    #[error("{why}")]
    CannotSend { why: String },
    #[error("{why}")]
    CannotEdit { why: String },
    #[error("This message is on its way, so it can't be changed anymore.")]
    BeingSent,
    #[error("Merle can't read {name}. Pick it again.")]
    FileUnreadable { name: String },
    #[error("A message can't carry more than {megabytes} MB of files. Send a link to this one instead.")]
    FilesTooLarge { megabytes: u64 },
    #[error("The file couldn't be saved: {why}.")]
    FileNotSaved { why: String },
    /// What was asked for doesn't apply, or didn't work: a sentence saying why.
    #[error("{why}")]
    CannotDo { why: String },
}

impl From<mail_store::Error> for MailError {
    fn from(error: mail_store::Error) -> Self {
        match error {
            mail_store::Error::WrongKey => Self::WrongKey,
            mail_store::Error::Tab(refused) => Self::CannotDo {
                why: refused.to_string(),
            },
            mail_store::Error::Rule(refused) => Self::CannotDo {
                why: refused.to_string(),
            },
            other => Self::Store {
                reason: other.to_string(),
            },
        }
    }
}

/// In the order the mailboxes are listed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, uniffi::Enum)]
pub enum FolderRole {
    Inbox,
    Sent,
    Drafts,
    Archive,
    Junk,
    Trash,
    Other,
}

impl From<Option<MailboxRole>> for FolderRole {
    fn from(role: Option<MailboxRole>) -> Self {
        match role {
            Some(MailboxRole::Inbox) => Self::Inbox,
            Some(MailboxRole::Sent) => Self::Sent,
            Some(MailboxRole::Drafts) => Self::Drafts,
            Some(MailboxRole::Trash) => Self::Trash,
            Some(MailboxRole::Archive) => Self::Archive,
            Some(MailboxRole::Junk) => Self::Junk,
            None => Self::Other,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Folder {
    pub id: u64,
    pub account: u64,
    pub name: String,
    pub role: FolderRole,
    /// How many of its messages are unread.
    pub unread: u64,
    /// When it was last in step with the server.
    pub updated: Option<SystemTime>,
    pub can_archive: bool,
    /// Trash itself can't: deleting for good asks first.
    pub can_trash: bool,
    pub can_snooze: bool,
    pub can_move: bool,
    pub can_junk: bool,
    pub can_unjunk: bool,
    /// How many of its conversations are snoozed.
    pub snoozed: u64,
}

/// An account whose mail is on this phone.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct MailAccount {
    pub id: u64,
    /// Who it sends as.
    pub person: Person,
}

/// A tab over the Inbox.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct InboxTab {
    pub id: String,
    pub name: String,
}

/// A conversation's place in a list. The apps put the day headings between them, in their own calendar.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Listed {
    pub id: u64,
    pub folder: u64,
    pub date: Option<SystemTime>,
}

/// Someone an email is from or to, as a row and the reader show them.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Person {
    /// Their name, or their address when they gave none.
    pub name: String,
    pub email: String,
    pub initial: String,
    /// Which of the four avatar colours is theirs, from 0.
    pub tint: u8,
}

impl Person {
    pub(crate) fn of(address: Option<&Address>) -> Self {
        let name = address.map_or_else(|| "(no sender)".to_owned(), shown);
        let email = address.map_or_default(|address| address.email.clone());
        Self {
            initial: avatar::initial(&name),
            tint: avatar::tint(&email),
            name,
            email,
        }
    }
}

/// A conversation as one folder lists it: its newest message there, and what its messages there are.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ThreadSummary {
    pub id: u64,
    /// Who the newest message is from; in Sent and Drafts, who it is to.
    pub person: Person,
    pub subject: Option<String>,
    pub date: Option<SystemTime>,
    /// The start of its text; empty when it is encrypted.
    pub snippet: String,
    pub encrypted: bool,
    /// Messages of the conversation in the folder.
    pub messages: u64,
    pub unread: bool,
    pub starred: bool,
}

/// The encrypted mail on this phone.
#[derive(uniffi::Object)]
pub struct MailStore {
    store: Mutex<Store>,
    /// Where it is, for the connections a sync opens beside it.
    place: (PathBuf, Key),
    shared: Arc<Shared>,
}

#[uniffi::export]
impl MailStore {
    /// Opens the store at `path`, or makes an empty one there, encrypted with the 32 bytes of `key`. The
    /// app keeps the key in the iOS Keychain or under the Android Keystore, never in a plain file.
    #[uniffi::constructor]
    pub fn open(path: &str, key: Vec<u8>) -> Result<Self, MailError> {
        let key = Zeroizing::new(key);
        let bytes = <[u8; 32]>::try_from(key.as_slice()).map(Zeroizing::new);
        let bytes = bytes.map_err(|_| MailError::KeyLength {
            length: u64::try_from(key.len()).unwrap_or(u64::MAX),
        })?;
        let place = (PathBuf::from(path), Key::from_bytes(*bytes));
        let mut store = Store::open(&place.0, &place.1)?;
        // No undo is on offer yet. What can't be deleted now is at the next start.
        store.forget_trashed_drafts().ok();
        Ok(Self {
            store: Mutex::new(store),
            shared: Shared::of(&place.0),
            place,
        })
    }

    pub fn accounts(&self) -> Result<Vec<MailAccount>, MailError> {
        let accounts = self.lock().accounts()?;
        let account = |account: Account| {
            let identity = account.identities.default_identity();
            let address = Address {
                name: identity.name,
                email: identity.email,
            };
            MailAccount {
                id: account.id.0,
                person: Person::of(Some(&address)),
            }
        };
        Ok(accounts.into_iter().map(account).collect())
    }

    /// The folders of every account, each account's in the desktop's order: the user's own come last.
    pub fn folders(&self) -> Result<Vec<Folder>, MailError> {
        let store = self.lock();
        let snoozed = store.snoozed_counts()?;
        let mut folders = Vec::new();
        for account in store.accounts()? {
            let first = folders.len();
            for (id, mailbox, unread) in store.mailboxes_with_unread(account.id)? {
                let allowed = Allowed::in_folder(&mailbox);
                folders.push(Folder {
                    id: id.0,
                    account: account.id.0,
                    role: FolderRole::from(mailbox.purpose()),
                    name: mailbox.name,
                    unread: count(unread),
                    updated: store.synced_at(id)?,
                    can_archive: allowed.archive,
                    can_trash: allowed.trash,
                    can_snooze: allowed.snoozes,
                    can_move: allowed.moves,
                    can_junk: allowed.junk,
                    can_unjunk: allowed.unjunk,
                    snoozed: snoozed.get(&id).map_or(0, |threads| count(*threads)),
                });
            }
            folders[first..].sort_by_key(|folder| folder.role);
        }
        Ok(folders)
    }

    /// The tabs the Inbox is split into, in order.
    pub fn tabs(&self) -> Result<Vec<InboxTab>, MailError> {
        let categories = self.lock().settings()?.categories;
        let tab = |category: Category| InboxTab {
            id: category.key().into_owned(),
            name: categories.name(category).to_owned(),
        };
        Ok(categories.shown().into_iter().map(tab).collect())
    }

    /// The conversations in `folder`, newest first; of the Inbox, only those under `tab`. A list keeps
    /// these and asks for the rows it shows with [`MailStore::rows`].
    pub fn conversations(&self, folder: u64, tab: Option<String>) -> Result<Vec<Listed>, MailError> {
        let store = self.lock();
        let is_inbox = role_of(&store, MailboxId(folder))? == Some(MailboxRole::Inbox);
        listed(&store, &[MailboxId(folder)], tab.filter(|_| is_inbox))
    }

    /// [`MailStore::conversations`] of every account's Inbox, as one list.
    pub fn all_inboxes(&self, tab: Option<String>) -> Result<Vec<Listed>, MailError> {
        let store = self.lock();
        listed(&store, &tabs::inboxes(&store)?, tab)
    }

    /// The rows of `ids` in `folder`, as [`MailStore::rows`].
    pub fn threads(&self, folder: u64, ids: Vec<u64>) -> Result<Vec<ThreadSummary>, MailError> {
        self.rows(ids.into_iter().map(|thread| Chosen { folder, thread }).collect())
    }

    /// The rows of `chosen`, in the order given and at most 200 of them. A conversation that has left its
    /// folder is left out.
    pub fn rows(&self, chosen: Vec<Chosen>) -> Result<Vec<ThreadSummary>, MailError> {
        let store = self.lock();
        let page = usize::try_from(LARGEST_PAGE).unwrap_or(usize::MAX);
        let mut folders: BTreeMap<u64, Vec<ThreadId>> = BTreeMap::new();
        let mut places = HashMap::new();
        for (place, Chosen { folder, thread }) in chosen.into_iter().take(page).enumerate() {
            folders.entry(folder).or_default().push(ThreadId(thread));
            places.insert((folder, thread), place);
        }
        let mut rows = Vec::new();
        for (folder, threads) in folders {
            let outgoing = is_outgoing(&store, MailboxId(folder))?;
            for row in store.thread_rows(MailboxId(folder), &threads)? {
                let place = places.get(&(folder, row.thread.0));
                rows.push((place, listed_row(&store, row, outgoing)?));
            }
        }
        rows.sort_by_key(|(place, _)| *place);
        Ok(rows.into_iter().map(|(_, row)| row).collect())
    }
}

impl MailStore {
    fn lock(&self) -> MutexGuard<'_, Store> {
        self.store.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn queued(&self) -> MutexGuard<'_, HashSet<u64>> {
        self.shared.queued()
    }
}

fn listed(store: &Store, folders: &[MailboxId], tab: Option<String>) -> Result<Vec<Listed>, MailError> {
    let threads = match tab.and_then(|tab| Category::from_key(&tab)) {
        Some(category) => store.threads_filed(folders, &store.settings()?.categories.listed_in(category))?,
        None => store.dated_threads_in(folders)?,
    };
    let listed = |((folder, thread), date): ((MailboxId, ThreadId), _)| Listed {
        id: thread.0,
        folder: folder.0,
        date,
    };
    Ok(threads.into_iter().map(listed).collect())
}

/// Whether `mailbox` lists mail by who it is to.
fn is_outgoing(store: &Store, mailbox: MailboxId) -> Result<bool, MailError> {
    let role = role_of(store, mailbox)?;
    Ok(matches!(role, Some(MailboxRole::Sent | MailboxRole::Drafts)))
}

fn listed_row(store: &Store, row: ThreadRow, outgoing: bool) -> Result<ThreadSummary, MailError> {
    // Text says it isn't encrypted; without any, or with armor, the header tells.
    let unreadable = row.snippet.is_empty() || row.snippet.starts_with("-----BEGIN PGP");
    let encrypted = unreadable
        && store
            .message(row.message)?
            .is_some_and(|message| message.envelope.marks.encrypted);
    let mut person = Person::of(if outgoing {
        row.to.first()
    } else {
        row.from.first()
    });
    if outgoing {
        let names: Vec<String> = row.to.iter().map(shown).collect();
        person.name = if names.is_empty() {
            "(no recipients)".to_owned()
        } else {
            names.join(", ")
        };
    }
    Ok(ThreadSummary {
        id: row.thread.0,
        person,
        subject: row.subject,
        date: row.date,
        snippet: reader::preview(row.snippet, encrypted),
        encrypted,
        messages: count(row.count),
        unread: row.unread,
        starred: row.flagged,
    })
}

/// The account `mailbox` belongs to, and the mailbox itself.
fn place_of(store: &Store, mailbox: MailboxId) -> Result<Option<(AccountId, Mailbox)>, MailError> {
    for account in store.accounts()? {
        let mut mailboxes = store.mailboxes(account.id)?.into_iter();
        if let Some((_, found)) = mailboxes.find(|(id, _)| *id == mailbox) {
            return Ok(Some((account.id, found)));
        }
    }
    Ok(None)
}

/// The account whose folder `mailbox` is.
fn account_of(store: &Store, mailbox: MailboxId) -> Result<Account, MailError> {
    let (id, _) = place_of(store, mailbox)?.ok_or(MailError::Gone)?;
    let mut accounts = store.accounts()?.into_iter();
    accounts.find(|account| account.id == id).ok_or(MailError::Gone)
}

/// Whether `mailbox` is where junk goes, also on a server that doesn't say so.
fn holds_junk(store: &Store, mailbox: MailboxId) -> Result<bool, MailError> {
    Ok(place_of(store, mailbox)?
        .is_some_and(|(_, mailbox)| engine::holds_junk(&mailbox.name, mailbox.purpose())))
}

fn role_of(store: &Store, mailbox: MailboxId) -> Result<Option<MailboxRole>, MailError> {
    Ok(place_of(store, mailbox)?.and_then(|(_, mailbox)| mailbox.purpose()))
}

fn count(n: usize) -> u64 {
    u64::try_from(n).unwrap_or(u64::MAX)
}

fn shown(address: &Address) -> String {
    match &address.name {
        Some(name) if !name.trim().is_empty() => name.clone(),
        _ => address.email.clone(),
    }
}

/// The version of Merle this library was built from.
#[uniffi::export]
pub fn version() -> String {
    engine::version().to_owned()
}
