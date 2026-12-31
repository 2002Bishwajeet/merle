//! Reading: a conversation, and one email of it decrypted, checked and ready to show.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::fmt::Write as _;
use std::time::SystemTime;

use base64::Engine as _;
use engine::{Acceptance, Address, INLINE_TYPES, MailboxId, MailboxRole, MessageId, ThreadId};
use mail_mime::{Attachment, ParsedMessage};
use mail_pgp::Fingerprint;
use mail_service::openpgp;
use mail_store::{Store, StoredMessage};

use crate::attachments::{AttachedFile, attached_files};
use crate::filing::Filing;
use crate::invitation::{Invitation, invitation};
use crate::protection::{Protection, protection};
use crate::unsubscribe::{UnsubscribeOffer, offer};
use crate::{MailError, MailStore, Person, count, holds_junk, role_of, shown};

/// The most an email's inline images come to in one page, in bytes: more stay out, so that one email can't
/// fill the phone's memory.
const INLINE_LIMIT: usize = 8 * 1024 * 1024;
/// How many unread emails above the newest a conversation opens with: each is kept in memory whole.
const OPENED_UNREAD: usize = 4;
/// A paragraph with more lines than this, such as a log, is cut here.
const PARAGRAPH_LINES: usize = 100;
/// What stands before and after the email in its [`page`].
pub(crate) const PAGE_START: &str = "</head><body>";
pub(crate) const PAGE_END: &str = "</body></html>";

/// A conversation, whichever folders its emails are in.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Conversation {
    pub subject: Option<String>,
    pub starred: bool,
    /// Oldest first.
    pub messages: Vec<MessageSummary>,
    /// The ids of those to open with it: the newest, and the unread ones just before.
    pub opens: Vec<u64>,
}

/// An email of a conversation before it is opened.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct MessageSummary {
    pub id: u64,
    /// The folder whose copy this is: the one the conversation was opened from, where it is in several.
    pub folder: u64,
    pub sender: Person,
    pub date: Option<SystemTime>,
    pub snippet: String,
    pub encrypted: bool,
    pub unread: bool,
}

/// An email as the reader shows it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct OpenedMessage {
    pub id: u64,
    pub subject: Option<String>,
    pub sender: Person,
    /// "To Nora Lindqvist, you", or `None` when it went to the user alone.
    pub recipients: Option<String>,
    /// How many people Reply all would write to.
    pub correspondents: u64,
    pub date: Option<SystemTime>,
    pub body: Body,
    pub images: RemoteImages,
    pub protection: Option<Protection>,
    /// It came encrypted and could be read here.
    pub decrypted: bool,
    /// Without the images its page shows and the calendar its `invitation` was read from.
    pub attachments: Vec<AttachedFile>,
    pub invitation: Option<Invitation>,
    /// How to leave the mailing list it came from.
    pub unsubscribe: Option<UnsubscribeOffer>,
    pub can_snooze: bool,
    pub can_move: bool,
    pub can_junk: bool,
    /// It is in Junk, or marked as junk where it is.
    pub can_unjunk: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum Body {
    /// Only the header is on this phone.
    NotDownloaded,
    /// As it was written, a paragraph at a time, so that an app draws only those on screen.
    Text { paragraphs: Vec<String> },
    /// A whole page for a web view, with a policy that lets nothing run and nothing load from the network
    /// but the images the reader asked for. The web view must have JavaScript off all the same.
    Html { page: String },
}

/// What becomes of the images an email would load from the network, which tell the sender it was read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum RemoteImages {
    None,
    /// Not loaded until the reader asks.
    Blocked,
    /// Never loaded, even when asked: they could leak what an encrypted email says.
    NeverInEncrypted,
    NeverInJunk,
    Loaded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum KeyDecision {
    /// The user compared the fingerprint with its owner.
    Checked,
    /// Use it without having compared it.
    Accepted,
    Rejected,
}

