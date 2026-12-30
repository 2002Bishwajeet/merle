//! Messages handed over to be sent: those that wait for their time or for the server, and how long one can be
//! taken back. [`MailStore::open_draft`] takes one back.

use std::time::SystemTime;

use mail_store::Departure;

use crate::compose::summary;
use crate::{MailError, MailStore, ThreadSummary};

/// When a message handed over goes out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum Leaving {
    At {
        at: SystemTime,
    },
    /// It is due, and goes as soon as the server can be reached.
    WhenOnline,
    /// It can't be taken back any more.
    OnItsWay,
}

/// A message under Scheduled. Its `row.id` is the draft's.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ScheduledMessage {
    pub row: ThreadSummary,
    pub leaving: Leaving,
}

#[uniffi::export]
impl MailStore {
    /// The messages of every account that go out later, or wait for the server, soonest first. One that can
    /// still be undone isn't among them yet.
    pub fn scheduled(&self) -> Result<Vec<ScheduledMessage>, MailError> {
        let scheduled = self.lock().scheduled_drafts()?;
        let message = |(draft, departure)| ScheduledMessage {
            row: summary(draft, None),
            leaving: match departure {
                Departure::At(at) => Leaving::At { at },
                Departure::WhenOnline => Leaving::WhenOnline,
                Departure::OnItsWay => Leaving::OnItsWay,
            },
        };
        Ok(scheduled.into_iter().map(message).collect())
    }

    /// Sends the message `draft`, handed over before, at another time, or now without one. The running sync is
    /// woken for it.
    pub fn send_at(&self, draft: u64, at: Option<SystemTime>) -> Result<(), MailError> {
        let mut store = self.lock();
        let handed_over = store.draft(draft)?.is_some_and(|draft| draft.sending);
        if !handed_over {
            return Err(MailError::Gone);
        }
        if !store.unsend(draft)? {
            return Err(MailError::BeingSent);
        }
        match at {
            Some(at) => store.schedule(draft, at)?,
            None => store.hand_over(draft, None)?,
        }
        Ok(())
    }

    /// Ends the time to undo of every message, as leaving the app does; how many there were. The running sync is
    /// woken to send them. The scheduled ones keep their time.
    pub fn send_undoable_now(&self) -> Result<u64, MailError> {
        Ok(crate::count(self.lock().send_held_now()?))
    }

    /// How many seconds a message can be taken back once it is sent.
    pub fn undo_seconds(&self) -> Result<u32, MailError> {
        Ok(self.lock().undo_send_seconds()?)
    }

    /// Sets [`MailStore::undo_seconds`], from 5 to 30.
    pub fn set_undo_seconds(&self, seconds: u32) -> Result<(), MailError> {
        Ok(self.lock().set_undo_send_seconds(seconds)?)
    }
}
