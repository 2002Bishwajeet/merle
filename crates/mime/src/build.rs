use std::borrow::Cow;
use std::collections::HashSet;
use std::path::Path;
use std::time::SystemTime;

use engine::{
    Address, AttachedFile, Attendance, Document, Envelope, Identities, Identity, InlineImage, LocalDraft,
};
use mail_builder::headers::address::Address as BuilderAddress;
use mail_builder::headers::content_type::ContentType;
use mail_builder::headers::message_id::MessageId;
use mail_builder::mime::{MimePart, make_boundary};
use mail_builder::{IoWriter, MessageBuilder};

use crate::document::{document_to_html, document_to_text};
use crate::parse::{rfc822_date, with_part_contents};
use crate::rich::{escape_html, text_to_html};
use crate::sanitize::{builder, shallow};
use crate::{Invitation, MAX_HTML_BYTES, ParsedMessage, Pgp};

/// An outgoing message, plain text or rich. Bcc recipients are not part of the message; the SMTP
/// envelope carries them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Draft {
    pub from: Address,
    pub to: Vec<Address>,
    pub cc: Vec<Address>,
    pub subject: String,
    /// The user's own words. Their formatting goes out when `rich`.
    pub text: Document,
    /// Plain signature of the sending identity, without the `-- ` separator.
    pub signature: String,
    /// The quoted original or forwarded message, placed below the signature.
    pub quoted: String,
    /// Message-ID being replied to, without angle brackets.
    pub in_reply_to: Option<String>,
    pub references: Vec<String>,
    pub reply_to: Option<Address>,
    pub attachments: Vec<NewAttachment>,
    /// Goes out as HTML made from `text`, with a plain-text alternative.
    pub rich: bool,
    /// The quoted original or forwarded message as HTML, when it had HTML; a rich message shows
    /// it in place of `quoted`.
    pub quoted_html: String,
    /// HTML an agent wrote, sanitised: a rich message sends it in place of HTML made from `text`,
    /// which is then its plain-text part as it stands.
    pub written_html: String,
    /// The images `text` (or `written_html` in its place) and `quoted_html` show as `cid:` links;
    /// those they no longer show are left out.
    pub inline: Vec<InlineImage>,
}

/// How the type of a calendar that says something to its reader starts (RFC 6047 §2.4).
const ITIP_TYPE: &str = "text/calendar; method=";

/// A file sent with a message. A calendar whose type names its method goes out beside the text, where calendar
/// programs look for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewAttachment {
    pub name: String,
    pub content_type: String,
    pub data: Vec<u8>,
}

/// A file attached to a draft that could not be read.
#[derive(Debug, thiserror::Error)]
#[error("{name} can't be read ({source})")]
pub struct AttachmentUnreadable {
    pub name: String,
    pub source: std::io::Error,
}

/// Why a saved draft can't be written on again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Uneditable {
    #[error("An encrypted draft can't be edited here.")]
    Encrypted,
    #[error("A draft with attachments can't be edited here.")]
    Attachments,
    #[error("A draft with formatting can't be edited here.")]
    Formatted,
}

/// The files `files` name, read for sending; `kept` reads the type and bytes of one the store
/// keeps. Blocks on disk: call it off the UI thread.
pub fn read_attachments(
    files: &[AttachedFile],
    mut kept: impl FnMut(u64) -> std::io::Result<(String, Vec<u8>)>,
) -> Result<Vec<NewAttachment>, AttachmentUnreadable> {
    files
        .iter()
        .map(|file| read_attachment(file, &mut kept))
        .collect()
}

fn read_attachment(
    file: &AttachedFile,
    kept: impl FnOnce(u64) -> std::io::Result<(String, Vec<u8>)>,
) -> Result<NewAttachment, AttachmentUnreadable> {
    let read = match file.kept {
        Some(id) => kept(id),
        None => std::fs::read(&file.path).map(|data| (content_type(&file.name).to_owned(), data)),
    };
    let (content_type, data) = read.map_err(|source| AttachmentUnreadable {
        name: file.name.clone(),
        source,
    })?;
    Ok(NewAttachment {
        name: file.name.clone(),
        content_type,
        data,
    })
}

/// [`build_message`] of a draft with `files` attached after its own attachments, written with
/// each file read by [`read_attachments`] only once the one before is written: one file's bytes
/// at a time. Its headers and text are built once, so each writing is the same message byte for
/// byte.
pub struct MessageReading<'f> {
    head: Vec<u8>,
    boundary: String,
    files: &'f [AttachedFile],
}

impl<'f> MessageReading<'f> {
    pub fn new(draft: &Draft, files: &'f [AttachedFile]) -> Self {
        if files.is_empty() {
            return Self {
                head: build_message(draft),
                boundary: String::new(),
                files,
            };
        }
        let boundary = make_boundary("_");
        let mixed = ContentType::new("multipart/mixed").attribute("boundary", boundary.as_str());
        let mut parts = vec![content(draft)];
        parts.extend(draft.attachments.iter().map(attachment_part));
        let mut head = serialize(headers(draft).body(MimePart::new(mixed, parts)));
        head.truncate(head.len().saturating_sub(format!("\r\n--{boundary}--\r\n").len()));
        Self {
            head,
            boundary,
            files,
        }
    }

    /// Its headers and text, before the files.
    pub fn head(&self) -> &[u8] {
        &self.head
    }

    /// Writes the message to `out`, reading the files `kept` reads as [`read_attachments`] does.
    /// A file that can't be read is an [`AttachmentUnreadable`] error.
    pub fn write_to(
        &self,
        mut out: impl std::io::Write,
        mut kept: impl FnMut(u64) -> std::io::Result<(String, Vec<u8>)>,
    ) -> std::io::Result<()> {
        out.write_all(&self.head)?;
        if self.files.is_empty() {
            return Ok(());
        }
        for file in self.files {
            let attachment = read_attachment(file, &mut kept).map_err(std::io::Error::other)?;
            out.write_all(format!("\r\n--{}\r\n", self.boundary).as_bytes())?;
            let mut part = IoWriter::new(&mut out);
            attachment_part(&attachment).write_part(&mut part);
            part.into_result()?;
        }
        out.write_all(format!("\r\n--{}--\r\n", self.boundary).as_bytes())
    }
}

/// The MIME type of a file by its extension.
// Adapted from Aviary's `src/ui/attachments.rs` (`inferred_mime`, Apache-2.0), see
// THIRD_PARTY_NOTICES.md.
pub fn content_type(name: &str) -> &'static str {
    let extension = Path::new(name)
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase);
    match extension.as_deref() {
        Some("pdf") => "application/pdf",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("svg") => "image/svg+xml",
        Some("txt" | "md") => "text/plain",
        Some("csv") => "text/csv",
        Some("ics") => "text/calendar",
        Some("eml") => "message/rfc822",
        Some("zip") => "application/zip",
        Some("doc") => "application/msword",
        Some("docx") => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        Some("xls") => "application/vnd.ms-excel",
        Some("xlsx") => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        Some("ppt") => "application/vnd.ms-powerpoint",
        Some("pptx") => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        Some("odt") => "application/vnd.oasis.opendocument.text",
        _ => "application/octet-stream",
    }
}

impl Draft {
    /// `draft` as it goes out: from the identity of its address (or the default), with its
    /// [`signature`], `attachments` already read, and rich unless the draft is plain.
    pub fn from_local(draft: &LocalDraft, identities: &Identities, attachments: Vec<NewAttachment>) -> Draft {
        let identity = identities.sending_from(&draft.from.email);
        Draft {
            from: draft.from.clone(),
            signature: signature(draft.text.as_str(), &identity).to_owned(),
            to: draft.to.clone(),
            cc: draft.cc.clone(),
            subject: draft.subject.clone(),
            text: draft.text.clone(),
            quoted: draft.quoted.clone(),
            in_reply_to: draft.in_reply_to.clone(),
            references: draft.references.clone(),
            attachments,
            rich: !draft.plain,
            quoted_html: draft.quoted_html.clone(),
            written_html: draft.written_html.clone(),
            inline: draft.inline.clone(),
            ..Draft::new(&identity)
        }
    }