#[uniffi::export]
impl MailStore {
    /// The emails of conversation `thread`, opened from `folder`: those in `folder`, and the rest but for drafts
    /// and what is only in Trash or Junk.
    pub fn conversation(&self, folder: u64, thread: u64) -> Result<Conversation, MailError> {
        let store = self.lock();
        let (folder, thread) = (MailboxId(folder), ThreadId(thread));
        let mut messages = Vec::new();
        let mut held = HashMap::from([(folder, store.thread_messages(folder, thread)?)]);
        for message in store.thread(thread)? {
            if let Some(here) = shown_as(copies_of(message.id, &held[&folder])) {
                messages.push(here);
                continue;
            }
            for mailbox in store.mailboxes_holding(message.id)? {
                let aside = matches!(
                    role_of(&store, mailbox)?,
                    Some(MailboxRole::Drafts | MailboxRole::Trash)
                );
                if aside || holds_junk(&store, mailbox)? {
                    continue;
                }
                let elsewhere = match held.entry(mailbox) {
                    Entry::Occupied(found) => found.into_mut(),
                    Entry::Vacant(place) => place.insert(store.thread_messages(mailbox, thread)?),
                };
                let elsewhere = shown_as(copies_of(message.id, elsewhere));
                messages.extend(elsewhere.filter(|copy| !copy.flags.draft));
                break;
            }
        }
        let (older, newest) = messages.split_at(messages.len().saturating_sub(1));
        let unread = older.iter().rev().filter(|message| !message.flags.seen);
        let mut opens: Vec<u64> = newest
            .iter()
            .chain(unread.take(OPENED_UNREAD))
            .map(|message| message.id.0)
            .collect();
        opens.reverse();
        Ok(Conversation {
            opens,
            subject: messages
                .iter()
                .find_map(|message| message.envelope.subject.clone()),
            starred: messages
                .iter()
                .any(|message| message.mailbox == folder && message.flags.flagged),
            messages: messages.into_iter().map(summary).collect(),
        })
    }

    /// Opens an email: decrypts it, checks its signature and makes its text safe to show. `load_images` is the
    /// reader asking for this email's remote images; encrypted mail and junk never load them.
    pub fn open_message(&self, id: u64, load_images: bool) -> Result<OpenedMessage, MailError> {
        let mut store = self.lock();
        let stored = store.message(MessageId(id))?.ok_or(MailError::Gone)?;
        let junk = is_junk(&store, &stored)?;
        let from = stored.envelope.from.first().cloned();
        let Some(raw) = store.body(stored.id)? else {
            return opened(&store, &stored, junk, Body::NotDownloaded);
        };
        let smime = mail_mime::smime_payload(&raw).is_some();
        let readable = openpgp::read(raw, from.as_ref(), stored.envelope.date, &mut store);
        let asked = load_images
            || store.settings()?.load_pictures
            || match &from {
                Some(from) => store.loads_remote_content(&from.email)?,
                None => false,
            };
        let policy = match (readable.trust.encrypted, junk) {
            (true, _) => RemoteImages::NeverInEncrypted,
            (false, true) => RemoteImages::NeverInJunk,
            (false, false) if asked => RemoteImages::Loaded,
            (false, false) => RemoteImages::Blocked,
        };
        let (body, images, laid_out) = body(&readable.message, &readable.raw, policy);
        let subject = readable.message.envelope.subject.clone();
        let (invitation, calendar) = invitation(&mut store, &stored, &readable)?;
        Ok(OpenedMessage {
            subject: subject.or_else(|| stored.envelope.subject.clone()),
            images,
            protection: protection(&readable.trust, smime, from.as_ref(), &store),
            decrypted: readable.trust.encrypted && readable.trust.undecryptable.is_none(),
            attachments: attached_files(
                &store,
                stored.id,
                &readable.message,
                &[laid_out, calendar].concat(),
            )?,
            invitation,
            unsubscribe: readable.message.unsubscribe.as_ref().and_then(offer),
            ..opened(&store, &stored, junk, body)?
        })
    }

    /// Loads remote images in all mail from `email` from now on, or no longer.
    pub fn always_load_images(&self, email: &str, load: bool) -> Result<(), MailError> {
        Ok(self.lock().set_loads_remote_content(email, load)?)
    }

