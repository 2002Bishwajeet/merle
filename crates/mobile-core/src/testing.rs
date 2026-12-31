//! An email of a test's own in a store of its own.

use engine::{
    AccountId, Address, Envelope, Flags, MailKey, MailboxId, MessageId, MessageSummary, NewMail, RuleNeeds,
    RuleScope, RuleStore as _, SyncState, ThreadId, Uid, UidValidity,
};
use tempfile::TempDir;

use crate::{FolderRole, MailStore, OpenedMessage};

pub(crate) struct Received {
    pub(crate) directory: TempDir,
    pub(crate) store: MailStore,
    pub(crate) inbox: u64,
    pub(crate) thread: u64,
    pub(crate) message: u64,
}

/// The Inbox of bea@example.org with nothing in it, in step with its server.
pub(crate) fn empty_inbox() -> Received {
    let directory = TempDir::new().unwrap();
    let store = opened(&directory);
    store.add_sample_mail(0).unwrap();
    let mut received = Received {
        directory,
        store,
        inbox: 0,
        thread: 0,
        message: 0,
    };
    received.inbox = received.folder(FolderRole::Inbox);
    received.reach(1);
    received
}

fn opened(directory: &TempDir) -> MailStore {
    let path = directory.path().join("mail.db");
    MailStore::open(&path.to_string_lossy(), vec![0x11; 32]).unwrap()
}

/// `raw` unread in the Inbox of bea@example.org, whose other folders are there too.
pub(crate) fn received(raw: &str) -> Received {
    let mut received = empty_inbox();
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
    /// The app is started again.
    pub(crate) fn restart(&mut self) {
        // The old store goes first: two of one process on one file have what they tell in common.
        self.store = opened(&TempDir::new().unwrap());
        self.store = opened(&self.directory);
    }

    /// Another store of this process on the same file.
    pub(crate) fn beside(&self) -> MailStore {
        opened(&self.directory)
    }

    /// A sync ends that got the Inbox in step with its server up to `uid_next`.
    pub(crate) fn reach(&self, uid_next: u32) {
        self.sync_state(|sync| sync.uid_next = Uid::new(uid_next).unwrap());
    }

    /// The server numbers the mail in the Inbox anew, and all of it is to come again.
    pub(crate) fn number_anew(&self) {
        self.sync_state(|sync| {
            sync.uid_validity = UidValidity::new(sync.uid_validity.get() + 1).unwrap();
        });
    }

    fn sync_state(&self, change: impl FnOnce(&mut SyncState)) {
        let account = AccountId(self.account());
        let mut store = self.store.lock();
        let mut mailboxes = store.mailboxes(account).unwrap().into_iter();
        let (_, mut inbox) = mailboxes.find(|(id, _)| id.0 == self.inbox).unwrap();
        change(inbox.sync.as_mut().unwrap());
        store.save_mailbox(account, &inbox).unwrap();
    }

    /// The rules go through the new mail, which they do after the junk filter.
    pub(crate) fn judge(&self) {
        let (account, scope) = (AccountId(self.account()), RuleScope::NewMail);
        let mut store = self.store.lock();
        while let Some(batch) = store
            .mail_to_rule(account, scope, None, RuleNeeds::default(), 100)
            .unwrap()
        {
            store.apply_rules(account, scope, &batch, &[]).unwrap();
        }
    }

    pub(crate) fn account(&self) -> u64 {
        self.store.accounts().unwrap()[0].id
    }

    /// [`Received::store_new`], and the sync ends with it.
    pub(crate) fn arrive(&self, uid: u32, subject: &str) -> NewMail {
        let mail = self.store_new(uid, subject);
        self.reach(uid + 1);
        mail
    }

    /// A sync stores an unread email from Inès, numbered `uid`: what it says of it once it is judged.
    pub(crate) fn store_new(&self, uid: u32, subject: &str) -> NewMail {
        let summary = MessageSummary {
            uid: Uid::new(uid).unwrap(),
            flags: Flags::default(),
            envelope: Envelope {
                from: vec![Address {
                    name: Some("Inès Laurent".to_owned()),
                    email: "ines@example.org".to_owned(),
                }],
                subject: Some(subject.to_owned()),
                message_id: Some(format!("{uid}@example.org")),
                ..Envelope::default()
            },
            modseq: None,
        };
        let mailbox = MailboxId(self.inbox);
        let key = MailKey {
            account: AccountId(self.account()),
            mailbox,
            uid: summary.uid,
        };
        let mail = NewMail::of(key, &summary.envelope, false);
        self.store.lock().add_messages(mailbox, &[summary]).unwrap();
        mail
    }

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