    /// A reply to `original` sent as the identity it was addressed to (or the default):
    /// threading headers, `Re:` subject and the quoted body. `all` also addresses the
    /// original's other recipients. None of `identities` is ever a recipient.
    pub fn reply(original: &ParsedMessage, identities: &Identities, all: bool) -> Draft {
        let identity = identities.for_reply(&original.envelope);
        let ours: Vec<Address> = identities.all().iter().map(Identity::address).collect();
        let envelope = &original.envelope;
        let mut to = if original.reply_to.is_empty() {
            envelope.from.clone()
        } else {
            original.reply_to.clone()
        };
        let mut cc = Vec::new();
        if all {
            to.extend(envelope.to.iter().cloned());
            cc = envelope.cc.clone();
        }
        to = distinct(to, &ours);
        if to.is_empty() {
            to = distinct(envelope.to.clone(), &ours);
        }
        let cc = distinct(cc, &[ours.as_slice(), &to].concat());
        let sender = envelope.from.first().map_or_else(String::new, display_address);
        let attribution = match envelope.date {
            Some(date) => format!("On {}, {sender} wrote:", rfc822_date(date)),
            None => format!("{sender} wrote:"),
        };
        let quoted_html = original.html.as_deref().map_or_else(String::new, |html| {
            format!(
                "<p>{}</p>\n<blockquote type=\"cite\">{}</blockquote>",
                escape_html(&attribution),
                clean_html(html)
            )
        });
        Draft {
            to,
            cc,
            subject: prefixed("Re", &["re"], envelope.subject.as_deref()),
            quoted: format!("\n\n{attribution}\n{}", quote(&original.plain_text())),
            quoted_html,
            in_reply_to: envelope.message_id.clone(),
            references: references(envelope),
            ..Draft::new(&identity)
        }
    }

    /// The `answer` to the `invitation` that came with `original`, from `identity` to its organiser. `None`
    /// without one. A subject goes out in the clear, so when the invitation came `encrypted` it is made from that of
    /// `original`, which did too.
    pub fn attendance(
        invitation: &Invitation,
        original: &Envelope,
        encrypted: bool,
        identity: &Identity,
        answer: Attendance,
        now: SystemTime,
    ) -> Option<Draft> {
        let guest = identity.address();
        let reply = invitation.reply(&guest, answer, now)?;
        let (prefix, said) = match answer {
            Attendance::Accepted => ("Accepted", "accepted"),
            Attendance::Tentative => ("Tentative", "tentatively accepted"),
            Attendance::Declined => ("Declined", "declined"),
        };
        let title = invitation.title.as_deref().filter(|_| !encrypted);
        let title = title.or(original.subject.as_deref());
        Some(Draft {
            to: invitation.organizer.clone().into_iter().collect(),
            subject: format!("{prefix}: {}", title.unwrap_or("your invitation")),
            text: format!(
                "{} {said} this invitation.",
                guest.name.as_ref().unwrap_or(&guest.email)
            )
            .into(),
            in_reply_to: original.message_id.clone(),
            references: references(original),
            attachments: vec![NewAttachment {
                name: "reply.ics".to_owned(),
                content_type: format!("{ITIP_TYPE}REPLY"),
                data: reply.into_bytes(),
            }],
            ..Draft::new(identity)
        })
    }

    /// A forward of `original` from `identity`, with its headers and text inline. Recipients are
    /// left to the user; the original's attachments are not carried over.
    pub fn forward(original: &ParsedMessage, identity: &Identity) -> Draft {
        let envelope = &original.envelope;
        let list = |addresses: &[Address]| {
            addresses
                .iter()
                .map(display_address)
                .collect::<Vec<_>>()
                .join(", ")
        };
        let mut header = format!(
            "---------- Forwarded message ----------\nFrom: {}\n",
            list(&envelope.from)
        );
        if let Some(date) = envelope.date {
            header.push_str(&format!("Date: {}\n", rfc822_date(date)));
        }
        header.push_str(&format!(
            "Subject: {}\nTo: {}\n",
            envelope.subject.as_deref().unwrap_or_default(),
            list(&envelope.to)
        ));
        if !envelope.cc.is_empty() {
            header.push_str(&format!("Cc: {}\n", list(&envelope.cc)));
        }
        let quoted_html = original.html.as_deref().map_or_else(String::new, |html| {
            format!("<p>{}</p>\n{}", text_to_html(header.trim_end()), clean_html(html))
        });
        Draft {
            subject: prefixed("Fwd", &["fwd", "fw"], envelope.subject.as_deref()),
            quoted: format!("\n\n{header}\n{}", original.plain_text()),
            quoted_html,
            references: envelope.message_id.iter().cloned().collect(),
            ..Draft::new(identity)
        }
    }

    /// The draft with the images of `original` that its quoted HTML shows by `cid:` link, so
    /// they still show in the reply or forward: of several with one Content-ID, the first. `raw`
    /// is the message `original` was parsed from.
    pub fn with_quoted_images(mut self, original: &ParsedMessage, raw: &[u8]) -> Draft {
        let mut taken: HashSet<&str> = self
            .inline
            .iter()
            .map(|image| image.content_id.as_str())
            .collect();
        let shown: Vec<_> = original
            .attachments
            .iter()
            .filter(|file| {
                file.stored
                    && file
                        .content_id
                        .as_deref()
                        .is_some_and(|id| self.quoted_html.contains(&format!("cid:{id}")) && taken.insert(id))
            })
            .collect();
        let paths: Vec<&[u32]> = shown.iter().map(|file| file.part.as_slice()).collect();
        let mut files = shown.into_iter();
        with_part_contents(raw, &paths, |content| {
            if let (Some(file), Some(content)) = (files.next(), content) {
                self.inline.push(InlineImage {
                    content_id: file.content_id.clone().unwrap_or_default(),
                    name: file.name.clone().unwrap_or_default(),
                    content_type: file.content_type.clone(),
                    data: content.as_ref().into(),
                });
            }
        });
        self
    }

    /// `saved`, a draft kept on the server, to be written on again: its headers and its text,
    /// split back into the user's words, and the quote below the identity's signature when it
    /// holds it. It is sent as the identity it was written as, or the default. Refused when it
    /// is encrypted, formatted (HTML) or has attachments, since none is carried over and replacing it would
    /// lose them.
    pub fn edit(saved: &ParsedMessage, identities: &Identities) -> Result<Draft, Uneditable> {
        if matches!(saved.pgp, Some(Pgp::MimeEncrypted | Pgp::InlineEncrypted)) {
            return Err(Uneditable::Encrypted);
        }
        if !saved.attachments.is_empty() {
            return Err(Uneditable::Attachments);
        }
        if saved.html.is_some() {
            return Err(Uneditable::Formatted);
        }
        let envelope = &saved.envelope;
        let identity = envelope.from.first().map_or_else(
            || identities.default_identity(),
            |from| identities.sending_from(&from.email),
        );
        let whole = saved.plain_text().replace("\r\n", "\n");
        let own = identity.signature.trim_end();
        let split = (!own.is_empty())
            .then(|| format!("\n-- \n{own}"))
            .and_then(|tail| {
                whole
                    .split_once(&tail)
                    .map(|(text, quoted)| (text.to_owned(), quoted.to_owned()))
            });
        let (text, quoted) = split.unwrap_or_else(|| (whole, String::new()));
        Ok(Draft {
            signature: signature(&text, &identity).to_owned(),
            to: envelope.to.clone(),
            cc: envelope.cc.clone(),
            subject: envelope.subject.clone().unwrap_or_default(),
            text: text.into(),
            quoted,
            in_reply_to: envelope.in_reply_to.clone(),
            references: envelope.references.clone(),
            ..Draft::new(&identity)
        })
    }

    /// An empty draft from `identity`.
    pub fn new(identity: &Identity) -> Draft {
        Draft {
            from: identity.address(),
            to: Vec::new(),
            cc: Vec::new(),
            subject: String::new(),
            text: Document::default(),
            signature: identity.signature.trim_end().to_owned(),
            quoted: String::new(),
            in_reply_to: None,
            references: Vec::new(),
            reply_to: identity.reply_to.clone(),
            attachments: Vec::new(),
            rich: false,
            quoted_html: String::new(),
            written_html: String::new(),
            inline: Vec::new(),
        }
    }

