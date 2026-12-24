//! What composing needs apart from the screen: the draft kept in the store while it is written,
//! reading the addresses typed into a field, and the checks before sending.

use std::sync::Arc;

use crate::{AccountId, Address, MessageId};

/// Attachments over this many bytes in total get a warning: many servers refuse such mail.
pub const LARGE_ATTACHMENTS: u64 = 20_000_000;

/// How a draft answers a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    Reply,
    ReplyAll,
    Forward,
}

/// A file attached to a draft. Only its path is kept: the file is read when the draft is sent or
/// saved to the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachedFile {
    /// Empty for a file kept in the store.
    pub path: String,
    pub name: String,
    pub size: u64,
    /// The file the store keeps in place of one on disk, as an agent attached it.
    pub kept: Option<u64>,
}

/// An image pasted or dropped into the text of a rich draft, which refers to it as
/// `cid:<content_id>`. Kept with the draft, since a pasted image has no file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineImage {
    pub content_id: String,
    pub name: String,
    pub content_type: String,
    /// Shared, so the copies of the draft made to keep, save and send it don't copy the image. A
    /// UniFFI export maps it as a bytes custom type (ADR-0005).
    pub data: Arc<[u8]>,
}

/// The types an inline image may be: those every mail reader shows, and no SVG, which can carry
/// scripts.
pub const INLINE_TYPES: [&str; 4] = ["image/png", "image/jpeg", "image/gif", "image/webp"];

impl InlineImage {
    /// Whether `text` still shows the image: a draft sends and keeps only those it does.
    pub fn shown_in(&self, text: &str) -> bool {
        text.contains(&format!("cid:{}", self.content_id))
    }
}

/// A draft as it is being written, saved in the store every few seconds so it survives closing
/// the compose pane or the app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalDraft {
    /// Also names the draft's saves to the server's Drafts mailbox (`Action::AppendDraft`).
    pub id: u64,
    pub account: AccountId,
    /// The message it answers, and how; `None` for a new message.
    pub answers: Option<(MessageId, Answer)>,
    pub from: Address,
    pub to: Vec<Address>,
    pub cc: Vec<Address>,
    pub bcc: Vec<Address>,
    pub subject: String,
    /// The user's own words: Markdown, unless the draft is plain.
    pub text: String,
    /// Sent as plain text only, rather than as HTML with a plain-text alternative.
    pub plain: bool,
    /// The quoted or forwarded message below them, which the user doesn't edit.
    pub quoted: String,
    /// The same as HTML, when the original had HTML: what a rich draft sends.
    pub quoted_html: String,
    /// HTML an agent wrote, sanitised: sent in place of HTML made from `text`, which is then its
    /// plain-text part as it stands.
    pub written_html: String,
    /// The images the text shows.
    pub inline: Vec<InlineImage>,
    pub in_reply_to: Option<String>,
    pub references: Vec<String>,
    pub attachments: Vec<AttachedFile>,
    /// Handed over to be sent: it is no longer offered for editing, unless sending fails.
    pub sending: bool,
    /// Goes out encrypted with OpenPGP, to the sender and every recipient (SPEC §3.6).
    pub encrypt: bool,
    /// Goes out signed with the sender's OpenPGP key.
    pub sign: bool,
}

impl LocalDraft {
    /// An empty rich draft from `from`, not answering anything, unprotected and not being sent.
    /// Build drafts as `LocalDraft { to, .., ..LocalDraft::new(id, account, from) }`, so a new
    /// field only touches the code that sets it.
    pub fn new(id: u64, account: AccountId, from: Address) -> Self {
        LocalDraft {
            id,
            account,
            answers: None,
            from,
            to: Vec::new(),
            cc: Vec::new(),
            bcc: Vec::new(),
            subject: String::new(),
            text: String::new(),
            plain: false,
            quoted: String::new(),
            quoted_html: String::new(),
            written_html: String::new(),
            inline: Vec::new(),
            in_reply_to: None,
            references: Vec::new(),
            attachments: Vec::new(),
            sending: false,
            encrypt: false,
            sign: false,
        }
    }

    /// Every To, Cc and Bcc address.
    pub fn recipients(&self) -> Vec<Address> {
        self.to.iter().chain(&self.cc).chain(&self.bcc).cloned().collect()
    }

