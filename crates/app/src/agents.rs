//! What agents may do and do over MCP, as the app shows it (ADR-0006, SPEC §3.7): the settings in
//! words, the approval card of a send an agent asked for, and the activity log with each call's
//! draft or send.

use std::io::{BufReader, Cursor};
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;
use std::time::SystemTime;

use engine::{
    AccountId, Address, AgentAccess, AgentTool, Agents, Identities, InlineImage, LocalDraft, MailKey,
    Mailbox, MailboxId, MessageId, Uid, one_line,
};
use gpui_kit::{RenderImage, SharedString};
use mail_mime::{Draft, build_message, display_address, image_texts, shown_address, shown_images};
use mail_store::{AgentCall, AgentSend, AgentSendState, Store};

use crate::attachments::preview;
use crate::format;
use crate::reader::{Body, OpenMessage};
use crate::texts::paragraph;
use crate::update::Install;

/// How many logged calls `Lately` shows.
pub(crate) const LATELY: usize = 3;
/// How many logged calls `Show everything` lists at a time.
pub(crate) const LOG_PAGE: usize = 50;
/// The longest a name an agent gave itself is shown.
const NAME_SHOWN: usize = 40;
/// The longest a subject or a call's arguments are shown.
const LINE_SHOWN: usize = 300;

/// A sentence, and the parts of it that stand out.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Sentence {
    pub text: String,
    pub strong: Vec<Range<usize>>,
}

impl Sentence {
    /// `marked` with what is between `**` standing out.
    fn new(marked: &str) -> Self {
        let mut sentence = Self::default();
        for (at, part) in marked.split("**").enumerate() {
            let start = sentence.text.len();
            sentence.text.push_str(part);
            if at % 2 == 1 {
                sentence.strong.push(start..sentence.text.len());
            }
        }
        sentence
    }
}

/// What agents can do now with `accounts`, all there are, from the settings the MCP server follows.
/// What only one account allows counts as well: [`account_words`] says which.
pub(crate) fn what_agents_can_do(agents: &Agents, accounts: &[AccountId]) -> Sentence {
    if !agents.enabled {
        return Sentence::new(&text!("agents.now.off"));
    }
    let seen = accounts.iter().filter(|&&id| agents.sees_account(id)).count();
    let read = match (seen, accounts.len()) {
        (0, _) => return Sentence::new(&text!("agents.now.no_account")),
        (1, 1) => text!("agents.can.read_your_account"),
        (2, 2) => text!("agents.can.read_both"),
        (seen, all) if seen == all => plural!("agents.can.read_all", all),
        (seen, all) => plural!("agents.can.read_some", all, seen = format::number(seen)),
    };
    let any = |allowed: &dyn Fn(AccountId) -> bool| accounts.iter().any(|&id| allowed(id));
    let changes = AgentTool::ALL
        .iter()
        .filter(|&&tool| any(&|id| agents.allows_tool(id, tool)))
        .count();
    let drafts = any(&|id| agents.allows(id, AgentAccess::Draft));
    let people = agents.recipients.len();
    let asks = any(&|id| agents.allows(id, AgentAccess::Send));
    let mut can = vec![read];
    if any(&|id| agents.decrypts(id)) {
        can.push(text!("agents.can.decrypt"));
    }
    if changes > 0 {
        can.push(plural!("agents.can.change", changes));
    }
    if drafts {
        can.push(match (people, agents.executable_attachments, asks) {
            (0, ..) => text!("agents.can.write_to_nobody"),
            (_, false, false) => plural!("agents.can.draft_to", people),
            (_, true, false) => plural!("agents.can.draft_attach", people),
            (_, false, true) => plural!("agents.can.draft_ask", people),
            (_, true, true) => plural!("agents.can.draft_attach_ask", people),
        });
    }
    can.push(text!("agents.now.nothing_sent"));
    Sentence::new(&paragraph(&can))
}

