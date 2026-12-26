//! What agents do over MCP, as the app shows it (ADR-0006, SPEC §3.7): the approval card of a
//! send an agent asked for, and the activity log with each call's draft or send.

use std::io::{BufReader, Cursor};
use std::sync::Arc;
use std::time::SystemTime;

use engine::{
    Address, Identities, InlineImage, LocalDraft, MailKey, MailboxId, MessageId, Uid, is_format_char,
};
use gpui_kit::RenderImage;
use mail_mime::{Draft, build_message, display_address, image_texts, shown_images};
use mail_store::{AgentCall, AgentSend, AgentSendState, Store};

use crate::attachments::preview;
use crate::compose::format_size;
use crate::reader::{Body, OpenMessage};

/// How many logged calls the activity view lists, newest first.
pub(crate) const ACTIVITY_SHOWN: usize = 100;

/// The headers of the message an agent asks to send, as it would go: every recipient, Bcc too, and
/// the text of each image in its HTML, which goes out unseen behind the image.
pub fn approval_fields(draft: &LocalDraft) -> Vec<(&'static str, String)> {
    let list = |addresses: &[Address]| addresses.iter().map(shown_address).collect::<Vec<_>>().join(", ");
    let mut fields = vec![("From", shown_address(&draft.from)), ("To", list(&draft.to))];
    if !draft.cc.is_empty() {
        fields.push(("Cc", list(&draft.cc)));
    }
    if !draft.bcc.is_empty() {
        fields.push(("Bcc", list(&draft.bcc)));
    }
    fields.push(("Subject", crate::labels::subject(Some(&draft.subject))));
    if !draft.plain {
        let texts = image_texts(&draft.written_html);
        fields.extend(texts.into_iter().map(|text| ("Image text", text)));
    }
    fields
}

