//! Mail engine: domain types and sync orchestration, independent of any UI.

mod actions;
pub mod autoconfig;
mod bodies;
mod category;
mod compose;
mod contact;
pub mod document;
mod drafts;
mod error;
mod identity;
mod imap;
mod junk;
mod meeting;
mod notifications;
pub mod oauth;
mod pacing;
mod pop3;
pub mod public;
mod rules;
mod search;
mod secret;
mod send;
mod server_search;
mod settings;
#[cfg(test)]
#[path = "../tests/shared/uid.rs"]
mod shared_uid;
mod sync;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
pub mod trust;
mod types;

pub use actions::{Action, Messages, Queued, Refusal, Replay, Reverse, SNOOZED, Undo, cancel_draft, replay};
pub use bodies::{
    ByteBudget, DEFAULT_MAX_BODY, Reservation, fetch_bodies, fetch_body, fetch_body_up_to, fetch_part,
    fetch_source,
};
pub use category::{
    Category, CategoryStore, Filed, Lacking, MAX_TAB_RULES, TabRefused, TabRule, category_by_model,
    category_by_rules, category_model_is_ready, category_tokens, domain_of, fallback_category, file_lacking,
    list_id,
};
pub use compose::{
    Answer, AttachedFile, INLINE_TYPES, InlineImage, LARGE_ATTACHMENTS, LocalDraft, is_valid_email,
    mentions_attachment, parse_address, parse_addresses, split_typed,
};
pub use contact::{BookContact, ContactId};
pub use document::Document;
pub use drafts::{DraftSave, SavedDraft, delete_draft, message_id, save_draft};
pub use error::{Error, Result};
pub use identity::{Identities, Identity};
pub use imap::{Connect, IdleEvent, ImapSession, PartBytes};
pub use junk::{
    JUNK, JUNK_ABOVE, JunkStore, LEARN_FROM, Learned, NOT_JUNK, filter_junk, filter_stored_junk, holds_junk,
    junk_score, junk_tokens, server_verdict,
};
pub use meeting::Attendance;
pub use notifications::{
    Alert, AlertId, AlertKind, FILING_WAIT, InboxChange, InboxChanges, MailKey, NewMail, Notifier,
    SUMMARY_OVER, is_automated,
};
pub use oauth::{Credential, Provider};
pub use pacing::{Check, Pacing, server_busy};
pub use pop3::{Download, Listed, Pop3Session, Pop3Store, poll_pop3, watch_pop3};
pub use rules::{
    Condition, Matches, Operator, Rule, RuleAction, RuleBatch, RuleId, RuleMail, RuleNeeds, RuleRefused,
    RuleRun, RuleScope, RuleStore, TextField, run_rules,
};
pub use search::{Day, Query, Searchable, Term};
pub use secret::Secret;
pub use send::{Delivery, LocalSent, Outbox, Outgoing, Rejected, SentMailbox, Transport};
pub use server_search::{SERVER_PAGE, ServerHit, ServerSearch};
pub use settings::{
    Accent, Acceptance, AccountAccess, AgentAccess, AgentTool, Agents, Appearance, Categories, ComposeCorner,
    ComposePlace, DEFAULT_LIST_WIDTH, Density, IconNumber, Junk, KeyOrigin, MAX_LIST_WIDTH, MIN_LIST_WIDTH,
    MailboxAccess, NotifyAccounts, NotifyMail, NotifyShows, NotifySound, ReplyPlace, SenderPhotos, Settings,
    SpellCheck, Tab, TextSize, ToolAccess, UpdateChannel,
};
pub use sync::{LocalStore, SyncEvent, Wake, sync_account, sync_mailbox, watch_inbox};
pub use types::{
    Account, AccountId, Address, BodyPart, Envelope, FlagUpdate, Flags, HeaderMarks, Mailbox, MailboxId,
    MailboxRole, MessageId, MessageStructure, MessageSummary, ModSeq, Protocol, Section, SmtpServer,
    StoreMode, SyncState, ThreadId, TlsMode, Uid, UidRange, UidValidity, WantedBody, header_fields,
    is_format_char, one_line,
};

pub const fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}
