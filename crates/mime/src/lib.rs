//! RFC 5322 / MIME: parsing received mail into what the reader, search and MCP need,
//! sanitising its HTML, and building outgoing messages.

mod agent;
mod build;
mod decode;
mod parse;
mod quote;
mod rich;
mod sanitize;
mod unsubscribe;

pub use agent::AgentText;
pub use build::{
    Draft, NewAttachment, build_body, build_encrypted, build_message, build_signed, build_smime_enveloped,
    build_smime_signed, display_address, new_content_id, prefixed, references, smime_signed_entity,
};
pub use decode::{TransferDecoder, TransferEncoding};
pub use parse::{
    Attachment, ParsedMessage, Pgp, PgpPayload, SmimePayload, parse, part_content, pgp_payload,
    smime_payload, with_part_contents,
};
pub use quote::{html_quote_start, text_quote_start};
pub use rich::{markdown_to_html, markdown_to_text};
pub use sanitize::{MAX_HTML_BYTES, SanitizedHtml, html_to_text, sanitize_html};
pub use unsubscribe::Unsubscribe;