/// An address as the card shows it: a domain that is not plain ASCII appears as punycode and
/// apart from the local part (`jose @ xn--bcher-kva.example`), so a look-alike of a colleague's
/// domain cannot pass for it.
pub(crate) fn shown_address(address: &Address) -> String {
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

/// The whole text that would go, an HTML email's plain-text part: the agent's words, the signature
/// of the identity it goes out as, and the quote or forward below them.
pub(crate) fn approval_body(draft: &LocalDraft, identities: &Identities) -> String {
    Draft {
        rich: false,
        ..Draft::from_local(draft, identities, Vec::new())
    }
    .body()
}

/// The UID the preview of a send is shown under. It names no stored message, and the preview's
/// images are in it, so the reader fetches nothing for it.
const PREVIEW_UID: Uid = match Uid::new(1) {
    Some(uid) => uid,
    None => panic!("1 is a valid UID"),
};

/// The HTML message an agent asks to send, `send`, for a reader of its own to lay out as it lays
/// out received mail: built from `draft` as it is sent, without the attached files the card lists,
/// and read back. Builds and parses the message: call it off the UI thread.
pub(crate) fn approval_preview(send: u64, draft: &LocalDraft, identities: &Identities) -> OpenMessage {
    let raw = build_message(&Draft::from_local(draft, identities, Vec::new()));
    let parsed = Body::parse(&raw);
    OpenMessage {
        key: MailKey {
            account: draft.account,
            mailbox: MailboxId(0),
            uid: PREVIEW_UID,
        },
        message: MessageId(send),
        subject: crate::labels::subject(Some(&draft.subject)).into(),
        sender: display_address(&draft.from).into(),
        date: "Not sent yet".into(),
        folder: "Draft".into(),
        recipients: crate::labels::addressees(draft.to.iter().chain(&draft.cc), &draft.from.email).into(),
        body: parsed.body,
        sender_email: None,
        loads_remote_content: false,
        load_pictures: false,
        junk: false,
        draft: false,
        unsubscribe: None,
        attachments: parsed.attachments,
        thread: Vec::new(),
        trust: None,
    }
}

/// A file the message an agent asks to send carries, as the approval card lists it.
#[derive(Debug, Clone)]
pub(crate) struct ApprovalFile {
    pub name: String,
    pub content_type: String,
    /// The bytes that would go, read from where they are kept.
    pub size: u64,
    /// A thumbnail of an image.
    pub preview: Option<Arc<RenderImage>>,
}

impl ApprovalFile {
    /// Its type and size, e.g. "image/png · 2 KB".
    pub fn description(&self) -> String {
        format!("{} \u{b7} {}", self.content_type, format_size(self.size))
    }
}

/// The images `draft` shows inline; a plain-text one shows none.
fn shown_inline(draft: &LocalDraft) -> impl Iterator<Item = &InlineImage> {
    shown_images(
        &draft.inline,
        &draft.text,
        &draft.written_html,
        &draft.quoted_html,
    )
    .filter(|_| !draft.plain)
}

/// Whether [`approval_files`] has anything to list for `draft`.
pub(crate) fn carries_files(draft: &LocalDraft) -> bool {
    !draft.attachments.is_empty() || shown_inline(draft).next().is_some()
}

/// Every file `draft` carries, read one at a time from the store or the disk, with a thumbnail
/// of each image, and then every image it shows inline, however small it draws it; a
/// file that can't be read is listed as missing. Reads and decodes: call it off the UI thread.
pub(crate) fn approval_files(store: &Store, draft: &LocalDraft) -> Vec<ApprovalFile> {
    let inline = shown_inline(draft).map(|image| ApprovalFile {
        name: image.name.clone(),
        content_type: image.content_type.clone(),
        size: u64::try_from(image.data.len()).unwrap_or(u64::MAX),
        preview: preview(Cursor::new(&image.data)),
    });
    draft
        .attachments
        .iter()
        .map(|file| {
            let (content_type, size, preview) = match file.kept {
                Some(id) => match store.kept_file(id).ok().flatten() {
                    Some((content_type, data)) => {
                        let shown = content_type
                            .starts_with("image/")
                            .then(|| preview(Cursor::new(&data)));
                        (
                            content_type,
                            u64::try_from(data.len()).unwrap_or(u64::MAX),
                            shown.flatten(),
                        )
                    }
                    None => ("missing".to_owned(), 0, None),
                },
                None => {
                    let content_type = mail_mime::content_type(&file.name).to_owned();
                    let shown = content_type.starts_with("image/").then(|| {
                        std::fs::File::open(&file.path)
                            .ok()
                            .and_then(|opened| preview(BufReader::new(opened)))
                    });
                    let size = std::fs::metadata(&file.path).map_or(0, |metadata| metadata.len());
                    (content_type, size, shown.flatten())
                }
            };
            ApprovalFile {
                name: file.name.clone(),
                content_type,
                size,
                preview,
            }
        })
        .chain(inline)
        .collect()
}

/// Who asks, for the card's title: the name the agent gave itself, without format characters.
pub fn asker(send: &AgentSend) -> String {
    let client: String = send
        .client
        .trim()
        .chars()
        .filter(|&c| !is_format_char(c))
        .collect();
    if client.is_empty() {
        "An agent".to_owned()
    } else {
        client
    }
}

/// Under the card's title: the name above is the agent's own word, and how much text follows.
pub fn approval_note(body: &str) -> String {
    format!(
        "Via agent. The name above is what the agent reported about itself, not verified. \
         Nothing goes until you approve it: check every recipient, every attachment and all {} \
         characters of the text.",
        body.chars().count()
    )
}

/// Whether a card scrolled to `offset` (zero or negative) of `max` has shown its last line.
pub fn seen_whole_body(offset: f32, max: f32) -> bool {
    max <= 0.0 || -offset >= max - 1.0
}

/// One line of the activity view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Activity {
    pub at: SystemTime,
    pub client: String,
    pub tool: String,
    /// The call's arguments, and why it failed when it did.
    pub summary: String,
    /// The draft or send the call wrote, and what became of it.
    pub linked: Option<String>,
}

/// The newest [`ACTIVITY_SHOWN`] calls agents made, each with the draft or send it wrote.
pub(crate) fn activity(store: &Store) -> Vec<Activity> {
    store
        .agent_log(ACTIVITY_SHOWN)
        .unwrap_or_default()
        .into_iter()
        .map(|call| Activity {
            linked: linked(store, &call),
            at: call.at,
            client: call.client.unwrap_or_else(|| "agent".to_owned()),
            summary: match call.outcome.as_str() {
                "ok" => call.arguments,
                outcome => format!("{} \u{b7} {outcome}", call.arguments),
            },
            tool: call.tool,
        })
        .collect()
}

