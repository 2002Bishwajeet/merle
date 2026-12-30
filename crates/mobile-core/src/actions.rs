//! What the phone apps change: each change is made in the store at once and queued for the server.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::SystemTime;

use engine::{
    AccountId, Action, Category, Flags, MailboxId, MailboxRole, MessageId, Messages, Reverse, StoreMode,
    ThreadId, Undo,
};
use mail_store::{DeletedTab, FormerCategory, Store};

use crate::filing::{away, cannot};
use crate::reader::copies_of;
use crate::session::save_back_from_trash;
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

#[uniffi::export]
impl Undoable {
    /// Whether to offer Undo: not for mail archived or deleted in an account that has no such folder yet, as it is
    /// gone from this phone until the server has made one, nor for mail that couldn't be found again on the server.
    pub fn can_undo(&self) -> bool {
        !self.0.iter().any(|change| match change {
            Change::Queued(undo) => undo.reverse == Reverse::Impossible,
            Change::ForGood => true,
            Change::Snoozed { .. } | Change::Filed(_) | Change::TabDeleted(_) => false,
        })
    }
}

/// Emails of one folder, each with when it comes back if it is snoozed there.
pub(crate) type Snoozes = Vec<(MessageId, Option<SystemTime>)>;

pub(crate) enum Change {
    Queued(Undo),
    /// Queued, with nothing here to take it back by.
    ForGood,
    /// Emails of `folder` were snoozed, woken or moved out, and what they were `before`.
    Snoozed {
        folder: MailboxId,
        before: Snoozes,
    },
    Filed(Vec<FormerCategory>),
    TabDeleted(DeletedTab),
}

/// One change to the store, worked out before any is made.
enum Step {
    Queue(AccountId, Action),
    /// Mail in Drafts goes to Trash, or to the folder that is the account's, along with what is kept here of it.
    TrashDrafts(AccountId, Messages, Option<String>),
    /// Has undo snooze again what a move wakes.
    Remember(MailboxId, Snoozes),
    Snooze {
        folder: MailboxId,
        thread: ThreadId,
        until: SystemTime,
    },
    File(Vec<MessageId>, Category),
}

#[uniffi::export]
impl MailStore {
    /// Does `action` with every conversation of `chosen` that is still there, all to be taken back at once.
    pub fn act_on(&self, chosen: Vec<Chosen>, action: &ListAction) -> Result<Arc<Undoable>, MailError> {
        let mut folders: BTreeMap<MailboxId, BTreeSet<ThreadId>> = BTreeMap::new();
        for Chosen { folder, thread } in chosen {
            let threads = folders.entry(MailboxId(folder)).or_default();
            threads.insert(ThreadId(thread));
        }
        let mut store = self.lock();
        let mut steps = Vec::new();
        for (folder, threads) in folders {
            steps.extend(steps_for(&store, folder, &threads, action)?);
        }
        if steps.is_empty() {
            return Err(MailError::Gone);
        }
        // What can't be taken back waits until the rest has worked.
        steps.sort_by_key(Step::is_for_good);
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
        let mut store = self.lock();
        let undone = take_back(&mut store, &change.0);
        // What can't be saved now is when the next sync starts.
        save_back_from_trash(&mut store).ok();
        undone
    }
}

