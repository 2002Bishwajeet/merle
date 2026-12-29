//! What the phone apps call: Merle's engine and store as plain records and one object, which UniFFI
//! turns into Swift and Kotlin (ADR-0005). Every call blocks, so the apps make them off their main
//! thread.

#[cfg(feature = "sample")]
mod sample;

use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::SystemTime;

use engine::{Address, MailboxId, MailboxRole, ThreadId};
use mail_store::{Key, Store};
use zeroize::Zeroizing;

uniffi::setup_scaffolding!("merle");

/// The most threads one page holds.
const LARGEST_PAGE: u32 = 200;

#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum MailError {
    /// The key doesn't open this store.
    #[error("the key doesn't open this mail store")]
    WrongKey,
    #[error("the key has {length} bytes instead of 32")]
    KeyLength { length: u64 },
    #[error("the mail store failed: {reason}")]
    Store { reason: String },
}

impl From<mail_store::Error> for MailError {
    fn from(error: mail_store::Error) -> Self {
        match error {
            mail_store::Error::WrongKey => Self::WrongKey,
            other => Self::Store {
                reason: other.to_string(),
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FolderRole {
    Inbox,
    Sent,
    Drafts,
    Trash,
    Archive,
    Junk,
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
}

/// A conversation as one folder lists it: its newest message there, and what its messages there are.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ThreadSummary {
    pub id: u64,
    /// The sender's name, or their address when they gave none; empty when the message names no sender.
    pub sender: String,
    pub subject: Option<String>,
    pub date: Option<SystemTime>,
    pub snippet: String,
    /// Messages of the conversation in the folder.
    pub messages: u64,
    pub unread: bool,
    pub flagged: bool,
}

/// The encrypted mail on this phone.
#[derive(uniffi::Object)]
pub struct MailStore {
    store: Mutex<Store>,
}

#[uniffi::export]
impl MailStore {
    /// Opens the store at `path`, or makes an empty one there, encrypted with the 32 bytes of `key`. The
    /// app keeps the key in the iOS Keychain or under the Android Keystore, never in a plain file.
    #[uniffi::constructor]
    pub fn open(path: String, key: Vec<u8>) -> Result<Self, MailError> {
        let key = Zeroizing::new(key);
        let bytes = <[u8; 32]>::try_from(key.as_slice()).map(Zeroizing::new);
        let bytes = bytes.map_err(|_| MailError::KeyLength {
            length: u64::try_from(key.len()).unwrap_or(u64::MAX),
        })?;
        let store = Store::open(Path::new(&path), &Key::from_bytes(*bytes))?;
        Ok(Self {
            store: Mutex::new(store),
        })
    }

    /// The folders of every account, in the store's order.
    pub fn folders(&self) -> Result<Vec<Folder>, MailError> {
        let store = self.lock();
        let mut folders = Vec::new();
        for account in store.accounts()? {
            for (id, mailbox, unread) in store.mailboxes_with_unread(account.id)? {
                folders.push(Folder {
                    id: id.0,
                    account: account.id.0,
                    role: mailbox.purpose().into(),
                    name: mailbox.name,
                    unread: u64::try_from(unread).unwrap_or(u64::MAX),
                });
            }
        }
        Ok(folders)
    }

    /// The ids of the conversations in `folder`, newest first. A list keeps these and asks for the rows it
    /// shows with [`MailStore::threads`].
    pub fn thread_ids(&self, folder: u64) -> Result<Vec<u64>, MailError> {
        let threads = self.lock().threads(MailboxId(folder))?;
        Ok(threads.into_iter().map(|thread| thread.0).collect())
    }

    /// The rows of `ids` in `folder`, in the order given and at most 200 of them. A conversation that has
    /// left the folder is left out.
    pub fn threads(&self, folder: u64, ids: Vec<u64>) -> Result<Vec<ThreadSummary>, MailError> {
        let page = usize::try_from(LARGEST_PAGE).unwrap_or(usize::MAX);
        let ids: Vec<ThreadId> = ids.into_iter().take(page).map(ThreadId).collect();
        let rows = self.lock().thread_rows(MailboxId(folder), &ids)?;
        Ok(rows
            .into_iter()
            .map(|row| ThreadSummary {
                id: row.thread.0,
                sender: row.from.into_iter().next().map(shown).unwrap_or_default(),
                subject: row.subject,
                date: row.date,
                snippet: row.snippet,
                messages: u64::try_from(row.count).unwrap_or(u64::MAX),
                unread: row.unread,
                flagged: row.flagged,
            })
            .collect())
    }
}

impl MailStore {
    fn lock(&self) -> MutexGuard<'_, Store> {
        self.store.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn shown(address: Address) -> String {
    match address.name {
        Some(name) if !name.trim().is_empty() => name,
        _ => address.email,
    }
}

/// The version of Merle this library was built from.
#[uniffi::export]
pub fn version() -> String {
    engine::version().to_owned()
}