fn linked(store: &Store, call: &AgentCall) -> Option<String> {
    if let Some(send) = call.send {
        let state = store.agent_send(send).ok().flatten().map(|send| send.state);
        let subject = call
            .draft
            .and_then(|draft| store.draft(draft).ok().flatten())
            .map_or_default(|draft| {
                format!(
                    " \u{201c}{}\u{201d}",
                    crate::labels::subject(Some(&draft.subject))
                )
            });
        return Some(match state {
            Some(AgentSendState::Pending) => format!("Send{subject} waits for your approval"),
            Some(AgentSendState::Approved) => format!("Send{subject} approved"),
            Some(AgentSendState::Returned) => format!("Send{subject} approved, not sent"),
            Some(AgentSendState::Sent) => format!("Send{subject} sent"),
            Some(AgentSendState::Unconfirmed) => format!("Send{subject} may have gone out"),
            Some(AgentSendState::Expired) => "Send not answered in time".to_owned(),
            Some(AgentSendState::Rejected) | None => "Send rejected".to_owned(),
        });
    }
    let draft = call.draft?;
    let kept = store.draft(draft).ok().flatten();
    let place = match call.uid {
        Some(uid) => format!("in Drafts, UID {}", uid.get()),
        None if kept.as_ref().is_some_and(|kept| kept.encrypt) => "kept on this computer".to_owned(),
        None => "waiting to be saved in Drafts".to_owned(),
    };
    let message_id = call
        .message_id
        .as_deref()
        .map_or_default(|id| format!(" \u{b7} <{id}>"));
    Some(match kept {
        Some(kept) => format!(
            "Draft \u{201c}{}\u{201d} {place}{message_id}",
            crate::labels::subject(Some(&kept.subject))
        ),
        None => format!("Draft sent or discarded{message_id}"),
    })
}

/// The demo send's body, as an agent writes it with format `markdown`: taller than its approval
/// card at [`window_size`](crate::theme::window_size), so Approve waits until it is scrolled to its end.
#[cfg(any(test, feature = "driver"))]
const DEMO_NOTES: &str = "Hi Grace,\n\nHere are the notes from Tuesday's review:\n\n\
    - The release moves to the **14th**.\n\
    - The migration guide needs *one more pass*.\n\
    - Ada writes the release notes.\n\
    - Alan checks the installers.\n\n\
    The full list is on [the wiki](https://wiki.example.org/release).\n\nThanks,";

/// A send an agent asks for, as the driver's `agent-send` command makes one: to grace@ from the
/// first account, written in Markdown, waiting for approval.
#[cfg(any(test, feature = "driver"))]
pub(crate) fn ask_for_demo_send(store: &mut Store) -> Result<u64, String> {
    ask_for_demo_send_quoting(store, "")
}

/// [`ask_for_demo_send`] as a reply that quotes `quoted_html` below.
#[cfg(any(test, feature = "driver"))]
pub(crate) fn ask_for_demo_send_quoting(store: &mut Store, quoted_html: &str) -> Result<u64, String> {
    let account = store
        .accounts()
        .map_err(|error| error.to_string())?
        .into_iter()
        .next()
        .ok_or("there is no account")?;
    let mut draft = LocalDraft {
        to: vec![Address {
            name: None,
            email: "grace@example.org".into(),
        }],
        cc: vec![Address {
            name: None,
            email: "ada@example.org".into(),
        }],
        subject: "Notes from Tuesday".into(),
        text: mail_mime::markdown_to_text(DEMO_NOTES),
        written_html: mail_mime::sanitize_agent_html(&mail_mime::markdown_to_html(DEMO_NOTES)),
        quoted_html: quoted_html.into(),
        ..LocalDraft::new(0, account.id, account.identities.default_identity().address())
    };
    let client = "my-agent";
    let asked = store
        .ask_to_send(&mut draft, client, SystemTime::now())
        .map_err(|error| error.to_string())?
        .map_err(|refused| format!("{refused:?}"))?;
    store
        .log_agent_call(&AgentCall {
            at: SystemTime::now(),
            client: Some(client.into()),
            grant: None,
            tool: "search".into(),
            arguments: r#"{"query":"from:grace review"}"#.into(),
            outcome: "ok".into(),
            account: None,
            draft: None,
            message_id: None,
            send: None,
            uid: None,
        })
        .map_err(|error| error.to_string())?;
    store
        .log_agent_call(&AgentCall {
            at: SystemTime::now(),
            client: Some(client.into()),
            grant: None,
            tool: "send_email".into(),
            arguments:
                r#"{"to":["grace@example.org"],"cc":["ada@example.org"],"subject":"Notes from Tuesday"}"#
                    .into(),
            outcome: "ok".into(),
            account: Some(account.id),
            draft: Some(draft.id),
            message_id: None,
            send: Some(asked),
            uid: None,
        })
        .map_err(|error| error.to_string())?;
    Ok(asked)
}