/// What agents may do with `account` in a few words, its folders in `shown` among them; while
/// agents are off, what they may once they are on again.
pub(crate) fn account_words(agents: &Agents, account: AccountId, shown: &[String]) -> String {
    let access = agents.access(account);
    let mut words = vec![level_name(agents, account, access)];
    if access > AgentAccess::Nothing {
        let changes = changes(agents, account);
        words.extend((changes > 0).then(|| plural!("agents.kinds_of_change", changes)));
        words.extend(
            agents
                .decrypt_accounts
                .contains(&account)
                .then(|| text!("agents.encrypted_mail")),
        );
        words.extend(shown.iter().map(SharedString::from));
    }
    let words = listed(words).unwrap_or_default();
    match agents.enabled || access == AgentAccess::Nothing {
        true => words.into(),
        false => text!("agents.paused", words = words).into(),
    }
}

pub(crate) fn level_name(agents: &Agents, account: AccountId, level: AgentAccess) -> SharedString {
    match level {
        AgentAccess::Nothing => text!("agents.level.nothing"),
        AgentAccess::Read if changes(agents, account) > 0 => text!("agents.level.read"),
        AgentAccess::Read => text!("agents.level.read_only"),
        AgentAccess::Draft => text!("agents.level.draft"),
        AgentAccess::Send => text!("agents.level.send"),
    }
}

/// What choosing `level` for `account` means, and that it takes back the changes allowed there.
pub(crate) fn level_line(
    agents: &Agents,
    account: AccountId,
    level: AgentAccess,
    shown: &[String],
) -> String {
    let line = match level {
        AgentAccess::Nothing => text!("agents.level.nothing_line"),
        AgentAccess::Read if shown.is_empty() => text!("agents.level.read_line"),
        AgentAccess::Read => text!("agents.level.read_too_line", folders = in_a_row(shown)),
        AgentAccess::Draft => text!("agents.level.draft_line"),
        AgentAccess::Send => text!("agents.level.send_line"),
    };
    let takes_back = level < AgentAccess::Draft && level < agents.access(account);
    match takes_back && changes(agents, account) > 0 {
        true => paragraph(&[line, text!("agents.level.takes_back")]),
        false => line.into(),
    }
}

/// What agents could do as well if an account went from the level `from` up to `to`.
pub(crate) fn widening(agents: &Agents, from: AgentAccess, to: AgentAccess) -> String {
    let people = agents.recipients.len();
    let adds = |level| from < level && level <= to;
    let attaches = agents.executable_attachments;
    let mut can = Vec::new();
    if adds(AgentAccess::Read) {
        can.push(text!("agents.will.read"));
    }
    can.extend(
        match (adds(AgentAccess::Draft), adds(AgentAccess::Send), people) {
            (false, false, _) => None,
            (true, false, 0) => Some(text!("agents.will.draft")),
            (true, true, 0) => Some(text!("agents.will.draft_ask")),
            (false, true, 0) => Some(text!("agents.will.ask")),
            (false, true, _) => Some(plural!("agents.will.ask_to", people)),
            (true, false, _) if attaches => Some(plural!("agents.will.draft_attach", people)),
            (true, true, _) if attaches => Some(plural!("agents.will.draft_attach_ask", people)),
            (true, false, _) => Some(plural!("agents.will.draft_to", people)),
            (true, true, _) => Some(plural!("agents.will.draft_ask_to", people)),
        },
    );
    if to >= AgentAccess::Draft && people == 0 {
        can.push(text!("agents.will.write_to_nobody"));
    }
    paragraph(&can)
}

/// Whether agents see `mailbox` only once the user shows it to them.
pub(crate) fn hidden_at_first(mailbox: &Mailbox) -> bool {
    !Agents::default().shows_mailbox(AccountId(0), &mailbox.name, mailbox.purpose())
}

/// What Settings calls `mailbox`.
pub(crate) fn folder_label(mailbox: &Mailbox) -> String {
    let role = mailbox.role.map(crate::inbox::role_name);
    role.map_or_else(|| mailbox.name.clone(), String::from)
}

/// `items` as the language lists them: "a, b and c".
pub(crate) fn in_a_row(items: &[impl AsRef<str>]) -> String {
    let Some((last, rest)) = items.split_last() else {
        return String::new();
    };
    let last = last.as_ref();
    let rest = rest
        .iter()
        .map(|item| SharedString::from(item.as_ref().to_owned()));
    listed(rest).map_or_else(
        || last.to_owned(),
        |list| text!("list.last", list = list, item = last).into(),
    )
}

