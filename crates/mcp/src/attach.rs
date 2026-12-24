//! What agents may attach to a draft or a send (#416): at most [`ATTACHMENTS_MAX`] files and
//! [`LARGE_ATTACHMENTS`] bytes, under names safe on every system, of the type their bytes show,
//! and no program or script unless the user allows them. An image with a `content_id` goes
//! inline, shown where the body names it as `cid:` (#417), and counts toward the same limits.

use base64::Engine as _;
use engine::{LARGE_ATTACHMENTS, LocalDraft};
use mail_mime::image_content_ids;
use schemars::JsonSchema;
use serde::Deserialize;

pub const ATTACHMENTS_MAX: usize = 10;

/// A file to attach: bytes the agent gives, or an attachment of a message it may read, whose
/// bytes it never needs to hold.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Attachment {
    Given(Given),
    Forwarded(Forwarded),
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Given {
    /// The file's name, e.g. "report.pdf". Folders and control characters are dropped.
    pub filename: String,
    /// Its MIME type, e.g. "application/pdf"; it must be the type its bytes show.
    pub content_type: String,
    /// Its bytes, base64-encoded (RFC 4648, with padding).
    pub data_base64: String,
    /// Shows this image inline instead: a markdown body or html names it as cid:<content_id>.
    /// Letters, digits and . _ @ - only.
    pub content_id: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Forwarded {
    /// The id of a message, as search returns it.
    pub from_message: u64,
    /// Which of its attachments, as read_message lists them, from 0.
    pub index: usize,
    /// Shows this image inline instead, as for given files.
    pub content_id: Option<String>,
}

impl Attachment {
    pub fn content_id(&self) -> Option<&str> {
        match self {
            Attachment::Given(given) => given.content_id.as_deref(),
            Attachment::Forwarded(forwarded) => forwarded.content_id.as_deref(),
        }
    }
}

/// Why an attachment was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Refused {
    #[error("Attach at most {ATTACHMENTS_MAX} files to one email.")]
    TooMany,
    #[error("The attachments come to more than 20 MB, which many mail servers refuse. Attach less.")]
    TooLarge,
    #[error("The data_base64 of {0:?} is not base64.")]
    NotBase64(String),
    #[error("{0:?} is not a MIME type, such as application/pdf.")]
    NotAType(String),
    #[error("{name:?} is not {content_type}: its bytes are of another type.")]
    WrongType { name: String, content_type: String },
    #[error(
        "{0:?} is a program or script. Agents may attach those only when the user allows it in the \
         app's Settings."
    )]
    Executable(String),
    #[error("Message {message} has no attachment {index}. read_message lists them, from 0.")]
    NoSuchAttachment { message: u64, index: usize },
    #[error("Message {0} is encrypted: its attachments can't be attached.")]
    Encrypted(u64),
    #[error("{0:?} is not a content_id: use at most {CONTENT_ID_MAX} letters, digits and . _ @ - only.")]
    BadContentId(String),
    #[error("Two inline images have the content_id {0:?}.")]
    ContentIdTwice(String),
    #[error(
        "The inline image {0:?} is not shown: put <img src=\"cid:{0}\"> in html, or ![name](cid:{0}) \
         in a body with format markdown."
    )]
    NotShown(String),
    #[error(
        "The body shows an image cid:{0}, but none of the attachments has that content_id. Attach the \
         image with it, or leave it out."
    )]
    NoSuchImage(String),
    #[error("{0:?} is shown inline, so it must be a PNG, JPEG, GIF or WebP image.")]
    NotAnImage(String),
}

const CONTENT_ID_MAX: usize = 100;

/// Refuses inline images of `given` whose content_id is malformed, repeated, taken by an image
/// `draft` has already, or not shown in the HTML it sends; a plain-text message shows none. Refuses
/// HTML that names an image neither has too: the owner who approves it would see no sign of it.
pub fn check_inline(given: &[Attachment], draft: &LocalDraft) -> Result<(), Refused> {
    let shown = image_content_ids(&draft.written_html);
    let mut seen: Vec<&str> = draft
        .inline
        .iter()
        .map(|image| image.content_id.as_str())
        .collect();
    for id in given.iter().filter_map(Attachment::content_id) {
        let valid = !id.is_empty()
            && id.len() <= CONTENT_ID_MAX
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._@-".contains(&b));
        if !valid {
            return Err(Refused::BadContentId(id.to_owned()));
        }
        if seen.contains(&id) {
            return Err(Refused::ContentIdTwice(id.to_owned()));
        }
        seen.push(id);
    }
    if let Some(id) = given
        .iter()
        .filter_map(Attachment::content_id)
        .find(|id| !shown.iter().any(|shown| shown == id))
    {
        return Err(Refused::NotShown(id.to_owned()));
    }
    match shown.into_iter().find(|id| !seen.contains(&id.as_str())) {
        Some(id) => Err(Refused::NoSuchImage(id)),
        None => Ok(()),
    }
}

impl From<Refused> for String {
    fn from(refused: Refused) -> Self {
        refused.to_string()
    }
}

/// The bytes of `given`, decoded.
pub fn decoded(given: &Given) -> Result<Vec<u8>, Refused> {
    base64::engine::general_purpose::STANDARD
        .decode(given.data_base64.trim())
        .map_err(|_| Refused::NotBase64(given.filename.clone()))
}

/// The bytes of all attachments so far, refused once they pass [`LARGE_ATTACHMENTS`].
#[derive(Debug, Default)]
pub struct Total(u64);

