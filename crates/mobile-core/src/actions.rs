//! What the phone apps change: each change is made in the store at once and queued for the server.

use std::sync::Arc;
use std::time::SystemTime;

use engine::{
    AccountId, Action, Category, Flags, MailboxId, MailboxRole, MessageId, Messages, StoreMode, ThreadId,
    Undo,
};
use mail_store::{DeletedTab, FormerCategory, Store};

use crate::filing::{cannot, snoozed_until, take_back_snooze};
use crate::reader::copies_of;
use crate::tabs::category;
use crate::{MailError, MailStore, place_of};

/// A conversation picked from a list, by the folder it is listed in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct Chosen {
    pub folder: u64,
    pub thread: u64,
}

/// What can be done with the conversations of a list, one or many.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum ListAction {
    Archive,
    /// Refused in Trash: deleting for good asks first, on a screen of its own.
    Trash,
    /// Moves them to Junk, and has the junk filter learn from them.
    Junk,
    /// Moves them from Junk to the Inbox, or takes the junk mark off them in another folder, and has the junk
    /// filter learn from them.
    NotJunk,
    /// Moves them to the folder `to` of the same account.
    Move {
        to: u64,
    },
    /// Files them under the tab `tab` of the Inbox, for good.
    File {
        tab: String,
    },
    /// Takes them out of the list until `until`, when they come back unread.
    Snooze {
        until: SystemTime,
    },
    Read {
        read: bool,
    },
    Star {
        starred: bool,
    },
}

/// A change that can be taken back with [`MailStore::undo`].
#[derive(uniffi::Object)]
pub struct Undoable(pub(crate) Vec<Change>);

pub(crate) enum Change {
    Queued(Undo),
    /// The conversation was snoozed or woken, in place of the time it was to come back `before`.
    Snoozed {
        folder: MailboxId,
        thread: ThreadId,
        before: Option<SystemTime>,
    },
    Filed(Vec<FormerCategory>),
    TabDeleted(DeletedTab),
}

/// One change to the store, worked out before any is made.
enum Step {
    Queue(AccountId, Action),
    Snooze {
        folder: MailboxId,
        thread: ThreadId,
        until: SystemTime,
        before: Option<SystemTime>,
    },
    File(Vec<MessageId>, Category),
}

#[uniffi::export]
impl MailStore {
    /// Does `action` with every conversation of `chosen` that is still there, all to be taken back at once.
    pub fn act_on(&self, chosen: Vec<Chosen>, action: &ListAction) -> Result<Arc<Undoable>, MailError> {
        let mut folders: Vec<(MailboxId, Vec<ThreadId>)> = Vec::new();
        for Chosen { folder, thread } in chosen {
            let (folder, thread) = (MailboxId(folder), ThreadId(thread));
            match folders.iter_mut().find(|(other, _)| *other == folder) {
                Some((_, threads)) => threads.push(thread),
                None => folders.push((folder, vec![thread])),
            }
        }
        let mut store = self.lock();
        let mut steps = Vec::new();
        for (folder, threads) in folders {
            steps.extend(steps_for(&store, folder, &threads, action)?);
        }
        if steps.is_empty() {
            return Err(MailError::Gone);
        }
        let mut done = Vec::with_capacity(steps.len());
        for step in steps {
            match step.take(&mut store) {
                Ok(change) => done.push(change),
                Err(error) => {
                    // Half of what was asked for isn't left behind.
                    take_back(&mut store, &done).ok();
                    return Err(error);
                }
            }
        }
        Ok(Arc::new(Undoable(done)))
    }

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
        flag_now(&mut store, folder, uids, read, seen())
    }

    /// Stars the conversation `thread` in `folder`, or takes its star off.
    pub fn set_starred(&self, folder: u64, thread: u64, starred: bool) -> Result<(), MailError> {
        let mut store = self.lock();
        let uids = uids_of(&store, MailboxId(folder), ThreadId(thread))?;
        flag_now(&mut store, MailboxId(folder), uids, starred, flagged())
    }

    /// Moves the conversation `thread` of `folder` to Archive.
    pub fn archive(&self, folder: u64, thread: u64) -> Result<Arc<Undoable>, MailError> {
        self.act_on(vec![Chosen { folder, thread }], &ListAction::Archive)
    }

    /// Moves the conversation `thread` of `folder` to Trash.
    pub fn trash(&self, folder: u64, thread: u64) -> Result<Arc<Undoable>, MailError> {
        self.act_on(vec![Chosen { folder, thread }], &ListAction::Trash)
    }

    /// Takes a change back: before the server has made it, or after with its opposite.
    pub fn undo(&self, change: &Undoable) -> Result<(), MailError> {
        take_back(&mut self.lock(), &change.0)
    }
}

/// Takes back every one of `changes` that can be, and says why the first that can't isn't.
fn take_back(store: &mut Store, changes: &[Change]) -> Result<(), MailError> {
    let mut failed = Ok(());
    for change in changes {
        let taken_back = match change {
            Change::Queued(undo) => store.undo(undo).map_err(MailError::from),
            Change::Snoozed {
                folder,
                thread,
                before,
            } => take_back_snooze(store, *folder, *thread, *before),
            Change::Filed(former) => store.undo_category_move(former).map_err(MailError::from),
            Change::TabDeleted(tab) => store.restore_tab(tab).map_err(MailError::from),
        };
        failed = failed.and(taken_back);
    }
    failed
}