    /// Records what the user decided about the key of `email` whose `fingerprint` they were shown. Refused with
    /// [`MailError::KeyChanged`] when another key has taken its place since.
    pub fn decide_key(
        &self,
        email: &str,
        fingerprint: String,
        decision: KeyDecision,
    ) -> Result<(), MailError> {
        let acceptance = match decision {
            KeyDecision::Checked => Acceptance::Verified,
            KeyDecision::Accepted => Acceptance::Accepted,
            KeyDecision::Rejected => Acceptance::Rejected,
        };
        match openpgp::decide(&mut self.lock(), email, &Fingerprint(fingerprint), acceptance)? {
            true => Ok(()),
            false => Err(MailError::KeyChanged),
        }
    }
}

/// `stored` with `body` and nothing to say of its protection yet.
fn opened(store: &Store, stored: &StoredMessage, junk: bool, body: Body) -> Result<OpenedMessage, MailError> {
    let envelope = &stored.envelope;
    let mut own = Vec::new();
    for account in store.accounts()? {
        own.extend(
            account
                .identities
                .all()
                .into_iter()
                .map(|identity| identity.email.to_lowercase()),
        );
    }
    let is_own = |address: &Address| own.contains(&address.email.to_lowercase());
    let to: Vec<&Address> = envelope.to.iter().chain(&envelope.cc).collect();
    let others = to.iter().filter(|address| !is_own(address)).count();
    let from_other = envelope.from.first().is_some_and(|from| !is_own(from));
    let filing = Filing::of(store, stored)?;
    Ok(OpenedMessage {
        id: stored.id.0,
        subject: envelope.subject.clone(),
        sender: Person::of(envelope.from.first()),
        recipients: (others > 0).then(|| recipients(&to, is_own)),
        correspondents: count(others + usize::from(from_other)),
        date: envelope.date,
        body,
        images: RemoteImages::None,
        protection: None,
        decrypted: false,
        attachments: Vec::new(),
        invitation: None,
        unsubscribe: None,
        can_snooze: filing.snoozes,
        can_move: filing.moves,
        can_junk: filing.moves && !junk,
        can_unjunk: filing.moves && junk,
    })
}

/// "To Ada, Grace and you": the user last, where they are one of them.
fn recipients(to: &[&Address], is_own: impl Fn(&Address) -> bool) -> String {
    let (own, others): (Vec<&Address>, Vec<&Address>) = to.iter().partition(|address| is_own(address));
    let mut names: Vec<String> = others.into_iter().map(shown).collect();
    if !own.is_empty() {
        names.push("you".to_owned());
    }
    match names.as_slice() {
        [first @ .., last] if !first.is_empty() => format!("To {} and {last}", first.join(", ")),
        _ => format!("To {}", names.join("")),
    }
}

fn summary(message: StoredMessage) -> MessageSummary {
    MessageSummary {
        id: message.id.0,
        folder: message.mailbox.0,
        sender: Person::of(message.envelope.from.first()),
        date: message.envelope.date,
        encrypted: message.envelope.marks.encrypted,
        snippet: preview(message.snippet, message.envelope.marks.encrypted),
        unread: !message.flags.seen,
    }
}

/// The start of a message's text for a row: none of an encrypted one, which is armor or nothing.
pub(crate) fn preview(snippet: String, encrypted: bool) -> String {
    if encrypted { String::new() } else { snippet }
}

/// The copies of email `id` among `messages`: a folder can hold two, as when it came both directly and from a list.
pub(crate) fn copies_of(id: MessageId, messages: &[StoredMessage]) -> impl Iterator<Item = &StoredMessage> {
    messages.iter().filter(move |copy| copy.id == id)
}

/// The copies of one email in a folder as one: unread or starred while any of them is, as the list counts them.
pub(crate) fn shown_as<'a>(mut copies: impl Iterator<Item = &'a StoredMessage>) -> Option<StoredMessage> {
    let mut shown = copies.next()?.clone();
    for copy in copies {
        shown.flags.seen &= copy.flags.seen;
        shown.flags.flagged |= copy.flags.flagged;
    }
    Some(shown)
}