    /// Switches the sender to `identity`: its address, Reply-To and signature. The signature
    /// is replaced, never added to, so switching repeatedly leaves one.
    pub fn as_identity(mut self, identity: &Identity) -> Draft {
        self.from = identity.address();
        self.reply_to = identity.reply_to.clone();
        self.signature = identity.signature.trim_end().to_owned();
        self
    }

    /// The plain-text body: the user's text, then the signature after a `-- ` separator
    /// (RFC 3676 §4.3), then the quoted original.
    pub fn body(&self) -> String {
        let mut body = if self.rich && self.written_html.is_empty() {
            document_to_text(&self.text)
        } else {
            self.text.as_str().to_owned()
        };
        if !self.signature.is_empty() {
            body.push_str("\n-- \n");
            body.push_str(&self.signature);
        }
        body.push_str(&self.quoted);
        body
    }

    /// The HTML body of a rich message: the user's text, the signature, then the quoted original.
    pub fn html(&self) -> Option<String> {
        if !self.rich {
            return None;
        }
        let mut html = String::from("<html><body>");
        if self.written_html.is_empty() {
            html.push_str(&document_to_html(&self.text));
        } else {
            html.push_str(&self.written_html);
        }
        if !self.signature.is_empty() {
            html.push_str(&format!(
                "<div>-- <br>\n{}</div>\n",
                text_to_html(&self.signature)
            ));
        }
        if !self.quoted_html.is_empty() {
            html.push_str(&self.quoted_html);
        } else if !self.quoted.is_empty() {
            html.push_str(&format!("<div>{}</div>", text_to_html(&self.quoted)));
        }
        html.push_str("</body></html>");
        Some(html)
    }

    /// The images it shows inline, which go out with it; a plain-text one shows none.
    pub fn shown_images(&self) -> impl Iterator<Item = &InlineImage> {
        shown_images(&self.inline, &self.text, &self.written_html, &self.quoted_html).filter(|_| self.rich)
    }
}

/// The signature `text` goes out with from `identity`: none when it already holds one, as a draft
/// saved by another mail app does.
pub fn signature<'a>(text: &str, identity: &'a Identity) -> &'a str {
    if text.starts_with("-- \n") || text.contains("\n-- \n") {
        ""
    } else {
        identity.signature.trim_end()
    }
}

/// The images of `inline` a rich message shows: in `written_html`, or in `text` when there is
/// none, or in `quoted_html`.
pub fn shown_images<'a>(
    inline: &'a [InlineImage],
    text: &'a Document,
    written_html: &'a str,
    quoted_html: &'a str,
) -> impl Iterator<Item = &'a InlineImage> {
    inline.iter().filter(move |image| {
        let written = match written_html.is_empty() {
            true => text.images().any(|id| id == image.content_id),
            false => image.shown_in(written_html),
        };
        written || image.shown_in(quoted_html)
    })
}

/// A received message's HTML made safe to send on: cleaned as the reader cleans it, without
/// linked stylesheets that would restyle the reply, nested no deeper than the reader allows, and cut where the reader stops reading.
fn clean_html(html: &str) -> String {
    let html = &html[..html.floor_char_boundary(MAX_HTML_BYTES)];
    let shallow = shallow(html);
    builder()
        .rm_tags(&["link"])
        .clean(shallow.as_deref().unwrap_or(html))
        .to_string()
        .trim()
        .to_owned()
}

/// A new Content-ID for an image pasted or dropped into a draft.
pub fn new_content_id() -> String {
    format!("{}@rust-mail", make_boundary("."))
}

/// Serialises a draft to RFC 5322 bytes, ready for SMTP or an IMAP APPEND.
pub fn build_message(draft: &Draft) -> Vec<u8> {
    serialize(with_content(headers(draft), draft))
}

/// The draft's content (text and attachments) as one MIME entity without message headers, with
/// CRLF line ends: what OpenPGP signs or encrypts (RFC 3156 §3).
pub fn build_body(draft: &Draft) -> Vec<u8> {
    let mut out = Vec::new();
    with_content(MessageBuilder::new(), draft).serialize_body(&mut out);
    out
}

/// A `multipart/signed` message (RFC 3156 §5): `entity` from [`build_body`], byte for byte, and
/// the armored detached signature over it, made with `hash`, as OpenPGP names it: "SHA256".
pub fn build_signed(draft: &Draft, entity: &[u8], signature: &str, hash: &str) -> Vec<u8> {
    let content_type = ContentType::new("multipart/signed")
        .attribute("micalg", format!("pgp-{}", hash.to_lowercase()))
        .attribute("protocol", "application/pgp-signature");
    let parts = vec![
        MimePart::raw(entity),
        MimePart::new("application/pgp-signature", signature.as_bytes()).attachment("signature.asc"),
    ];
    serialize(headers(draft).body(MimePart::new(content_type, parts)))
}

/// A `multipart/encrypted` message (RFC 3156 §4) carrying the armored OpenPGP message.
pub fn build_encrypted(draft: &Draft, armored: &str) -> Vec<u8> {
    let content_type =
        ContentType::new("multipart/encrypted").attribute("protocol", "application/pgp-encrypted");
    let parts = vec![
        MimePart::new("application/pgp-encrypted", b"Version: 1\r\n".as_slice()),
        MimePart::new("application/octet-stream", armored.as_bytes()).attachment("encrypted.asc"),
    ];
    serialize(headers(draft).body(MimePart::new(content_type, parts)))
}

/// An S/MIME `multipart/signed` entity without message headers (RFC 8551 §3.5.3): `entity` from
/// [`build_body`], byte for byte, and the DER detached signature over it, made with SHA-256.
pub fn smime_signed_entity(entity: &[u8], signature: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    MessageBuilder::new()
        .body(smime_signed(entity, signature))
        .serialize_body(&mut out);
    out
}

/// The message `draft` as [`smime_signed_entity`] under its headers.
pub fn build_smime_signed(draft: &Draft, entity: &[u8], signature: &[u8]) -> Vec<u8> {
    serialize(headers(draft).body(smime_signed(entity, signature)))
}

/// An `application/pkcs7-mime` message carrying the DER CMS enveloped data (RFC 8551 §3.3).
pub fn build_smime_enveloped(draft: &Draft, enveloped: &[u8]) -> Vec<u8> {
    let content_type = ContentType::new("application/pkcs7-mime")
        .attribute("smime-type", "enveloped-data")
        .attribute("name", "smime.p7m");
    serialize(headers(draft).body(MimePart::new(content_type, enveloped).attachment("smime.p7m")))
}

fn smime_signed<'e>(entity: &'e [u8], signature: &'e [u8]) -> MimePart<'e> {
    let content_type = ContentType::new("multipart/signed")
        .attribute("protocol", "application/pkcs7-signature")
        .attribute("micalg", "sha-256");
    let signature_type = ContentType::new("application/pkcs7-signature").attribute("name", "smime.p7s");
    let parts = vec![
        MimePart::raw(entity),
        MimePart::new(signature_type, signature).attachment("smime.p7s"),
    ];
    MimePart::new(content_type, parts)
}

fn headers(draft: &Draft) -> MessageBuilder<'_> {
    let domain = draft
        .from
        .email
        .rsplit_once('@')
        .map_or("localhost", |(_, domain)| domain);
    let mut builder = MessageBuilder::new()
        .message_id(format!("{}@{domain}", make_boundary(".")))
        .from(builder_address(&draft.from))
        .subject(draft.subject.as_str());
    if !draft.to.is_empty() {
        builder = builder.to(builder_addresses(&draft.to));
    }
    if !draft.cc.is_empty() {
        builder = builder.cc(builder_addresses(&draft.cc));
    }
    if let Some(reply_to) = &draft.reply_to {
        builder = builder.reply_to(builder_address(reply_to));
    }
    // They come from received mail and go out as they are, and a line break ends a header.
    let fits = |id: &&str| !id.contains(char::is_control);
    if let Some(id) = draft.in_reply_to.as_deref().filter(fits) {
        builder = builder.in_reply_to(id);
    }
    let references: Vec<&str> = draft.references.iter().map(String::as_str).filter(fits).collect();
    if !references.is_empty() {
        builder = builder.references(MessageId::new_list(references.into_iter()));
    }
    builder
}