#[cfg(test)]
mod tests {
    use engine::AccountId;

    use super::*;

    fn store() -> (tempfile::TempDir, Store, AccountId) {
        let directory = tempfile::tempdir().unwrap();
        let profile = crate::Profile::scratch(directory.path());
        let mut store = Store::open(&profile.database, &profile.key).unwrap();
        let account = crate::demo::seed(&mut store, 0).unwrap();
        (directory, store, account)
    }

    fn address(email: &str) -> Address {
        Address {
            name: None,
            email: email.into(),
        }
    }

    #[test]
    fn a_mapped_away_character_in_the_domain_stays_visible() {
        let shown = shown_address(&address("bob@\u{ff45}xample.com"));
        assert!(
            shown.starts_with("bob @ xn--") && shown.ends_with(".com"),
            "{shown}"
        );
        assert_ne!(shown, "bob @ example.com");
        assert_eq!(
            shown_address(&address("jose@b\u{fc}cher.example")),
            "jose @ xn--bcher-kva.example"
        );
    }

    #[test]
    fn the_approval_card_shows_the_whole_message() {
        let draft = LocalDraft {
            to: vec![address("grace@example.org")],
            cc: vec![address("ada@example.org")],
            bcc: vec![address("bea@example.org")],
            subject: "Notes".into(),
            text: "Here they are.".into(),
            quoted: "\n\nGrace wrote:\n> Notes?".into(),
            ..LocalDraft::new(1, AccountId(1), address("demo1@example.org"))
        };
        let identities = Identities::new(engine::Identity {
            name: None,
            email: "demo1@example.org".into(),
            reply_to: None,
            signature: "Ada".into(),
        });
        assert_eq!(
            (approval_fields(&draft), approval_body(&draft, &identities)),
            (
                vec![
                    ("From", "demo1@example.org".to_owned()),
                    ("To", "grace@example.org".to_owned()),
                    ("Cc", "ada@example.org".to_owned()),
                    ("Bcc", "bea@example.org".to_owned()),
                    ("Subject", "Notes".to_owned()),
                ],
                "Here they are.\n-- \nAda\n\nGrace wrote:\n> Notes?".to_owned()
            )
        );
    }

    #[test]
    fn the_approval_card_renders_the_html_as_sent() {
        let (_directory, mut store, account) = store();
        let send = ask_for_demo_send(&mut store).unwrap();
        let (_, draft) = store.pending_agent_send().unwrap().unwrap();
        let identities = store.accounts().unwrap()[0].identities.clone();
        let sent = mail_mime::parse(&build_message(&Draft::from_local(
            &draft,
            &identities,
            Vec::new(),
        )));
        let sent_html = mail_mime::sanitize_html(sent.html.as_deref().unwrap_or_default(), &sent.attachments);
        let preview = approval_preview(send, &draft, &identities);
        let shown = match &preview.body {
            Body::Html { html, .. } => Some(html.html.clone()),
            _ => None,
        };
        assert_eq!(
            (
                draft.account,
                preview.message,
                shown
                    .as_deref()
                    .map(|html| html.contains("<strong>14th</strong>")),
                shown,
            ),
            (account, MessageId(send), Some(true), Some(sent_html.html))
        );
    }

