//! Putting a conversation off, in another folder or out as junk, each to be taken back like the rest.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::SystemTime;

use engine::{Mailbox, MailboxId, MailboxRole, ThreadId};
use jiff::tz::TimeZone;
use mail_service::later::{Preset, presets};
use mail_store::{Store, StoredMessage};

use crate::actions::{Change, Chosen, ListAction, Snoozes};
use crate::reader::copies_of;
use crate::{MailError, MailStore, ThreadSummary, Undoable, is_outgoing, listed_row, place_of};

/// A time offered to snooze a conversation until.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SnoozeTime {
    /// "Tomorrow"
    pub label: String,
    pub at: SystemTime,
}

/// A conversation that is away from its folder's list until `until`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SnoozedThread {
    pub folder: u64,
    pub until: SystemTime,
    pub row: ThreadSummary,
}

/// The times offered now where the clock is that of `zone`, such as "Europe/Paris", soonest first; none in a
/// zone Merle doesn't know.
#[uniffi::export]
pub fn snooze_times(zone: &str) -> Vec<SnoozeTime> {
    let Ok(zone) = TimeZone::get(zone) else {
        return Vec::new();
    };
    let offered = presets(SystemTime::now(), &zone);
    let time = |(preset, at): (Preset, SystemTime)| SnoozeTime {
        label: preset.to_string(),
        at,
    };
    offered.into_iter().map(time).collect()
}

#[uniffi::export]
impl MailStore {
    /// Takes the conversation `thread` out of `folder`'s list until `until`, when it comes back unread.
    pub fn snooze(&self, folder: u64, thread: u64, until: SystemTime) -> Result<Arc<Undoable>, MailError> {
        self.act_on(vec![Chosen { folder, thread }], &ListAction::Snooze { until })
    }

    /// The snoozed conversations of every account, the soonest due first.
    pub fn snoozed(&self) -> Result<Vec<SnoozedThread>, MailError> {
        let store = self.lock();
        let (mut snoozed, mut folders) = (Vec::new(), HashMap::new());
        for (row, until) in store.snoozed()? {
            let outgoing = match folders.get(&row.mailbox) {
                Some(outgoing) => *outgoing,
                None => *folders
                    .entry(row.mailbox)
                    .or_insert(is_outgoing(&store, row.mailbox)?),
            };
            snoozed.push(SnoozedThread {
                folder: row.mailbox.0,
                until,
                row: listed_row(&store, row, outgoing)?,
            });
        }
        Ok(snoozed)
    }

    /// Brings the snoozed conversation `thread` back to `folder`'s list now, read or unread as it was.
    pub fn unsnooze(&self, folder: u64, thread: u64) -> Result<Arc<Undoable>, MailError> {
        let (folder, thread) = (MailboxId(folder), ThreadId(thread));
        let mut store = self.lock();
        let before = away(&store, folder, thread)?;
        if before.is_empty() {
            return Err(MailError::Gone);
        }
        store.unsnooze(folder, thread)?;
        Ok(Undoable::one(Change::Snoozed { folder, before }))
    }

    /// Brings back what was snoozed until now, unread, and says when the next is due, for the app to call this
    /// again. A sync does it too as it starts.
    pub fn wake_snoozed(&self) -> Result<Option<SystemTime>, MailError> {
        let mut store = self.lock();
        store.wake_snoozed(SystemTime::now())?;
        Ok(store.next_wake()?)
    }

    /// Moves the conversation `thread` of `folder` to the folder `to` of the same account.
    pub fn move_to(&self, folder: u64, thread: u64, to: u64) -> Result<Arc<Undoable>, MailError> {
        self.act_on(vec![Chosen { folder, thread }], &ListAction::Move { to })
    }

    /// Moves the conversation `thread` of `folder` to Junk, and has the junk filter learn from it.
    pub fn junk(&self, folder: u64, thread: u64) -> Result<Arc<Undoable>, MailError> {
        self.act_on(vec![Chosen { folder, thread }], &ListAction::Junk)
    }