fn with_content<'d>(builder: MessageBuilder<'d>, draft: &'d Draft) -> MessageBuilder<'d> {
    let (calendars, files): (Vec<_>, Vec<_>) = draft
        .attachments
        .iter()
        .partition(|file| file.content_type.starts_with(ITIP_TYPE));
    let mut content = content(draft);
    if !calendars.is_empty() {
        let calendars = calendars
            .into_iter()
            .map(|file| MimePart::new(file.content_type.as_str(), String::from_utf8_lossy(&file.data)));
        content = MimePart::new(
            "multipart/alternative",
            std::iter::once(content).chain(calendars).collect::<Vec<_>>(),
        );
    }
    if files.is_empty() {
        return builder.body(content);
    }
    let mut mixed = vec![content];
    mixed.extend(files.into_iter().map(attachment_part));
    builder.body(MimePart::new("multipart/mixed", mixed))
}

/// The text of `draft`, with its HTML and the images that shows when it is rich.
fn content(draft: &Draft) -> MimePart<'_> {
    let text = MimePart::new("text/plain", Cow::Owned(draft.body()));
    match draft.html() {
        None => text,
        Some(html) => {
            let mut related = vec![MimePart::new("text/html", Cow::Owned(html))];
            related.extend(draft.shown_images().map(|image| {
                MimePart::new(image.content_type.as_str(), &*image.data)
                    .inline()
                    .cid(image.content_id.as_str())
            }));
            let html = if related.len() == 1 {
                related.remove(0)
            } else {
                MimePart::new("multipart/related", related)
            };
            MimePart::new("multipart/alternative", vec![text, html])
        }
    }
}

fn attachment_part(attachment: &NewAttachment) -> MimePart<'_> {
    MimePart::new(attachment.content_type.as_str(), attachment.data.as_slice())
        .attachment(attachment.name.as_str())
}

fn serialize(builder: MessageBuilder<'_>) -> Vec<u8> {
    let mut out = Vec::new();
    builder.serialize(&mut out);
    out
}

fn builder_address(address: &Address) -> BuilderAddress<'_> {
    BuilderAddress::new_address(address.name.as_deref(), address.email.as_str())
}

fn builder_addresses(addresses: &[Address]) -> BuilderAddress<'_> {
    BuilderAddress::new_list(addresses.iter().map(builder_address).collect())
}

/// `Name <email>`, or just the email without a name.
pub fn display_address(address: &Address) -> String {
    match &address.name {
        Some(name) => format!("{name} <{}>", address.email),
        None => address.email.clone(),
    }
}

/// An address as whoever approves a send is shown it: a domain that is not plain ASCII appears as punycode and
/// apart from the local part (`jose @ xn--bcher-kva.example`), so a look-alike of a colleague's
/// domain cannot pass for it.
pub fn shown_address(address: &Address) -> String {
    let Some((local, domain)) = address.email.rsplit_once('@') else {
        return display_address(address);
    };
    if domain.is_ascii() {
        return display_address(address);
    }
    let ascii = punycode_domain(domain);
    let email = format!("{local} @ {ascii}");
    match &address.name {
        Some(name) => format!("{name} <{email}>"),
        None => email,
    }
}

/// The exact domain, label by label, with no UTS46 mapping: a non-ASCII label becomes `xn--` and
/// its punycode, or its `\u{..}` escapes when it can't be encoded, so a character the mapping
/// would fold away (a fullwidth letter) stays visible.
fn punycode_domain(domain: &str) -> String {
    domain
        .split('.')
        .map(|label| {
            if label.is_ascii() {
                label.to_owned()
            } else {
                idna::punycode::encode_str(label)
                    .map_or_else(|| label.escape_unicode().to_string(), |p| format!("xn--{p}"))
            }
        })
        .collect::<Vec<_>>()
        .join(".")
}

/// `addresses` without duplicates and without any in `exclude`, compared by email.
fn distinct(addresses: Vec<Address>, exclude: &[Address]) -> Vec<Address> {
    let mut seen: Vec<String> = exclude.iter().map(|a| a.email.to_lowercase()).collect();
    addresses
        .into_iter()
        .filter(|address| {
            let email = address.email.to_lowercase();
            let new = !seen.contains(&email);
            seen.push(email);
            new
        })
        .collect()
}

/// `subject` with `prefix:` before it ("Re: Lunch"), unless it starts with one of the `existing`
/// prefixes already, in any case.
pub fn prefixed(prefix: &str, existing: &[&str], subject: Option<&str>) -> String {
    let subject = subject.unwrap_or_default().trim();
    let lower = subject.to_lowercase();
    if existing.iter().any(|p| lower.starts_with(&format!("{p}:"))) {
        subject.to_owned()
    } else {
        format!("{prefix}: {subject}")
    }
}

