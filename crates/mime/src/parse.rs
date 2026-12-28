use std::borrow::Cow;
use std::ops::Range;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use engine::{Address, Envelope, HeaderMarks, header_fields, list_id};
use mail_parser::{AddressList, Charset, Encoding, Message, MessageParser, MessagePart, PartKind};

use crate::invitation::{Invitation, MAX_CALENDAR_BYTES};
use crate::rich::escape_html;
use crate::{TransferEncoding, Unsubscribe, html_to_text};

/// A received message, decoded for the reader, search and the MCP server.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParsedMessage {
    pub envelope: Envelope,
    pub reply_to: Vec<Address>,
    /// The `text/plain` body parts, joined; `None` when there are none.
    pub text: Option<String>,
    /// The `text/html` body parts, joined and unsanitised: pass them through
    /// [`crate::sanitize_html`] before display.
    pub html: Option<String>,
    pub attachments: Vec<Attachment>,
    /// How the message is protected with OpenPGP: only by its top-level part (RFC 3156 §4, §5),
    /// or an armored block in its text.
    pub pgp: Option<Pgp>,
    /// The message is S/MIME encrypted as a whole (RFC 8551 §3.3, §3.4), also when then signed
    /// (§3.7). Apart from [`Self::is_encrypted`], which only knows OpenPGP.
    pub smime_encrypted: bool,
    /// The first signed or encrypted part below the top, which protects only itself.
    pub protected_part: Option<ProtectedPart>,
    /// The top part announces protected header fields with its `hp` parameter (RFC 9788 §2.1.1):
    /// its Subject is then the one a signature over it covers.
    pub protected_headers: bool,
    /// How to leave the mailing list it came from, when its header says.
    pub unsubscribe: Option<Unsubscribe>,
    /// The meeting it invites to, changes or cancels. Its calendar part is among the attachments too.
    pub invitation: Option<Box<Invitation>>,
}

impl ParsedMessage {
    /// The text body, or the HTML body converted to text when there is none.
    pub fn plain_text(&self) -> String {
        match (&self.text, &self.html) {
            (Some(text), _) => text.clone(),
            (None, Some(html)) => html_to_text(html),
            (None, None) => String::new(),
        }
    }

    /// Whether the message is encrypted with OpenPGP, as a whole or in an armored block.
    pub fn is_encrypted(&self) -> bool {
        matches!(self.pgp, Some(Pgp::MimeEncrypted | Pgp::InlineEncrypted))
    }
}

/// A non-body part, listed without its content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attachment {
    pub name: Option<String>,
    /// Lower-case MIME type, e.g. `image/png`.
    pub content_type: String,
    /// The `charset` parameter of its Content-Type, as given: what [`decode_text`] converts its
    /// content from.
    pub charset: Option<String>,
    /// Decoded size in bytes. For a part stored without its content, as the engine stores the
    /// attachments of a large message until asked, the RFC 2183 `size` its Content-Disposition
    /// gives.
    pub size: usize,
    /// Content-ID without angle brackets: what `cid:` URLs point at.
    pub content_id: Option<String>,
    /// Where the part sits, numbered from 1 as IMAP numbers sections (RFC 9051 §6.4.5).
    pub part: Vec<u32>,
    /// How the part's content is encoded for transfer.
    pub encoding: TransferEncoding,
    /// Whether the parsed message holds the content, unlike a part the engine left on the
    /// server.
    pub stored: bool,
    /// Where the part's content, still transfer-encoded, sits in the raw message it was parsed
    /// from.
    pub body: Range<usize>,
}

/// How a message is protected with OpenPGP.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pgp {
    /// `multipart/encrypted` (RFC 3156 §4).
    MimeEncrypted,
    /// `multipart/signed` (RFC 3156 §5).
    MimeSigned,
    /// An armored `PGP MESSAGE` block in the text body.
    InlineEncrypted,
    /// An armored `PGP SIGNED MESSAGE` block in the text body.
    InlineSigned,
}

/// A signed or encrypted part inside a message. A message is signed or encrypted only by its
/// top-level Content-Type (RFC 3156 §4, §5; RFC 8551 §3), so such a part leaves it unprotected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProtectedPart {
    Signed,
    Encrypted,
}

/// Parses a raw RFC 5322 message. Never fails: broken MIME yields whatever could be recovered.
pub fn parse(raw: &[u8]) -> ParsedMessage {
    let Some(message) = MessageParser::new().parse(raw) else {
        return ParsedMessage::default();
    };
    let (unsplit, attachments): (Vec<_>, Vec<_>) = attachment_parts(&message)
        .into_iter()
        .partition(is_unsplit_multipart);
    let unsplit_text = unsplit
        .iter()
        .map(|part| String::from_utf8_lossy(&content(part)).into_owned());
    let text = merged_body(message.text_body(), false, html_to_text, unsplit_text);
    let html = merged_body(message.html_body(), true, escape_html, std::iter::empty());
    let root = message.root_part();
    let pgp = pgp_mime(&root).or_else(|| text.as_deref().and_then(inline_pgp));
    let fields = header_fields(raw);
    let invitation = attachments.iter().find_map(invitation).map(Box::new);
    ParsedMessage {
        envelope: Envelope {
            from: addresses(message.from()),
            to: addresses(message.to()),
            cc: addresses(message.cc()),
            subject: message.subject().map(str::to_owned),
            date: message
                .date()
                .filter(mail_parser::DateTime::is_valid)
                .and_then(|date| u64::try_from(date.to_timestamp()).ok())
                .map(|secs| UNIX_EPOCH + Duration::from_secs(secs)),
            message_id: message.message_id().map(str::to_owned),
            in_reply_to: message
                .in_reply_to()
                .and_then(|ids| ids.first())
                .map(str::to_owned),
            references: message
                .references()
                .map_or_default(|ids| ids.iter().map(str::to_owned).collect()),
            marks: HeaderMarks::of(&fields),
            list_id: list_id(&fields),
        },
        reply_to: addresses(message.reply_to()),
        text,
        html,
        attachments: attachments.into_iter().map(attachment).collect(),
        pgp,
        smime_encrypted: smime_message_encrypted(&root),
        protected_part: protected_part(root),
        protected_headers: root.content_type().is_some_and(|ct| ct.attribute("hp").is_some()),
        unsubscribe: Unsubscribe::from_fields(&fields),
        invitation,
    }
}

