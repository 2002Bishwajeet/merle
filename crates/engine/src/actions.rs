use std::time::{Duration, SystemTime};

use crate::imap::delete_messages;
use crate::junk::{JUNK, NOT_JUNK, holds_junk};
use crate::sync::stored_mailbox;
use crate::{
    AccountId, DraftSave, Error, Flags, ImapSession, LocalStore, Mailbox, MailboxRole, MessageId, Result,
    SavedDraft, StoreMode, SyncState, Uid, UidValidity, delete_draft, save_draft,
};

/// The keyword a snoozed message carries on the server, which keeps it where keywords are
/// allowed (#23). The snooze itself is kept locally.
pub const SNOOZED: &str = "$Snoozed";

const FIRST_RETRY: Duration = Duration::from_secs(60);
const MAX_DEFERRALS: u32 = 6;

/// Messages of one mailbox, by their UIDs under its UIDVALIDITY.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Messages {
    pub mailbox: String,
    pub uid_validity: UidValidity,
    pub uids: Vec<Uid>,
}

/// A change to make on the server. The store applies it locally and queues it at once, and
/// [`replay`] makes it on the server, so it survives being offline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Flag {
        messages: Messages,
        mode: StoreMode,
        flags: Flags,
    },
    Move {
        messages: Messages,
        to: String,
    },
    /// Copies the messages to `to`, but for those already there by Message-ID, so that a replay after
    /// a lost connection makes no second copy.
    Copy {
        messages: Messages,
        to: String,
    },
    /// Deletes from `from`, for good, the copies that an [`Action::Copy`] of the messages with these
    /// Message-IDs made there. One that was there before the copy stays.
    Uncopy {
        from: String,
        message_ids: Vec<String>,
        /// The [`Undo::queued`] of the copy.
        copy: u64,
        /// The copies it made, as [`LocalStore::copied`] recorded them; [`LocalStore::next_action`]
        /// fills this in. `None` when the server refused the copy or didn't say.
        made: Option<Messages>,
    },
    /// Takes `flags` off `messages`, and off those with these Message-IDs that are among the newest in
    /// their mailbox: a message moved away and back has another UID there.
    Unflag {
        messages: Messages,
        message_ids: Vec<String>,
        flags: Flags,
    },
    /// Moves the messages with these Message-IDs from `from` to `to`: undoes a move the server
    /// made, whose UIDs in `from` aren't known until it syncs. Of several copies of a message, as many
    /// move as it is named times, the newest first. Refused with [`Error::NotFound`] when one is among
    /// the newest messages of neither mailbox.
    MoveBack {
        from: String,
        message_ids: Vec<String>,
        to: String,
        /// The keyword the undone move had put on them, such as [`JUNK`], taken off again.
        keyword: Option<String>,
        /// The keyword it had taken off them in exchange, put back.
        restored: Option<String>,
    },
    /// Removes the messages for good: `\Deleted`, then UID EXPUNGE (RFC 4315). Use [`Action::Trash`]
    /// for a user's delete; this is for "delete forever".
    Delete {
        messages: Messages,
    },
    CreateMailbox {
        name: String,
    },
    RenameMailbox {
        from: String,
        to: String,
    },
    /// Deletes a mailbox with the messages in it.
    DeleteMailbox {
        name: String,
    },
    /// Moves the messages to the mailbox with the `\Trash` role, or to a "Trash" mailbox it
    /// creates when the server has none. Messages already in Trash are deleted for good.
    Trash {
        messages: Messages,
    },
    /// Moves the messages to the mailbox with the `\Archive` role, or to an "Archive" mailbox it
    /// creates when the server has none.
    Archive {
        messages: Messages,
    },
    /// Marks the messages [`JUNK`] and moves them to the mailbox with the `\Junk` role, or to a
    /// "Junk" mailbox it creates when the server has none. With `junk` false it marks them
    /// [`NOT_JUNK`], and moves those in Junk to the Inbox. The marks are left out where the
    /// server keeps no keywords.
    Junk {
        messages: Messages,
        junk: bool,
    },
    /// Saves a version of a draft in the Drafts mailbox and deletes the versions it supersedes,
    /// as [`save_draft`] does.
    AppendDraft {
        /// Names the draft across its versions, e.g. by its compose window. A version queued
        /// while an earlier one still waits takes its place, and each version replaces the ones
        /// saved before it.
        draft: u64,
        /// Each version needs its own Message-ID: a replayed save recognises the copy it
        /// appended before the connection dropped by that header.
        message: Vec<u8>,
        /// Versions saved some other way that this one supersedes, such as the draft being
        /// edited.
        replaces: Vec<SavedDraft>,
    },
}