/// `text` quoted for a reply, without its signature (RFC 3676 §4.3).
fn quote(text: &str) -> String {
    let unsigned: Vec<&str> = text.lines().take_while(|line| *line != "-- ").collect();
    unsigned
        .join("\n")
        .trim_end()
        .lines()
        .map(|line| match line {
            "" => ">".to_owned(),
            quoted if quoted.starts_with('>') => format!(">{quoted}"),
            line => format!("> {line}"),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// RFC 5322 §3.6.4: the parent's References, or its In-Reply-To when it has none, then its
/// Message-ID.
pub fn references(envelope: &Envelope) -> Vec<String> {
    let mut references = if envelope.references.is_empty() {
        envelope.in_reply_to.iter().cloned().collect()
    } else {
        envelope.references.clone()
    };
    references.extend(envelope.message_id.iter().cloned());
    references
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, UNIX_EPOCH};

    use engine::document::Style;

    use super::*;
    use crate::{parse, part_content};

    #[test]
    fn a_mapped_away_character_in_the_domain_stays_visible() {
        let shown = |email: &str, name: Option<&str>| {
            shown_address(&Address {
                name: name.map(Into::into),
                email: email.into(),
            })
        };
        let look_alike = shown("bob@\u{ff45}xample.com", None);
        assert!(
            look_alike.starts_with("bob @ xn--") && look_alike.ends_with(".com"),
            "{look_alike}"
        );
        assert_eq!(
            [
                shown("jose@b\u{fc}cher.example", None),
                shown("jose@b\u{fc}cher.example", Some("Jos\u{e9}")),
                shown("jose@example.com", Some("Jos\u{e9}")),
            ],
            [
                "jose @ xn--bcher-kva.example",
                "Jos\u{e9} <jose @ xn--bcher-kva.example>",
                "Jos\u{e9} <jose@example.com>",
            ]
        );
    }

    #[test]
    fn from_local_carries_every_field_and_shares_the_image_bytes() {
        let mut identities = Identities::new(identity("ada@example.org", "Ada"));
        identities.add(identity("ada@work.example", "Ada, at work"));
        let inline = InlineImage {
            content_id: "pic@x".into(),
            name: "pic.png".into(),
            content_type: "image/png".into(),
            data: vec![1, 2].into(),
        };
        let attachment = NewAttachment {
            name: "a.pdf".into(),
            content_type: "application/pdf".into(),
            data: vec![9],
        };
        let draft = LocalDraft {
            to: vec![addr(None, "grace@example.org")],
            cc: vec![addr(None, "cc@example.org")],
            subject: "Notes".into(),
            text: "Body".into(),
            plain: false,
            quoted: "> old".into(),
            quoted_html: "<p>old</p>".into(),
            written_html: "<p>Body</p>".into(),
            inline: vec![inline.clone()],
            in_reply_to: Some("a@x".into()),
            references: vec!["a@x".into()],
            ..LocalDraft::new(1, engine::AccountId(1), addr(None, "ADA@work.example"))
        };
        let built = Draft::from_local(&draft, &identities, vec![attachment.clone()]);
        assert!(std::sync::Arc::ptr_eq(
            &built.inline[0].data,
            &draft.inline[0].data
        ));
        assert_eq!(
            built,
            Draft {
                from: draft.from.clone(),
                to: draft.to.clone(),
                cc: draft.cc,
                subject: "Notes".into(),
                text: "Body".into(),
                signature: "Ada, at work".into(),
                quoted: "> old".into(),
                in_reply_to: Some("a@x".into()),
                references: vec!["a@x".into()],
                reply_to: None,
                attachments: vec![attachment],
                rich: true,
                quoted_html: "<p>old</p>".into(),
                written_html: "<p>Body</p>".into(),
                inline: vec![inline],
            }
        );
    }

    #[test]
    fn read_attachments_reads_and_types_the_files() {
        let dir = std::env::temp_dir().join(format!("mime-attach-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("notes");
        std::fs::write(&path, b"%PDF-1.7").unwrap();
        let file = AttachedFile {
            path: path.display().to_string(),
            name: "notes.PDF".into(),
            size: 8,
            kept: None,
        };
        let read = read_attachments(&[file], none_kept).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(
            read,
            vec![NewAttachment {
                name: "notes.PDF".into(),
                content_type: "application/pdf".into(),
                data: b"%PDF-1.7".to_vec(),
            }]
        );
    }

    #[test]
    fn read_attachments_names_the_file_it_cannot_read() {
        let gone = AttachedFile {
            path: "/nonexistent/rust-mail/slides.odp".into(),
            name: "slides.odp".into(),
            size: 1,
            kept: None,
        };
        let error = read_attachments(&[gone], none_kept).unwrap_err();
        assert!(error.to_string().starts_with("slides.odp can't be read"));
    }

    fn addr(name: Option<&str>, email: &str) -> Address {
        Address {
            name: name.map(str::to_owned),
            email: email.to_owned(),
        }
    }

    fn me() -> Address {
        addr(Some("Me"), "me@example.com")
    }

    #[test]
    fn a_text_with_its_own_signature_is_not_given_another() {
        let identities = Identities::new(identity("ada@example.org", "Ada"));
        let built = |text: &str| {
            let draft = LocalDraft {
                plain: true,
                text: text.into(),
                ..LocalDraft::new(0, engine::AccountId(1), addr(None, "ada@example.org"))
            };
            Draft::from_local(&draft, &identities, Vec::new()).body()
        };
        assert_eq!(
            ["Hi", "Hi\n-- \nAda, elsewhere", "Hi -- \nthere"].map(built),
            [
                "Hi\n-- \nAda",
                "Hi\n-- \nAda, elsewhere",
                "Hi -- \nthere\n-- \nAda"
            ]
        );
    }

    fn identity(email: &str, signature: &str) -> Identity {
        Identity {
            name: None,
            email: email.into(),
            reply_to: None,
            signature: signature.into(),
        }
    }

    fn me_identity() -> Identity {
        Identity {
            name: Some("Me".into()),
            ..identity("me@example.com", "")
        }
    }

    fn mine() -> Identities {
        Identities::new(me_identity())
    }

    fn original() -> ParsedMessage {
        ParsedMessage {
            envelope: Envelope {
                from: vec![addr(Some("Ann"), "ann@example.com")],
                to: vec![me(), addr(None, "bob@example.com")],
                cc: vec![addr(None, "cy@example.com"), addr(None, "ANN@example.com")],
                subject: Some("Plans".into()),
                date: Some(UNIX_EPOCH + Duration::from_secs(1_637_446_921)),
                message_id: Some("m2@example.com".into()),
                in_reply_to: Some("m1@example.com".into()),
                references: vec!["m1@example.com".into()],
                ..Envelope::default()
            },
            text: Some("Lunch?\n\n> earlier\n".into()),
            ..ParsedMessage::default()
        }
    }

    #[test]
    fn a_saved_draft_with_crlf_lines_is_split_at_its_signature() {
        let identities = Identities::new(Identity {
            signature: "Me".into(),
            ..identity("me@example.com", "Me")
        });
        let mut saved = original();
        saved.envelope.from = vec![me()];
        saved.text = Some("Hi\r\n-- \r\nMe\r\n\r\n> earlier\r\n".into());
        let draft = Draft::edit(&saved, &identities).unwrap();
        assert_eq!(
            (draft.text, draft.quoted),
            ("Hi".into(), "\n\n> earlier\n".to_owned())
        );
    }

    #[test]
    fn a_saved_draft_is_edited_with_its_headers_and_its_whole_text() {
        let identities = Identities::new(identity("me@example.com", "Me"));
        let mut saved = original();
        saved.envelope.from = vec![me()];
        let draft = Draft::edit(&saved, &identities).unwrap();
        assert_eq!(
            (draft.from, draft.to, draft.subject, draft.text, draft.in_reply_to),
            (
                identities.default_identity().address(),
                saved.envelope.to,
                "Plans".to_owned(),
                "Lunch?\n\n> earlier\n".into(),
                Some("m1@example.com".to_owned())
            )
        );
    }

    #[test]
    fn a_saved_draft_is_split_at_the_signature_so_it_is_added_once() {
        let identities = Identities::new(identity("me@example.com", "Me"));
        let mut saved = original();
        saved.envelope.from = vec![me()];
        saved.text = Some("Hi\n-- \nMe\n\n> quoted\n".into());
        let draft = Draft::edit(&saved, &identities).unwrap();
        assert_eq!(
            (draft.text.as_str(), draft.quoted.as_str(), draft.body()),
            ("Hi", "\n\n> quoted\n", "Hi\n-- \nMe\n\n> quoted\n".to_owned())
        );
    }

    #[test]
    fn a_saved_draft_with_another_signature_is_not_given_a_second_one() {
        let identities = Identities::new(Identity {
            signature: "New".into(),
            ..identity("me@example.com", "Me")
        });
        let mut saved = original();
        saved.envelope.from = vec![me()];
        saved.text = Some("Hi\n-- \nOld\n".into());
        let draft = Draft::edit(&saved, &identities).unwrap();
        assert_eq!(draft.body(), "Hi\n-- \nOld\n");
    }

    #[test]
    fn a_draft_with_attachments_encryption_or_html_is_not_edited() {
        let identities = mine();
        let mut with_file = Draft::new(&me_identity());
        with_file.attachments.push(NewAttachment {
            content_type: "application/pdf".into(),
            name: "plan.pdf".into(),
            data: b"%PDF".to_vec(),
        });
        let with_file = parse(&build_message(&with_file));
        let mut encrypted = original();
        encrypted.pgp = Some(Pgp::MimeEncrypted);
        let mut html = original();
        html.html = Some("<p>Lunch?</p>".into());
        for (saved, why) in [
            (with_file, Uneditable::Attachments),
            (encrypted, Uneditable::Encrypted),
            (html, Uneditable::Formatted),
        ] {
            assert_eq!(Draft::edit(&saved, &identities), Err(why));
        }
    }

    #[test]
    fn reply_goes_to_the_sender_threaded_onto_the_original_and_quotes_it() {
        let draft = Draft::reply(&original(), &mine(), false);
        assert_eq!(
            (draft.to, draft.cc, draft.subject.as_str()),
            (vec![addr(Some("Ann"), "ann@example.com")], vec![], "Re: Plans")
        );
        assert_eq!(
            (draft.in_reply_to.as_deref(), draft.references),
            (
                Some("m2@example.com"),
                vec!["m1@example.com".to_owned(), "m2@example.com".to_owned()]
            )
        );
        assert_eq!(
            draft.quoted,
            "\n\nOn Sat, 20 Nov 2021 22:22:01 +0000, Ann <ann@example.com> wrote:\n> Lunch?\n>\n>> earlier"
        );
    }

    #[test]
    fn reply_threads_from_in_reply_to_when_parent_has_no_references() {
        let mut parent = original();
        parent.envelope.references.clear();
        let draft = Draft::reply(&parent, &mine(), false);
        assert_eq!(
            draft.references,
            vec!["m1@example.com".to_owned(), "m2@example.com".to_owned()]
        );
    }

    #[test]
    fn a_message_id_with_a_control_character_is_left_out_of_a_reply() {
        for control in ['\r', '\0', '\u{7f}'] {
            let original = parse(
                format!(
                    "From: ann@example.com\r\nMessage-ID: <m2{control}2@example.com>\r\n\
                     References: <m0@example.com> <m1{control}1@example.com>\r\n\r\nLunch?\r\n"
                )
                .as_bytes(),
            );
            let received = original.envelope.message_id.as_deref();
            assert_eq!(received, Some(format!("m2{control}2@example.com").as_str()));
            let reply = parse(&build_message(&Draft::reply(&original, &mine(), false)));
            assert_eq!(
                (reply.envelope.in_reply_to, reply.envelope.references),
                (None, vec!["m0@example.com".to_owned()])
            );
        }
    }

    #[test]
    fn reply_leaves_the_original_signature_out_of_the_quote() {
        let mut original = original();
        original.text = Some("Lunch?\r\n-- \r\nAnn\r\nSent from my phone\r\n".into());
        let draft = Draft::reply(&original, &mine(), false);
        assert!(draft.quoted.ends_with("wrote:\n> Lunch?"), "{}", draft.quoted);
    }

    #[test]
    fn reply_prefers_reply_to() {
        let mut msg = original();
        msg.reply_to = vec![addr(None, "list@example.com")];
        assert_eq!(
            Draft::reply(&msg, &mine(), false).to,
            vec![addr(None, "list@example.com")]
        );
    }

    #[test]
    fn reply_all_adds_recipients_without_me_or_duplicates() {
        let draft = Draft::reply(&original(), &mine(), true);
        assert_eq!(
            (draft.to, draft.cc),
            (
                vec![
                    addr(Some("Ann"), "ann@example.com"),
                    addr(None, "bob@example.com")
                ],
                vec![addr(None, "cy@example.com")]
            )
        );
    }

    #[test]
    fn reply_to_own_message_goes_to_its_recipients() {
        let mut msg = original();
        msg.envelope.from = vec![me()];
        assert_eq!(
            Draft::reply(&msg, &mine(), false).to,
            vec![addr(None, "bob@example.com")]
        );
    }

    #[test]
    fn reply_keeps_existing_re_prefix() {
        let mut msg = original();
        msg.envelope.subject = Some("RE: Plans".into());
        assert_eq!(Draft::reply(&msg, &mine(), false).subject, "RE: Plans");
    }

    #[test]
    fn forward_includes_original_headers_and_text() {
        let draft = Draft::forward(&original(), &me_identity());
        let expected = concat!(
            "\n\n---------- Forwarded message ----------\n",
            "From: Ann <ann@example.com>\n",
            "Date: Sat, 20 Nov 2021 22:22:01 +0000\n",
            "Subject: Plans\n",
            "To: Me <me@example.com>, bob@example.com\n",
            "Cc: cy@example.com, ANN@example.com\n",
            "\nLunch?\n\n> earlier\n",
        );
        assert_eq!(
            (draft.subject.as_str(), draft.body().as_str()),
            ("Fwd: Plans", expected)
        );
    }

    #[test]
    fn reply_is_sent_as_the_identity_it_was_addressed_to() {
        let mut identities = mine();
        identities.add(Identity {
            name: Some("Ada".into()),
            reply_to: Some(addr(None, "desk@example.com")),
            ..identity("bob@example.com", "Ada\nExample Ltd\n")
        });
        let draft = Draft::reply(&original(), &identities, false);
        assert_eq!(me_identity().address(), draft.from);
        let mut msg = original();
        msg.envelope.to = vec![addr(None, "bob@example.com")];
        let draft = Draft::reply(&msg, &identities, false);
        let parsed = parse(&build_message(&draft));
        assert_eq!(
            (draft.from.email.as_str(), parsed.reply_to[0].email.as_str()),
            ("bob@example.com", "desk@example.com")
        );
    }

    #[test]
    fn signature_sits_between_the_users_text_and_the_quote() {
        let mut identities = mine();
        identities.add(identity("bob@example.com", "Ada"));
        let mut msg = original();
        msg.envelope.to = vec![addr(None, "bob@example.com")];
        let mut draft = Draft::reply(&msg, &identities, false);
        draft.text = "Hi Ann".into();
        assert_eq!(
            draft.body(),
            "Hi Ann\n-- \nAda\n\nOn Sat, 20 Nov 2021 22:22:01 +0000, Ann <ann@example.com> wrote:\n> Lunch?\n>\n>> earlier"
        );
    }

    #[test]
    fn switching_identity_replaces_the_signature() {
        let mut draft = Draft::forward(&original(), &identity("me@example.com", "Ada"));
        draft.text = "FYI".into();
        let draft = draft.as_identity(&identity("work@example.com", "Bob"));
        let body = draft.body();
        assert_eq!(
            (
                body.matches("\n-- \n").count(),
                body.contains("Ada"),
                body.starts_with("FYI\n-- \nBob\n")
            ),
            (1, false, true)
        );
    }

    #[test]
    fn reply_all_drops_every_one_of_our_identities() {
        let mut identities = mine();
        identities.add(identity("work@example.com", ""));
        let mut msg = original();
        msg.envelope.to = vec![addr(None, "work@example.com"), addr(None, "bob@example.com")];
        msg.envelope.cc = vec![me(), addr(None, "cy@example.com")];
        let draft = Draft::reply(&msg, &identities, true);
        assert_eq!(
            (draft.from.email.as_str(), draft.to, draft.cc),
            (
                "work@example.com",
                vec![
                    addr(Some("Ann"), "ann@example.com"),
                    addr(None, "bob@example.com")
                ],
                vec![addr(None, "cy@example.com")]
            )
        );
    }

    #[test]
    fn a_reply_to_an_invitation_goes_out_beside_its_text() {
        let asked = parse(include_bytes!("../tests/corpus/34-invitation-google.eml"));
        let guest = identity("demo1@example.org", "Ada, at work");
        let now = UNIX_EPOCH + Duration::from_secs(1_798_466_400);
        let mut answer = Draft::attendance(
            asked.invitation.as_deref().unwrap(),
            &asked.envelope,
            false,
            &guest,
            Attendance::Declined,
            now,
        )
        .unwrap();
        assert_eq!(
            (answer.to.as_slice(), answer.subject.as_str(), &answer.in_reply_to),
            (
                &[addr(Some("Marek Dvořák"), "marek@choir.example")][..],
                "Declined: Rehearsal for the spring concert",
                &Some("calendar-6f0a1c@choir.example".to_owned()),
            )
        );
        let calendar = answer.attachments[0].data.clone();
        let raw = build_message(&answer);
        let written = String::from_utf8_lossy(&raw);
        assert!(written.contains("multipart/alternative") && !written.contains("multipart/mixed"));
        assert!(!written.contains("Content-Disposition"), "{written}");
        assert!(
            written.contains("Content-Type: text/calendar; method=REPLY; charset=\"utf-8\""),
            "{written}"
        );
        let sent = parse(&raw);
        let part = part_content(&raw, &sent.attachments[0].part).unwrap();
        assert_eq!(part, calendar);
        assert!(sent.text.unwrap().contains("declined this invitation."));

        answer.attachments.push(NewAttachment {
            name: "map.png".into(),
            content_type: "image/png".into(),
            data: vec![7; 9],
        });
        let sent = parse(&build_message(&answer));
        let files: Vec<_> = sent
            .attachments
            .iter()
            .map(|file| file.content_type.as_str())
            .collect();
        assert_eq!(files, ["text/calendar", "image/png"]);
    }

    #[test]
    fn the_answer_to_an_encrypted_invitation_keeps_its_title_out_of_the_subject() {
        let asked = parse(include_bytes!("../tests/corpus/34-invitation-google.eml"));
        let guest = identity("demo1@example.org", "");
        let subject = |outer: Option<&str>| {
            let original = Envelope {
                subject: outer.map(str::to_owned),
                ..asked.envelope.clone()
            };
            let invitation = asked.invitation.as_deref().unwrap();
            let answer = Attendance::Accepted;
            Draft::attendance(invitation, &original, true, &guest, answer, UNIX_EPOCH)
                .unwrap()
                .subject
        };
        assert_eq!(
            [subject(Some("...")), subject(None)],
            ["Accepted: ...", "Accepted: your invitation"]
        );
    }

    #[test]
    fn built_message_parses_back() {
        let draft = Draft {
            from: me(),
            to: vec![addr(Some("Zoë"), "zoe@example.com")],
            cc: vec![addr(None, "cy@example.com")],
            subject: "Grüße".into(),
            text: "Hallo Zoë\n".into(),
            signature: String::new(),
            quoted: String::new(),
            in_reply_to: Some("m2@example.com".into()),
            references: vec!["m1@example.com".into(), "m2@example.com".into()],
            reply_to: None,
            attachments: vec![NewAttachment {
                name: "notes.txt".into(),
                content_type: "text/plain".into(),
                data: b"remember".to_vec(),
            }],
            rich: false,
            quoted_html: String::new(),
            written_html: String::new(),
            inline: Vec::new(),
        };
        let parsed = parse(&build_message(&draft));
        let envelope = &parsed.envelope;
        assert_eq!(
            (
                &envelope.from,
                &envelope.to,
                &envelope.cc,
                envelope.subject.as_deref(),
                envelope.in_reply_to.as_deref(),
                &envelope.references,
                parsed.text.as_deref(),
                parsed.attachments.len(),
                parsed.attachments[0].name.as_deref(),
            ),
            (
                &vec![me()],
                &draft.to,
                &draft.cc,
                Some("Grüße"),
                Some("m2@example.com"),
                &draft.references,
                Some("Hallo Zoë\r\n"),
                1,
                Some("notes.txt"),
            )
        );
        let id = envelope.message_id.as_deref().unwrap_or_default();
        assert!(id.ends_with("@example.com"), "{id}");
        assert!(envelope.date.is_some());
    }

    fn none_kept(_: u64) -> std::io::Result<(String, Vec<u8>)> {
        Err(std::io::ErrorKind::NotFound.into())
    }

    fn png(id: u64) -> (String, Vec<u8>) {
        ("image/png".into(), format!("png {id}").into_bytes())
    }

    fn kept_file(id: u64) -> AttachedFile {
        AttachedFile {
            path: String::new(),
            name: format!("{id}.png"),
            size: 5,
            kept: Some(id),
        }
    }

    #[test]
    fn read_attachments_reads_a_kept_file_with_its_kept_type() {
        assert_eq!(
            read_attachments(&[kept_file(4)], |id| Ok(png(id))).unwrap(),
            vec![NewAttachment {
                name: "4.png".into(),
                content_type: "image/png".into(),
                data: b"png 4".to_vec(),
            }]
        );
    }

    /// A message's subject, text, and each attachment's name, type and bytes.
    type Said = (
        Option<String>,
        Option<String>,
        Vec<(Option<String>, String, Option<Vec<u8>>)>,
    );

    /// What a message says, apart from its boundaries, Message-ID and Date.
    fn said(raw: &[u8]) -> Said {
        let parsed = parse(raw);
        let attachments = parsed
            .attachments
            .iter()
            .map(|a| {
                (
                    a.name.clone(),
                    a.content_type.clone(),
                    crate::part_content(raw, &a.part),
                )
            })
            .collect();
        (parsed.envelope.subject, parsed.text, attachments)
    }

    fn written(
        message: &MessageReading<'_>,
        kept: impl FnMut(u64) -> std::io::Result<(String, Vec<u8>)>,
    ) -> Vec<u8> {
        let mut out = Vec::new();
        message.write_to(&mut out, kept).unwrap();
        out
    }

    #[test]
    fn a_message_built_reading_one_file_at_a_time_is_the_message_built_whole_every_time() {
        let draft = draft_with_attachment();
        assert_eq!(
            said(&written(&MessageReading::new(&draft, &[]), none_kept)),
            said(&build_message(&draft)),
            "no files"
        );

        let files = [kept_file(1), kept_file(2)];
        let mut whole = draft.clone();
        whole
            .attachments
            .extend(read_attachments(&files, |id| Ok(png(id))).unwrap());
        let message = MessageReading::new(&draft, &files);
        let mut read = Vec::new();
        let first = written(&message, |id| {
            read.push(id);
            Ok(png(id))
        });
        assert_eq!((said(&first), read), (said(&build_message(&whole)), vec![1, 2]));
        assert!(first.starts_with(message.head()));
        assert_eq!(written(&message, |id| Ok(png(id))), first);
    }

    #[test]
    fn a_message_whose_file_is_gone_is_not_written() {
        let draft = draft_with_attachment();
        let files = [kept_file(1)];
        let error = MessageReading::new(&draft, &files)
            .write_to(Vec::new(), none_kept)
            .unwrap_err();
        assert!(error.to_string().starts_with("1.png can't be read"));
    }

    fn draft_with_attachment() -> Draft {
        Draft {
            text: "line one\nline two\n".into(),
            attachments: vec![NewAttachment {
                name: "notes.txt".into(),
                content_type: "text/plain".into(),
                data: b"remember".to_vec(),
            }],
            quoted: String::new(),
            signature: String::new(),
            ..Draft::forward(&original(), &me_identity())
        }
    }

    #[test]
    fn body_parses_as_the_draft_content_and_has_no_bare_line_feeds() {
        let body = build_body(&draft_with_attachment());
        let bare = body
            .iter()
            .enumerate()
            .any(|(i, &b)| b == b'\n' && (i == 0 || body[i - 1] != b'\r'));
        assert!(!bare, "{}", String::from_utf8_lossy(&body));
        let parsed = parse(&body);
        assert_eq!(
            (parsed.text.as_deref(), parsed.attachments.len()),
            (Some("line one\r\nline two\r\n"), 1)
        );
    }

    #[test]
    fn signed_message_carries_entity_byte_for_byte() {
        let draft = draft_with_attachment();
        let entity = build_body(&draft);
        let raw = build_signed(&draft, &entity, "-----BEGIN PGP SIGNATURE-----\r\n", "SHA256");
        assert_eq!(
            (parse(&raw).pgp, crate::pgp_payload(&raw)),
            (
                Some(crate::Pgp::MimeSigned),
                Some(crate::PgpPayload::Signed {
                    content: entity,
                    signature: b"-----BEGIN PGP SIGNATURE-----\r\n".to_vec()
                })
            )
        );
        assert_eq!(parse(&raw).envelope.subject.as_deref(), Some("Fwd: Plans"));
    }

    #[test]
    fn encrypted_message_carries_armored_payload() {
        let armored = "-----BEGIN PGP MESSAGE-----\r\n\r\nabc\r\n-----END PGP MESSAGE-----\r\n";
        let raw = build_encrypted(&draft_with_attachment(), armored);
        assert_eq!(
            (parse(&raw).pgp, crate::pgp_payload(&raw)),
            (
                Some(crate::Pgp::MimeEncrypted),
                Some(crate::PgpPayload::Encrypted(armored.as_bytes().to_vec()))
            )
        );
    }

    #[test]
    fn smime_signed_message_and_entity_carry_the_entity_byte_for_byte() {
        let draft = draft_with_attachment();
        let entity = build_body(&draft);
        let signature = [0x30, 0x80, 0xff];
        for raw in [
            build_smime_signed(&draft, &entity, &signature),
            smime_signed_entity(&entity, &signature),
        ] {
            assert_eq!(
                crate::smime_payload(&raw),
                Some(crate::SmimePayload::Signed {
                    content: entity.clone(),
                    signature: signature.to_vec()
                })
            );
        }
    }

    #[test]
    fn a_reply_to_html_mail_quotes_its_html_without_scripts() {
        let draft = rich_reply();
        assert_eq!(
            draft.quoted_html,
            "<p>On Sat, 20 Nov 2021 22:22:01 +0000, Ann &lt;ann@example.com&gt; wrote:</p>\n\
             <blockquote type=\"cite\"><p>Lunch <b>Friday</b>?</p></blockquote>"
        );
    }

    #[test]
    fn smime_enveloped_message_carries_the_cms_object_and_headers() {
        let raw = build_smime_enveloped(&draft_with_attachment(), &[0x30, 0x80, 0xff]);
        assert_eq!(
            (
                crate::smime_payload(&raw),
                parse(&raw).envelope.subject.as_deref()
            ),
            (
                Some(crate::SmimePayload::Opaque(vec![0x30, 0x80, 0xff])),
                Some("Fwd: Plans")
            )
        );
    }

    #[test]
    fn written_html_goes_out_in_place_of_the_markdown_with_its_own_text_part() {
        let draft = Draft {
            text: "Yes, noon.\n\n[image: map.png]".into(),
            written_html: "<p>Yes, <b>noon</b>.</p><img src=\"cid:map@x\" alt=\"map.png\">".into(),
            ..rich_reply()
        };
        let raw = build_message(&draft);
        let parsed = parse(&raw);
        let html = parsed.html.unwrap_or_default().replace("\r\n", "\n");
        assert_eq!(
            (
                parsed
                    .text
                    .as_deref()
                    .map(|text| text.starts_with("Yes, noon.\r\n\r\n[image: map.png]\r\n-- \r\nAda")),
                parsed
                    .text
                    .as_deref()
                    .map(|text| text.contains("wrote:\r\n> Lunch?")),
                html.starts_with(
                    "<html><body><p>Yes, <b>noon</b>.</p><img src=\"cid:map@x\" alt=\"map.png\"><div>-- "
                ),
                html.contains("<blockquote type=\"cite\"><p>Lunch <b>Friday</b>?</p></blockquote>"),
                parsed
                    .attachments
                    .first()
                    .and_then(|image| image.content_id.clone()),
            ),
            (Some(true), Some(true), true, true, Some("map@x".to_owned()))
        );
    }

    #[test]
    fn written_html_sends_only_the_images_it_shows() {
        let draft = Draft {
            text: "Yes.".into(),
            written_html: "<p>Yes.</p>".into(),
            ..rich_reply()
        };
        assert_eq!(parse(&build_message(&draft)).attachments.len(), 0);
    }

    #[test]
    fn a_rich_draft_goes_out_as_html_with_a_clean_text_alternative() {
        let raw = build_message(&rich_reply());
        let parsed = parse(&raw);
        let raw = String::from_utf8_lossy(&raw);
        let html = parsed.html.unwrap_or_default().replace("\r\n", "\n");
        assert_eq!(
            (
                raw.contains("multipart/alternative"),
                raw.contains("multipart/related"),
                parsed
                    .text
                    .as_deref()
                    .map(|text| text.starts_with("Yes, noon.\r\n\r\n[image: map.png]\r\n-- \r\nAda")),
                html.starts_with("<html><body><p>Yes, <strong>noon</strong>.</p>"),
                html.contains("<img src=\"cid:map@x\" alt=\"map.png\">"),
                html.contains("<div>-- <br>\nAda</div>"),
                html.contains("<blockquote type=\"cite\"><p>Lunch <b>Friday</b>?</p></blockquote>"),
                parsed
                    .attachments
                    .first()
                    .and_then(|image| image.content_id.clone()),
            ),
            (
                true,
                true,
                Some(true),
                true,
                true,
                true,
                true,
                Some("map@x".to_owned())
            )
        );
    }

    #[test]
    fn quoted_cid_images_go_out_with_the_reply_and_the_forward() {
        let raw = html_with_an_image();
        let original = parse(&raw);
        let sent = |draft: Draft| {
            let raw = build_message(&Draft {
                rich: true,
                ..draft.with_quoted_images(&original, &raw)
            });
            let sent = parse(&raw);
            let image = sent
                .attachments
                .first()
                .map(|image| (image.content_id.clone(), crate::part_content(&raw, &image.part)));
            (
                sent.html.unwrap_or_default().contains("<img src=\"cid:logo@x\">"),
                image,
            )
        };
        let shown = (true, Some((Some("logo@x".to_owned()), Some(b"png".to_vec()))));
        assert_eq!(
            (
                sent(Draft::reply(&original, &mine(), false)),
                sent(Draft::forward(&original, &me_identity()))
            ),
            (shown.clone(), shown)
        );
    }

    /// A message whose HTML shows the image it carries as `cid:logo@x`.
    fn html_with_an_image() -> Vec<u8> {
        b"From: Ann <ann@example.com>\r\n\
          To: ada@example.com\r\n\
          Subject: Logo\r\n\
          Message-ID: <logo@example.com>\r\n\
          MIME-Version: 1.0\r\n\
          Content-Type: multipart/related; boundary=\"b\"\r\n\
          \r\n\
          --b\r\n\
          Content-Type: text/html\r\n\
          \r\n\
          <p>Our logo: <img src=\"cid:logo@x\"></p>\r\n\
          --b\r\n\
          Content-Type: image/png\r\n\
          Content-ID: <logo@x>\r\n\
          Content-Disposition: inline; filename=\"logo.png\"\r\n\
          Content-Transfer-Encoding: base64\r\n\
          \r\n\
          cG5n\r\n\
          --b--\r\n"
            .to_vec()
    }

    fn rich_reply() -> Draft {
        let mut original = original();
        original.html = Some(
            "<html><head><title>Your receipt</title><style>p{}</style></head><body><p>Lunch <b>Friday</b>?</p><script>x()</script></body></html>"
                .into(),
        );
        let mut identities = mine();
        identities.add(identity("bob@example.com", "Ada"));
        original.envelope.to = vec![addr(None, "bob@example.com")];
        Draft {
            text: crate::markdown_to_document("Yes, **noon**.\n\n![map.png](cid:map@x)"),
            rich: true,
            inline: vec![InlineImage {
                content_id: "map@x".into(),
                name: "map.png".into(),
                content_type: "image/png".into(),
                data: b"png".as_slice().into(),
            }],
            ..Draft::reply(&original, &identities, false)
        }
    }

    #[test]
    fn a_rich_message_goes_out_as_the_document_reads() {
        let mut text =
            crate::markdown_to_document("Bring:\n- **salt**\n- [bread](https://example.org/bread)");
        text.toggle_style(&(0..5), Style::Italic);
        let sent = parse(&build_message(&Draft { text, ..rich_reply() }));
        let html = sent.html.unwrap().replace("\r\n", "\n");
        assert!(
            html.contains(
                "<p><em>Bring</em>:</p>\n<ul>\n<li><strong>salt</strong></li>\n\
                 <li><a href=\"https://example.org/bread\">bread</a></li>\n</ul>\n"
            ),
            "{html}"
        );
        let text = sent.text.unwrap().replace("\r\n", "\n");
        assert!(
            text.starts_with("Bring:\n- salt\n- bread <https://example.org/bread>\n-- \nAda"),
            "{text}"
        );
    }

    #[test]
    fn an_image_the_text_no_longer_shows_is_left_out() {
        let draft = Draft {
            text: "No picture after all.".into(),
            ..rich_reply()
        };
        let raw = String::from_utf8_lossy(&build_message(&draft)).into_owned();
        assert_eq!(
            (raw.contains("multipart/related"), raw.contains("map@x")),
            (false, false)
        );
    }

    #[test]
    fn a_plain_draft_goes_out_as_plain_text_only() {
        let draft = Draft {
            rich: false,
            text: "Yes, **noon**.".into(),
            ..rich_reply()
        };
        let parsed = parse(&build_message(&draft));
        assert_eq!(
            (
                parsed.html,
                parsed
                    .text
                    .is_some_and(|text| text.starts_with("Yes, **noon**.\r\n-- \r\nAda"))
            ),
            (None, true)
        );
    }

    #[test]
    fn a_rich_forward_of_plain_mail_shows_its_text_in_the_html() {
        let mut draft = Draft::forward(&original(), &me_identity());
        draft.rich = true;
        draft.text = "FYI".into();
        let html = parse(&build_message(&draft))
            .html
            .unwrap_or_default()
            .replace("\r\n", "\n");
        assert!(
            html.contains("<p>FYI</p>\n<div><br>\n<br>\n---------- Forwarded message ----------<br>\nFrom: Ann &lt;ann@example.com&gt;"),
            "{html}"
        );
    }
}