/// The parts of one body list in document order, those not of the wanted kind converted with
/// `convert`. `None` unless a part of the wanted kind (or an `extra` one) is present, so an
/// HTML-only message has no text body and a plain one has no HTML body.
fn merged_body<'m>(
    parts: impl Iterator<Item = MessagePart<'m>>,
    html: bool,
    convert: impl Fn(&str) -> String,
    extra: impl Iterator<Item = String>,
) -> Option<String> {
    let mut has_wanted = false;
    let mut bodies: Vec<String> = parts
        .filter_map(|part| {
            let is_html = matches!(part.kind(), PartKind::Html);
            let mut text = part.text()?;
            if drops_final_equals(&part) {
                text.to_mut().push('=');
            }
            has_wanted |= is_html == html;
            Some(if is_html == html {
                text.into_owned()
            } else {
                convert(&text)
            })
        })
        .collect();
    let extra: Vec<_> = extra.collect();
    has_wanted |= !extra.is_empty();
    bodies.extend(extra);
    has_wanted.then(|| bodies.join("\n"))
}

/// Every leaf part that is not a text or HTML body part, in document order. mail-parser follows
/// RFC 8621 §4.1.4, which leaves inline media shown in both bodies out of `attachments`.
fn attachment_parts<'m>(message: &'m Message<'_>) -> Vec<MessagePart<'m>> {
    let inline_media = message
        .text_body()
        .chain(message.html_body())
        .filter(|part| !matches!(part.kind(), PartKind::Text | PartKind::Html));
    let mut parts: Vec<_> = message.attachments().chain(inline_media).collect();
    parts.sort_by_key(MessagePart::id);
    parts.dedup_by_key(|part| part.id());
    parts
}

/// Whether a raw message has an attachment by the test its BODYSTRUCTURE allows without the message: a
/// part with a file name or the `attachment` disposition. An image its HTML shows is none.
pub fn has_attachment(raw: &[u8]) -> bool {
    fn is_attached(part: &MessagePart<'_>) -> bool {
        if part.is_multipart() {
            return part.children().any(|part| is_attached(&part));
        }
        part.attachment_name().is_some()
            || part
                .content_disposition()
                .is_some_and(|d| d.ctype().eq_ignore_ascii_case("attachment"))
    }
    let message = MessageParser::new().parse(raw);
    message.is_some_and(|message| is_attached(&message.root_part()))
}

/// A `multipart/*` part that could not be split, e.g. for want of a `boundary` parameter.
fn is_unsplit_multipart(part: &MessagePart<'_>) -> bool {
    !part.is_multipart()
        && part
            .content_type()
            .is_some_and(|ct| ct.ctype().eq_ignore_ascii_case("multipart"))
}

fn addresses(list: Option<AddressList<'_>>) -> Vec<Address> {
    let Some(list) = list else { return Vec::new() };
    list.mailboxes()
        .filter_map(|mailbox| {
            Some(Address {
                name: mailbox.name().map(str::to_owned),
                email: mailbox.address()?.to_owned(),
            })
        })
        .collect()
}

fn attachment(part: MessagePart<'_>) -> Attachment {
    let content_type = part
        .content_type()
        .map_or_else(
            || "application/octet-stream".to_owned(),
            |ct| match ct.subtype() {
                Some(subtype) => format!("{}/{subtype}", ct.ctype()),
                None => ct.ctype().to_owned(),
            },
        )
        .to_ascii_lowercase();
    let announced = announced_size(&part);
    let decoded = part.decoded_len() + usize::from(drops_final_equals(&part));
    Attachment {
        name: part.attachment_name().map(str::to_owned),
        content_type,
        charset: part
            .content_type()
            .and_then(|ct| ct.attribute("charset"))
            .map(str::to_owned),
        size: match decoded {
            0 => announced.unwrap_or(0),
            decoded => decoded,
        },
        content_id: part.content_id().map(str::to_owned),
        part: path(&part),
        encoding: match part.encoding() {
            Encoding::Base64 => TransferEncoding::Base64,
            Encoding::QuotedPrintable => TransferEncoding::QuotedPrintable,
            Encoding::None => TransferEncoding::Plain,
        },
        stored: decoded > 0 || announced.is_none_or(|size| size == 0),
        body: offset(part.offset_body())..offset(part.offset_end()),
    }
}

/// The invitation a `text/calendar` part holds (RFC 6047 §2.4).
fn invitation(part: &MessagePart<'_>) -> Option<Invitation> {
    if !part.is_content_type("text", "calendar") || part.decoded_len() > MAX_CALENDAR_BYTES {
        return None;
    }
    let parameter = |name| part.content_type().and_then(|ct| ct.attribute(name));
    let text = decode_text(parameter("charset"), &content(part));
    Invitation::read(&text, parameter("method"), path(part))
}

fn offset(at: impl TryInto<usize>) -> usize {
    at.try_into().unwrap_or(usize::MAX)
}

/// The IMAP section path of `part`: its position in each enclosing multipart, and `[1]` for
/// the body of a message that isn't multipart.
fn path(part: &MessagePart<'_>) -> Vec<u32> {
    let mut path = Vec::new();
    let mut child = *part;
    while let Some(parent) = child.parent() {
        let at = parent.children().position(|sibling| sibling.id() == child.id());
        path.push(at.map_or(0, |at| at as u32 + 1));
        child = parent;
    }
    if path.is_empty() {
        path.push(1);
    }
    path.reverse();
    path
}

/// The decoded content of the part at `path` of a raw message, as [`Attachment::part`] names it.
pub fn part_content(raw: &[u8], path: &[u32]) -> Option<Vec<u8>> {
    let mut content = None;
    with_part_contents(raw, &[path], |part| content = part.map(Cow::into_owned));
    content
}