impl Action {
    /// The messages the action changes by UID; `None` for a move back, taking a copy back, a draft
    /// save or a change to a mailbox.
    pub fn messages(&self) -> Option<&Messages> {
        match self {
            Self::Flag { messages, .. }
            | Self::Unflag { messages, .. }
            | Self::Move { messages, .. }
            | Self::Copy { messages, .. }
            | Self::Delete { messages }
            | Self::Trash { messages }
            | Self::Archive { messages }
            | Self::Junk { messages, .. } => Some(messages),
            Self::MoveBack { .. }
            | Self::Uncopy { .. }
            | Self::AppendDraft { .. }
            | Self::CreateMailbox { .. }
            | Self::RenameMailbox { .. }
            | Self::DeleteMailbox { .. } => None,
        }
    }

    /// The mailboxes the action changes, a draft save's Drafts mailbox aside.
    pub fn mailboxes(&self) -> Vec<&str> {
        match self {
            Self::Flag { messages, .. }
            | Self::Unflag { messages, .. }
            | Self::Delete { messages }
            | Self::Trash { messages }
            | Self::Archive { messages }
            | Self::Junk { messages, .. } => vec![messages.mailbox.as_str()],
            Self::Move { messages, to } | Self::Copy { messages, to } => {
                vec![messages.mailbox.as_str(), to.as_str()]
            }
            Self::Uncopy { from, .. } => vec![from.as_str()],
            Self::MoveBack { from, to, .. } => vec![from.as_str(), to.as_str()],
            Self::AppendDraft { .. }
            | Self::CreateMailbox { .. }
            | Self::RenameMailbox { .. }
            | Self::DeleteMailbox { .. } => Vec::new(),
        }
    }

    /// What to tell the user when the server refused the action for `error`, such as
    /// "Couldn't move 3 messages to Archive: mailbox is over quota".
    pub fn refusal(&self, error: &Error) -> String {
        let what = match self {
            Self::Flag {
                messages,
                mode,
                flags,
            } => {
                let n = counted_messages(messages.uids.len());
                match (mode, flags.seen, flags.flagged) {
                    (StoreMode::Add, true, false) => format!("mark {n} as read"),
                    (StoreMode::Remove, true, false) => format!("mark {n} as unread"),
                    (StoreMode::Add, false, true) => format!("star {n}"),
                    (StoreMode::Remove, false, true) => format!("unstar {n}"),
                    _ => format!("change the flags of {n}"),
                }
            }
            Self::Move { messages, to } => format!("move {} to {to}", counted_messages(messages.uids.len())),
            Self::Copy { messages, to } => format!("copy {} to {to}", counted_messages(messages.uids.len())),
            Self::Uncopy {
                from, message_ids, ..
            } => {
                format!("take {} out of {from} again", counted_messages(message_ids.len()))
            }
            Self::Unflag { messages, .. } => {
                format!(
                    "change the flags of {} back",
                    counted_messages(messages.uids.len())
                )
            }
            Self::MoveBack { message_ids, to, .. } => {
                format!("move {} back to {to}", counted_messages(message_ids.len()))
            }
            Self::Delete { messages } => format!("delete {}", counted_messages(messages.uids.len())),
            Self::Trash { messages } => format!("move {} to Trash", counted_messages(messages.uids.len())),
            Self::Archive { messages } => format!("archive {}", counted_messages(messages.uids.len())),
            Self::Junk { messages, junk } => {
                let kind = if *junk { "junk" } else { "not junk" };
                format!("mark {} as {kind}", counted_messages(messages.uids.len()))
            }
            Self::AppendDraft { .. } => "save the draft".to_owned(),
            Self::CreateMailbox { name } => format!("create the folder {name}"),
            Self::RenameMailbox { from, to } => format!("rename the folder {from} to {to}"),
            Self::DeleteMailbox { name } => format!("delete the folder {name}"),
        };
        format!("Couldn't {what}: {}", reason(error))
    }
}

/// "1 message", or "3 messages".
pub fn counted_messages(count: usize) -> String {
    match count {
        1 => "1 message".to_owned(),
        n => format!("{n} messages"),
    }
}

/// The RFC 5530 response codes a refusal names, in words.
const REASONS: [(&str, &str); 9] = [
    ("[ALREADYEXISTS]", "a folder with that name exists"),
    ("[CANNOT]", "the server doesn't allow that name"),
    ("[OVERQUOTA]", "mailbox is over quota"),
    ("[NOPERM]", "no permission"),
    ("[INUSE]", "mailbox is in use"),
    ("[UNAVAILABLE]", "mailbox is unavailable"),
    ("[TRYCREATE]", "mailbox doesn't exist"),
    ("[NONEXISTENT]", "mailbox doesn't exist"),
    ("[LIMIT]", "a server limit was reached"),
];

fn reason(error: &Error) -> &'static str {
    let text = error.to_string().to_ascii_uppercase();
    if let Some((_, reason)) = REASONS.iter().find(|(code, _)| text.contains(code)) {
        return reason;
    }
    match error {
        Error::UidValidityChanged { .. } => "the mailbox changed on the server",
        Error::NotFound(_) => "not found on the server",
        _ => "the server refused",
    }
}