    #[test]
    fn the_approval_card_renders_the_html_as_sent_with_every_element_painted() {
        let agent_html = "<h1>One</h1><h2>Two</h2><h3>Three</h3><h4>Four</h4><h5>Five</h5><h6>Six</h6>\
            <p>Para<br>Break</p><hr><div>Block <span>Inline</span></div>\
            <ul><li>Bullet</li></ul><ol start=\"3\"><li>Numbered</li></ol>\
            <table><caption>Caption</caption><thead><tr><th>Header</th></tr></thead>\
            <tbody><tr><td colspan=\"0\">Cell</td></tr></tbody><tfoot><tr><td>Footer</td></tr></tfoot></table>\
            <p><a href=\"https://example.org/\">Link</a> <b>Bold</b> <strong>Strong</strong> <i>Italic</i> \
            <em>Stressed</em> <u>Underlined</u> <s>Struck</s> <code>Code</code></p>\
            <pre>Verbatim</pre><blockquote>Quoted</blockquote><img src=\"cid:none@x\" alt=\"Missing\">";
        let words = [
            "One",
            "Two",
            "Three",
            "Four",
            "Five",
            "Six",
            "Para",
            "Break",
            "Block",
            "Inline",
            "Bullet",
            "Numbered",
            "Caption",
            "Header",
            "Cell",
            "Footer",
            "Link",
            "https://example.org/",
            "Bold",
            "Strong",
            "Italic",
            "Stressed",
            "Underlined",
            "Struck",
            "Code",
            "Verbatim",
            "Quoted",
            "Missing",
        ];
        let (_directory, store, account) = store();
        let draft = LocalDraft {
            written_html: mail_mime::sanitize_agent_html(agent_html),
            ..LocalDraft::new(1, account, address("demo1@example.org"))
        };
        let preview = approval_preview(1, &draft, &store.accounts().unwrap()[0].identities);
        let Body::Html { html, .. } = &preview.body else {
            panic!("the preview has no HTML");
        };
        let (page, document) = mail_render::open(
            html,
            &[],
            600.,
            1.,
            mail_render::Remote::Blocked,
            &mail_render::Session::default(),
        )
        .unwrap()
        .unwrap();
        let found = words.map(|word| (word, document.find(word, 0).unwrap().0.map(|found| found.rect)));
        document.find("nowhere in the message", 0).unwrap();
        let tiles: Vec<_> = (0..page.tiles())
            .map(|index| document.paint(index).unwrap().unwrap())
            .collect();
        let inside = |at: u16, start: f32, length: f32| (start..start + length).contains(&f32::from(at));
        let inked = |rect: mail_render::Rect| {
            let rows = tiles
                .iter()
                .flat_map(|tile| tile.rgba.as_chunks::<{ 600 * 4 }>().0);
            (0u16..)
                .zip(rows)
                .filter(|&(y, _)| inside(y, rect.y, rect.height))
                .flat_map(|(_, row)| (0u16..).zip(row.as_chunks::<4>().0))
                .any(|(x, pixel)| inside(x, rect.x, rect.width) && pixel[1] < 160)
        };
        let unpainted: Vec<&str> = found
            .into_iter()
            .filter(|(_, rect)| !rect.is_some_and(&inked))
            .map(|(word, _)| word)
            .collect();
        assert_eq!(unpainted, Vec::<&str>::new());
    }

