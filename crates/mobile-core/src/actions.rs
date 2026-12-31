//! What the phone apps change: each change is made in the store at once and queued for the server.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::SystemTime;

use engine::{
    AccountId, Action, Category, Flags, Mailbox, MailboxId, MailboxRole, MessageId, Messages, Reverse,
    StoreMode, ThreadId, Undo,
};
use mail_store::{DeletedTab, FormerCategory, Store};

use crate::filing::{Allowed, away, cannot};
use crate::reader::copies_of;
use crate::sending::to_come;
use crate::session::save_back_from_trash;
use crate::tabs::category;
use crate::{MailError, MailStore, place_of, reader};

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
pub struct Undoable {
    changes: Vec<Change>,
    changed: Vec<Chosen>,
}

impl Undoable {
    pub(crate) fn one(change: Change) -> Arc<Self> {
        Arc::new(Self {
            changes: vec![change],
            changed: Vec::new(),
        })
    }
}

#[uniffi::export]
impl Undoable {
    /// Whether to offer Undo: not for mail archived or deleted in an account that has no such folder yet, as it is
    /// gone from this phone until the server has made one, nor for mail that couldn't be found again on the server.
    pub fn can_undo(&self) -> bool {
        !self.changes.iter().any(|change| match change {
            Change::Queued(undo) => undo.reverse == Reverse::Impossible,
            Change::ForGood => true,
            Change::Snoozed { .. } | Change::Filed(_) | Change::TabDeleted(_) => false,
        })
    }