    /// Moves the conversation `thread` from Junk to the Inbox, or takes the junk mark off it in another `folder`,
    /// and has the junk filter learn from it.
    pub fn not_junk(&self, folder: u64, thread: u64) -> Result<Arc<Undoable>, MailError> {
        self.act_on(vec![Chosen { folder, thread }], &ListAction::NotJunk)
    }
}

/// The snoozed emails of `thread` in `folder`, with when each comes back.
pub(crate) fn away(store: &Store, folder: MailboxId, thread: ThreadId) -> Result<Snoozes, MailError> {
    let mut snoozes = store.snoozes(folder, thread)?;
    snoozes.retain(|(_, until)| until.is_some());
    Ok(snoozes)
}

pub(crate) fn cannot(why: &str) -> MailError {
    MailError::CannotDo { why: why.to_owned() }
}

/// What can be done with the mail of a folder: what the apps offer, and what [`MailStore::act_on`] goes by.
pub(crate) struct Allowed {
    pub(crate) archive: bool,
    pub(crate) trash: bool,
    pub(crate) snoozes: bool,
    pub(crate) moves: bool,
    pub(crate) junk: bool,
    pub(crate) unjunk: bool,
}

impl Allowed {
    pub(crate) fn in_folder(mailbox: &Mailbox) -> Self {
        let role = mailbox.purpose();
        let is_junk = engine::holds_junk(&mailbox.name, role);
        let is_trash = role == Some(MailboxRole::Trash);
        // What is unfinished stays where it can be finished, or goes to Trash.
        let moves = role != Some(MailboxRole::Drafts);
        let snoozes = moves && !is_junk && !is_trash;
        Self {
            archive: snoozes && role != Some(MailboxRole::Archive),
            trash: !is_trash,
            snoozes,
            moves,
            junk: moves && !is_junk,
            unjunk: is_junk,
        }
    }
}

/// What can be done with an email where it is.
pub(crate) struct Filing {
    pub(crate) snoozes: bool,
    pub(crate) moves: bool,
}

impl Filing {
    pub(crate) fn of(store: &Store, stored: &StoredMessage) -> Result<Self, MailError> {
        let mut filing = Self {
            snoozes: false,
            moves: false,
        };
        for mailbox in store.mailboxes_holding(stored.id)? {
            let messages = store.thread_messages(mailbox, stored.thread)?;
            // One whose move is still on its way has no number on the server to move it by.
            if copies_of(stored.id, &messages).all(|copy| copy.uid.is_none()) {
                continue;
            }
            if let Some((_, mailbox)) = place_of(store, mailbox)? {
                let allowed = Allowed::in_folder(&mailbox);
                filing.moves |= allowed.moves;
                filing.snoozes |= allowed.snoozes;
            }
        }
        Ok(filing)
    }
}