    #[test]
    fn the_approval_card_paints_the_text_of_every_tag_an_agent_may_use() {
        let unpainted: Vec<&str> = mail_mime::AGENT_HTML_TAGS
            .iter()
            .copied()
            .filter(|tag| !["br", "hr"].contains(tag))
            .filter(|&tag| {
                let agent_html = match tag {
                    "img" => "<img alt=\"Word\">".to_owned(),
                    "table" | "tr" => "<table><tr><td>Word</td></tr></table>".to_owned(),
                    "thead" | "tbody" | "tfoot" => {
                        format!("<table><{tag}><tr><td>Word</td></tr></{tag}></table>")
                    }
                    "th" | "td" => format!("<table><tr><{tag}>Word</{tag}></tr></table>"),
                    "caption" => "<table><caption>Word</caption><tr><td></td></tr></table>".to_owned(),
                    _ => format!("<{tag}>Word</{tag}>"),
                };
                let sent = mail_mime::sanitize_agent_html(&agent_html);
                assert!(
                    tag == "img" || sent.contains(&format!("<{tag}>")),
                    "{tag}: {sent}"
                );
                let (_, document) = mail_render::open(
                    &mail_mime::sanitize_html(&sent, &[]),
                    &[],
                    600.,
                    1.,
                    mail_render::Remote::Blocked,
                    &mail_render::Session::default(),
                )
                .unwrap()
                .unwrap();
                let laid_out = document.find("Word", 0).unwrap().0.is_some();
                document.find("nowhere in the message", 0).unwrap();
                let tile = document.paint(0).unwrap().unwrap();
                let inked = tile.rgba.as_chunks::<4>().0.iter().any(|pixel| pixel[1] < 160);
                !(laid_out && inked)
            })
            .collect();
        assert_eq!(unpainted, Vec::<&str>::new());
    }

    #[test]
    fn the_approval_card_lists_the_text_of_each_image() {
        let fields = |plain| {
            let draft = LocalDraft {
                written_html:
                    r#"<img src="cid:a" alt="Q3 &amp; Q4"><img src="cid:b"><img src="cid:a" alt="Again">"#
                        .into(),
                plain,
                ..LocalDraft::new(1, AccountId(1), address("demo1@example.org"))
            };
            let mut fields = approval_fields(&draft);
            fields.retain(|(label, _)| *label == "Image text");
            fields
        };
        assert_eq!(
            (fields(false), fields(true)),
            (
                vec![
                    ("Image text", "Q3 & Q4".to_owned()),
                    ("Image text", "Again".to_owned())
                ],
                Vec::new()
            )
        );
    }

    #[test]
    fn the_approval_card_shows_the_plain_text_part_one_tab_away() {
        let (_directory, mut store, _) = store();
        ask_for_demo_send(&mut store).unwrap();
        let (_, draft) = store.pending_agent_send().unwrap().unwrap();
        let identities = store.accounts().unwrap()[0].identities.clone();
        let sent = mail_mime::parse(&build_message(&Draft::from_local(
            &draft,
            &identities,
            Vec::new(),
        )));
        let sent_text = sent.text.unwrap_or_default().replace("\r\n", "\n");
        let body = approval_body(&draft, &identities);
        assert_eq!(
            (
                sent_text.starts_with(&body),
                body.contains("- The release moves to the 14th."),
                body.contains("the wiki <https://wiki.example.org/release>"),
            ),
            (true, true, true)
        );
    }

    #[test]
    fn the_approval_card_lists_every_attachment() {
        use base64::Engine as _;
        let (_directory, mut store, account) = store();
        let png = base64::engine::general_purpose::STANDARD
            .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==")
            .unwrap();
        let kept = |store: &mut Store, name: &str, content_type: &str, data: &[u8]| engine::AttachedFile {
            path: String::new(),
            name: name.into(),
            size: 1,
            kept: Some(store.keep_file(content_type, data).unwrap()),
        };
        let draft = LocalDraft {
            attachments: vec![
                kept(&mut store, "dot.png", "image/png", &png),
                kept(&mut store, "notes.pdf", "application/pdf", b"%PDF-1.7"),
            ],
            ..LocalDraft::new(1, account, address("demo1@example.org"))
        };
        let listed: Vec<(String, String, u64, bool)> = approval_files(&store, &draft)
            .into_iter()
            .map(|file| (file.name, file.content_type, file.size, file.preview.is_some()))
            .collect();
        assert_eq!(
            listed,
            [
                (
                    "dot.png".into(),
                    "image/png".into(),
                    u64::try_from(png.len()).unwrap(),
                    true
                ),
                ("notes.pdf".into(), "application/pdf".into(), 8, false),
            ]
        );
    }