/// The text of a part's decoded `content`, converted from `charset` as mail-parser converts
/// text parts; a byte order mark overrides the label, as WHATWG Encoding §6 decodes.
pub fn decode_text(charset: Option<&str>, content: &[u8]) -> String {
    let charset = match content {
        [0xFF, 0xFE, ..] | [0xFE, 0xFF, ..] => Charset::Utf16,
        [0xEF, 0xBB, 0xBF, rest @ ..] => return String::from_utf8_lossy(rest).into_owned(),
        _ => charset
            .and_then(|label| Charset::from_label(label.as_bytes()))
            .unwrap_or_default(),
    };
    charset.decode(content).into_owned()
}

/// Hands `each` the decoded content of the part at each of `paths` of a raw message in turn, or
/// `None` for a part it lacks, parsing the message once.
pub fn with_part_contents(raw: &[u8], paths: &[&[u32]], mut each: impl FnMut(Option<Cow<'_, [u8]>>)) {
    let message = MessageParser::new().parse(raw);
    let root = message.as_ref().map(Message::root_part);
    for path in paths {
        let part = root.and_then(|root| match (root.is_multipart(), path) {
            (false, [1]) => Some(root),
            _ => path.iter().try_fold(root, |part, &n| {
                part.children().nth(usize::try_from(n).ok()?.checked_sub(1)?)
            }),
        });
        each(part.as_ref().map(content));
    }
}

/// The transfer-decoded body of `part`, as [`crate::TransferDecoder`] decodes it at its end.
fn content<'m>(part: &MessagePart<'m>) -> Cow<'m, [u8]> {
    let mut content = part.decoded();
    if drops_final_equals(part) {
        content.to_mut().push(b'=');
    }
    content
}

/// Whether mail-parser takes a lone `=` that ends a quoted-printable `part` for a soft line
/// break and drops it. In a run of `=` each pair is a broken escape, which it keeps.
fn drops_final_equals(part: &MessagePart<'_>) -> bool {
    part.encoding() == Encoding::QuotedPrintable
        && part
            .raw_body()
            .iter()
            .rev()
            .take_while(|&&byte| byte == b'=')
            .count()
            % 2
            == 1
}

/// The RFC 2183 `size` parameter of the part's Content-Disposition: the last of several, as the
/// engine adds its own after the sender's to a part it leaves on the server.
fn announced_size(part: &MessagePart<'_>) -> Option<usize> {
    let mut parameters = part.content_disposition()?.attributes();
    let (_, size) = parameters.rfind(|(name, _)| *name == "size")?;
    size.trim().parse().ok()
}

/// What OpenPGP needs from a PGP/MIME message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PgpPayload {
    /// The OpenPGP message of a `multipart/encrypted` part (RFC 3156 §4).
    Encrypted(Vec<u8>),
    /// The first part of a `multipart/signed` part, headers included, exactly as sent, and the
    /// detached signature over it (RFC 3156 §5).
    Signed { content: Vec<u8>, signature: Vec<u8> },
}

/// The OpenPGP payload of a raw PGP/MIME message; `None` when its top-level part isn't
/// PGP/MIME or lacks its two parts. Inline PGP lives in [`ParsedMessage::text`].
pub fn pgp_payload(raw: &[u8]) -> Option<PgpPayload> {
    let message = MessageParser::new().parse(raw)?;
    let root = message.root_part();
    let kind = pgp_mime(&root)?;
    let (content, payload) = two_parts(raw, &root)?;
    Some(match kind {
        Pgp::MimeEncrypted => PgpPayload::Encrypted(payload),
        _ => PgpPayload::Signed {
            content,
            signature: payload,
        },
    })
}

/// The first part of a two-part multipart, headers included, exactly as sent, and the decoded
/// content of the second.
fn two_parts(raw: &[u8], part: &MessagePart<'_>) -> Option<(Vec<u8>, Vec<u8>)> {
    let mut children = part.children();
    let (first, second) = (children.next()?, children.next()?);
    let content = raw.get(first.offset_header() as usize..first.offset_end() as usize)?;
    Some((content.to_vec(), second.decoded().into_owned()))
}

/// What S/MIME needs from a message (RFC 8551).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SmimePayload {
    /// The DER CMS object of an `application/pkcs7-mime` part: enveloped data, or signed data
    /// carrying the entity it signs (§3.3, §3.5.2).
    Opaque(Vec<u8>),
    /// The first part of a `multipart/signed` part, headers included, exactly as sent, and the
    /// detached CMS signature over it (§3.5.3).
    Signed { content: Vec<u8>, signature: Vec<u8> },
}

/// The S/MIME payload of a raw message whose top-level part is an `application/pkcs7-mime`
/// object (RFC 8551 §3.3) or an S/MIME `multipart/signed` (§3.5.3). `None` otherwise: a `.p7m`
/// attachment isn't the message's protection.
pub fn smime_payload(raw: &[u8]) -> Option<SmimePayload> {
    let message = MessageParser::new().parse(raw)?;
    let root = message.root_part();
    if smime_opaque(&root) {
        return Some(SmimePayload::Opaque(root.decoded().into_owned()));
    }
    if !smime_signed(&root) {
        return None;
    }
    let (content, signature) = two_parts(raw, &root)?;
    Some(SmimePayload::Signed { content, signature })
}

fn smime_opaque(part: &MessagePart<'_>) -> bool {
    part.is_content_type("application", "pkcs7-mime") || part.is_content_type("application", "x-pkcs7-mime")
}

fn smime_signed(part: &MessagePart<'_>) -> bool {
    part.is_content_type("multipart", "signed")
        && (protocol_is(part, "application/pkcs7-signature")
            || protocol_is(part, "application/x-pkcs7-signature"))
}

fn protocol_is(part: &MessagePart<'_>, expected: &str) -> bool {
    part.content_type()
        .and_then(|ct| ct.attribute("protocol"))
        .is_some_and(|protocol| protocol.trim().eq_ignore_ascii_case(expected))
}