/// `items` one after another: "a, b, c".
pub(crate) fn listed(items: impl IntoIterator<Item = SharedString>) -> Option<SharedString> {
    let mut items = items.into_iter();
    let first = items.next()?;
    Some(items.fold(first, |list, item| text!("list.next", list = list, item = item)))
}

/// How many kinds of change the user allowed in `account`.
fn changes(agents: &Agents, account: AccountId) -> usize {
    agents.tools.iter().filter(|tool| tool.account == account).count()
}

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
        invitation: None,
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
        format!("{} \u{b7} {}", self.content_type, format::size(self.size))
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

/// `text`, which an agent wrote, as one line of at most `max` characters of plain text.
fn plain_line(text: &str, max: usize) -> String {
    let line = one_line(text);
    match line.chars().count() > max {
        true => format!("{}\u{2026}", line.chars().take(max - 1).collect::<String>()),
        false => line,
    }
}

/// Who asks, for the card's title and the strip in Settings: the name the agent gave itself.
pub fn asker(send: &AgentSend) -> String {
    let client = plain_line(&send.client, NAME_SHOWN);
    if client.is_empty() {
        text!("agents.an_agent").into()
    } else {
        client
    }
}

/// What the strip in Settings says of the send `send` of `draft`, one of `waiting`.
pub(crate) fn waiting_words(send: &AgentSend, draft: &LocalDraft, waiting: usize) -> String {
    let mut recipients = draft.to.iter().chain(&draft.cc).chain(&draft.bcc);
    let first = recipients
        .next()
        .map(|first| plain_line(&shown_address(first), LINE_SHOWN));
    let agent = asker(send);
    let words = match (first, recipients.count()) {
        (None, _) => text!("agents.waiting.nobody", agent = agent),
        (Some(to), 0) => text!("agents.waiting.to", agent = agent, to = to),
        (Some(to), others) => plural!("agents.waiting.to_and", others, agent = agent, to = to),
    };
    match waiting {
        0 | 1 => words.into(),
        waiting => format!("{words} \u{b7} {}", plural!("agents.waiting.count", waiting)),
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

/// Some calls of the log, newest first, and where the ones older than them start, if there are any.
pub(crate) type ActivityPage = (Vec<Activity>, Option<u64>);

/// The newest `limit` calls agents made before the one numbered `before`, or of all, each with
/// the draft or send it wrote.
pub(crate) fn activity(store: &Store, before: Option<u64>, limit: usize) -> Result<ActivityPage, String> {
    let mut calls = store
        .agent_log_before(before, limit + 1)
        .map_err(|error| error.to_string())?;
    let more = calls.len() > limit;
    calls.truncate(limit);
    let older = calls.last().filter(|_| more).map(|&(id, _)| id);
    let lines = calls
        .into_iter()
        .map(|(_, call)| Activity {
            linked: linked(store, &call),
            at: call.at,
            client: plain_line(
                call.client.as_deref().unwrap_or(&text!("agents.log.agent")),
                NAME_SHOWN,
            ),
            summary: plain_line(
                &match call.outcome.as_str() {
                    "ok" => call.arguments,
                    outcome => format!("{} \u{b7} {outcome}", call.arguments),
                },
                LINE_SHOWN,
            ),
            tool: plain_line(&call.tool, NAME_SHOWN),
        })
        .collect();
    Ok((lines, older))
}

/// The program an agent starts to reach Merle installed as `install`, with its own at `exe`:
/// none for an AppImage, whose `merle-mcp` is only there while the AppImage runs.
pub(crate) fn connect_command(install: Install, exe: &Path) -> Option<String> {
    let path = match install {
        Install::AppImage => return None,
        // The .deb puts it on the PATH.
        Install::Deb => return Some("merle-mcp".to_owned()),
        Install::App | Install::Nsis | Install::Unpackaged => {
            let windows = exe
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"));
            exe.with_file_name(if windows { "merle-mcp.exe" } else { "merle-mcp" })
        }
    };
    Some(path.display().to_string())
}

/// `command` as a terminal takes it, where that isn't the path as it is.
pub(crate) fn in_a_shell(command: &str) -> Option<String> {
    let plain = |c: char| c.is_alphanumeric() || "/._-+:".contains(c);
    if command.chars().all(plain) {
        return None;
    }
    // A Windows path can't hold a double quote; anywhere else only single quotes keep all of it.
    Some(match command.ends_with(".exe") {
        true => format!("\"{command}\""),
        false => format!("'{}'", command.replace('\'', r"'\''")),
    })
}

/// `command` as a JSON file writes it, where it has to be escaped there.
pub(crate) fn in_json(command: &str) -> Option<String> {
    let json = serde_json::Value::from(command).to_string();
    (json != format!("\"{command}\"")).then_some(json)
}

fn linked(store: &Store, call: &AgentCall) -> Option<String> {
    let kept = call.draft.and_then(|draft| store.draft(draft).ok().flatten());
    let subject = kept
        .as_ref()
        .map(|kept| plain_line(&crate::labels::subject(Some(&kept.subject)), LINE_SHOWN));
    if let Some(send) = call.send {
        let state = store.agent_send(send).ok().flatten().map(|send| send.state);
        return Some(send_line(state, subject).into());
    }
    call.draft?;
    let encrypted = kept.is_some_and(|kept| kept.encrypt);
    let line = match (subject, call.uid) {
        (None, _) => text!("agents.log.draft_gone"),
        (Some(subject), Some(uid)) => text!("agents.log.draft_saved", subject = subject, uid = uid.get()),
        (Some(subject), None) if encrypted => text!("agents.log.draft_kept_here", subject = subject),
        (Some(subject), None) => text!("agents.log.draft_waits", subject = subject),
    };
    Some(match &call.message_id {
        Some(id) => format!("{line} \u{b7} <{id}>"),
        None => line.into(),
    })
}

/// What became of a send, with the `subject` of its draft while that is kept.
fn send_line(state: Option<AgentSendState>, subject: Option<String>) -> SharedString {
    use AgentSendState::{Approved, Expired, Pending, Rejected, Returned, Sent, Unconfirmed};
    match (state, subject) {
        (Some(Pending), Some(subject)) => text!("agents.log.send_waits_named", subject = subject),
        (Some(Pending), None) => text!("agents.log.send_waits"),
        (Some(Approved), Some(subject)) => text!("agents.log.send_approved_named", subject = subject),
        (Some(Approved), None) => text!("agents.log.send_approved"),
        (Some(Returned), Some(subject)) => text!("agents.log.send_returned_named", subject = subject),
        (Some(Returned), None) => text!("agents.log.send_returned"),
        (Some(Sent), Some(subject)) => text!("agents.log.send_sent_named", subject = subject),
        (Some(Sent), None) => text!("agents.log.send_sent"),
        (Some(Unconfirmed), Some(subject)) => text!("agents.log.send_unconfirmed_named", subject = subject),
        (Some(Unconfirmed), None) => text!("agents.log.send_unconfirmed"),
        (Some(Expired), _) => text!("agents.log.send_expired"),
        (Some(Rejected) | None, _) => text!("agents.log.send_rejected"),
    }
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
    use engine::MailboxRole;

    use super::*;
    use crate::texts::tests::{in_the_test_language, is_put_together};

    const ADA: AccountId = AccountId(1);
    const STUDIO: AccountId = AccountId(2);
    const CHOIR: AccountId = AccountId(3);

    /// Agents on, with these levels, and `people` they may write to.
    fn agents(levels: &[(AccountId, AgentAccess)], people: usize) -> Agents {
        let mut agents = Agents {
            enabled: true,
            ..Agents::default()
        };
        for &(account, level) in levels {
            agents.set_access(account, level);
        }
        for person in 0..people {
            agents.allow_recipient(&format!("person{person}@example.org"), true);
        }
        agents
    }

    #[test]
    fn the_sentence_says_what_agents_can_do_now() {
        use AgentAccess::{Draft, Read, Send};
        let (one, both, three) = (&[ADA][..], &[ADA, STUDIO][..], &[ADA, STUDIO, CHOIR][..]);
        let changed = |mut agents: Agents, change: &dyn Fn(&mut Agents)| {
            change(&mut agents);
            agents
        };
        let off = changed(agents(&[(ADA, Send)], 4), &|agents| agents.enabled = false);
        let extras = changed(agents(&[(ADA, Send), (STUDIO, Read)], 1), &|agents| {
            agents.allow_decryption(STUDIO, true);
            agents.allow_tool(ADA, AgentTool::Flag, true);
            agents.allow_tool(STUDIO, AgentTool::Flag, true);
            agents.allow_tool(STUDIO, AgentTool::Trash, true);
            agents.executable_attachments = true;
        });
        for (agents, accounts, said) in [
            (off, one, "Agents can't see your mail."),
            (agents(&[], 4), both, "Agents can't see any of your accounts."),
            (agents(&[], 0), &[][..], "Agents can't see any of your accounts."),
            (
                agents(&[(ADA, Read)], 4),
                one,
                "Agents can read **your account**. **Nothing is sent without you.**",
            ),
            (
                agents(&[(ADA, Draft), (STUDIO, Read)], 4),
                both,
                "Agents can read **both accounts**. They can write drafts to **4 people**. \
                 **Nothing is sent without you.**",
            ),
            (
                agents(&[(ADA, Send), (CHOIR, Read)], 1),
                three,
                "Agents can read **2 of 3 accounts**. They can write drafts to **1 person** and ask you to send. \
                 **Nothing is sent without you.**",
            ),
            (
                agents(&[(ADA, Send), (STUDIO, Draft), (CHOIR, Read)], 0),
                three,
                "Agents can read **all 3 accounts**. They can't write to anyone until you add people below. \
                 **Nothing is sent without you.**",
            ),
            (
                extras,
                both,
                "Agents can read **both accounts**. They can open encrypted mail. They can make **2 kinds of \
                 change**. They can write drafts to **1 person**, attach programs or scripts and ask you to send. \
                 **Nothing is sent without you.**",
            ),
        ] {
            assert_eq!(what_agents_can_do(&agents, accounts), Sentence::new(said));
        }
    }

    #[test]
    fn no_sentence_on_agents_is_put_together() {
        use AgentAccess::{Draft, Nothing, Read, Send};
        in_the_test_language();
        for (people, attaches) in [(0, false), (1, false), (5, false), (5, true)] {
            for level in [Read, Draft, Send] {
                let mut agents = agents(&[(ADA, level)], people);
                agents.executable_attachments = attaches;
                let widened = [Nothing, Read, Draft].into_iter().filter(|&from| from < level);
                let widened = widened.map(|from| widening(&agents, from, level));
                for shown in widened.chain([what_agents_can_do(&agents, &[ADA]).text]) {
                    assert!(!is_put_together(&shown), "{shown}");
                }
            }
        }
    }

    #[test]
    fn the_strong_parts_of_a_sentence_are_the_words_between_the_marks() {
        let sentence = Sentence::new("Read **both accounts**. **Nothing.**");
        let strong: Vec<_> = sentence
            .strong
            .iter()
            .map(|part| &sentence.text[part.clone()])
            .collect();
        assert_eq!(
            (sentence.text.as_str(), strong),
            ("Read both accounts. Nothing.", vec!["both accounts", "Nothing."])
        );
    }

    #[test]
    fn nothing_agents_can_do_goes_unsaid() {
        let folder = |name: &str, role| Mailbox {
            name: name.to_owned(),
            delimiter: None,
            role: Some(role),
            spare_role: None,
            sync: None,
        };
        let folders = [
            folder("INBOX", MailboxRole::Inbox),
            folder("Spam", MailboxRole::Junk),
            folder("Bin", MailboxRole::Trash),
        ];
        type Extra = Box<dyn Fn(&mut Agents)>;
        let mut extras: Vec<Extra> = vec![
            Box::new(|_| {}),
            Box::new(|agents| agents.allow_decryption(ADA, true)),
            Box::new(|agents| agents.show_mailbox(ADA, "Spam", true)),
            Box::new(|agents| agents.show_mailbox(ADA, "Bin", true)),
            Box::new(|agents| agents.executable_attachments = true),
        ];
        extras.extend(
            AgentTool::ALL.iter().map(|&tool| {
                Box::new(move |agents: &mut Agents| agents.allow_tool(ADA, tool, true)) as Box<_>
            }),
        );
        for &level in AgentAccess::ALL {
            for extra in &extras {
                let mut agents = agents(&[(ADA, level)], 2);
                extra(&mut agents);
                let shown: Vec<_> = folders
                    .iter()
                    .filter(|folder| hidden_at_first(folder))
                    .filter(|folder| agents.sees_mailbox(ADA, &folder.name, folder.purpose()))
                    .map(folder_label)
                    .collect();
                let said = format!(
                    "{} {}",
                    what_agents_can_do(&agents, &[ADA]).text,
                    account_words(&agents, ADA, &shown)
                );
                let writes = agents.allows(ADA, AgentAccess::Draft);
                for (can, words) in [
                    (agents.sees_account(ADA), "read your account"),
                    (writes, "write drafts to 2 people"),
                    (agents.allows(ADA, AgentAccess::Send), "ask you to send"),
                    (agents.decrypts(ADA), "encrypted mail"),
                    (agents.sees_mailbox(ADA, "Spam", Some(MailboxRole::Junk)), "Junk"),
                    (agents.sees_mailbox(ADA, "Bin", Some(MailboxRole::Trash)), "Trash"),
                    (
                        AgentTool::ALL.iter().any(|&tool| agents.allows_tool(ADA, tool)),
                        "1 kind of change",
                    ),
                    (writes && agents.executable_attachments, "programs or scripts"),
                ] {
                    assert_eq!(said.contains(words), can, "{level:?}, {words:?}: {said}");
                }
            }
        }
    }

    #[test]
    fn the_strip_says_what_a_higher_level_adds() {
        use AgentAccess::{Draft, Nothing, Read, Send};
        for (from, to, people, said) in [
            (
                Read,
                Send,
                4,
                "Agents will also be able to write drafts to 4 people and ask you to send.",
            ),
            (
                Draft,
                Send,
                1,
                "Agents will also be able to ask you to send to 1 person.",
            ),
            (
                Nothing,
                Read,
                0,
                "Agents will be able to search and read this account.",
            ),
            (
                Nothing,
                Send,
                2,
                "Agents will be able to search and read this account. Agents will also be able to write drafts \
                 to 2 people and ask you to send.",
            ),
            (
                Read,
                Draft,
                0,
                "Agents will also be able to write drafts. Agents can't write to anyone until you add people \
                 below.",
            ),
        ] {
            assert_eq!(widening(&agents(&[], people), from, to), said);
        }
    }

    #[test]
    fn the_strip_names_programs_and_scripts_only_when_drafts_to_someone_are_new() {
        use AgentAccess::{Draft, Read, Send};
        for (from, to, people, said) in [
            (
                Read,
                Draft,
                4,
                "Agents will also be able to write drafts to 4 people and attach programs or scripts.",
            ),
            (
                Read,
                Send,
                1,
                "Agents will also be able to write drafts to 1 person, attach programs or scripts and ask \
                 you to send.",
            ),
            (
                Draft,
                Send,
                4,
                "Agents will also be able to ask you to send to 4 people.",
            ),
            (
                Read,
                Draft,
                0,
                "Agents will also be able to write drafts. Agents can't write to anyone until you add people \
                 below.",
            ),
        ] {
            let mut agents = agents(&[], people);
            agents.executable_attachments = true;
            assert_eq!(widening(&agents, from, to), said);
        }
    }

    #[test]
    fn an_accounts_words_say_what_is_paused_and_what_a_lower_level_takes_back() {
        let mut agents = agents(&[(ADA, AgentAccess::Draft)], 0);
        agents.allow_tool(ADA, AgentTool::Flag, true);
        let on = account_words(&agents, ADA, &[]);
        let lines: Vec<_> = AgentAccess::ALL
            .iter()
            .map(|&level| level_line(&agents, ADA, level, &["Junk".to_owned(), "Trash".to_owned()]))
            .collect();
        agents.enabled = false;
        assert_eq!(
            (
                on.as_str(),
                account_words(&agents, ADA, &[]).as_str(),
                account_words(&agents, STUDIO, &[]).as_str()
            ),
            (
                "Read and draft, 1 kind of change",
                "Paused: Read and draft, 1 kind of change",
                "Nothing"
            )
        );
        assert_eq!(
            lines,
            [
                "Agents don't know this account is here. The changes you allowed go off.",
                "Search and read, Junk and Trash too. The changes you allowed go off.",
                "Also write drafts, only to the people you list below.",
                "Also ask to send. You read and approve each message first.",
            ]
        );
    }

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
    fn the_activity_is_told_in_the_language_in_use() {
        use AgentSendState::{Approved, Expired, Pending, Rejected, Returned, Sent, Unconfirmed};
        let (_directory, mut store, account) = store();
        let mut kept = LocalDraft {
            encrypt: true,
            ..LocalDraft::new(0, account, address("demo1@example.org"))
        };
        store.put_agent_draft(&mut kept, "", "m1@example.org").unwrap();
        let call = |draft: u64, uid: Option<u32>| AgentCall {
            at: SystemTime::now(),
            client: None,
            grant: None,
            tool: "create_draft".into(),
            arguments: "{}".into(),
            outcome: "ok".into(),
            account: Some(account),
            draft: Some(draft),
            message_id: None,
            send: None,
            uid: uid.and_then(Uid::new),
        };
        for logged in [
            call(kept.id, None),
            call(kept.id, Some(7)),
            call(kept.id + 1, None),
        ] {
            store.log_agent_call(&logged).unwrap();
        }
        in_the_test_language();
        let calls = activity(&store, None, LOG_PAGE).unwrap().0.into_iter();
        let calls = calls.flat_map(|line| [Some(line.client), line.linked]);
        let states = [Pending, Approved, Returned, Sent, Unconfirmed, Expired, Rejected];
        let sends = states.into_iter().flat_map(|state| {
            [None, Some("5".to_owned())].map(|subject| Some(send_line(Some(state), subject).into()))
        });
        let shown: Vec<_> = calls.chain(sends).map(Option::unwrap).collect();
        assert_eq!(shown.len(), 3 * 2 + 7 * 2);
        for line in shown {
            let no_subject = text!("message.no_subject");
            assert!(!is_put_together(&line.replace(no_subject.as_str(), "")), "{line}");
        }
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
        let linked: Vec<_> = activity(&store, None, LOG_PAGE)
            .unwrap()
            .0
            .into_iter()
            .map(|line| line.linked)
            .collect();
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
        let shown: Vec<(String, String, Option<String>)> = activity(&store, None, LOG_PAGE)
            .unwrap()
            .0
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

    #[test]
    fn the_command_is_the_one_for_this_install() {
        let at = |install, exe: &str| connect_command(install, Path::new(exe));
        let said = [
            at(Install::AppImage, "/tmp/.mount_Merle/usr/bin/merle"),
            at(Install::Deb, "/usr/bin/merle"),
            at(Install::App, "/Applications/Merle.app/Contents/MacOS/merle"),
            at(Install::Nsis, "C:/Program Files/Merle/merle.exe"),
            at(Install::Unpackaged, "/work/target/debug/merle"),
        ];
        assert_eq!(
            said.each_ref().map(Option::as_deref),
            [
                None,
                Some("merle-mcp"),
                Some("/Applications/Merle.app/Contents/MacOS/merle-mcp"),
                Some("C:/Program Files/Merle/merle-mcp.exe"),
                Some("/work/target/debug/merle-mcp"),
            ]
        );
    }

    #[test]
    fn a_path_is_quoted_for_a_terminal_and_escaped_for_json_only_where_it_must_be() {
        let paths = [
            "merle-mcp",
            "/Users/Ada Byron/merle-mcp",
            "/home/o'neil/$x/merle-mcp",
            r"C:\Users\First Last\Merle\merle-mcp.exe",
        ];
        assert_eq!(
            paths.map(|path| (in_a_shell(path), in_json(path))),
            [
                (None, None),
                (Some("'/Users/Ada Byron/merle-mcp'".to_owned()), None),
                (Some(r"'/home/o'\''neil/$x/merle-mcp'".to_owned()), None),
                (
                    Some(r#""C:\Users\First Last\Merle\merle-mcp.exe""#.to_owned()),
                    Some(r#""C:\\Users\\First Last\\Merle\\merle-mcp.exe""#.to_owned()),
                ),
            ]
        );
    }
}
