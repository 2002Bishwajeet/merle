//! The mail components every screen composes, drawn from the product theme (#18).
//! `gallery` shows each of them in each state.

mod address;
mod avatar;
mod body_notice;
mod brand;
mod confirm;
mod empty_state;
mod file_drop;
mod hint;
mod loading;
mod mailbox_row;
mod message_row;
mod page;
mod provider_button;
mod reader_header;
mod step;
mod sync_strip;
mod toolbar_button;
mod undo_toast;

pub(crate) use address::{address_line, address_lines};
pub use avatar::Avatar;
pub(crate) use avatar::initial;
pub use body_notice::BodyNotice;
pub(crate) use brand::{mark, wordmark};
pub(crate) use confirm::{Ask, ask_text, confirm};
pub use empty_state::EmptyState;
pub(crate) use file_drop::{DraggedIn, TakesFiles, on_files};
pub(crate) use hint::{Hint, Hinted};
pub use loading::{LoadingRows, loading_bar};
pub use mailbox_row::{Count, MailboxRow};
pub use message_row::{Density, MessageRow};
pub(crate) use message_row::{ROW_GROUP, check_disc};
pub(crate) use page::{
    choice, choices, error_line, first_button, labelled_field, note_card, page_button, page_cancel,
    page_field, page_heading, photo_offer, small_button,
};
pub(crate) use provider_button::{BrowserSignIn, provider_button};
pub use reader_header::{ReaderHeader, Signature, Trust};
pub(crate) use step::{muted_line, step_button, step_heading};
pub(crate) use sync_strip::{FetchBar, FetchLine, SyncStrip, first_sync};
pub use toolbar_button::ToolbarButton;
pub use undo_toast::{
    ToastMessage, dismiss_undo_toast, status_toast, toast_text, undo_toast, with_message, with_offer,
};