/// Whether any copy of `stored` is in a Junk folder, or marked as junk where it is.
pub(crate) fn is_junk(store: &Store, stored: &StoredMessage) -> Result<bool, MailError> {
    for mailbox in store.mailboxes_holding(stored.id)? {
        if holds_junk(store, mailbox)? {
            return Ok(true);
        }
        let messages = store.thread_messages(mailbox, stored.thread)?;
        let marked = |copy: &StoredMessage, mark: &str| {
            let mut keywords = copy.flags.keywords.iter();
            keywords.any(|keyword| keyword.eq_ignore_ascii_case(mark))
        };
        if copies_of(stored.id, &messages)
            .any(|copy| marked(copy, engine::JUNK) && !marked(copy, engine::NOT_JUNK))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The body to show, what became of its remote images under `policy`, and which attachments it shows.
fn body(message: &ParsedMessage, raw: &[u8], policy: RemoteImages) -> (Body, RemoteImages, Vec<usize>) {
    let Some(html) = &message.html else {
        let paragraphs = paragraphs(&message.plain_text());
        return (Body::Text { paragraphs }, RemoteImages::None, Vec::new());
    };
    let safe = mail_mime::sanitize_html(html, &message.attachments);
    let sources = inline_images(&safe.inline, &message.attachments, raw);
    let html = mail_mime::without_window_heights(&safe.html);
    // Counted again here, as one image can be shown many times and its bytes are in the page each time.
    let mut left = INLINE_LIMIT * 4 / 3 + 1024;
    let mut shown = Vec::new();
    let html = mail_mime::with_image_sources(&html, |index| {
        let (_, source) = sources.iter().find(|(inline, _)| *inline == index)?;
        left = left.checked_sub(source.len())?;
        shown.push(index);
        Some(source.as_str())
    });
    let images = match safe.remote_resources.is_empty() {
        true => RemoteImages::None,
        false => policy,
    };
    let page = match images {
        RemoteImages::Loaded => page(
            &mail_mime::with_remote_sources(&html, &safe.remote_resources),
            true,
        ),
        _ => page(&html, false),
    };
    (Body::Html { page }, images, shown)
}

/// The images `inline` points at, as `data:` URLs.
fn inline_images(inline: &[usize], attachments: &[Attachment], raw: &[u8]) -> Vec<(usize, String)> {
    let mut left = INLINE_LIMIT;
    let mut images = Vec::new();
    for &index in inline {
        let content = attachments
            .get(index)
            .filter(|attachment| attachment.size <= left)
            .and_then(|attachment| mail_mime::part_content(raw, &attachment.part));
        let Some(content) = content.filter(|content| content.len() <= left) else {
            continue;
        };
        let Some(kind) = mail_mime::sniffed_type(&content).filter(|kind| INLINE_TYPES.contains(kind)) else {
            continue;
        };
        left -= content.len();
        let mut source = format!("data:{kind};base64,");
        base64::engine::general_purpose::STANDARD.encode_string(&content, &mut source);
        images.push((index, source));
    }
    images
}

/// `html`, sanitised, as a page of its own on white: mail is written for white paper. Newsletters set to 600 wide
/// are laid out again at the phone's width, so their text keeps its size: WebKit holds a table to its width even
/// where that is more than `max-width`. The viewport has no scale, so that a web view shrinks what still doesn't fit.
fn page(html: &str, loads_images: bool) -> String {
    let (images, styles, upgrade) = match loads_images {
        true => (" https:", " https:", "; upgrade-insecure-requests"),
        false => ("", "", ""),
    };
    let mut page = String::with_capacity(html.len() + 1024);
    let _ = write!(
        page,
        "<!doctype html><html><head><meta charset=\"utf-8\">\
         <meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; img-src data:{images}; \
         style-src 'unsafe-inline'{styles}{upgrade}\">\
         <meta name=\"referrer\" content=\"no-referrer\">\
         <meta name=\"viewport\" content=\"width=device-width\">\
         <style>:root{{color-scheme:light}}body{{position:relative;margin:0;background:#fff;color:#19202a;\
         font:16px/1.5 system-ui,sans-serif;overflow-wrap:break-word}}\
         body *{{max-width:100%}}img{{height:auto}}\
         table:not([width*='%'],[style*='%']){{width:auto!important}}a{{color:#1f5fa6}}pre{{white-space:pre-wrap}}\
         blockquote{{margin:0 0 0 8px;padding-left:12px;border-left:2px solid #e2e7ee}}</style>\
         {PAGE_START}{html}{PAGE_END}"
    );
    page
}

fn paragraphs(text: &str) -> Vec<String> {
    let lines: Vec<&str> = text.lines().collect();
    lines
        .split(|line| line.trim().is_empty())
        .flat_map(|paragraph| paragraph.chunks(PARAGRAPH_LINES))
        .map(|lines| lines.join("\n"))
        .collect()
}

#[cfg(all(test, feature = "sample"))]
mod tests {
    use engine::{Flags, Mailbox, MessageSummary as Header, Uid};
    use tempfile::TempDir;

    use super::*;
    use crate::Folder;

    /// Sample mail, with a copy of `sender`'s newest email of `folder` in `other` as well, marked with `flags`. A new
    /// `other` has no role. Gives the email and the ids of both folders.
    fn copied(
        folder: &str,
        sender: &str,
        other: &str,
        flags: Flags,
    ) -> (TempDir, MailStore, StoredMessage, [u64; 2]) {
        let directory = TempDir::new().unwrap();
        let path = directory.path().join("mail.db");
        let mail = MailStore::open(&path.to_string_lossy(), vec![0x11; 32]).unwrap();
        mail.add_sample_mail(9).unwrap();
        let find = |name: &str| -> Option<Folder> {
            mail.folders()
                .unwrap()
                .into_iter()
                .find(|folder| folder.name == name)
        };
        let from = find(folder).unwrap().id;
        let listed = mail.conversations(from, None).unwrap();
        let rows = mail.threads(from, listed.into_iter().map(|listed| listed.id).collect());
        let row = rows
            .unwrap()
            .into_iter()
            .find(|row| row.person.name.starts_with(sender))
            .unwrap();
        let to = find(other).map(|folder| folder.id);

        let mut store = mail.lock();
        let message = store
            .thread_messages(MailboxId(from), ThreadId(row.id))
            .unwrap()
            .pop()
            .unwrap();
        let (account, place) = crate::place_of(&store, message.mailbox).unwrap().unwrap();
        let to = to.unwrap_or_else(|| {
            let unmarked = Mailbox {
                name: other.to_owned(),
                role: None,
                ..place
            };
            store.save_mailbox(account, &unmarked).unwrap().0
        });
        let copy = Header {
            uid: Uid::new(4_000).unwrap(),
            flags,
            envelope: message.envelope.clone(),
            modseq: None,
        };
        assert_eq!(store.add_messages(MailboxId(to), &[copy]).unwrap(), [message.id]);
        drop(store);
        (directory, mail, message, [from, to])
    }

    #[test]
    fn an_email_that_is_also_in_a_junk_folder_without_a_role_loads_no_images() {
        let (_directory, mail, message, _) = copied("INBOX", "Atelier", "JUNK", Flags::default());
        let opened = mail.open_message(message.id.0, true).unwrap();
        assert_eq!(opened.images, RemoteImages::NeverInJunk);
    }

    #[test]
    fn encrypted_mail_never_loads_images_however_it_is_asked() {
        let (_directory, mail, message, _) = copied("INBOX", "Atelier", "Archive", Flags::default());
        let mut store = mail.lock();
        let own = mail_pgp::testing::TestKey::p384(&["bea@example.org"]).save(&mut openpgp::Keys(&mut store));
        let draft = mail_mime::Draft {
            rich: true,
            text: "The proof.".into(),
            quoted_html: "<img src=\"https://vasseur.example/proof-a.jpg\" alt=\"\">".to_owned(),
            ..mail_mime::Draft::new(&engine::Identity {
                name: None,
                email: "bea@example.org".to_owned(),
                reply_to: None,
                signature: String::new(),
            })
        };
        let to = [("bea@example.org".to_owned(), own)];
        let keys = openpgp::Keys(&mut store);
        let sealed = mail_pgp::protect(&draft, mail_pgp::Protection::Encrypt, &to, &keys).unwrap();
        store.save_body(message.id, &sealed).unwrap();
        drop(store);
        mail.always_load_images("studio@vasseur.example", true).unwrap();
        let opened = mail.open_message(message.id.0, true).unwrap();
        assert_eq!(opened.images, RemoteImages::NeverInEncrypted);
        assert!(matches!(&opened.body, Body::Html { page } if !page.contains("vasseur.example")));
        assert!(opened.decrypted);
        // On a phone without the key.
        let closed = crate::testing::received(str::from_utf8(&sealed).unwrap()).opened();
        assert!(closed.protection.is_some() && !closed.decrypted);
    }

    #[test]
    fn an_inline_image_shown_many_times_is_counted_each_time() {
        let mut image = b"\x89PNG\r\n\x1a\n".to_vec();
        image.resize(3 * 1024 * 1024, 0);
        let encoded = base64::engine::general_purpose::STANDARD.encode(&image);
        let raw = format!(
            "MIME-Version: 1.0\r\nContent-Type: multipart/related; boundary=b\r\n\r\n--b\r\n\
             Content-Type: text/html\r\n\r\n{}\r\n--b\r\nContent-Type: image/png\r\nContent-ID: <a>\r\n\
             Content-Disposition: inline; filename=a.png\r\nContent-Transfer-Encoding: base64\r\n\r\n{encoded}\r\n--b--\r\n",
            "<img src=\"cid:a\">".repeat(100)
        );
        let (shown, ..) = body(
            &mail_mime::parse(raw.as_bytes()),
            raw.as_bytes(),
            RemoteImages::Blocked,
        );
        let Body::Html { page } = shown else {
            panic!("not a page")
        };
        assert_eq!(page.matches("data:image/png").count(), 2);
    }

    #[test]
    fn an_email_marked_junk_in_one_of_its_folders_loads_no_images() {
        let junk = Flags {
            keywords: vec![engine::JUNK.to_owned()],
            ..Flags::default()
        };
        let (_directory, mail, message, _) = copied("INBOX", "Atelier", "Archive", junk);
        let opened = mail.open_message(message.id.0, true).unwrap();
        assert_eq!(opened.images, RemoteImages::NeverInJunk);
    }

    #[test]
    fn a_folder_with_two_copies_of_an_email_is_read_and_checked_for_junk_by_both() {
        let (_directory, mail, message, [inbox, _]) = copied("INBOX", "Atelier", "INBOX", Flags::default());
        let unread = || {
            let conversation = mail.conversation(inbox, message.thread.0).unwrap();
            conversation.messages.iter().any(|message| message.unread)
        };
        assert!(unread());
        mail.mark_read(inbox, message.id.0, true).unwrap();
        assert!(!unread());
        assert!(!mail.threads(inbox, vec![message.thread.0]).unwrap()[0].unread);

        let junk = Flags {
            keywords: vec![engine::JUNK.to_owned()],
            ..Flags::default()
        };
        let (_directory, mail, message, _) = copied("INBOX", "Atelier", "INBOX", junk);
        let opened = mail.open_message(message.id.0, true).unwrap();
        assert_eq!(opened.images, RemoteImages::NeverInJunk);
    }

    #[test]
    fn marks_are_those_of_the_folder_the_email_was_opened_from() {
        let (_directory, mail, message, [sent, inbox]) = copied("Sent", "Nora", "INBOX", Flags::default());
        let shown = |folder: u64| {
            let conversation = mail.conversation(folder, message.thread.0).unwrap();
            conversation
                .messages
                .into_iter()
                .find(|shown| shown.id == message.id.0)
                .unwrap()
        };
        assert!(message.flags.seen && !shown(sent).unread);
        assert_eq!((shown(inbox).folder, shown(inbox).unread), (inbox, true));
        mail.mark_read(inbox, message.id.0, true).unwrap();
        assert!(!shown(inbox).unread);
        mail.mark_read(inbox, message.id.0, false).unwrap();
        assert!(shown(inbox).unread && !shown(sent).unread);

        let starred = |folder| mail.conversation(folder, message.thread.0).unwrap().starred;
        mail.set_starred(sent, message.thread.0, true).unwrap();
        assert!(starred(sent) && !starred(inbox));
    }

    #[test]
    fn text_comes_a_paragraph_at_a_time_and_a_long_one_in_parts() {
        let mail = "Hi,\r\n\r\n \t\r\n  one\r\ntwo\n\n";
        assert_eq!(paragraphs(mail), ["Hi,", "  one\ntwo"]);
        assert!(paragraphs("").is_empty());
        let log = paragraphs(&"line\n".repeat(PARAGRAPH_LINES + 1));
        assert_eq!(log.len(), 2);
        assert_eq!(log[1], "line");
    }
}