/// Takes back a change the store applied and queued: what its `queue` returns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Undo {
    pub account: AccountId,
    /// The queued action. Until [`replay`] claims it, undo drops it and the local change, where
    /// the store can take that back.
    pub queued: u64,
    /// What undo does once the action is claimed or made.
    pub reverse: Reverse,
}

/// How [`Undo`] takes back an action the server may have made already.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reverse {
    /// Queue the opposite change.
    Queue(Action),
    /// Take back the junk mark of `messages`, for the filter, and queue `actions`, the opposite
    /// changes on the server; none where the mark stayed local.
    Unmark {
        messages: Vec<MessageId>,
        actions: Vec<Action>,
    },
    /// The action changed nothing there is to take back.
    Nothing,
    /// The server's change can't be taken back, or only for some of the messages: a delete, a
    /// flag replace, or a move of a message without a Message-ID to find it by.
    Impossible,
}

/// An action waiting in the queue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Queued {
    pub id: u64,
    pub action: Action,
    /// How many times the server turned it away for now ([`Error::Deferred`]).
    pub deferrals: u32,
    /// Not to be tried again before then.
    pub retry_at: Option<SystemTime>,
}

/// What [`replay`] did besides the actions it made.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Replay {
    /// Actions the server refused, or turned away for now too often, each with its error. They
    /// left the queue, except draft saves, which the store keeps as failed with their message.
    pub refused: Vec<(Action, Error)>,
    /// The mailboxes moves put messages in. Until synced, e.g. with
    /// [`sync_mailbox`](crate::sync_mailbox), they hold those messages without a UID, so a body
    /// not yet stored can't be fetched.
    pub moved_to: Vec<String>,
    /// A mailbox was created, renamed or deleted: the server's list of mailboxes has changed.
    pub relist: bool,
    /// Cancelled drafts whose saved versions could not be deleted from Drafts, still recorded
    /// ([`LocalStore::cancelled_drafts`]): call [`cancel_draft`] with each to retry.
    pub undeleted: Vec<u64>,
    /// The error that stopped the replay, leaving the action it hit and the later ones queued.
    pub stopped: Option<Error>,
    /// When the action holding back the queue, turned away for now, is due to be tried again.
    pub retry_at: Option<SystemTime>,
}

impl Replay {
    fn note_moved_to(&mut self, mailbox: &str) {
        if !self.moved_to.iter().any(|m| m == mailbox) {
            self.moved_to.push(mailbox.to_owned());
        }
    }
}

/// Makes the actions queued for `account` on the server, oldest first, dequeuing each once
/// made. Stops at the first `Network`, `Auth`, `Busy` or `TooManyConnections` error, or store
/// error.
///
/// An action the server turns away for now ([`Error::Deferred`]) stays queued, and holds back
/// the later ones, until a replay after its retry time ([`Replay::retry_at`]), which doubles
/// from one minute. The sixth time it is turned away, it counts as refused. A refused action is
/// reported and given up
/// ([`LocalStore::give_up`]): a draft save is kept as failed, and a move's messages return to
/// their mailbox. The store still shows the effect a refused action had there, so the mailbox
/// needs a full compare: with CONDSTORE any later sync makes one, without it only
/// [`sync_account`](crate::sync_account) and the next pass of
/// [`watch_inbox`](crate::watch_inbox) do.
///
/// Two replays of one account at once would both make its oldest action, so only one task may
/// call this. [`watch_inbox`](crate::watch_inbox) replays whenever it is woken: an app running
/// it wakes it instead.
pub async fn replay(imap: &mut impl ImapSession, store: &mut impl LocalStore, account: AccountId) -> Replay {
    let mut done = Replay::default();
    let stopped = replay_into(imap, store, account, &mut done).await.err();
    Replay { stopped, ..done }
}