impl Total {
    /// The bytes left for further attachments.
    pub fn room(&self) -> u64 {
        LARGE_ATTACHMENTS.saturating_sub(self.0)
    }

    pub fn add(&mut self, size: usize) -> Result<(), Refused> {
        self.0 = self.0.saturating_add(u64::try_from(size).unwrap_or(u64::MAX));
        if self.0 > LARGE_ATTACHMENTS {
            return Err(Refused::TooLarge);
        }
        Ok(())
    }
}

/// The name `name` goes out under, once `data` may go as `content_type`.
pub fn checked(name: &str, content_type: &str, data: &[u8], executables: bool) -> Result<String, Refused> {
    let name = mail_mime::portable_filename(name);
    if !is_mime_type(content_type) {
        return Err(Refused::NotAType(content_type.to_owned()));
    }
    let sniffed = mail_mime::sniffed_type(data).unwrap_or_default();
    if !executables
        && (mail_mime::is_executable(&name, content_type) || mail_mime::is_executable("", sniffed))
    {
        return Err(Refused::Executable(name));
    }
    if !mail_mime::declared_type_fits(content_type, data) {
        return Err(Refused::WrongType {
            name,
            content_type: content_type.to_owned(),
        });
    }
    Ok(name)
}

/// `type/subtype` of RFC 2045 tokens, with no parameters to smuggle into the header.
fn is_mime_type(content_type: &str) -> bool {
    let token = |part: &str| {
        !part.is_empty()
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"!#$&-^_.+".contains(&b))
    };
    content_type
        .split_once('/')
        .is_some_and(|(kind, subtype)| token(kind) && token(subtype))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refusals_of_a_program_point_to_settings() {
        assert_eq!(
            checked("setup.exe", "application/octet-stream", b"MZ\x90", false),
            Err(Refused::Executable("setup.exe".into()))
        );
    }

    #[test]
    fn refusals_of_a_program_lift_when_the_user_allows_them() {
        assert_eq!(
            checked("setup.exe", "application/octet-stream", b"MZ\x90", true),
            Ok("setup.exe".into())
        );
    }

    #[test]
    fn refusals_catch_a_program_by_its_bytes() {
        assert_eq!(
            checked("invoice.pdf", "application/pdf", b"MZ\x90", false),
            Err(Refused::Executable("invoice.pdf".into()))
        );
    }

    #[test]
    fn refusals_catch_a_type_the_bytes_contradict() {
        assert_eq!(
            checked("photo.png", "image/png", b"%PDF-1.7", false),
            Err(Refused::WrongType {
                name: "photo.png".into(),
                content_type: "image/png".into()
            })
        );
    }

    #[test]
    fn refusals_catch_parameters_in_the_type() {
        assert_eq!(
            checked("a.txt", "text/plain; name=b.exe", b"hi", false),
            Err(Refused::NotAType("text/plain; name=b.exe".into()))
        );
    }

    #[test]
    fn refusals_count_bytes_past_twenty_mb() {
        let mut total = Total::default();
        let first = total.add(15_000_000);
        assert_eq!((first, total.add(5_000_001)), (Ok(()), Err(Refused::TooLarge)));
    }

    fn inline(content_id: &str) -> Attachment {
        Attachment::Given(Given {
            filename: "chart.png".into(),
            content_type: "image/png".into(),
            data_base64: String::new(),
            content_id: Some(content_id.into()),
        })
    }

    fn draft(html: &str) -> LocalDraft {
        let from = engine::Address {
            name: None,
            email: "ada@example.com".into(),
        };
        LocalDraft {
            written_html: html.into(),
            ..LocalDraft::new(1, engine::AccountId(1), from)
        }
    }

    #[test]
    fn refusals_of_an_inline_image_need_it_shown() {
        assert_eq!(
            check_inline(&[inline("chart@x")], &draft("<p>no image</p>")),
            Err(Refused::NotShown("chart@x".into()))
        );
    }

    #[test]
    fn refusals_of_an_inline_image_take_a_clean_content_id() {
        assert_eq!(
            check_inline(&[inline("a\"><b")], &draft("cid:a\"><b")),
            Err(Refused::BadContentId("a\"><b".into()))
        );
    }

    #[test]
    fn refusals_of_an_inline_image_catch_a_repeated_content_id() {
        assert_eq!(
            check_inline(&[inline("a"), inline("a")], &draft("cid:a")),
            Err(Refused::ContentIdTwice("a".into()))
        );
    }

    #[test]
    fn refusals_of_an_inline_image_catch_one_only_the_text_names() {
        assert_eq!(
            check_inline(&[inline("chart@x")], &draft("<p>See cid:chart@x</p>")),
            Err(Refused::NotShown("chart@x".into()))
        );
    }

    #[test]
    fn refusals_catch_an_image_nothing_attached_is() {
        assert_eq!(
            check_inline(&[inline("a")], &draft("<img src=\"cid:a\"><img src=\"cid:ab\">")),
            Err(Refused::NoSuchImage("ab".into()))
        );
    }

    #[test]
    fn refusals_leave_a_shown_inline_image_alone() {
        assert_eq!(
            check_inline(&[inline("chart@x")], &draft("<img src=\"cid:chart@x\">")),
            Ok(())
        );
    }

    #[test]
    fn refusals_leave_a_clean_name_alone() {
        assert_eq!(
            checked("q1/re\u{7}port.pdf", "application/pdf", b"%PDF-1.7", false),
            Ok("q1_report.pdf".into())
        );
    }
}