    /// The bytes of the attached files and of the images in the text.
    pub fn attachments_size(&self) -> u64 {
        let images = self
            .inline
            .iter()
            .map(|image| u64::try_from(image.data.len()).unwrap_or(u64::MAX));
        self.attachments
            .iter()
            .map(|file| file.size)
            .chain(images)
            .fold(0, u64::saturating_add)
    }
}

/// One address as typed: `ada@example.org`, `Ada Lovelace <ada@example.org>` or
/// `"Lovelace, Ada" <ada@example.org>`. `None` when there is nothing but spaces.
pub fn parse_address(typed: &str) -> Option<Address> {
    let typed = typed.trim();
    if typed.is_empty() {
        return None;
    }
    let (name, email) = match (typed.rfind('<'), typed.ends_with('>')) {
        (Some(open), true) => (typed[..open].trim(), &typed[open + 1..typed.len() - 1]),
        _ => ("", typed),
    };
    let name = name.trim_matches('"').trim();
    Some(Address {
        name: (!name.is_empty()).then(|| name.to_owned()),
        email: email.trim().to_owned(),
    })
}

/// The addresses typed into a field, split at commas and semicolons outside quotes and angle
/// brackets.
pub fn parse_addresses(typed: &str) -> Vec<Address> {
    split_at_separators(typed)
        .iter()
        .filter_map(|piece| parse_address(piece))
        .collect()
}

/// What typing has finished in an address field: the addresses before its last separator, and
/// the text after it, still being typed.
pub fn split_typed(typed: &str) -> (Vec<Address>, String) {
    let mut pieces = split_at_separators(typed);
    let rest = pieces.pop().unwrap_or_default();
    let done = pieces.iter().filter_map(|piece| parse_address(piece)).collect();
    (done, rest.trim_start().to_owned())
}

fn split_at_separators(typed: &str) -> Vec<String> {
    let mut pieces = vec![String::new()];
    let (mut quoted, mut bracketed) = (false, false);
    for c in typed.chars() {
        match c {
            '"' if !bracketed => quoted = !quoted,
            '<' if !quoted => bracketed = true,
            '>' if !quoted => bracketed = false,
            ',' | ';' if !quoted && !bracketed => {
                pieces.push(String::new());
                continue;
            }
            _ => {}
        }
        if let Some(piece) = pieces.last_mut() {
            piece.push(c);
        }
    }
    pieces
}

/// Whether `email` looks deliverable: one `@` with something on each side, a dot in the domain,
/// and no spaces.
pub fn is_valid_email(email: &str) -> bool {
    let Some((local, domain)) = email.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && !domain.contains('@')
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && !email
            .chars()
            .any(|c| c.is_whitespace() || matches!(c, '<' | '>' | ',' | ';'))
}

const FILE_EXTENSIONS: [&str; 18] = [
    "pdf", "doc", "docx", "odt", "rtf", "xls", "xlsx", "ods", "csv", "ppt", "pptx", "odp", "zip", "png",
    "jpg", "jpeg", "gif", "txt",
];

/// Whether the user's own words say something is attached ("attached", "attachment",
/// "enclosed") or name a file ("report.pdf"), so sending without an attachment is probably a
/// mistake. Quoted lines, the signature and links don't count.
pub fn mentions_attachment(text: &str) -> bool {
    text.lines()
        .take_while(|line| *line != "-- ")
        .filter(|line| !line.trim_start().starts_with('>'))
        .flat_map(str::split_whitespace)
        .filter(|word| !word.contains("://") && !word.to_lowercase().starts_with("www."))
        .any(|word| {
            let word = word.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase();
            word.starts_with("attach") || word.starts_with("enclos") || names_a_file(&word)
        })
}