async fn replay_into(
    imap: &mut impl ImapSession,
    store: &mut impl LocalStore,
    account: AccountId,
    done: &mut Replay,
) -> Result<()> {
    let now = SystemTime::now();
    while let Some(queued) = store.next_action(account)? {
        if let Some(at) = queued.retry_at.filter(|&at| at > now) {
            done.retry_at = Some(at);
            return Ok(());
        }
        let Queued {
            id,
            action,
            deferrals,
            ..
        } = queued;
        if !store.claim(id)? {
            continue;
        }
        let made = match perform(imap, &action, done).await {
            Ok(made) => made,
            Err(error) if error.ends_session() => return Err(error),
            Err(Error::Deferred(_)) if deferrals + 1 < MAX_DEFERRALS => {
                let retry_at = SystemTime::now() + FIRST_RETRY.saturating_mul(1 << deferrals);
                done.retry_at = Some(retry_at);
                return store.defer(id, deferrals + 1, retry_at);
            }
            Err(error) => {
                if matches!(error, Error::Deferred(_)) {
                    clear_deleted(imap, &action).await;
                }
                for mailbox in action.mailboxes() {
                    forget_sync_state(store, account, mailbox)?;
                }
                if matches!(
                    action,
                    Action::CreateMailbox { .. }
                        | Action::RenameMailbox { .. }
                        | Action::DeleteMailbox { .. }
                ) {
                    done.relist = true;
                }
                store.give_up(id, &error)?;
                done.refused.push((action, error));
                continue;
            }
        };
        match (action, made) {
            (Action::Copy { .. }, Some(Made::Copies(copies))) => store.copied(id, &copies)?,
            (Action::MoveBack { from, .. }, Some(Made::LeftCopies)) => {
                forget_sync_state(store, account, &from)?;
                store.dequeue(id)?;
            }
            (Action::AppendDraft { draft, .. }, Some(Made::Draft(saved))) => {
                let orphans = store.draft_saved(account, id, draft, &saved.versions())?;
                if let Err(error) = delete_all(imap, store, account, draft, orphans).await {
                    done.undeleted.push(draft);
                    if matches!(error, Error::Network(_) | Error::Auth(_)) {
                        return Err(error);
                    }
                }
            }
            (
                Action::CreateMailbox { .. } | Action::RenameMailbox { .. } | Action::DeleteMailbox { .. },
                _,
            ) => {
                store.dequeue(id)?;
                done.relist = true;
            }
            _ => store.dequeue(id)?,
        }
    }
    Ok(())
}

/// Cancels the saves of `draft` still queued, e.g. once it has been sent, and deletes the
/// versions of it already in the Drafts mailbox. If a delete fails the versions stay recorded:
/// call it again to retry.
pub async fn cancel_draft(
    imap: &mut impl ImapSession,
    store: &mut impl LocalStore,
    account: AccountId,
    draft: u64,
) -> Result<()> {
    let versions = store.cancel_draft(account, draft)?;
    delete_all(imap, store, account, draft, versions).await
}

async fn delete_all(
    imap: &mut impl ImapSession,
    store: &mut impl LocalStore,
    account: AccountId,
    draft: u64,
    versions: Vec<SavedDraft>,
) -> Result<()> {
    if versions.is_empty() {
        return Ok(());
    }
    for version in versions {
        delete_draft(imap, version).await?;
    }
    store.forget_draft(account, draft)
}

/// What the store records of an action the server made.
enum Made {
    Draft(DraftSave),
    Copies(Messages),
    /// A move back left other copies of its messages where they were. The store may have taken one of
    /// them for the copy that moved, so that mailbox needs a full compare.
    LeftCopies,
}

async fn perform(imap: &mut impl ImapSession, action: &Action, done: &mut Replay) -> Result<Option<Made>> {
    let made = match action {
        Action::Flag {
            messages,
            mode,
            flags,
        } => {
            select(imap, messages).await?;
            imap.store_flags(&messages.uids, *mode, flags).await
        }
        Action::Move { messages, to } => {
            select(imap, messages).await?;
            imap.move_messages(&messages.uids, to).await?;
            done.note_moved_to(to);
            Ok(())
        }
        Action::Copy { messages, to } => {
            let copies = copy(imap, messages, to).await?;
            done.note_moved_to(to);
            return Ok(copies.map(Made::Copies));
        }
        Action::Uncopy { from, made, .. } => {
            let Some(made) = made else {
                return Err(Error::NotFound(format!("the copies in {from}")));
            };
            if made.uids.is_empty() {
                return Ok(None);
            }
            select(imap, made).await?;
            delete_messages(imap, &made.uids).await
        }
        Action::Unflag {
            messages,
            message_ids,
            flags,
        } => {
            select(imap, messages).await?;
            let mut uids = messages.uids.clone();
            uids.extend(find(imap, message_ids).await?.into_iter().map(|(uid, _)| uid));
            imap.store_flags(&uids, StoreMode::Remove, flags).await
        }
        Action::MoveBack {
            from,
            message_ids,
            to,
            keyword,
            restored,
        } => {
            imap.select(from).await?;
            let mut found = find(imap, message_ids).await?;
            let copies = found.len();
            let mut wanted: Vec<&String> = message_ids.iter().collect();
            found.sort_unstable();
            found.reverse();
            found.retain(|(_, id)| {
                let at = wanted.iter().position(|wanted| *wanted == id);
                at.map(|at| wanted.swap_remove(at)).is_some()
            });
            let left = (copies > found.len()).then_some(Made::LeftCopies);
            if !found.is_empty() {
                let uids: Vec<Uid> = found.iter().map(|(uid, _)| *uid).collect();
                if let Some(keyword) = keyword {
                    set_keyword(imap, &uids, StoreMode::Remove, keyword).await?;
                }
                if let Some(restored) = restored {
                    set_keyword(imap, &uids, StoreMode::Add, restored).await?;
                }
                imap.move_messages(&uids, to).await?;
                done.note_moved_to(to);
            }
            let missing: Vec<String> = message_ids
                .iter()
                .filter(|id| !found.iter().any(|(_, found)| found == *id))
                .cloned()
                .collect();
            if missing.is_empty() {
                return Ok(left);
            }
            imap.select(to).await?;
            if find(imap, &missing).await?.len() < missing.len() {
                return Err(Error::NotFound(format!(
                    "{} in {from}",
                    counted_messages(missing.len())
                )));
            }
            return Ok(left);
        }
        Action::Delete { messages } => {
            select(imap, messages).await?;
            delete_messages(imap, &messages.uids).await
        }
        Action::CreateMailbox { name } => imap.create_mailbox(name).await,
        Action::RenameMailbox { from, to } => match imap.rename_mailbox(from, to).await {
            Err(error) if !error.ends_session() && already_renamed(imap, from, to).await => Ok(()),
            renamed => renamed,
        },
        Action::DeleteMailbox { name } => imap.delete_mailbox(name).await,
        Action::Trash { messages } => file_under(imap, messages, MailboxRole::Trash, done).await,
        Action::Archive { messages } => file_under(imap, messages, MailboxRole::Archive, done).await,
        Action::Junk { messages, junk } => mark_junk(imap, messages, *junk, done).await,
        Action::AppendDraft {
            message, replaces, ..
        } => {
            let saved = save_draft(imap, message, replaces).await?;
            return Ok(Some(Made::Draft(saved)));
        }
    };
    made.map(|()| None)
}

