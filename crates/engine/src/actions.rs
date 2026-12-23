use std::time::{Duration, SystemTime};

use crate::imap::delete_messages;
use crate::sync::stored_mailbox;
use crate::{
    AccountId, DraftSave, Error, Flags, ImapSession, LocalStore, Mailbox, MailboxRole, Result, SavedDraft,
    StoreMode, SyncState, Uid, UidValidity, delete_draft, save_draft,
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
    /// Moves the messages with these Message-IDs from `from` to `to`: undoes a move the server
    /// made, whose UIDs in `from` aren't known until it syncs. Refused with [`Error::NotFound`]
    /// when one is among the newest messages of neither mailbox.
    MoveBack {
        from: String,
        message_ids: Vec<String>,
        to: String,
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
    /// The messages the action changes by UID; `None` for a move back, a draft save or a change
    /// to a mailbox.
    pub fn messages(&self) -> Option<&Messages> {
        match self {
            Self::Flag { messages, .. }
            | Self::Move { messages, .. }
            | Self::Delete { messages }
            | Self::Trash { messages }
            | Self::Archive { messages } => Some(messages),
            Self::MoveBack { .. }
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
            | Self::Delete { messages }
            | Self::Trash { messages }
            | Self::Archive { messages } => vec![messages.mailbox.as_str()],
            Self::Move { messages, to } => vec![messages.mailbox.as_str(), to.as_str()],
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
                let n = count(messages.uids.len());
                match (mode, flags.seen, flags.flagged) {
                    (StoreMode::Add, true, false) => format!("mark {n} as read"),
                    (StoreMode::Remove, true, false) => format!("mark {n} as unread"),
                    (StoreMode::Add, false, true) => format!("star {n}"),
                    (StoreMode::Remove, false, true) => format!("unstar {n}"),
                    _ => format!("change the flags of {n}"),
                }
            }
            Self::Move { messages, to } => format!("move {} to {to}", count(messages.uids.len())),
            Self::MoveBack { message_ids, to, .. } => {
                format!("move {} back to {to}", count(message_ids.len()))
            }
            Self::Delete { messages } => format!("delete {}", count(messages.uids.len())),
            Self::Trash { messages } => format!("move {} to Trash", count(messages.uids.len())),
            Self::Archive { messages } => format!("archive {}", count(messages.uids.len())),
            Self::AppendDraft { .. } => "save the draft".to_owned(),
            Self::CreateMailbox { name } => format!("create the folder {name}"),
            Self::RenameMailbox { from, to } => format!("rename the folder {from} to {to}"),
            Self::DeleteMailbox { name } => format!("delete the folder {name}"),
        };
        format!("Couldn't {what}: {}", reason(error))
    }
}

fn count(messages: usize) -> String {
    match messages {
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
        let saved = match perform(imap, &action, done).await {
            Ok(saved) => saved,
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
        match (action, saved) {
            (Action::AppendDraft { draft, .. }, Some(saved)) => {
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

async fn perform(
    imap: &mut impl ImapSession,
    action: &Action,
    done: &mut Replay,
) -> Result<Option<DraftSave>> {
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
        Action::MoveBack {
            from,
            message_ids,
            to,
        } => {
            imap.select(from).await?;
            let found = find(imap, message_ids).await?;
            if !found.is_empty() {
                let uids: Vec<Uid> = found.iter().map(|(uid, _)| *uid).collect();
                imap.move_messages(&uids, to).await?;
                done.note_moved_to(to);
            }
            let missing: Vec<String> = message_ids
                .iter()
                .filter(|id| !found.iter().any(|(_, found)| found == *id))
                .cloned()
                .collect();
            if missing.is_empty() {
                return Ok(None);
            }
            imap.select(to).await?;
            if find(imap, &missing).await?.len() < missing.len() {
                return Err(Error::NotFound(format!("{} in {from}", count(missing.len()))));
            }
            Ok(())
        }
        Action::Delete { messages } => {
            select(imap, messages).await?;
            delete_messages(imap, &messages.uids).await
        }
        Action::CreateMailbox { name } => imap.create_mailbox(name).await,
        Action::RenameMailbox { from, to } => imap.rename_mailbox(from, to).await,
        Action::DeleteMailbox { name } => imap.delete_mailbox(name).await,
        Action::Trash { messages } => file_under(imap, messages, MailboxRole::Trash, done).await,
        Action::Archive { messages } => file_under(imap, messages, MailboxRole::Archive, done).await,
        Action::AppendDraft {
            message, replaces, ..
        } => return save_draft(imap, message, replaces).await.map(Some),
    };
    made.map(|()| None)
}

/// A give-up of a deferred move or delete: the retry that would have set `\\Deleted` again will
/// not run, so the flag a deferred expunge left behind is cleared. Best effort.
async fn clear_deleted(imap: &mut impl ImapSession, action: &Action) {
    let (Action::Move { messages, .. }
    | Action::Delete { messages }
    | Action::Trash { messages }
    | Action::Archive { messages }) = action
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
    let target = match mailboxes.iter().find(|m| m.role == Some(role)) {
        Some(mailbox) => mailbox.name.clone(),
        None => {
            let name = role_folder_name(role);
            match mailboxes.iter().find(|m| m.name.eq_ignore_ascii_case(name)) {
                Some(existing) => existing.name.clone(),
                None => {
                    imap.create_mailbox(name).await?;
                    name.to_owned()
                }
            }
        }
    };
    imap.move_messages(&messages.uids, &target).await?;
    done.note_moved_to(&target);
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
async fn select(imap: &mut impl ImapSession, messages: &Messages) -> Result<()> {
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