/// What doing `action` with `threads` of `folder` takes; nothing for those that are gone.
fn steps_for(
    store: &Store,
    folder: MailboxId,
    threads: &[ThreadId],
    action: &ListAction,
) -> Result<Vec<Step>, MailError> {
    let (account, mailbox) = place_of(store, folder)?.ok_or(MailError::Gone)?;
    let role = mailbox.purpose();
    let step = match action {
        ListAction::Snooze { until } => return snooze(store, folder, threads, *until),
        ListAction::File { .. } if role != Some(MailboxRole::Inbox) => {
            return Err(cannot("Only mail in the Inbox goes under a tab."));
        }
        ListAction::File { tab } => file_under(store, folder, threads, category(tab)?)?,
        ListAction::Archive => queue(store, folder, threads, |messages| Action::Archive { messages })?,
        ListAction::Trash if role == Some(MailboxRole::Trash) => {
            return Err(cannot("It's in Trash already."));
        }
        ListAction::Trash => queue(store, folder, threads, |messages| Action::Trash { messages })?,
        ListAction::Junk if engine::holds_junk(&mailbox.name, role) => {
            return Err(cannot("It's in Junk already."));
        }
        ListAction::Junk | ListAction::NotJunk => {
            let junk = *action == ListAction::Junk;
            queue(store, folder, threads, |messages| Action::Junk { messages, junk })?
        }
        ListAction::Move { to } => {
            let (other, to) = place_of(store, MailboxId(*to))?.ok_or(MailError::Gone)?;
            if other != account {
                return Err(cannot("Mail can't move to another account."));
            }
            if to.name == mailbox.name {
                return Err(cannot("It's in this folder already."));
            }
            let to = to.name;
            queue(store, folder, threads, |messages| Action::Move { messages, to })?
        }
        ListAction::Read { read } => queue(store, folder, threads, |messages| flag(messages, *read, seen()))?,
        ListAction::Star { starred } => queue(store, folder, threads, |messages| {
            flag(messages, *starred, flagged())
        })?,
    };
    Ok(step.into_iter().collect())
}

fn queue(
    store: &Store,
    folder: MailboxId,
    threads: &[ThreadId],
    action: impl FnOnce(Messages) -> Action,
) -> Result<Option<Step>, MailError> {
    let mut uids = Vec::new();
    for &thread in threads {
        uids.extend(uids_of(store, folder, thread)?);
    }
    let messages = addressed(store, folder, uids)?;
    Ok(messages.map(|(account, messages)| Step::Queue(account, action(messages))))
}

fn file_under(
    store: &Store,
    folder: MailboxId,
    threads: &[ThreadId],
    tab: Category,
) -> Result<Option<Step>, MailError> {
    let mut messages = Vec::new();
    for &thread in threads {
        let there = store.thread_messages(folder, thread)?;
        messages.extend(there.into_iter().map(|message| message.id));
    }
    Ok((!messages.is_empty()).then_some(Step::File(messages, tab)))
}

fn snooze(
    store: &Store,
    folder: MailboxId,
    threads: &[ThreadId],
    until: SystemTime,
) -> Result<Vec<Step>, MailError> {
    if until <= SystemTime::now() {
        return Err(cannot("Pick a time that hasn't passed yet."));
    }
    let mut steps = Vec::new();
    for &thread in threads {
        if !store.thread_messages(folder, thread)?.is_empty() {
            steps.push(Step::Snooze {
                folder,
                thread,
                until,
                before: snoozed_until(store, folder, thread)?,
            });
        }
    }
    Ok(steps)
}

impl Step {
    fn take(self, store: &mut Store) -> Result<Change, MailError> {
        Ok(match self {
            Self::Queue(account, action) => Change::Queued(store.queue(account, &action)?),
            Self::Snooze {
                folder,
                thread,
                until,
                before,
            } => {
                store.snooze(folder, thread, until)?;
                Change::Snoozed {
                    folder,
                    thread,
                    before,
                }
            }
            Self::File(messages, tab) => Change::Filed(store.move_to_category(&messages, tab)?),
        })
    }
}

fn seen() -> Flags {
    Flags {
        seen: true,
        ..Flags::default()
    }
}

fn flagged() -> Flags {
    Flags {
        flagged: true,
        ..Flags::default()
    }
}

fn flag(messages: Messages, on: bool, flags: Flags) -> Action {
    Action::Flag {
        messages,
        mode: if on { StoreMode::Add } else { StoreMode::Remove },
        flags,
    }
}

fn uids_of(store: &Store, folder: MailboxId, thread: ThreadId) -> Result<Vec<engine::Uid>, MailError> {
    let messages = store.thread_messages(folder, thread)?;
    Ok(messages.into_iter().filter_map(|message| message.uid).collect())
}

fn flag_now(
    store: &mut Store,
    folder: MailboxId,
    uids: Vec<engine::Uid>,
    on: bool,
    flags: Flags,
) -> Result<(), MailError> {
    if let Some((account, messages)) = addressed(store, folder, uids)? {
        store.queue(account, &flag(messages, on, flags))?;
    }
    Ok(())
}

/// `uids` of `folder` as an action names them; `None` for no messages, or a folder that hasn't synced.
fn addressed(
    store: &Store,
    folder: MailboxId,
    uids: Vec<engine::Uid>,
) -> Result<Option<(AccountId, Messages)>, MailError> {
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