/// Makes an [`Action::Copy`]; returns the copies it made, or `None` when the server didn't say.
async fn copy(imap: &mut impl ImapSession, messages: &Messages, to: &str) -> Result<Option<Messages>> {
    select(imap, messages).await?;
    let sources = imap.fetch_summaries_of(&messages.uids).await?;
    let ids: Vec<String> = sources
        .iter()
        .filter_map(|source| source.envelope.message_id.clone())
        .collect();
    let target = imap.select(to).await?;
    let there = find(imap, &ids).await?;
    let uids: Vec<Uid> = sources
        .iter()
        .filter(|source| {
            let id = source.envelope.message_id.as_ref();
            !there.iter().any(|(_, found)| Some(found) == id)
        })
        .map(|source| source.uid)
        .collect();
    if uids.is_empty() {
        return Ok(Some(Messages {
            mailbox: to.to_owned(),
            uid_validity: target.uid_validity,
            uids,
        }));
    }
    select(imap, messages).await?;
    let copies = imap.copy_messages(&uids, to).await?;
    // A server that holds a message once per mailbox may name the copy that was there.
    Ok(copies
        .filter(|copies| copies.uid_validity == target.uid_validity)
        .map(|mut copies| {
            copies.uids.retain(|&uid| uid >= target.uid_next);
            copies
        }))
}

/// A give-up of a deferred move or delete: the retry that would have set `\\Deleted` again will
/// not run, so the flag a deferred expunge left behind is cleared. Best effort.
async fn clear_deleted(imap: &mut impl ImapSession, action: &Action) {
    let (Action::Move { messages, .. }
    | Action::Delete { messages }
    | Action::Trash { messages }
    | Action::Archive { messages }
    | Action::Junk { messages, .. }) = action
    else {
        return;
    };
    let deleted = Flags {
        deleted: true,
        ..Flags::default()
    };
    if select(imap, messages).await.is_ok() {
        let _ = imap
            .store_flags(&messages.uids, StoreMode::Remove, &deleted)
            .await;
    }
}

async fn mark_junk(
    imap: &mut impl ImapSession,
    messages: &Messages,
    junk: bool,
    done: &mut Replay,
) -> Result<()> {
    select(imap, messages).await?;
    let (on, off) = if junk { (JUNK, NOT_JUNK) } else { (NOT_JUNK, JUNK) };
    set_keyword(imap, &messages.uids, StoreMode::Remove, off).await?;
    set_keyword(imap, &messages.uids, StoreMode::Add, on).await?;
    let in_junk = imap
        .list_mailboxes()
        .await?
        .iter()
        .any(|m| m.name == messages.mailbox && holds_junk(&m.name, m.purpose()));
    if junk && !in_junk {
        file_under(imap, messages, MailboxRole::Junk, done).await?;
    } else if in_junk && !junk {
        let inbox = role_folder_name(MailboxRole::Inbox);
        imap.move_messages(&messages.uids, inbox).await?;
        done.note_moved_to(inbox);
    }
    Ok(())
}

/// Whether the server has the folder `to` and no `from`, as when the answer to an earlier rename was lost.
async fn already_renamed(imap: &mut impl ImapSession, from: &str, to: &str) -> bool {
    let has = |listed: &[Mailbox], name| listed.iter().any(|mailbox| mailbox.name == name);
    let listed = imap.list_mailboxes().await;
    listed.is_ok_and(|listed| has(&listed, to) && !has(&listed, from))
}

