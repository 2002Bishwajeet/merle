//! Messages handed over to be sent: those that wait for their time or for the server, and how long one can be
//! taken back. [`MailStore::open_draft`] takes one back.

use std::time::{SystemTime, UNIX_EPOCH};

use engine::LocalDraft;
use mail_store::{Departure, Store};

use crate::compose::{discard, summary};
use crate::filing::cannot;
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

impl From<Departure> for Leaving {
    fn from(departure: Departure) -> Self {
        match departure {
            Departure::At(at) => Self::At { at },
            Departure::WhenOnline => Self::WhenOnline,
            Departure::OnItsWay => Self::OnItsWay,
        }
    }
}

impl Leaving {
    /// Whether both go out in the same minute, or wait for the same thing.
    fn is_with(self, other: Self) -> bool {
        let minute = |at: SystemTime| {
            at.duration_since(UNIX_EPOCH)
                .map_or(0, |since| since.as_secs() / 60)
        };
        match (self, other) {
            (Self::At { at }, Self::At { at: other }) => minute(at) == minute(other),
            _ => self == other,
        }
    }
}

/// The messages under Scheduled that go out together. The `id` of each is the draft's.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ScheduledGroup {
    pub leaving: Leaving,
    pub messages: Vec<ThreadSummary>,
}

/// The time picked for something still to come. It may have passed while the user was deciding.
pub(crate) fn to_come(at: SystemTime) -> Result<SystemTime, MailError> {
    if at > SystemTime::now() {
        Ok(at)
    } else {
        Err(cannot("Pick a time that hasn't passed yet."))
    }
}

#[uniffi::export]
impl MailStore {
    /// The messages of every account that go out later, or wait for the server, soonest first. One that can
    /// still be undone isn't among them yet.
    pub fn scheduled(&self) -> Result<Vec<ScheduledGroup>, MailError> {
        let mut groups: Vec<ScheduledGroup> = Vec::new();
        for (draft, departure) in self.lock().scheduled_drafts()? {
            let (message, leaving) = (summary(draft, None), Leaving::from(departure));
            match groups.iter_mut().find(|group| group.leaving.is_with(leaving)) {
                Some(group) => group.messages.push(message),
                None => groups.push(ScheduledGroup {
                    leaving,
                    messages: vec![message],
                }),
            }
        }
        Ok(groups)
    }

    /// Sends the message `draft`, handed over before, at another time, or now without one. The running sync is
    /// woken for it.
    pub fn send_at(&self, draft: u64, at: Option<SystemTime>) -> Result<(), MailError> {
        let at = at.map(to_come).transpose()?;
        let mut store = self.lock();
        handed_over(&store, draft)?;
        if !store.reschedule(draft, at)? {
            return Err(MailError::BeingSent);
        }
        self.queued().remove(&draft);
        Ok(())
    }

    /// Deletes the message `draft`, handed over before, here and from the server's Drafts: it isn't sent.
    pub fn delete_scheduled(&self, draft: u64) -> Result<(), MailError> {
        let mut store = self.lock();
        let message = handed_over(&store, draft)?;
        if !store.unsend(draft)? {
            return Err(MailError::BeingSent);
        }
        discard(&mut store, &message)
    }

    /// Ends the time to undo of every message, as leaving the app does; how many there were. The running sync is
    /// woken to send them. The scheduled ones keep their time.
    pub fn send_undoable_now(&self) -> Result<u64, MailError> {
        Ok(crate::count(self.lock().send_held_now()?))
    }

    /// Whether a message is on its way, of this run of the app or an earlier one: a sync stopped now could cut it off,
    /// and nobody would know whether it arrived. While the server can be reached (`online`), one that is due counts too.
    pub fn is_sending(&self, online: bool) -> Result<bool, MailError> {
        let messages = self.lock().scheduled_drafts()?;
        Ok(messages.iter().any(|(_, departure)| match departure {
            Departure::At(_) => false,
            Departure::WhenOnline => online,
            Departure::OnItsWay => true,
        }))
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

fn handed_over(store: &Store, draft: u64) -> Result<LocalDraft, MailError> {
    store
        .draft(draft)?
        .filter(|draft| draft.sending)
        .ok_or(MailError::Gone)
}
