//! RFC 5322 / MIME: parsing received mail into what the reader, search and MCP need,
//! sanitising its HTML, and building outgoing messages.

mod agent;
mod build;
mod colour;
mod decode;
mod document;
mod event;
mod files;
mod invitation;
mod mbox;
mod parse;
mod pieces;
mod quote;
mod rich;
mod sanitize;
mod saved;
mod unpainted;
mod unsubscribe;
pub mod vcard;
mod written;

pub use agent::AgentText;
pub use build::{
    AttachmentUnreadable, Draft, MessageReading, NewAttachment, Uneditable, build_body, build_encrypted,
    build_message, build_signed, build_smime_enveloped, build_smime_signed, content_type, display_address,
    new_content_id, prefixed, read_attachments, references, shown_address, shown_images, signature,
    smime_signed_entity,
};
pub use decode::{TransferDecoder, TransferEncoding};
pub use document::{document_to_html, document_to_text, html_to_document, links, markdown_to_document};
pub use event::{Alarm, Event, EventState, Guest, Occurrence, Occurrences, occurrences};
pub use files::{
    FileKind, declared_type_fits, is_executable, portable_filename, sanitize_filename, sniffed_type,
};
pub use invitation::{Every, Invitation, Moment, Repeats, Until, invitation_parts};
pub use mbox::{Entry as MboxEntry, Mbox, is_mbox};
pub use parse::{
    Attachment, ParsedMessage, Pgp, PgpPayload, ProtectedPart, SmimePayload, cms_content_type, decode_text,
    has_attachment, parse, part_content, pgp_payload, smime_payload, with_part_contents,
};
pub use pieces::html_pieces;
pub use quote::{History, html_history, text_history};
pub use rich::{escape_html, markdown_to_html, markdown_to_text};
pub use sanitize::{MAX_HTML_BYTES, SanitizedHtml, html_to_text, sanitize_html, written_text};
pub use saved::SavedMessage;
pub use unpainted::{
    image_content_ids, image_texts, with_image_sources, with_remote_sources, without_window_heights,
};
pub use unsubscribe::Unsubscribe;
pub use written::{MAX_AGENT_HTML_BYTES, TAGS as AGENT_HTML_TAGS, sanitize_agent_html};