/// Changes a keyword of `uids`, where the server keeps keywords. One it refuses is left as it
/// was: the mark is a hint to other clients, not worth giving up the move it goes with.
async fn set_keyword(
    imap: &mut impl ImapSession,
    uids: &[Uid],
    mode: StoreMode,
    keyword: &str,
) -> Result<()> {
    if !imap.keywords_allowed() {
        return Ok(());
    }
    let flags = Flags {
        keywords: vec![keyword.to_owned()],
        ..Flags::default()
    };
    match imap.store_flags(uids, mode, &flags).await {
        Err(error) if error.ends_session() => Err(error),
        Ok(()) | Err(_) => Ok(()),
    }
}

/// Moves `messages` to the mailbox with `role`, creating one named after it when the server has
/// none. Messages already in Trash are deleted for good; those already in `role`'s mailbox stay.
async fn file_under(
    imap: &mut impl ImapSession,
    messages: &Messages,
    role: MailboxRole,
    done: &mut Replay,
) -> Result<()> {
    select(imap, messages).await?;
    let mailboxes = imap.list_mailboxes().await?;
    let source_role = mailboxes
        .iter()
        .find(|m| m.name == messages.mailbox)
        .and_then(|m| m.role);
    if source_role == Some(role) {
        return if role == MailboxRole::Trash {
            delete_messages(imap, &messages.uids).await
        } else {
            Ok(())
        };
    }
    let name = role_folder_name(role);
    let with_role = mailboxes.iter().find(|m| m.role == Some(role));
    let listed = with_role.or_else(|| mailboxes.iter().find(|m| m.name.eq_ignore_ascii_case(name)));
    let target = match listed {
        Some(existing) => existing.name.as_str(),
        None => {
            imap.create_mailbox(name).await?;
            done.relist = true;
            name
        }
    };
    if let Err(error) = imap.move_messages(&messages.uids, target).await {
        // A `\Noselect` name is listed but holds no mail until it is created.
        let only_a_name = with_role.is_none() && listed.is_some() && !error.is_retried();
        if !only_a_name || imap.create_mailbox(target).await.is_err() {
            return Err(error);
        }
        done.relist = true;
        imap.move_messages(&messages.uids, target).await?;
    }
    done.note_moved_to(target);
    Ok(())
}

fn role_folder_name(role: MailboxRole) -> &'static str {
    match role {
        MailboxRole::Inbox => "INBOX",
        MailboxRole::Sent => "Sent",
        MailboxRole::Drafts => "Drafts",
        MailboxRole::Trash => "Trash",
        MailboxRole::Archive => "Archive",
        MailboxRole::Junk => "Junk",
    }
}

/// Mail a move put in a mailbox has its highest UIDs, unless more came in after it.
const MOVE_BACK_SCAN: usize = 100;

/// The messages with `message_ids` among the newest in the selected mailbox, by UID and
/// Message-ID.
// ponytail: a scan of the newest UIDs; SEARCH HEADER Message-ID would find older ones too.
async fn find(imap: &mut impl ImapSession, message_ids: &[String]) -> Result<Vec<(Uid, String)>> {
    let uids = imap.list_uids().await?;
    let newest = &uids[uids.len().saturating_sub(MOVE_BACK_SCAN + message_ids.len())..];
    if newest.is_empty() {
        return Ok(Vec::new());
    }
    let found = imap.fetch_summaries_of(newest).await?;
    Ok(found
        .into_iter()
        .filter_map(|summary| {
            let id = summary.envelope.message_id?;
            message_ids.contains(&id).then_some((summary.uid, id))
        })
        .collect())
}

/// After a UIDVALIDITY change the UIDs of `messages` name other messages, or none.
pub(crate) async fn select(imap: &mut impl ImapSession, messages: &Messages) -> Result<()> {
    if imap.select(&messages.mailbox).await?.uid_validity != messages.uid_validity {
        return Err(Error::UidValidityChanged {
            mailbox: messages.mailbox.clone(),
        });
    }
    Ok(())
}