    #[test]
    fn the_approval_card_lists_an_inline_image_the_html_draws_at_no_size() {
        use base64::Engine as _;
        let (_directory, store, account) = store();
        let png = base64::engine::general_purpose::STANDARD
            .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==")
            .unwrap();
        let image = |content_id: &str, name: &str| engine::InlineImage {
            content_id: content_id.into(),
            name: name.into(),
            content_type: "image/png".into(),
            data: png.clone().into(),
        };
        let draft = LocalDraft {
            text: "Hi".into(),
            written_html: r#"<p>Hi</p><img src="cid:x" width="0" height="0">"#.into(),
            quoted_html: r#"<blockquote><img src="cid:q"></blockquote>"#.into(),
            inline: vec![
                image("x", "hidden.png"),
                image("y", "unused.png"),
                image("q", "quoted.png"),
            ],
            ..LocalDraft::new(1, account, address("demo1@example.org"))
        };
        let listed: Vec<(String, String, u64, bool)> = approval_files(&store, &draft)
            .into_iter()
            .map(|file| (file.name, file.content_type, file.size, file.preview.is_some()))
            .collect();
        assert_eq!(
            listed,
            ["hidden.png", "quoted.png"].map(|name| (
                name.into(),
                "image/png".into(),
                u64::try_from(png.len()).unwrap(),
                true
            ))
        );
    }

    #[test]
    fn a_draft_to_be_encrypted_is_logged_as_kept_on_this_computer() {
        let (_directory, mut store, account) = store();
        let mut draft = LocalDraft {
            subject: "Lunch?".into(),
            encrypt: true,
            ..LocalDraft::new(0, account, address("demo1@example.org"))
        };
        store
            .put_agent_draft(&mut draft, "claude-code", "m1@example.org")
            .unwrap();
        store
            .log_agent_call(&AgentCall {
                at: SystemTime::now(),
                client: Some("claude-code".into()),
                grant: None,
                tool: "create_draft".into(),
                arguments: "{}".into(),
                outcome: "ok".into(),
                account: Some(account),
                draft: Some(draft.id),
                message_id: None,
                send: None,
                uid: None,
            })
            .unwrap();
        let linked: Vec<_> = activity(&store).into_iter().map(|line| line.linked).collect();
        assert_eq!(
            linked,
            [Some(
                "Draft \u{201c}Lunch?\u{201d} kept on this computer".to_owned()
            )]
        );
    }

    #[test]
    fn the_activity_view_lists_every_call_with_its_draft_or_send() {
        let (_directory, mut store, account) = store();
        ask_for_demo_send(&mut store).unwrap();
        let mut draft = LocalDraft {
            subject: "Lunch?".into(),
            ..LocalDraft::new(0, account, address("demo1@example.org"))
        };
        store
            .put_agent_draft(&mut draft, "claude-code", "m1@example.org")
            .unwrap();
        let call = |tool: &str, outcome: &str| AgentCall {
            at: SystemTime::now(),
            client: Some("claude-code".into()),
            grant: None,
            tool: tool.into(),
            arguments: "{}".into(),
            outcome: outcome.into(),
            account: Some(account),
            draft: None,
            message_id: None,
            send: None,
            uid: None,
        };
        let logged = [
            AgentCall {
                draft: Some(draft.id),
                message_id: Some("m1@example.org".into()),
                ..call("create_draft", "ok")
            },
            call("read_message", "There is no message 9."),
        ];
        for entry in &logged {
            store.log_agent_call(entry).unwrap();
        }
        let shown: Vec<(String, String, Option<String>)> = activity(&store)
            .into_iter()
            .map(|line| (line.tool, line.summary, line.linked))
            .collect();
        assert_eq!(
            shown,
            [
                (
                    "read_message".into(),
                    "{} \u{b7} There is no message 9.".into(),
                    None
                ),
                (
                    "create_draft".into(),
                    "{}".into(),
                    Some(
                        "Draft \u{201c}Lunch?\u{201d} waiting to be saved in Drafts \u{b7} <m1@example.org>"
                            .into()
                    )
                ),
                (
                    "send_email".into(),
                    r#"{"to":["grace@example.org"],"cc":["ada@example.org"],"subject":"Notes from Tuesday"}"#
                        .into(),
                    Some("Send \u{201c}Notes from Tuesday\u{201d} waits for your approval".into())
                ),
                ("search".into(), r#"{"query":"from:grace review"}"#.into(), None),
            ]
        );
    }
}