#[cfg(all(test, feature = "sample"))]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::FolderRole::{Archive, Inbox, Junk, Trash};
    use crate::place_of;
    use crate::testing::{Received, received};

    /// A starred email, unread.
    fn letter() -> Received {
        let mail = received(
            "From: Ada <ada@example.org>\r\nTo: bea@example.org\r\nSubject: Boat\r\nMessage-ID: <boat@example.org>\r\n\r\nSunday?\r\n",
        );
        mail.store.set_starred(mail.inbox, mail.thread, true).unwrap();
        mail
    }

    const HOUR: Duration = Duration::from_secs(3600);
    const MARKS: Option<(bool, bool)> = Some((true, true));

    /// Has the server make every change queued.
    fn replay(mail: &Received) {
        let mut store = mail.store.lock();
        let account = store.accounts().unwrap()[0].id;
        while let Some(queued) = store.next_action(account).unwrap() {
            assert!(store.claim(queued.id).unwrap());
            store.dequeue(queued.id).unwrap();
        }
    }

    #[test]
    fn mail_the_server_could_not_find_again_says_its_move_cannot_be_undone() {
        let raw = "From: Ada <ada@example.org>\r\nTo: bea@example.org\r\nSubject: Boat\r\n\r\nSunday?\r\n";
        for (mail, can_undo) in [(letter(), true), (received(raw), false)] {
            let archived = mail.store.archive(mail.inbox, mail.thread).unwrap();
            assert_eq!(archived.can_undo(), can_undo);
            replay(&mail);
            assert_eq!(mail.store.undo(&archived).is_ok(), can_undo);
        }
    }

    #[test]
    fn a_snoozed_conversation_leaves_the_list_and_undo_brings_it_back_as_it_was() {
        let mail = letter();
        let until = SystemTime::now() + HOUR;
        assert!(mail.opened().can_snooze);
        let snoozed = mail.store.snooze(mail.inbox, mail.thread, until).unwrap();
        assert_eq!(mail.listed(Inbox), None);
        assert_eq!(mail.keywords(mail.inbox), [engine::SNOOZED]);
        let due = mail.store.wake_snoozed().unwrap().unwrap();
        assert!(until.duration_since(due).unwrap() < Duration::from_secs(1));

        // Snoozed again, it goes back to its former time.
        let again = mail.store.snooze(mail.inbox, mail.thread, until + HOUR).unwrap();
        mail.store.undo(&again).unwrap();
        assert_eq!(mail.store.wake_snoozed().unwrap(), Some(due));

        mail.store.undo(&snoozed).unwrap();
        assert_eq!(mail.listed(Inbox), MARKS);
        assert!(mail.keywords(mail.inbox).is_empty());
        assert_eq!(mail.store.wake_snoozed().unwrap(), None);
    }

    #[test]
    fn what_is_due_comes_back_unread() {
        let mail = letter();
        mail.store.mark_read(mail.inbox, mail.message, true).unwrap();
        let past = SystemTime::now() - HOUR;
        let refused = mail.store.snooze(mail.inbox, mail.thread, past).err();
        assert!(matches!(refused, Some(MailError::CannotDo { .. })));
        assert_eq!(mail.listed(Inbox), Some((false, true)));

        let (folder, thread) = (MailboxId(mail.inbox), ThreadId(mail.thread));
        mail.store.lock().snooze(folder, thread, past).unwrap();
        assert_eq!(mail.listed(Inbox), None);
        assert_eq!(mail.store.wake_snoozed().unwrap(), None);
        assert_eq!(mail.listed(Inbox), MARKS);
    }

    #[test]
    fn a_moved_conversation_goes_back_before_the_server_moved_it_and_after() {
        for on_the_server in [false, true] {
            let mail = letter();
            assert!(mail.opened().can_move);
            let archive = mail.folder(Archive);
            let moved = mail.store.move_to(mail.inbox, mail.thread, archive).unwrap();
            assert_eq!((mail.listed(Inbox), mail.listed(Archive)), (None, MARKS));
            if on_the_server {
                replay(&mail);
            }
            mail.store.undo(&moved).unwrap();
            assert_eq!((mail.listed(Inbox), mail.listed(Archive)), (MARKS, None));
        }
    }

    #[test]
    fn mail_only_moves_to_another_folder_of_its_account() {
        let mail = letter();
        let archive = mail.folder(Archive);
        let other = {
            let mut store = mail.store.lock();
            let mut account = store.accounts().unwrap().remove(0);
            account.username = "ada".to_owned();
            let account = store.add_account(&account).unwrap();
            let (_, place) = place_of(&store, MailboxId(archive)).unwrap().unwrap();
            store.save_mailbox(account, &place).unwrap().0
        };
        for to in [mail.inbox, other] {
            let refused = mail.store.move_to(mail.inbox, mail.thread, to).err();
            assert!(matches!(refused, Some(MailError::CannotDo { .. })), "{refused:?}");
        }
        let nowhere = mail.store.move_to(mail.inbox, mail.thread, 999).err();
        assert!(matches!(nowhere, Some(MailError::Gone)));
        assert_eq!(mail.listed(Inbox), MARKS);
    }

    #[test]
    fn junk_and_not_junk_move_and_mark_and_undo_takes_both_back() {
        for on_the_server in [false, true] {
            let mail = letter();
            let junk = mail.folder(Junk);
            let opened = mail.opened();
            assert!(opened.can_junk && !opened.can_unjunk);
            let marked = mail.store.junk(mail.inbox, mail.thread).unwrap();
            assert_eq!((mail.listed(Inbox), mail.listed(Junk)), (None, MARKS));
            assert_eq!(mail.keywords(junk), [engine::JUNK]);
            if on_the_server {
                replay(&mail);
            }
            mail.store.undo(&marked).unwrap();
            assert_eq!((mail.listed(Inbox), mail.listed(Junk)), (MARKS, None));
            assert!(!mail.keywords(mail.inbox).contains(&engine::JUNK.to_owned()));
        }
    }

    #[test]
    fn mail_in_junk_goes_back_to_the_inbox() {
        for on_the_server in [false, true] {
            let mail = letter();
            let junk = mail.folder(Junk);
            // As if the server had filed it there.
            let place = |mail: &Received, to: u64| {
                let mut store = mail.store.lock();
                let message = engine::MessageId(mail.message);
                let summary = engine::MessageSummary {
                    uid: engine::Uid::new(901).unwrap(),
                    flags: engine::Flags {
                        flagged: true,
                        ..engine::Flags::default()
                    },
                    envelope: store.message(message).unwrap().unwrap().envelope,
                    modseq: None,
                };
                store.add_messages(MailboxId(to), &[summary]).unwrap();
                let gone = [engine::Uid::new(900).unwrap()];
                store.remove_messages(MailboxId(mail.inbox), &gone).unwrap();
            };
            place(&mail, junk);
            let opened = mail.opened();
            assert!(opened.can_unjunk && opened.can_move && !opened.can_junk && !opened.can_snooze);
            let refused = mail.store.junk(junk, mail.thread).err();
            assert!(matches!(refused, Some(MailError::CannotDo { .. })));

            let good = mail.store.not_junk(junk, mail.thread).unwrap();
            assert_eq!((mail.listed(Inbox), mail.listed(Junk)), (MARKS, None));
            assert_eq!(mail.keywords(mail.inbox), [engine::NOT_JUNK]);
            if on_the_server {
                replay(&mail);
            }
            mail.store.undo(&good).unwrap();
            assert_eq!((mail.listed(Inbox), mail.listed(Junk)), (None, MARKS));
            assert!(!mail.keywords(junk).contains(&engine::NOT_JUNK.to_owned()));
        }
    }

    #[test]
    fn mail_in_trash_moves_but_is_not_snoozed() {
        let mail = letter();
        mail.store
            .move_to(mail.inbox, mail.thread, mail.folder(Trash))
            .unwrap();
        // Until the server has moved it, it has no number there.
        let opened = mail.opened();
        assert!(!opened.can_move && !opened.can_junk && !opened.can_snooze);
    }

    #[test]
    fn the_times_offered_are_mornings_where_the_phone_is() {
        let labels = |zone| -> Vec<String> {
            let offered = snooze_times(zone).into_iter();
            offered.map(|time| time.label).collect()
        };
        assert!(labels("Asia/Kolkata").ends_with(&["Tomorrow".to_owned(), "Next week".to_owned()]));
        assert!(labels("Mars/Olympus").is_empty());
        let minutes = |zone| {
            let next_week = snooze_times(zone).pop().unwrap().at;
            let since = next_week.duration_since(SystemTime::UNIX_EPOCH).unwrap();
            since.as_secs() / 60 % (24 * 60)
        };
        // 8:00 at UTC+5:30, which has no summer time.
        assert_eq!(minutes("Asia/Kolkata"), 2 * 60 + 30);
    }
}