fn pgp_mime(part: &MessagePart<'_>) -> Option<Pgp> {
    if part.is_content_type("multipart", "encrypted") && protocol_is(part, "application/pgp-encrypted") {
        return Some(Pgp::MimeEncrypted);
    }
    if part.is_content_type("multipart", "signed") && protocol_is(part, "application/pgp-signature") {
        return Some(Pgp::MimeSigned);
    }
    None
}

/// The first signed or encrypted part below `part`.
fn protected_part(part: MessagePart<'_>) -> Option<ProtectedPart> {
    part.children().find_map(|child| match pgp_mime(&child) {
        Some(Pgp::MimeEncrypted) => Some(ProtectedPart::Encrypted),
        Some(_) => Some(ProtectedPart::Signed),
        None if smime_signed(&child) => Some(ProtectedPart::Signed),
        None if smime_enveloped(&child) => Some(ProtectedPart::Encrypted),
        None => protected_part(child),
    })
}

/// Whether a message is S/MIME encrypted as a whole: its top part is the encrypted object, or
/// that object is what an S/MIME signed top part signs, detached or opaque (RFC 8551 §3.7).
fn smime_message_encrypted(root: &MessagePart<'_>) -> bool {
    smime_object_encrypted(root)
        || smime_signed(root)
            && root
                .children()
                .next()
                .is_some_and(|signed| smime_object_encrypted(&signed))
        || smime_opaque(root)
            && signed_content(&root.decoded())
                .and_then(|entity| MessageParser::new().parse(entity))
                .is_some_and(|entity| smime_object_encrypted(&entity.root_part()))
}

/// Without the optional `smime-type` (RFC 8551 §3.2.2) the CMS content tells, and it is taken as
/// encrypted unless that says signed: a large message is stored without it.
fn smime_object_encrypted(part: &MessagePart<'_>) -> bool {
    let declared = part.content_type().and_then(|ct| ct.attribute("smime-type"));
    smime_enveloped(part)
        || smime_opaque(part) && declared.is_none() && cms_content_type(&part.decoded()) != Some(SIGNED_DATA)
}

/// The value of the content type OID a CMS `ContentInfo` starts with (RFC 5652 §3), read from
/// its first bytes, so even from what is left of a truncated object.
pub fn cms_content_type(cms: &[u8]) -> Option<&[u8]> {
    let (0x30, _, rest) = tlv(cms)? else {
        return None;
    };
    let (0x06, length, rest) = tlv(rest)? else {
        return None;
    };
    rest.get(..length)
}

const SIGNED_DATA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x07, 0x02];

/// The start of what a CMS signed-data object carries (RFC 5652 §5.2): the first chunk of its
/// octet string, which holds the signed entity's headers.
fn signed_content(cms: &[u8]) -> Option<&[u8]> {
    const DATA: &[u8] = &[0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x07, 0x01];
    if cms_content_type(cms) != Some(SIGNED_DATA) {
        return None;
    }
    let at = cms.windows(DATA.len()).position(|window| window == DATA)?;
    let mut rest = cms.get(at + DATA.len()..)?;
    loop {
        let (tag, length, value) = tlv(rest)?;
        match tag {
            0x04 => return Some(value.get(..length).unwrap_or(value)),
            // The explicit [0] and a constructed octet string only wrap it.
            0xa0 | 0x24 => rest = value,
            _ => return None,
        }
    }
}

/// A BER value's tag, its length (0 when indefinite), and all that follows the length.
fn tlv(bytes: &[u8]) -> Option<(u8, usize, &[u8])> {
    let (&tag, rest) = bytes.split_first()?;
    let (&first, rest) = rest.split_first()?;
    if first <= 0x80 {
        return Some((tag, usize::from(first & 0x7f), rest));
    }
    let (octets, rest) = rest.split_at_checked(usize::from(first & 0x7f))?;
    let length = octets.iter().fold(0_usize, |length, &octet| {
        length.saturating_mul(256).saturating_add(usize::from(octet))
    });
    Some((tag, length, rest))
}

/// An opaque S/MIME part whose `smime-type` says it is encrypted. A signed `.p7m` attachment,
/// such as an e-invoice, is a file, not a protected part.
fn smime_enveloped(part: &MessagePart<'_>) -> bool {
    smime_opaque(part)
        && part
            .content_type()
            .and_then(|ct| ct.attribute("smime-type"))
            .is_some_and(|kind| {
                let kind = kind.trim();
                kind.eq_ignore_ascii_case("enveloped-data") || kind.eq_ignore_ascii_case("authEnveloped-data")
            })
}

fn inline_pgp(text: &str) -> Option<Pgp> {
    text.lines().find_map(|line| match line.trim_end() {
        "-----BEGIN PGP MESSAGE-----" => Some(Pgp::InlineEncrypted),
        "-----BEGIN PGP SIGNED MESSAGE-----" => Some(Pgp::InlineSigned),
        _ => None,
    })
}