fn names_a_file(word: &str) -> bool {
    word.rsplit_once('.').is_some_and(|(stem, extension)| {
        !stem.is_empty() && !stem.contains('@') && FILE_EXTENSIONS.contains(&extension)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn address(name: Option<&str>, email: &str) -> Address {
        Address {
            name: name.map(str::to_owned),
            email: email.to_owned(),
        }
    }

    #[test]
    fn a_bare_address_has_no_name() {
        assert_eq!(
            parse_address(" ada@example.org "),
            Some(address(None, "ada@example.org"))
        );
    }

    #[test]
    fn a_named_address_keeps_its_name() {
        assert_eq!(
            parse_address("Ada Lovelace <ada@example.org>"),
            Some(address(Some("Ada Lovelace"), "ada@example.org"))
        );
    }

    #[test]
    fn a_quoted_name_loses_its_quotes() {
        assert_eq!(
            parse_address("\"Lovelace, Ada\" <ada@example.org>"),
            Some(address(Some("Lovelace, Ada"), "ada@example.org"))
        );
    }

    #[test]
    fn blank_text_is_no_address() {
        assert_eq!(parse_address("   "), None);
    }

    #[test]
    fn addresses_split_at_commas_and_semicolons_outside_quotes() {
        assert_eq!(
            parse_addresses("\"Lovelace, Ada\" <ada@example.org>; grace@example.org,, alan@example.org"),
            [
                address(Some("Lovelace, Ada"), "ada@example.org"),
                address(None, "grace@example.org"),
                address(None, "alan@example.org"),
            ]
        );
    }

    #[test]
    fn typing_keeps_the_text_after_the_last_separator() {
        assert_eq!(
            split_typed("ada@example.org, Grace <grace@example.org>; ala"),
            (
                vec![
                    address(None, "ada@example.org"),
                    address(Some("Grace"), "grace@example.org")
                ],
                "ala".to_owned()
            )
        );
    }

    #[test]
    fn typing_a_quoted_comma_finishes_nothing() {
        assert_eq!(split_typed("\"Lovelace, A"), (vec![], "\"Lovelace, A".to_owned()));
    }

    #[test]
    fn deliverable_addresses_are_valid() {
        let valid = ["ada@example.org", "a.b+c@mail.example.co.uk"];
        let invalid = [
            "ada",
            "@example.org",
            "ada@",
            "ada@localhost",
            "ada@@x.org",
            "a da@x.org",
            "ada@x.org.",
        ];
        assert_eq!(
            (
                valid.iter().all(|email| is_valid_email(email)),
                invalid.iter().any(|email| is_valid_email(email))
            ),
            (true, false)
        );
    }

    #[test]
    fn saying_something_is_attached_mentions_an_attachment() {
        for text in [
            "I attached the slides.",
            "See the attachment",
            "Attaching both versions",
            "The contract is enclosed.",
            "Here is report.PDF for Thursday",
        ] {
            assert!(mentions_attachment(text), "{text}");
        }
    }

    #[test]
    fn quotes_signatures_links_and_addresses_do_not_mention_an_attachment() {
        for text in [
            "Sounds good.\n> I attached the slides.",
            "Thanks!\n-- \nAll attachments are confidential.",
            "Details at https://example.org/attachments/report.pdf",
            "Write to report.pdf@example.org or www.example.org/x.pdf",
            "The example.com site is down.",
        ] {
            assert!(!mentions_attachment(text), "{text}");
        }
    }

    #[test]
    fn a_new_draft_is_empty_unprotected_and_not_being_sent() {
        let draft = LocalDraft::new(1, AccountId(1), address(None, "me@example.org"));
        assert_eq!(
            (
                draft.answers,
                draft.recipients(),
                draft.subject.is_empty() && draft.text.is_empty() && draft.quoted.is_empty(),
                draft.attachments_size(),
                [draft.plain, draft.sending, draft.encrypt, draft.sign],
            ),
            (None, Vec::new(), true, 0, [false; 4])
        );
    }

    #[test]
    fn recipients_are_every_address_the_size_counts_images_and_copies_share_them() {
        let draft = LocalDraft {
            to: vec![address(None, "to@example.org")],
            cc: vec![address(None, "cc@example.org")],
            bcc: vec![address(None, "bcc@example.org")],
            plain: true,
            inline: vec![InlineImage {
                content_id: "a@x".into(),
                name: "a.png".into(),
                content_type: "image/png".into(),
                data: vec![0; 5].into(),
            }],
            attachments: vec![
                AttachedFile {
                    path: "/tmp/a".into(),
                    name: "a".into(),
                    size: 3,
                    kept: None,
                },
                AttachedFile {
                    path: "/tmp/b".into(),
                    name: "b".into(),
                    size: 4,
                    kept: None,
                },
            ],
            ..LocalDraft::new(1, AccountId(1), address(None, "me@example.org"))
        };
        let emails: Vec<String> = draft.recipients().into_iter().map(|a| a.email).collect();
        let shared = Arc::ptr_eq(&draft.clone().inline[0].data, &draft.inline[0].data);
        assert_eq!(
            (emails, draft.attachments_size(), shared),
            (
                vec![
                    "to@example.org".to_owned(),
                    "cc@example.org".to_owned(),
                    "bcc@example.org".to_owned()
                ],
                12,
                true
            )
        );
    }
}
