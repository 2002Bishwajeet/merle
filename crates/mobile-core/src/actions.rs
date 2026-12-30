//! What the phone apps change: each change is made in the store at once and queued for the server.

use std::sync::Arc;
use std::time::SystemTime;

use engine::{Action, Flags, MailboxId, MailboxRole, MessageId, Messages, StoreMode, ThreadId, Undo};
use mail_store::Store;

use crate::filing::take_back_snooze;
use crate::reader::copies_of;
use crate::{MailError, MailStore, place_of, role_of};

/// A change that can be taken back with [`MailStore::undo`].
#[derive(uniffi::Object)]
pub struct Undoable(pub(crate) Change);

pub(crate) enum Change {
    Queued(Undo),
    /// The conversation was snoozed, in place of the time it was to come back `before`.
    Snoozed {
        folder: MailboxId,
        thread: ThreadId,
        before: Option<SystemTime>,
    },
}

#[uniffi::export]
impl MailStore {
    /// Marks an email read or unread in `folder`: each folder it is in keeps its own marks.
    pub fn mark_read(&self, folder: u64, message: u64, read: bool) -> Result<(), MailError> {
        let mut store = self.lock();
        let folder = MailboxId(folder);
        let stored = store.message(MessageId(message))?.ok_or(MailError::Gone)?;
        let messages = store.thread_messages(folder, stored.thread)?;
        let mut copies = copies_of(stored.id, &messages).peekable();
        copies.peek().ok_or(MailError::Gone)?;
        // One whose move is still on its way has no number on the server to flag it by.
        let uids = copies
            .filter(|copy| copy.flags.seen != read)
            .filter_map(|copy| copy.uid);
        let uids = uids.collect();
        let seen = Flags {
            seen: true,
            ..Flags::default()
        };
        flag(&mut store, folder, uids, read, seen)
    }

    /// Stars the conversation `thread` in `folder`, or takes its star off.
    pub fn set_starred(&self, folder: u64, thread: u64, starred: bool) -> Result<(), MailError> {
        let mut store = self.lock();
        let uids = uids_of(&store, MailboxId(folder), ThreadId(thread))?;
        let flagged = Flags {
            flagged: true,
            ..Flags::default()
        };
        flag(&mut store, MailboxId(folder), uids, starred, flagged)
    }

    /// Moves the conversation `thread` of `folder` to Archive.
    pub fn archive(&self, folder: u64, thread: u64) -> Result<Arc<Undoable>, MailError> {
        self.file(folder, thread, |messages| Action::Archive { messages })
    }

    /// Moves the conversation `thread` of `folder` to Trash. Refused in Trash: deleting for good asks first,
    /// on a screen of its own.
    pub fn trash(&self, folder: u64, thread: u64) -> Result<Arc<Undoable>, MailError> {
        if role_of(&self.lock(), MailboxId(folder))? == Some(MailboxRole::Trash) {
            return Err(MailError::Store {
                reason: "it is in Trash already".to_owned(),
            });
        }
        self.file(folder, thread, |messages| Action::Trash { messages })
    }

    /// Takes a change back: before the server has made it, or after with its opposite.
    pub fn undo(&self, change: &Undoable) -> Result<(), MailError> {
        let mut store = self.lock();
        match &change.0 {
            Change::Queued(undo) => Ok(store.undo(undo)?),
            Change::Snoozed {
                folder,
                thread,
                before,
            } => take_back_snooze(&mut store, *folder, *thread, *before),
        }
    }
}

impl MailStore {
    pub(crate) fn file(
        &self,
        folder: u64,
        thread: u64,
        action: impl FnOnce(Messages) -> Action,
    ) -> Result<Arc<Undoable>, MailError> {
        let mut store = self.lock();
        let uids = uids_of(&store, MailboxId(folder), ThreadId(thread))?;
        let (account, messages) = addressed(&store, MailboxId(folder), uids)?.ok_or(MailError::Gone)?;
        let undo = store.queue(account, &action(messages))?;
        Ok(Arc::new(Undoable(Change::Queued(undo))))
    }
}

fn uids_of(store: &Store, folder: MailboxId, thread: ThreadId) -> Result<Vec<engine::Uid>, MailError> {
    let messages = store.thread_messages(folder, thread)?;
    Ok(messages.into_iter().filter_map(|message| message.uid).collect())
}

fn flag(
    store: &mut Store,
    folder: MailboxId,
    uids: Vec<engine::Uid>,
    on: bool,
    flags: Flags,
) -> Result<(), MailError> {
    let Some((account, messages)) = addressed(store, folder, uids)? else {
        return Ok(());
    };
    let mode = if on { StoreMode::Add } else { StoreMode::Remove };
    store.queue(
        account,
        &Action::Flag {
            messages,
            mode,
            flags,
        },
    )?;
    Ok(())
}

/// `uids` of `folder` as an action names them; `None` for no messages, or a folder that hasn't synced.
fn addressed(
    store: &Store,
    folder: MailboxId,
    uids: Vec<engine::Uid>,
) -> Result<Option<(engine::AccountId, Messages)>, MailError> {
    let Some((account, mailbox)) = place_of(store, folder)?.filter(|_| !uids.is_empty()) else {
        return Ok(None);
    };
    Ok(mailbox.sync.map(|sync| {
        let messages = Messages {
            mailbox: mailbox.name,
            uid_validity: sync.uid_validity,
            uids,
        };
        (account, messages)
    }))
}