fn forget_sync_state(store: &mut impl LocalStore, account: AccountId, name: &str) -> Result<()> {
    if let Some((id, mailbox)) = stored_mailbox(store, account, name)? {
        let sync = mailbox.sync.map(|state| SyncState {
            highest_modseq: None,
            ..state
        });
        store.save_mailbox(account, &Mailbox { sync, ..mailbox })?;
        store.set_full_compare_owed(id, true)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::FakeServer;

    fn inbox(uids: &[u32]) -> Messages {
        Messages {
            mailbox: "INBOX".into(),
            uid_validity: UidValidity::new(1).unwrap(),
            uids: uids.iter().filter_map(|&n| Uid::new(n)).collect(),
        }
    }

    #[test]
    fn refused_archive_says_how_many_messages_and_why() {
        let archive = Action::Move {
            messages: inbox(&[1, 2, 3]),
            to: "Archive".into(),
        };
        let over_quota = Error::Deferred("[OVERQUOTA] IMAP MOVE failed: NO mailbox full".into());
        assert_eq!(
            archive.refusal(&over_quota),
            "Couldn't move 3 messages to Archive: mailbox is over quota"
        );
    }

    #[test]
    fn refused_mark_as_read_of_one_message_says_so() {
        let read = Action::Flag {
            messages: inbox(&[1]),
            mode: StoreMode::Add,
            flags: Flags {
                seen: true,
                ..Flags::default()
            },
        };
        let refused = Error::Protocol("[NOPERM] IMAP STORE failed: NO read-only".into());
        assert_eq!(
            read.refusal(&refused),
            "Couldn't mark 1 message as read: no permission"
        );
    }

    fn copied(uids: &[u32]) -> Action {
        Action::Copy {
            messages: inbox(uids),
            to: "Projects".into(),
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_copy_replayed_after_a_lost_connection_makes_no_second_one() {
        let server = server(&[("Projects", None)]);
        server.deliver("INBOX", WON.as_bytes()).unwrap();
        run(&server, &copied(&[1])).await.unwrap();
        run(&server, &copied(&[1])).await.unwrap();
        assert_eq!(
            (
                keywords_in(&server, "INBOX").await.len(),
                keywords_in(&server, "Projects").await.len()
            ),
            (1, 1)
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn taking_a_copy_back_leaves_other_copies_of_the_message() {
        let server = server(&[("Projects", None)]);
        for raw in [WON, WON, WON] {
            server.deliver("Projects", raw.as_bytes()).unwrap();
        }
        let back = |made: Option<Messages>| Action::Uncopy {
            from: "Projects".into(),
            message_ids: vec!["1@x".into()],
            copy: 1,
            made,
        };
        let made = Messages {
            mailbox: "Projects".into(),
            ..inbox(&[2])
        };
        run(&server, &back(Some(made))).await.unwrap();
        let unknown = run(&server, &back(None)).await.unwrap_err();
        assert!(matches!(unknown, Error::NotFound(_)));
        let mut imap = server.session();
        imap.login("ada", "secret").await.unwrap();
        imap.select("Projects").await.unwrap();
        let left: Vec<u32> = imap
            .list_uids()
            .await
            .unwrap()
            .into_iter()
            .map(Uid::get)
            .collect();
        assert_eq!(left, [1, 3]);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn flags_come_off_a_message_that_was_moved_away_and_back() {
        let server = server(&[("Projects", None)]);
        server.deliver("INBOX", WON.as_bytes()).unwrap();
        let tag = Flags {
            keywords: vec!["work".into()],
            ..Flags::default()
        };
        let flag = Action::Flag {
            messages: inbox(&[1]),
            mode: StoreMode::Add,
            flags: tag.clone(),
        };
        let moved = Action::Move {
            messages: inbox(&[1]),
            to: "Projects".into(),
        };
        let back = Action::MoveBack {
            from: "Projects".into(),
            message_ids: vec!["1@x".into()],
            to: "INBOX".into(),
            keyword: None,
            restored: None,
        };
        let unflag = Action::Unflag {
            messages: inbox(&[1]),
            message_ids: vec!["1@x".into()],
            flags: tag,
        };
        for action in [&flag, &moved, &back, &unflag] {
            run(&server, action).await.unwrap();
        }
        assert_eq!(keywords_in(&server, "INBOX").await, [Vec::<String>::new()]);
    }

    const WON: &str = "From: win@lottery.example\r\nMessage-ID: <1@x>\r\nSubject: Won\r\n\r\nHi\r\n";

    fn server(mailboxes: &[(&str, Option<MailboxRole>)]) -> FakeServer {
        let server = FakeServer::new("ada", "secret");
        for (name, role) in mailboxes {
            server.add_mailbox(name, *role);
        }
        server
    }

    async fn run(server: &FakeServer, action: &Action) -> Result<Replay> {
        let mut imap = server.session();
        imap.login("ada", "secret").await?;
        let mut done = Replay::default();
        perform(&mut imap, action, &mut done).await?;
        Ok(done)
    }

    async fn keywords_in(server: &FakeServer, mailbox: &str) -> Vec<Vec<String>> {
        let mut imap = server.session();
        imap.login("ada", "secret").await.unwrap();
        imap.select(mailbox).await.unwrap();
        let uids = imap.list_uids().await.unwrap();
        let found = imap.fetch_summaries_of(&uids).await.unwrap();
        found.into_iter().map(|m| m.flags.keywords).collect()
    }

    fn mark(mailbox: &str, junk: bool) -> Action {
        Action::Junk {
            messages: Messages {
                mailbox: mailbox.into(),
                ..inbox(&[1])
            },
            junk,
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn junk_goes_to_the_junk_mailbox_with_its_keyword() {
        let server = server(&[("Spam", Some(MailboxRole::Junk))]);
        server.deliver("INBOX", WON.as_bytes()).unwrap();
        let done = run(&server, &mark("INBOX", true)).await.unwrap();
        assert_eq!(
            (
                keywords_in(&server, "INBOX").await,
                keywords_in(&server, "Spam").await,
                done.moved_to
            ),
            (vec![], vec![vec![JUNK.to_owned()]], vec!["Spam".to_owned()])
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn junk_marked_not_junk_goes_to_the_inbox_and_swaps_its_keyword() {
        let server = server(&[("Spam", Some(MailboxRole::Junk))]);
        server.deliver("INBOX", WON.as_bytes()).unwrap();
        run(&server, &mark("INBOX", true)).await.unwrap();
        run(&server, &mark("Spam", false)).await.unwrap();
        assert_eq!(
            (
                keywords_in(&server, "INBOX").await,
                keywords_in(&server, "Spam").await
            ),
            (vec![vec![NOT_JUNK.to_owned()]], vec![])
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn junk_marked_not_junk_in_a_second_junk_mailbox_goes_to_the_inbox() {
        let junk = Some(MailboxRole::Junk);
        let server = server(&[("Junk", junk), ("Spam", junk)]);
        server.deliver("Spam", WON.as_bytes()).unwrap();
        run(&server, &mark("Spam", false)).await.unwrap();
        assert_eq!(keywords_in(&server, "INBOX").await, [[NOT_JUNK.to_owned()]]);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn archive_creates_the_folder_when_only_its_unselectable_name_is_listed() {
        let server = server(&[("Archive/2024", None)]);
        server.add_unselectable_mailbox("Archive");
        server.deliver("INBOX", WON.as_bytes()).unwrap();
        let archive = Action::Archive {
            messages: inbox(&[1]),
        };
        let done = run(&server, &archive).await.unwrap();
        assert_eq!(
            (
                keywords_in(&server, "INBOX").await.len(),
                keywords_in(&server, "Archive").await.len(),
                done.moved_to,
                done.relist
            ),
            (0, 1, vec!["Archive".to_owned()], true)
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn junk_marked_not_junk_outside_junk_stays_where_it_is() {
        let server = server(&[("Projects", None)]);
        server.deliver("Projects", WON.as_bytes()).unwrap();
        run(&server, &mark("Projects", false)).await.unwrap();
        assert_eq!(keywords_in(&server, "Projects").await, [[NOT_JUNK.to_owned()]]);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn junk_moves_without_a_keyword_where_the_server_keeps_none() {
        let server = server(&[("Junk", Some(MailboxRole::Junk))]);
        server.without_keywords();
        server.deliver("INBOX", WON.as_bytes()).unwrap();
        run(&server, &mark("INBOX", true)).await.unwrap();
        assert_eq!(keywords_in(&server, "Junk").await, [Vec::<String>::new()]);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn junk_moves_when_the_server_refuses_its_keyword() {
        let server = server(&[("Junk", Some(MailboxRole::Junk))]);
        server.fail_next(
            "store_flags",
            Error::Protocol("NO [LIMIT] too many keywords".into()),
        );
        server.deliver("INBOX", WON.as_bytes()).unwrap();
        run(&server, &mark("INBOX", true)).await.unwrap();
        assert_eq!(keywords_in(&server, "Junk").await.len(), 1);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn junk_gets_a_mailbox_where_the_server_has_none() {
        let server = server(&[]);
        server.deliver("INBOX", WON.as_bytes()).unwrap();
        run(&server, &mark("INBOX", true)).await.unwrap();
        run(&server, &mark("Junk", false)).await.unwrap();
        assert_eq!(keywords_in(&server, "INBOX").await.len(), 1);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn junk_moved_back_swaps_its_keyword_back() {
        let server = server(&[("Junk", Some(MailboxRole::Junk))]);
        server.deliver("INBOX", WON.as_bytes()).unwrap();
        run(&server, &mark("INBOX", true)).await.unwrap();
        let back = Action::MoveBack {
            from: "Junk".into(),
            message_ids: vec!["1@x".into()],
            to: "INBOX".into(),
            keyword: Some(JUNK.into()),
            restored: Some(NOT_JUNK.into()),
        };
        run(&server, &back).await.unwrap();
        assert_eq!(keywords_in(&server, "INBOX").await, [[NOT_JUNK.to_owned()]]);
    }

    #[test]
    fn junk_refused_says_what_was_refused() {
        assert_eq!(
            mark("INBOX", true).refusal(&Error::Deferred("[OVERQUOTA] NO".into())),
            "Couldn't mark 1 message as junk: mailbox is over quota"
        );
    }

    #[test]
    fn refused_draft_save_without_a_known_code_says_the_server_refused() {
        let save = Action::AppendDraft {
            draft: 1,
            message: Vec::new(),
            replaces: Vec::new(),
        };
        let refused = Error::Protocol("IMAP APPEND failed: NO nope".into());
        assert_eq!(
            save.refusal(&refused),
            "Couldn't save the draft: the server refused"
        );
    }
}
