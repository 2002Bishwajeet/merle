use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::SystemTime;

use engine::{
    AccountId, FlagUpdate, LocalStore, Mailbox, MailboxId, MessageId, MessageSummary, Messages, Queued,
    SavedDraft, Uid, WantedBody,
};
use mail_store::Store;

/// The server's store, locked for one call at a time: [`LocalStore`] for the engine's network
/// code, which must not hold the lock across a slow server.
#[derive(Clone)]
pub struct Shared(Arc<Mutex<Store>>);

impl Shared {
    pub fn new(store: Store) -> Self {
        Self(Arc::new(Mutex::new(store)))
    }

    pub fn lock(&self) -> MutexGuard<'_, Store> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

macro_rules! delegate {
    ($(($($recv:tt)+) $name:ident($($arg:ident: $ty:ty),*) -> $ret:ty;)*) => {$(
        fn $name($($recv)+ self $(, $arg: $ty)*) -> engine::Result<$ret> {
            LocalStore::$name(&mut *self.lock(), $($arg),*)
        }
    )*};
}

impl LocalStore for Shared {
    delegate! {
        (&) mailboxes(account: AccountId) -> Vec<(MailboxId, Mailbox)>;
        (&mut) save_mailbox(account: AccountId, mailbox: &Mailbox) -> MailboxId;
        (&mut) remove_mailbox(mailbox: MailboxId) -> ();
        (&) known_uids(mailbox: MailboxId) -> Vec<Uid>;
        (&) history_below(mailbox: MailboxId) -> Option<Uid>;
        (&mut) set_history_below(mailbox: MailboxId, below: Option<Uid>) -> ();
        (&) full_compare_owed(mailbox: MailboxId) -> bool;
        (&mut) set_full_compare_owed(mailbox: MailboxId, owed: bool) -> ();
        (&mut) set_keywords_allowed(mailbox: MailboxId, allowed: bool) -> ();
        (&mut) add_messages(mailbox: MailboxId, messages: &[MessageSummary]) -> Vec<Uid>;
        (&mut) update_flags(mailbox: MailboxId, updates: &[FlagUpdate]) -> Vec<Uid>;
        (&mut) remove_messages(mailbox: MailboxId, uids: &[Uid]) -> ();
        (&mut) settle_moves(mailbox: MailboxId) -> ();
        (&) body(message: MessageId) -> Option<Vec<u8>>;
        (&) source(message: MessageId) -> Option<Vec<u8>>;
        (&) copy_of(message: MessageId) -> Option<(MailboxId, Mailbox, Uid)>;
        (&mut) save_body(message: MessageId, raw: &[u8]) -> ();
        (&mut) save_text_parts(message: MessageId, readable: &[u8]) -> ();
        (&) bodies_wanted(mailbox: MailboxId, now: SystemTime, limit: usize) -> Vec<WantedBody>;
        (&mut) body_failed(message: MessageId, failures: u32, retry_at: SystemTime) -> ();
        (&) next_action(account: AccountId) -> Option<Queued>;
        (&mut) claim(id: u64) -> bool;
        (&mut) dequeue(id: u64) -> ();
        (&mut) copied(id: u64, copies: &Messages) -> ();
        (&mut) defer(id: u64, deferrals: u32, retry_at: SystemTime) -> ();
        (&mut) give_up(id: u64, error: &engine::Error) -> ();
        (&mut) draft_saved(account: AccountId, id: u64, draft: u64, versions: &[SavedDraft]) -> Vec<SavedDraft>;
        (&mut) cancel_draft(account: AccountId, draft: u64) -> Vec<SavedDraft>;
        (&mut) forget_draft(account: AccountId, draft: u64) -> ();
        (&) cancelled_drafts(account: AccountId) -> Vec<u64>;
    }
}