    /// Those that [`MailStore::act_on`] did it with: not the ones that are gone, nor the ones whose last move the
    /// server hasn't made yet.
    pub fn changed(&self) -> Vec<Chosen> {
        self.changed.clone()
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

/// What an action takes in one folder, and the conversations it is done with.
#[derive(Default)]
struct Plan {
    steps: Vec<Step>,
    threads: Vec<ThreadId>,
}

#[uniffi::export]
impl MailStore {
    /// Does `action` with every conversation of `chosen` that is still there and that the server can change, all to
    /// be taken back at once. [`Undoable::changed`] says which those are.
    pub fn act_on(&self, chosen: Vec<Chosen>, action: &ListAction) -> Result<Arc<Undoable>, MailError> {
        let mut folders: BTreeMap<MailboxId, BTreeSet<ThreadId>> = BTreeMap::new();
        for Chosen { folder, thread } in chosen {
            let threads = folders.entry(MailboxId(folder)).or_default();
            threads.insert(ThreadId(thread));
        }
        let mut store = self.lock();
        let (mut steps, mut changed) = (Vec::new(), Vec::new());
        for (&folder, threads) in &folders {
            let plan = plan(&store, folder, threads, action)?;
            steps.extend(plan.steps);
            changed.extend(plan.threads.into_iter().map(|thread| Chosen {
                folder: folder.0,
                thread: thread.0,
            }));
        }
        if steps.is_empty() {
            return Err(why_not(&store, &folders, action, !changed.is_empty())?);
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
        Ok(Arc::new(Undoable {
            changes: done,
            changed,
        }))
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
        let undone = take_back(&mut store, &change.changes);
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

/// Why `action` changes none of what is in `folders`, whose marks it may be `marked` with already.
fn why_not(
    store: &Store,
    folders: &BTreeMap<MailboxId, BTreeSet<ThreadId>>,
    action: &ListAction,
    marked: bool,
) -> Result<MailError, MailError> {
    if marked {
        return Ok(cannot(match action {
            ListAction::Read { read: true } => "Already marked as read.",
            ListAction::Read { .. } => "Already marked as unread.",
            ListAction::Star { starred: true } => "Already starred.",
            _ => "There is no star to remove.",
        }));
    }
    for (&folder, threads) in folders {
        for &thread in threads {
            if !store.thread_messages(folder, thread)?.is_empty() {
                return Ok(cannot(
                    "Still being moved on the server. Try again once that's done.",
                ));
            }
        }
    }
    Ok(MailError::Gone)
}

/// What doing `action` with `threads` of `folder` takes; nothing for those that are gone.
fn plan(
    store: &Store,
    folder: MailboxId,
    threads: &BTreeSet<ThreadId>,
    action: &ListAction,
) -> Result<Plan, MailError> {
    let (account, mailbox) = place_of(store, folder)?.ok_or(MailError::Gone)?;
    let is_here = matches!(action, ListAction::Snooze { .. } | ListAction::File { .. });
    let mut plan = Plan::default();
    let (mut ids, mut uids, mut snoozed) = (BTreeSet::new(), Vec::new(), Vec::new());
    let (mut is_junk, mut is_marked) = (false, true);
    for &thread in threads {
        let mut messages = store.thread_messages(folder, thread)?;
        // One whose move is still on its way has no number on the server to change it by.
        messages.retain(|message| is_here || message.uid.is_some());
        if messages.is_empty() {
            continue;
        }
        plan.threads.push(thread);
        for message in &messages {
            is_marked &= match action {
                ListAction::Read { read } => message.flags.seen == *read,
                ListAction::Star { starred } => message.flags.flagged == *starred,
                _ => false,
            };
            is_junk |= *action == ListAction::NotJunk && reader::is_junk(store, message)?;
            // An email can be in a folder twice, and undo takes each back once.
            ids.insert(message.id);
            uids.extend(message.uid);
        }
        snoozed.extend(away(store, folder, thread)?);
    }
    if let Some(why) = refusal(&mailbox, action, is_junk) {
        return Err(cannot(&why));
    }
    let messages = addressed(store, folder, uids)?.map(|(_, messages)| messages);
    let trash = folder_with(store, account, MailboxRole::Trash)?;
    let action = match (action, messages) {
        (&ListAction::Snooze { until }, _) => {
            to_come(until)?;
            let snooze = |&thread: &ThreadId| Step::Snooze {
                folder,
                thread,
                until,
            };
            plan.steps = plan.threads.iter().map(snooze).collect();
            return Ok(plan);
        }
        (ListAction::File { tab }, _) => {
            let tab = category(tab)?;
            if !ids.is_empty() {
                plan.steps.push(Step::File(ids.into_iter().collect(), tab));
            }
            return Ok(plan);
        }
        (_, None) => return Ok(Plan::default()),
        (ListAction::Read { .. } | ListAction::Star { .. }, _) if is_marked => return Ok(plan),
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
            if !Allowed::in_folder(&mailbox).moves && Some(&to.name) != trash.as_ref() {
                return Err(cannot(DRAFT));
            }
            Action::Move {
                messages,
                to: to.name,
            }
        }
    };
    let from_drafts = mailbox.purpose() == Some(MailboxRole::Drafts);
    let step = match action {
        Action::Flag { .. } => {
            plan.steps.push(Step::Queue(account, action));
            return Ok(plan);
        }
        Action::Trash { messages } if from_drafts => Step::TrashDrafts(account, messages, None),
        Action::Move { messages, to } if from_drafts && Some(&to) == trash.as_ref() => {
            Step::TrashDrafts(account, messages, Some(to))
        }
        action => Step::Queue(account, action),
    };
    plan.steps.extend([step, Step::Remember(folder, snoozed)]);
    Ok(plan)
}

const DRAFT: &str = "A draft only goes to Trash.";

/// Why `action` can't be done with the mail of `mailbox`, going by what its [`crate::Folder`] offers. Mail marked as
/// junk outside Junk can lose the mark.
fn refusal(mailbox: &Mailbox, action: &ListAction, is_junk: bool) -> Option<String> {
    let (role, allowed) = (mailbox.purpose(), Allowed::in_folder(mailbox));
    let why = match action {
        ListAction::Archive if role == Some(MailboxRole::Archive) => "It's in Archive already.",
        ListAction::Archive if !allowed.archive => {
            return Some(format!("Mail in {} can't be archived.", mailbox.name));
        }
        ListAction::Trash if !allowed.trash => "It's in Trash already.",
        ListAction::Junk if allowed.unjunk => "It's in Junk already.",
        ListAction::NotJunk if !allowed.unjunk && !is_junk => "It isn't junk.",
        ListAction::Junk if !allowed.junk => DRAFT,
        ListAction::Snooze { .. } if !allowed.snoozes => {
            return Some(format!("Mail in {} can't be snoozed.", mailbox.name));
        }
        ListAction::File { .. } if role != Some(MailboxRole::Inbox) => {
            "Only mail in the Inbox goes under a tab."
        }
        _ => return None,
    };
    Some(why.to_owned())
}

/// The name of the folder of `account` with `role`; `None` when it has none yet.
fn folder_with(store: &Store, account: AccountId, role: MailboxRole) -> Result<Option<String>, MailError> {
    let mut mailboxes = store.mailboxes(account)?.into_iter();
    let found = mailboxes.find(|(_, mailbox)| mailbox.purpose() == Some(role));
    Ok(found.map(|(_, mailbox)| mailbox.name))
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
