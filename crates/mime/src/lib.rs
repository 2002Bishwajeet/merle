//! RFC 5322 / MIME: parsing received mail into what the reader, search and MCP need,
//! sanitising its HTML, and building outgoing messages.

mod build;
mod decode;
mod parse;
mod sanitize;

pub use build::{
    Draft, NewAttachment, build_body, build_encrypted, build_message, build_signed, display_address,
    references,
};
pub use decode::{TransferDecoder, TransferEncoding};
pub use parse::{
    Attachment, ParsedMessage, Pgp, PgpPayload, parse, part_content, pgp_payload, with_part_contents,
};
pub use sanitize::{MAX_HTML_BYTES, SanitizedHtml, html_to_text, sanitize_html};
