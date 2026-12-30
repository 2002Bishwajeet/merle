//! An email of a test's own in a store of its own.

use engine::{Flags, MailboxId, MessageId, MessageSummary, ThreadId, Uid};
use tempfile::TempDir;

use crate::{FolderRole, MailStore, OpenedMessage};

pub(crate) struct Received {
    pub(crate) directory: TempDir,
    pub(crate) store: MailStore,
    pub(crate) inbox: u64,
    pub(crate) thread: u64,
    pub(crate) message: u64,
}

/// `raw` unread in the Inbox of bea@example.org, whose other folders are there too.
pub(crate) fn received(raw: &str) -> Received {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join("mail.db");
    let store = MailStore::open(&path.to_string_lossy(), vec![0x11; 32]).unwrap();
    store.add_sample_mail(0).unwrap();
    let mut received = Received {
        directory,
        store,
        inbox: 0,
        thread: 0,
        message: 0,
    };
    received.inbox = received.folder(FolderRole::Inbox);
    let summary = MessageSummary {
        uid: Uid::new(900).unwrap(),
        flags: Flags::default(),
        envelope: mail_mime::parse(raw.as_bytes()).envelope,
        modseq: None,
    };
    let mut store = received.store.lock();
    let id = store.add_messages(MailboxId(received.inbox), &[summary]).unwrap()[0];
    store.save_body(id, raw.as_bytes()).unwrap();
    received.thread = store.message(id).unwrap().unwrap().thread.0;
    received.message = id.0;
    drop(store);
    received
}

impl Received {
    pub(crate) fn folder(&self, role: FolderRole) -> u64 {
        let mut folders = self.store.folders().unwrap().into_iter();
        folders.find(|folder| folder.role == role).unwrap().id
    }

    pub(crate) fn opened(&self) -> OpenedMessage {
        self.store.open_message(self.message, false).unwrap()
    }

    /// The conversation's row in the folder with `role`, as whether it is unread and starred.
    pub(crate) fn listed(&self, role: FolderRole) -> Option<(bool, bool)> {
        let rows = self.store.threads(self.folder(role), vec![self.thread]).unwrap();
        rows.first().map(|row| (row.unread, row.starred))
    }

    /// What the email is marked with in `folder`.
    pub(crate) fn keywords(&self, folder: u64) -> Vec<String> {
        let store = self.store.lock();
        let messages = store.thread_messages(MailboxId(folder), ThreadId(self.thread));
        let mut messages = messages.unwrap().into_iter();
        let copy = messages.find(|copy| copy.id == MessageId(self.message));
        copy.unwrap().flags.keywords
    }
}