/// Takes back every one of `changes` that can be, and says why the first that can't isn't.
fn take_back(store: &mut Store, changes: &[Change]) -> Result<(), MailError> {
    let mut failed = Ok(());
    for change in changes {
        let taken_back = match change {
            Change::Queued(undo) => store.undo(undo).map_err(MailError::from),
            Change::ForGood => Err(cannot("It can't be undone.")),
            Change::Snoozed { folder, before } => {
                store.restore_snoozes(*folder, before).map_err(MailError::from)
            }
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
    threads: &BTreeSet<ThreadId>,
    action: &ListAction,
) -> Result<Vec<Step>, MailError> {
    let (account, mailbox) = place_of(store, folder)?.ok_or(MailError::Gone)?;
    let role = mailbox.purpose();
    let mut uids = Vec::new();
    let mut snoozed = Vec::new();
    for &thread in threads {
        uids.extend(uids_of(store, folder, thread)?);
        snoozed.extend(away(store, folder, thread)?);
    }
    let messages = addressed(store, folder, uids)?.map(|(_, messages)| messages);
    let trash = folder_with(store, account, MailboxRole::Trash)?;
    let action = match (action, messages) {
        (ListAction::Snooze { until }, _) => return snooze(store, folder, threads, *until),
        (ListAction::File { tab }, _) if role == Some(MailboxRole::Inbox) => {
            return file_under(store, folder, threads, category(tab)?);
        }
        (ListAction::File { .. }, _) => return Err(cannot("Only mail in the Inbox goes under a tab.")),
        (ListAction::Archive, _) if role == Some(MailboxRole::Archive) => {
            return Err(cannot("It's in Archive already."));
        }
        (ListAction::Trash, _) if role == Some(MailboxRole::Trash) => {
            return Err(cannot("It's in Trash already."));
        }
        (ListAction::Junk, _) if engine::holds_junk(&mailbox.name, role) => {
            return Err(cannot("It's in Junk already."));
        }
        (_, None) => return Ok(Vec::new()),
        (ListAction::Read { read }, Some(messages)) => flag(messages, *read, seen()),
        (ListAction::Star { starred }, Some(messages)) => flag(messages, *starred, flagged()),
        (ListAction::Archive, Some(messages)) => match folder_with(store, account, MailboxRole::Archive)? {
            Some(to) => Action::Move { messages, to },
            None => Action::Archive { messages },
        },
        (ListAction::Trash, Some(messages)) => match trash.clone() {
            Some(to) => Action::Move { messages, to },
            None => Action::Trash { messages },
        },
        (ListAction::Junk | ListAction::NotJunk, Some(messages)) => Action::Junk {
            messages,
            junk: *action == ListAction::Junk,
        },
        (ListAction::Move { to }, Some(messages)) => {
            let (other, to) = place_of(store, MailboxId(*to))?.ok_or(MailError::Gone)?;
            if other != account {
                return Err(cannot("Mail can't move to another account."));
            }
            if to.name == mailbox.name {
                return Err(cannot("It's in this folder already."));
            }
            Action::Move {
                messages,
                to: to.name,
            }
        }
    };
    let from_drafts = role == Some(MailboxRole::Drafts);
    let step = match action {
        Action::Flag { .. } => return Ok(vec![Step::Queue(account, action)]),
        Action::Trash { messages } if from_drafts => Step::TrashDrafts(account, messages, None),
        Action::Move { messages, to } if from_drafts && Some(&to) == trash.as_ref() => {
            Step::TrashDrafts(account, messages, Some(to))
        }
        action => Step::Queue(account, action),
    };
    Ok(vec![step, Step::Remember(folder, snoozed)])
}

/// The name of the folder of `account` with `role`; `None` when it has none yet.
fn folder_with(store: &Store, account: AccountId, role: MailboxRole) -> Result<Option<String>, MailError> {
    let mut mailboxes = store.mailboxes(account)?.into_iter();
    let found = mailboxes.find(|(_, mailbox)| mailbox.purpose() == Some(role));
    Ok(found.map(|(_, mailbox)| mailbox.name))
}

fn file_under(
    store: &Store,
    folder: MailboxId,
    threads: &BTreeSet<ThreadId>,
    tab: Category,
) -> Result<Vec<Step>, MailError> {
    // An email can be in a folder twice, and undo takes each back once.
    let mut messages = BTreeSet::new();
    for &thread in threads {
        let there = store.thread_messages(folder, thread)?;
        messages.extend(there.into_iter().map(|message| message.id));
    }
    let messages: Vec<_> = messages.into_iter().collect();
    Ok(match messages.is_empty() {
        true => Vec::new(),
        false => vec![Step::File(messages, tab)],
    })
}

fn snooze(
    store: &Store,
    folder: MailboxId,
    threads: &BTreeSet<ThreadId>,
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
            });
        }
    }
    Ok(steps)
}

impl Step {
    /// The server makes the folder it needs first: until then the mail is in none here.
    fn is_for_good(&self) -> bool {
        matches!(
            self,
            Self::Queue(_, Action::Archive { .. } | Action::Trash { .. }) | Self::TrashDrafts(_, _, None)
        )
    }

    fn take(self, store: &mut Store) -> Result<Change, MailError> {
        let for_good = self.is_for_good();
        let undo = match self {
            Self::Queue(account, action) => store.queue(account, &action)?,
            Self::TrashDrafts(account, messages, trash) => {
                store.trash_drafts(account, &messages, trash.as_deref(), None)?
            }
            Self::Remember(folder, before) => return Ok(Change::Snoozed { folder, before }),
            Self::Snooze {
                folder,
                thread,
                until,
            } => {
                let before = store.snoozes(folder, thread)?;
                store.snooze(folder, thread, until)?;
                return Ok(Change::Snoozed { folder, before });
            }
            Self::File(messages, tab) => return Ok(Change::Filed(store.move_to_category(&messages, tab)?)),
        };
        Ok(match for_good {
            true => Change::ForGood,
            false => Change::Queued(undo),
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