/// The `Date:` of `time` in RFC 5322 form, for attribution lines.
pub(crate) fn rfc822_date(time: SystemTime) -> String {
    let secs = time.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    mail_parser::DateTime::from_timestamp(i64::try_from(secs).unwrap_or(i64::MAX)).to_rfc822()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn crlf(lines: &[&str]) -> Vec<u8> {
        lines.join("\r\n").into_bytes()
    }

    #[test]
    fn parse_reads_envelope_fields() {
        let msg = parse(&crlf(&[
            "From: Ann Example <ann@example.com>",
            "To: bob@example.org, \"Cy\" <cy@example.org>",
            "Cc: dee@example.net",
            "Reply-To: list@example.com",
            "Subject: =?utf-8?q?caf=C3=A9?=",
            "Date: Sat, 20 Nov 2021 14:22:01 -0800",
            "Message-ID: <m2@example.com>",
            "In-Reply-To: <m1@example.com>",
            "References: <m0@example.com> <m1@example.com>",
            "",
            "hi",
        ]));
        let expected = Envelope {
            from: vec![Address {
                name: Some("Ann Example".into()),
                email: "ann@example.com".into(),
            }],
            to: vec![
                Address {
                    name: None,
                    email: "bob@example.org".into(),
                },
                Address {
                    name: Some("Cy".into()),
                    email: "cy@example.org".into(),
                },
            ],
            cc: vec![Address {
                name: None,
                email: "dee@example.net".into(),
            }],
            subject: Some("café".into()),
            date: Some(UNIX_EPOCH + Duration::from_secs(1_637_446_921)),
            message_id: Some("m2@example.com".into()),
            in_reply_to: Some("m1@example.com".into()),
            references: vec!["m0@example.com".into(), "m1@example.com".into()],
            marks: HeaderMarks::default(),
            list_id: None,
        };
        assert_eq!(msg.envelope, expected);
        assert_eq!(msg.reply_to[0].email, "list@example.com");
    }

    #[test]
    fn a_list_message_is_sent_in_bulk() {
        let msg = parse(&crlf(&[
            "From: list@example.com",
            "List-Id: <users.example.com>",
            "",
            "hi",
        ]));
        assert!(msg.envelope.marks.sent_in_bulk());
    }

    #[test]
    fn parse_of_empty_input_is_empty() {
        assert_eq!(parse(b""), ParsedMessage::default());
    }

    #[test]
    fn alternative_yields_both_bodies_without_copies() {
        let msg = parse(&crlf(&[
            "Content-Type: multipart/alternative; boundary=b",
            "",
            "--b",
            "Content-Type: text/plain",
            "",
            "plain",
            "--b",
            "Content-Type: text/html",
            "",
            "<p>rich</p>",
            "--b--",
        ]));
        assert_eq!(
            (msg.text.as_deref(), msg.html.as_deref()),
            (Some("plain"), Some("<p>rich</p>"))
        );
    }

    #[test]
    fn mixed_html_message_with_plain_footer_keeps_the_message_in_text() {
        let msg = parse(&crlf(&[
            "Content-Type: multipart/mixed; boundary=b",
            "",
            "--b",
            "Content-Type: text/html",
            "",
            "<p>The announcement</p>",
            "--b",
            "Content-Type: text/plain",
            "",
            "-- list footer",
            "--b--",
        ]));
        let text = msg.plain_text();
        assert!(
            text.contains("The announcement") && text.contains("-- list footer"),
            "{text:?}"
        );
    }

    #[test]
    fn mixed_plain_intro_with_html_keeps_the_intro_in_html() {
        let msg = parse(&crlf(&[
            "Content-Type: multipart/mixed; boundary=b",
            "",
            "--b",
            "Content-Type: text/plain",
            "",
            "Intro <here> & now",
            "--b",
            "Content-Type: text/html",
            "",
            "<p>Body</p>",
            "--b--",
        ]));
        let html = msg.html.unwrap_or_default();
        assert!(
            html.contains("Intro &lt;here&gt; &amp; now") && html.contains("<p>Body</p>"),
            "{html:?}"
        );
    }

    #[test]
    fn an_html_only_message_has_no_text_body_and_its_plain_text_is_converted() {
        let msg = parse(&crlf(&[
            "Content-Type: text/html",
            "",
            "<p>Hello <b>there</b></p>",
        ]));
        assert_eq!(msg.text, None);
        assert_eq!(msg.plain_text().trim(), "Hello there");
    }

    #[test]
    fn a_text_attachment_is_decoded_from_its_charset() {
        let raw = crlf(&[
            "Content-Type: multipart/mixed; boundary=b",
            "",
            "--b",
            "Content-Type: text/plain",
            "",
            "see attached",
            "--b",
            "Content-Type: text/csv; charset=\"windows-1252\"; name=\"invoice.csv\"",
            "Content-Transfer-Encoding: base64",
            "Content-Disposition: attachment",
            "",
            "Y2Fm6SyAMgo=",
            "--b--",
        ]);
        let attachment = parse(&raw).attachments.remove(0);
        let content = part_content(&raw, &attachment.part).unwrap();
        assert_eq!(
            (
                attachment.charset.as_deref(),
                decode_text(attachment.charset.as_deref(), &content)
            ),
            (Some("windows-1252"), "café,€2\n".to_owned())
        );
    }

    #[test]
    fn a_byte_order_mark_overrides_the_charset() {
        let utf16: Vec<u8> = [0xFF, 0xFE]
            .into_iter()
            .chain("<s:svg>".encode_utf16().flat_map(u16::to_le_bytes))
            .collect();
        assert_eq!(
            [
                decode_text(Some("iso-8859-1"), &utf16),
                decode_text(None, b"\xEF\xBB\xBFhi"),
                decode_text(None, b"caf\xc3\xa9"),
                decode_text(Some("x-unknown"), b"caf\xe9"),
            ],
            ["<s:svg>", "hi", "café", "caf\u{FFFD}"]
        );
    }

    #[test]
    fn attachments_report_name_type_size_content_id_and_where_they_sit() {
        let raw = crlf(&[
            "Content-Type: multipart/mixed; boundary=b",
            "",
            "--b",
            "Content-Type: text/plain",
            "",
            "see attached",
            "--b",
            "Content-Type: Image/PNG; name=\"dot.png\"",
            "Content-Transfer-Encoding: base64",
            "Content-ID: <dot@example>",
            "Content-Disposition: attachment",
            "",
            "AAECAwQF",
            "--b--",
        ]);
        let msg = parse(&raw);
        let expected = vec![Attachment {
            name: Some("dot.png".into()),
            content_type: "image/png".into(),
            charset: None,
            size: 6,
            content_id: Some("dot@example".into()),
            part: vec![2],
            encoding: TransferEncoding::Base64,
            stored: true,
            body: msg.attachments[0].body.clone(),
        }];
        assert_eq!(msg.attachments, expected);
        let body = msg.attachments[0].body.clone();
        assert_eq!(raw[body].trim_ascii(), b"AAECAwQF");
    }

    #[test]
    fn attachments_in_nested_multiparts_name_their_imap_section() {
        let msg = parse(&crlf(&[
            "Content-Type: multipart/mixed; boundary=outer",
            "",
            "--outer",
            "Content-Type: multipart/related; boundary=inner",
            "",
            "--inner",
            "Content-Type: text/html",
            "",
            "<img src=\"cid:logo\">",
            "--inner",
            "Content-Type: image/png",
            "Content-ID: <logo>",
            "",
            "png",
            "--inner--",
            "--outer",
            "Content-Type: application/pdf; name=a.pdf",
            "Content-Transfer-Encoding: quoted-printable",
            "",
            "pdf",
            "--outer--",
        ]));
        let parts: Vec<_> = msg
            .attachments
            .iter()
            .map(|a| (a.part.clone(), a.encoding))
            .collect();
        assert_eq!(
            parts,
            [
                (vec![1, 2], TransferEncoding::Plain),
                (vec![2], TransferEncoding::QuotedPrintable)
            ]
        );
    }

    #[test]
    fn finish_keeps_trailing_escape_in_parse() {
        let message = |content_type: &str, body: &str| {
            format!(
                "Content-Type: {content_type}\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\n{body}"
            )
            .into_bytes()
        };
        for (body, expected) in [
            ("a=", "a="),
            ("a=4", "a=4"),
            ("a==", "a=="),
            ("a===", "a==="),
            ("a=3D=", "a=="),
            ("a=\r\n", "a"),
        ] {
            let text = message("text/plain", body);
            assert_eq!(parse(&text).text.as_deref(), Some(expected), "{body:?}");
            let file = message("application/octet-stream", body);
            assert_eq!(part_content(&file, &[1]), Some(expected.into()), "{body:?}");
            assert_eq!(parse(&file).attachments[0].size, expected.len(), "{body:?}");
        }
        let html = message("text/html", "<p>a</p>=");
        assert_eq!(parse(&html).html.as_deref(), Some("<p>a</p>="));
    }

    #[test]
    fn a_single_part_image_message_is_an_attachment_with_its_body() {
        let raw = crlf(&[
            "Content-Type: image/png; name=dot.png",
            "Content-Transfer-Encoding: base64",
            "",
            "AAECAwQF",
        ]);
        let attachments = parse(&raw).attachments;
        assert_eq!(
            (attachments.len(), attachments[0].name.as_deref()),
            (1, Some("dot.png"))
        );
        assert_eq!(attachments[0].part, [1]);
        assert_eq!(part_content(&raw, &[1]), Some(vec![0, 1, 2, 3, 4, 5]));
    }

    #[test]
    fn part_contents_are_decoded_and_handed_over_in_the_order_asked() {
        let raw = crlf(&[
            "Content-Type: multipart/mixed; boundary=b",
            "",
            "--b",
            "Content-Type: text/plain",
            "",
            "see attached",
            "--b",
            "Content-Type: application/octet-stream",
            "Content-Transfer-Encoding: base64",
            "",
            "AAECAwQF",
            "--b--",
        ]);
        assert_eq!(part_content(&raw, &[2]), Some(vec![0, 1, 2, 3, 4, 5]));
        assert_eq!(part_content(&raw, &[3]), None);
        let mut contents = Vec::new();
        with_part_contents(&raw, &[&[2], &[3], &[1]], |part| {
            contents.push(part.map(Cow::into_owned));
        });
        assert_eq!(
            contents,
            [Some(vec![0, 1, 2, 3, 4, 5]), None, Some(b"see attached".to_vec())]
        );
    }

    #[test]
    fn attachment_stored_without_content_reports_its_announced_size() {
        let msg = parse(&crlf(&[
            "Content-Type: multipart/mixed; boundary=b",
            "",
            "--b",
            "Content-Type: text/plain",
            "",
            "see attached",
            "--b",
            "Content-Type: application/pdf; name=\"report.pdf\"",
            "Content-Disposition: attachment; filename=\"report.pdf\";",
            " size=3145728",
            "Content-Transfer-Encoding: base64",
            "",
            "",
            "--b--",
        ]));
        let sizes: Vec<_> = msg.attachments.iter().map(|a| (a.size, a.stored)).collect();
        assert_eq!(sizes, [(3_145_728, false)]);
    }

    #[test]
    fn attachment_is_stored_only_when_the_message_holds_its_content() {
        let stored = |disposition: &str, content: &str| {
            let msg = parse(&crlf(&[
                "Content-Type: multipart/mixed; boundary=b",
                "",
                "--b",
                "Content-Type: application/pdf",
                &format!("Content-Disposition: attachment{disposition}"),
                "",
                content,
                "--b--",
            ]));
            (msg.attachments[0].size, msg.attachments[0].stored)
        };
        assert_eq!(
            [
                stored("", "%PDF"),
                stored("; size=900", "%PDF"),
                stored("; size=900", ""),
                stored("; size=unknown;\r\n size=900", ""),
                stored("; size=0;\r\n size=900", ""),
                stored("", ""),
                stored("; size=0", ""),
            ],
            [
                (4, true),
                (4, true),
                (900, false),
                (900, false),
                (900, false),
                (0, true),
                (0, true),
            ]
        );
    }

    #[test]
    fn inline_image_between_text_parts_is_an_attachment() {
        let msg = parse(&crlf(&[
            "Content-Type: multipart/mixed; boundary=b",
            "",
            "--b",
            "Content-Type: text/plain",
            "",
            "before",
            "--b",
            "Content-Type: image/jpeg",
            "Content-Disposition: inline; filename=IMG_1234.jpg",
            "Content-Transfer-Encoding: base64",
            "Content-ID: <x>",
            "",
            "AAECAwQF",
            "--b",
            "Content-Type: text/plain",
            "",
            "after",
            "--b--",
        ]));
        let expected = vec![Attachment {
            name: Some("IMG_1234.jpg".into()),
            content_type: "image/jpeg".into(),
            charset: None,
            size: 6,
            content_id: Some("x".into()),
            part: vec![2],
            encoding: TransferEncoding::Base64,
            stored: true,
            body: msg.attachments[0].body.clone(),
        }];
        assert_eq!(
            (msg.text.as_deref(), msg.attachments),
            (Some("before\nafter"), expected)
        );
    }

    #[test]
    fn multipart_without_boundary_keeps_its_body_as_text() {
        let msg = parse(&crlf(&[
            "Content-Type: multipart/mixed",
            "",
            "--lost",
            "Content-Type: text/plain",
            "",
            "Lost in the void.",
            "--lost--",
        ]));
        assert!(msg.attachments.is_empty(), "{:?}", msg.attachments);
        assert!(msg.text.is_some_and(|text| text.contains("Lost in the void.")));
    }

    #[test]
    fn detects_pgp_mime_encrypted() {
        let msg = parse(&crlf(&[
            "Content-Type: multipart/encrypted; protocol=\"application/pgp-encrypted\"; boundary=b",
            "",
            "--b",
            "Content-Type: application/pgp-encrypted",
            "",
            "Version: 1",
            "--b",
            "Content-Type: application/octet-stream",
            "",
            "-----BEGIN PGP MESSAGE-----",
            "--b--",
        ]));
        assert_eq!(msg.pgp, Some(Pgp::MimeEncrypted));
    }

    fn in_mixed(part: &[&str]) -> Vec<u8> {
        let mut lines = vec![
            "Subject: A new subject",
            "Content-Type: multipart/mixed; boundary=outer",
            "",
            "--outer",
        ];
        lines.extend_from_slice(part);
        lines.extend(["--outer", "Content-Type: text/plain", "", "footer", "--outer--"]);
        crlf(&lines)
    }

    const PGP_SIGNED: &[&str] = &[
        "Content-Type: multipart/signed; micalg=pgp-sha256; protocol=\"application/pgp-signature\"; boundary=b",
        "",
        "--b",
        "Content-Type: text/plain",
        "",
        "signed text",
        "--b",
        "Content-Type: application/pgp-signature",
        "",
        "-----BEGIN PGP SIGNATURE-----",
        "--b--",
    ];

    #[test]
    fn a_protected_part_nested_in_mixed_is_not_the_message_s_protection() {
        const PGP_ENCRYPTED: &[&str] = &[
            "Content-Type: multipart/encrypted; protocol=\"application/pgp-encrypted\"; boundary=b",
            "",
            "--b",
            "Content-Type: application/pgp-encrypted",
            "",
            "Version: 1",
            "--b",
            "Content-Type: application/octet-stream",
            "",
            "-----BEGIN PGP MESSAGE-----",
            "--b--",
        ];
        const SMIME_SIGNED: &[&str] = &[
            "Content-Type: multipart/signed; protocol=\"application/pkcs7-signature\"; boundary=b",
            "",
            "--b",
            "Content-Type: text/plain",
            "",
            "hi",
            "--b",
            "Content-Type: application/pkcs7-signature",
            "Content-Transfer-Encoding: base64",
            "",
            "AQID",
            "--b--",
        ];
        const SMIME_ENCRYPTED: &[&str] = &[
            "Content-Type: application/pkcs7-mime; smime-type=enveloped-data; name=smime.p7m",
            "Content-Transfer-Encoding: base64",
            "",
            "AQID",
        ];
        for (part, kind) in [
            (PGP_SIGNED, ProtectedPart::Signed),
            (PGP_ENCRYPTED, ProtectedPart::Encrypted),
            (SMIME_SIGNED, ProtectedPart::Signed),
            (SMIME_ENCRYPTED, ProtectedPart::Encrypted),
        ] {
            let raw = in_mixed(part);
            let msg = parse(&raw);
            assert_eq!((msg.pgp, msg.protected_part), (None, Some(kind)), "{part:?}");
            assert_eq!((pgp_payload(&raw), smime_payload(&raw)), (None, None), "{part:?}");
        }
    }

    #[test]
    fn smime_encryption_is_told_by_type_or_else_by_content() {
        // A CMS ContentInfo, indefinite length, of enveloped and of signed data.
        const ENVELOPED: &str = "MIAGCSqGSIb3DQEHAw==";
        const SIGNED: &str = "MIAGCSqGSIb3DQEHAg==";
        let encrypted = |kind: &str, body: &str| {
            let raw = format!(
                "Content-Type: application/pkcs7-mime{kind}\r\n\
                 Content-Transfer-Encoding: base64\r\n\r\n{body}\r\n"
            );
            parse(raw.as_bytes()).smime_encrypted
        };
        assert_eq!(
            [
                encrypted("; smime-type=enveloped-data", ""),
                encrypted("; smime-type=authEnveloped-data", ENVELOPED),
                encrypted("", ENVELOPED),
                // Stored with its header only, as a large message is.
                encrypted("", ""),
                encrypted("; smime-type=signed-data", SIGNED),
                encrypted("; smime-type=certs-only", SIGNED),
                encrypted("", SIGNED),
            ],
            [true, true, true, true, false, false, false]
        );
    }

    #[test]
    fn smime_encrypted_then_signed_is_encrypted() {
        let signed = |inner: &str| {
            let raw = crlf(&[
                "Content-Type: multipart/signed; protocol=\"application/pkcs7-signature\"; boundary=b",
                "",
                "--b",
                inner,
                "",
                "",
                "--b",
                "Content-Type: application/pkcs7-signature",
                "",
                "",
                "--b--",
                "",
            ]);
            parse(&raw).smime_encrypted
        };
        assert_eq!(
            [
                signed("Content-Type: application/pkcs7-mime; smime-type=enveloped-data"),
                signed("Content-Type: application/pkcs7-mime"),
                signed("Content-Type: text/plain"),
            ],
            [true, true, false]
        );
    }

    #[test]
    fn smime_encrypted_then_signed_opaquely_is_encrypted() {
        // Signed data as a streaming signer writes it, around `entity` in one octet string, or
        // in a constructed one.
        let signed = |entity: &str, constructed: bool| {
            let mut raw = b"Content-Type: application/pkcs7-mime; smime-type=signed-data\r\n\
                Content-Transfer-Encoding: binary\r\n\r\n"
                .to_vec();
            raw.extend(b"\x30\x80\x06\x09\x2a\x86\x48\x86\xf7\x0d\x01\x07\x02\xa0\x80\x30\x80");
            raw.extend(b"\x02\x01\x01\x31\x00\x30\x80\x06\x09\x2a\x86\x48\x86\xf7\x0d\x01\x07\x01\xa0\x80");
            if constructed {
                raw.extend(b"\x24\x80");
            }
            raw.extend([0x04, 0x81, u8::try_from(entity.len()).unwrap()]);
            raw.extend(entity.as_bytes());
            raw.extend([0; 12]);
            parse(&raw).smime_encrypted
        };
        let enveloped = "Content-Type: application/pkcs7-mime; smime-type=enveloped-data\r\n\r\n";
        assert_eq!(
            [
                signed(enveloped, false),
                signed(enveloped, true),
                signed("Content-Type: text/plain\r\n\r\nHi", false),
            ],
            [true, true, false]
        );
    }

    #[test]
    fn a_protected_root_has_no_protected_part_inside() {
        let msg = parse(&crlf(PGP_SIGNED));
        assert_eq!((msg.pgp, msg.protected_part), (Some(Pgp::MimeSigned), None));
    }

    #[test]
    fn protected_headers_are_announced_by_the_hp_parameter() {
        let msg = parse(&crlf(&[
            "Content-Type: text/plain; charset=utf-8; hp=\"clear\"",
            "Subject: Plans",
            "",
            "hi",
        ]));
        assert!(msg.protected_headers);
        assert!(!parse(&crlf(&["Subject: Plans", "", "hi"])).protected_headers);
    }

    #[test]
    fn signed_payload_is_first_part_without_delimiter_line_break() {
        let payload = pgp_payload(&crlf(&[
            "Content-Type: multipart/signed; protocol=\"application/pgp-signature\"; boundary=b",
            "",
            "--b",
            "Content-Type: text/plain",
            "",
            "signed text",
            "--b",
            "Content-Type: application/pgp-signature",
            "",
            "SIG",
            "--b--",
        ]));
        assert_eq!(
            payload,
            Some(PgpPayload::Signed {
                content: b"Content-Type: text/plain\r\n\r\nsigned text".to_vec(),
                signature: b"SIG".to_vec()
            })
        );
    }

    #[test]
    fn smime_signed_payload_is_the_first_part_and_the_decoded_signature() {
        let payload = smime_payload(&crlf(&[
            "Content-Type: multipart/signed; protocol=\"application/pkcs7-signature\"; micalg=sha-256; boundary=b",
            "",
            "--b",
            "Content-Type: text/plain",
            "",
            "hi",
            "--b",
            "Content-Type: application/pkcs7-signature",
            "Content-Transfer-Encoding: base64",
            "",
            "AQID",
            "--b--",
        ]));
        assert_eq!(
            payload,
            Some(SmimePayload::Signed {
                content: b"Content-Type: text/plain\r\n\r\nhi".to_vec(),
                signature: vec![1, 2, 3],
            })
        );
    }

    #[test]
    fn smime_opaque_payload_is_the_decoded_cms_object() {
        let payload = smime_payload(&crlf(&[
            "Content-Type: application/x-pkcs7-mime; smime-type=enveloped-data; name=smime.p7m",
            "Content-Transfer-Encoding: base64",
            "",
            "AQID",
        ]));
        assert_eq!(payload, Some(SmimePayload::Opaque(vec![1, 2, 3])));
    }

    #[test]
    fn a_p7m_attachment_is_not_the_message_s_protection() {
        let raw = crlf(&[
            "Content-Type: multipart/mixed; boundary=b",
            "",
            "--b",
            "Content-Type: text/plain",
            "",
            "Invoice attached",
            "--b",
            "Content-Type: application/pkcs7-mime; name=IT0123_001.xml.p7m",
            "Content-Transfer-Encoding: base64",
            "",
            "AQID",
            "--b--",
        ]);
        assert_eq!((smime_payload(&raw), parse(&raw).protected_part), (None, None));
    }

    #[test]
    fn pgp_and_smime_signatures_are_not_taken_for_each_other() {
        assert_eq!(smime_payload(&crlf(PGP_SIGNED)), None);
        let smime = crlf(&[
            "Content-Type: multipart/signed; protocol=\"application/pkcs7-signature\"; boundary=b",
            "",
            "--b",
            "Content-Type: text/plain",
            "",
            "hi",
            "--b--",
        ]);
        assert_eq!((parse(&smime).pgp, pgp_payload(&smime)), (None, None));
    }

    #[test]
    fn detects_inline_pgp_signed() {
        let msg = parse(&crlf(&[
            "",
            "-----BEGIN PGP SIGNED MESSAGE-----",
            "Hash: SHA256",
            "",
            "hi",
        ]));
        assert_eq!(msg.pgp, Some(Pgp::InlineSigned));
    }

    #[test]
    fn quoted_inline_pgp_block_is_not_detected() {
        let msg = parse(&crlf(&["", "> -----BEGIN PGP MESSAGE-----"]));
        assert_eq!(msg.pgp, None);
    }

    #[test]
    fn rfc822_date_formats_utc() {
        let date = rfc822_date(UNIX_EPOCH + Duration::from_secs(1_637_446_921));
        assert_eq!(date, "Sat, 20 Nov 2021 22:22:01 +0000");
    }

    #[test]
    fn a_deeply_nested_html_only_message_parses_to_text() {
        let depth = 10_000;
        let raw = format!(
            "Content-Type: text/html\r\n\r\n{}deep{}",
            "<div>".repeat(depth),
            "</div>".repeat(depth)
        );
        let msg = parse(raw.as_bytes());
        assert_eq!((msg.text.as_deref(), msg.plain_text().trim()), (None, "deep"));
    }
}
