//! The compose pane over the reader (docs/DESIGN.md, "Layout"; SPEC §3.6): To, Cc, Bcc and Subject
//! collapsed into one line until focused, the user's text above the quoted original, the
//! attached files, Encrypt and Sign, and the checks before sending. The draft is kept in the store
//! every few seconds and saved to the server's Drafts once typing pauses and when the pane closes.

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use engine::{
    AccountId, Answer, AttachedFile, LARGE_ATTACHMENTS, LocalDraft, MessageId, is_valid_email,
    mentions_attachment,
};
use gpui_kit::assets::IconName;
use gpui_kit::base::Selectable as _;
use gpui_kit::component::attachment::{
    Attachment, AttachmentContent, AttachmentDescription, AttachmentGroup, AttachmentMedia, AttachmentTitle,
};
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::input::{Enter, Escape, Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::{
    Action, App, AppContext as _, Bounds, Context, DragMoveEvent, Entity, EventEmitter, ExternalPaths,
    FocusHandle, Focusable, InteractiveElement as _, IntoElement, KeyBinding, MouseButton, MouseUpEvent,
    ParentElement as _, PathPromptOptions, Pixels, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Task, TestSupportExt as _, Window, actions, div, prelude::FluentBuilder as _,
};

use crate::labels;
use crate::mail::Mail;
use crate::openpgp::KeyStatus;
use crate::recipients::{RecipientEvent, RecipientInput};
use crate::theme::{self, StyledText as _, TextRole};

actions!(
    compose,
    [
        /// Sends the draft, after asking about a missing subject or a forgotten attachment.
        Send,
        /// Asks when to send the draft, then schedules it, after the same questions as Send.
        SendLater,
        /// Closes the compose pane, keeping the draft.
        Close,
        AttachFiles,
        /// Deletes the draft, after asking.
        Discard,
        /// Opens To, Cc, Bcc and Subject for editing.
        EditRecipients,
        /// Turns OpenPGP encryption on or off.
        ToggleEncrypt,
        /// Turns the OpenPGP signature on or off.
        ToggleSign
    ]
);

pub(crate) const KEY_CONTEXT: &str = "Compose";
const SEND_KEY: &str = if cfg!(target_os = "macos") {
    "cmd-enter"
} else {
    "ctrl-enter"
};
const SEND_LATER_KEY: &str = if cfg!(target_os = "macos") {
    "cmd-shift-enter"
} else {
    "ctrl-shift-enter"
};
const ATTACH_KEY: &str = if cfg!(target_os = "macos") {
    "cmd-shift-a"
} else {
    "ctrl-shift-a"
};
const DISCARD_KEY: &str = if cfg!(target_os = "macos") {
    "cmd-shift-d"
} else {
    "ctrl-shift-d"
};
const EDIT_RECIPIENTS_KEY: &str = if cfg!(target_os = "macos") {
    "cmd-shift-t"
} else {
    "ctrl-shift-t"
};
const ENCRYPT_KEY: &str = if cfg!(target_os = "macos") {
    "cmd-shift-e"
} else {
    "ctrl-shift-e"
};
const SIGN_KEY: &str = if cfg!(target_os = "macos") {
    "cmd-shift-s"
} else {
    "ctrl-shift-s"
};
/// How often the draft is kept in the store while it changes.
const AUTOSAVE: Duration = Duration::from_secs(3);
/// After this many autosaves without a change, typing has paused: the draft goes to the server.
const PAUSE: u32 = 3;
/// The quoted message is sent whole; the pane shows its beginning.
const QUOTE_LINES_SHOWN: usize = 200;

pub(crate) fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new(SEND_KEY, Send, Some(KEY_CONTEXT)),
        KeyBinding::new(SEND_LATER_KEY, SendLater, Some(KEY_CONTEXT)),
        KeyBinding::new("escape", Close, Some(KEY_CONTEXT)),
        KeyBinding::new(ATTACH_KEY, AttachFiles, Some(KEY_CONTEXT)),
        KeyBinding::new(DISCARD_KEY, Discard, Some(KEY_CONTEXT)),
        KeyBinding::new(EDIT_RECIPIENTS_KEY, EditRecipients, Some(KEY_CONTEXT)),
        KeyBinding::new(ENCRYPT_KEY, ToggleEncrypt, Some(KEY_CONTEXT)),
        KeyBinding::new(SIGN_KEY, ToggleSign, Some(KEY_CONTEXT)),
    ]);
}

/// The compose pane closed: the draft was sent, kept or discarded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Closed;

/// The draft was handed over to be sent once `window` is over, or at `scheduled`; until then it
/// can be taken back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sent {
    pub draft: u64,
    pub window: Duration,
    pub scheduled: Option<SystemTime>,
}

/// What to ask before sending.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Check {
    NoSubject,
    ForgottenAttachment,
}

/// The questions to ask before sending `draft`, in order, or why it can't be sent.
fn before_sending(draft: &LocalDraft) -> Result<Vec<Check>, String> {
    let recipients = draft.recipients();
    if recipients.is_empty() {
        return Err("Add a recipient to send the message.".into());
    }
    if let Some(wrong) = recipients.iter().find(|address| !is_valid_email(&address.email)) {
        return Err(format!(
            "\u{201c}{}\u{201d} isn't an email address. Correct it to send the message.",
            wrong.email
        ));
    }
    let mut checks = Vec::new();
    if draft.subject.trim().is_empty() {
        checks.push(Check::NoSubject);
    }
    if draft.attachments.is_empty()
        && (mentions_attachment(&draft.subject) || mentions_attachment(&draft.text))
    {
        checks.push(Check::ForgottenAttachment);
    }
    Ok(checks)
}

/// Whether `draft` goes out encrypted and signed unless the user says otherwise: when the
/// auto-encrypt setting is on, every recipient and the sender have a key, and none is in Bcc.
fn protected_by_default(keys: &KeyStatus, draft: &LocalDraft, auto_encrypt: bool) -> bool {
    auto_encrypt
        && keys.encrypts
        && !draft.recipients().is_empty()
        && draft.bcc.is_empty()
        && keys.missing.is_empty()
}

/// The line about encryption under the headers, and whether it stops the draft being sent.
fn key_note(draft: &LocalDraft, keys: &KeyStatus) -> Option<(String, bool)> {
    let missing = keys.missing.join(", ");
    if draft.encrypt && !keys.own {
        return Some((
            format!(
                "No key of yours for {}. Generate or import one in Settings, or turn off Encrypt.",
                draft.from.email
            ),
            true,
        ));
    }
    if draft.encrypt && !keys.encrypts {
        return Some((
            format!(
                "Your key for {} can't encrypt. Import one that can in Settings, or turn off Encrypt.",
                draft.from.email
            ),
            true,
        ));
    }
    if draft.encrypt && !draft.bcc.is_empty() {
        return Some((
            "Bcc recipients can't read encrypted mail. Move them to Cc or turn off Encrypt.".into(),
            true,
        ));
    }
    let unaccepted = keys.unaccepted.join(", ");
    let without_keys: Vec<&str> = keys
        .missing
        .iter()
        .filter(|email| !keys.unaccepted.contains(email))
        .map(String::as_str)
        .collect();
    let lacking = match (without_keys.is_empty(), unaccepted.is_empty()) {
        (_, true) => format!("No key for {missing}."),
        (true, false) => format!("The key found for {unaccepted} isn't accepted yet."),
        (false, false) => format!(
            "No key for {}, and the key found for {unaccepted} isn't accepted yet.",
            without_keys.join(", ")
        ),
    };
    if draft.encrypt && !keys.missing.is_empty() {
        let fix = if unaccepted.is_empty() { "Import" } else { "Accept" };
        return Some((
            format!("{lacking} {fix} it in Settings or turn off Encrypt."),
            true,
        ));
    }
    let some_have_keys = keys.missing.len() < draft.recipients().len();
    (!draft.encrypt && keys.encrypts && !keys.missing.is_empty() && some_have_keys).then(|| {
        if unaccepted.is_empty() {
            (
                format!("Won't be encrypted: there's no key for {missing}."),
                false,
            )
        } else {
            (format!("Won't be encrypted. {lacking}"), false)
        }
    })
}

/// A draft from what the mime crate prepared: a new message, or a reply or forward with its
/// headers and quote.
pub fn local_draft(
    id: u64,
    account: AccountId,
    answers: Option<(MessageId, Answer)>,
    draft: mail_mime::Draft,
) -> LocalDraft {
    LocalDraft {
        id,
        account,
        answers,
        from: draft.from,
        to: draft.to,
        cc: draft.cc,
        bcc: Vec::new(),
        subject: draft.subject,
        text: draft.text,
        quoted: draft.quoted,
        in_reply_to: draft.in_reply_to,
        references: draft.references,
        attachments: Vec::new(),
        sending: false,
        encrypt: false,
        sign: false,
    }
}

/// A file size as people read it.
/// The line under `files` attachments of `total` bytes, and whether it warns that they are too
/// large for many servers.
fn attachments_note(files: usize, total: u64) -> (String, bool) {
    let files = match files {
        1 => "1 file".to_owned(),
        count => format!("{count} files"),
    };
    if total > LARGE_ATTACHMENTS {
        let note = format!(
            "{files}, {} in total. Many mail servers refuse messages over {}.",
            format_size(total),
            format_size(LARGE_ATTACHMENTS)
        );
        (note, true)
    } else {
        (format!("{files}, {}", format_size(total)), false)
    }
}

// Adapted from Aviary's `src/ui/attachments.rs` (`format_size`, Apache-2.0), see
// THIRD_PARTY_NOTICES.md.
pub(crate) fn format_size(size: u64) -> String {
    match size {
        1 => "1 byte".to_owned(),
        0..1_000 => format!("{size} bytes"),
        1_000..1_000_000 => format!("{:.0} KB", size as f64 / 1e3),
        _ => format!("{:.1} MB", size as f64 / 1e6),
    }
}

pub struct Compose {
    mail: Entity<Mail>,
    /// The draft apart from what its fields hold.
    draft: LocalDraft,
    to: Entity<RecipientInput>,
    cc: Entity<RecipientInput>,
    bcc: Entity<RecipientInput>,
    subject: Entity<InputState>,
    body: Entity<TextareaState>,
    /// To, Cc, Bcc and Subject are open for editing rather than summed up in one line.
    expanded: bool,
    /// Changed since it was last kept in the store.
    unkept: bool,
    /// Kept in the store since it was last saved to the server: the autosaves since then.
    unsaved_on_server: Option<u32>,
    /// Files being dragged over the pane, and its bounds.
    dragged_in: Option<(Bounds<Pixels>, Vec<PathBuf>)>,
    /// The keys there are for the sender and the recipients.
    keys: KeyStatus,
    /// The user turned Encrypt or Sign on or off, so recipients no longer decide.
    protection_chosen: bool,
    /// The recipients not to look up online: those the draft opened with, and those added since
    /// whose keys were asked for. Only an address being added is looked up.
    looked_up: HashSet<String>,
    focus_handle: FocusHandle,
    _autosave: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<Closed> for Compose {}
impl EventEmitter<Sent> for Compose {}

impl Focusable for Compose {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Compose {
    /// Opens `draft`. A reply starts in its text with the headers summed up; anything else
    /// starts in To. A draft kept before, or one that starts encrypted, keeps its Encrypt and
    /// Sign; the keys decide them for a new one.
    pub fn new(mail: Entity<Mail>, draft: LocalDraft, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let kept = mail.read(cx).store().draft(draft.id).ok().flatten().is_some();
        let protection_chosen = kept || draft.encrypt;
        let recipients =
            |id: &str, addresses: &[engine::Address], window: &mut Window, cx: &mut Context<Self>| {
                let mail = mail.clone();
                let addresses = addresses.to_vec();
                cx.new(|cx| RecipientInput::new(id, addresses, mail, window, cx))
            };
        let to = recipients("compose-to", &draft.to, window, cx);
        let cc = recipients("compose-cc", &draft.cc, window, cx);
        let bcc = recipients("compose-bcc", &draft.bcc, window, cx);
        let subject = cx.new(|cx| {
            let mut subject = InputState::new(window, cx).placeholder("Subject");
            subject.set_value(draft.subject.clone(), window, cx);
            subject
        });
        let body = cx.new(|cx| {
            let mut body = TextareaState::new(window, cx).placeholder("Write your message");
            body.set_value(draft.text.clone(), window, cx);
            body
        });
        let mut subscriptions = Vec::new();
        for field in [&to, &cc, &bcc] {
            subscriptions.push(
                cx.subscribe_in(
                    field,
                    window,
                    |this, _, event: &RecipientEvent, _, cx| match event {
                        RecipientEvent::Changed => {
                            this.check_keys(cx);
                            this.changed(cx);
                        }
                        RecipientEvent::Focused => this.expand(cx),
                    },
                ),
            );
        }
        subscriptions.push(cx.subscribe_in(
            &subject,
            window,
            |this, _, event: &InputEvent, _, cx| match event {
                InputEvent::Change => this.changed(cx),
                InputEvent::Focus => this.expand(cx),
                InputEvent::PressEnter { .. } | InputEvent::Blur => {}
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &body,
            window,
            |this, _, event: &InputEvent, _, cx| match event {
                InputEvent::Change => this.changed(cx),
                InputEvent::Focus => {
                    this.expanded = false;
                    cx.notify();
                }
                InputEvent::PressEnter { .. } | InputEvent::Blur => {}
            },
        ));
        let autosave = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(AUTOSAVE).await;
                if this.update(cx, Compose::autosave).is_err() {
                    break;
                }
            }
        });
        let answering =
            matches!(draft.answers, Some((_, Answer::Reply | Answer::ReplyAll))) && !draft.to.is_empty();
        let looked_up = draft
            .recipients()
            .into_iter()
            .map(|address| address.email)
            .collect();
        let mut compose = Self {
            mail,
            draft,
            to,
            cc,
            bcc,
            subject,
            body,
            expanded: !answering,
            unkept: false,
            unsaved_on_server: None,
            dragged_in: None,
            keys: KeyStatus::default(),
            protection_chosen,
            looked_up,
            focus_handle: cx.focus_handle(),
            _autosave: autosave,
            _subscriptions: subscriptions,
        };
        compose.check_keys(cx);
        if answering {
            compose.body.update(cx, |body, cx| body.focus(window, cx));
        } else {
            compose.to.update(cx, |to, cx| to.focus(window, cx));
        }
        compose
    }

    /// The draft as its fields stand.
    pub fn draft(&self, cx: &App) -> LocalDraft {
        LocalDraft {
            to: self.to.read(cx).addresses(cx),
            cc: self.cc.read(cx).addresses(cx),
            bcc: self.bcc.read(cx).addresses(cx),
            subject: self.subject.read(cx).value().to_string(),
            text: self.body.read(cx).value().to_string(),
            ..self.draft.clone()
        }
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        self.unkept = true;
        cx.notify();
    }

    /// Looks up the keys for the draft's addresses and, unless the user chose, encrypts and signs
    /// it when they allow. Without a key of the sender's it isn't signed, but a draft to be
    /// encrypted stays so until the user turns Encrypt off, so it never goes out in the clear.
    fn check_keys(&mut self, cx: &mut Context<Self>) {
        let draft = self.draft(cx);
        let recipients = draft.recipients();
        self.keys = self
            .mail
            .update(cx, |mail, _| mail.key_status(&draft.from.email, &recipients));
        let auto_encrypt = self.mail.read(cx).settings().auto_encrypt;
        if !self.protection_chosen {
            let protect = protected_by_default(&self.keys, &draft, auto_encrypt);
            self.draft.encrypt = protect;
            self.draft.sign = protect;
        }
        if !self.keys.own {
            self.draft.sign = false;
        }
        self.find_keys(cx);
    }

    /// Looks up online the keys of the recipients added without one, typed in full rather than
    /// still being typed, then checks the keys again.
    fn find_keys(&mut self, cx: &mut Context<Self>) {
        let added: Vec<String> = [&self.to, &self.cc, &self.bcc]
            .into_iter()
            .flat_map(|field| field.read(cx).finished())
            .map(|address| address.email.clone())
            .filter(|email| self.keys.unknown.contains(email) && !self.looked_up.contains(email))
            .collect();
        if added.is_empty() {
            return;
        }
        self.looked_up.extend(added.iter().cloned());
        let finding = self.mail.update(cx, |mail, cx| mail.find_keys(added, cx));
        cx.spawn(async move |this, cx| {
            if finding.await {
                this.update(cx, |this, cx| {
                    this.check_keys(cx);
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    fn toggle_encrypt(&mut self, cx: &mut Context<Self>) {
        if self.keys.own || self.draft.encrypt {
            self.protection_chosen = true;
            self.draft.encrypt = !self.draft.encrypt;
            self.changed(cx);
        }
    }

    fn toggle_sign(&mut self, cx: &mut Context<Self>) {
        if self.keys.own {
            self.protection_chosen = true;
            self.draft.sign = !self.draft.sign;
            self.changed(cx);
        }
    }

    fn expand(&mut self, cx: &mut Context<Self>) {
        if !self.expanded {
            self.expanded = true;
            cx.notify();
        }
    }

    fn edit_recipients(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.expand(cx);
        self.to.update(cx, |to, cx| to.focus(window, cx));
    }

    fn autosave(&mut self, cx: &mut Context<Self>) {
        if self.unkept {
            self.keep(cx);
        } else if let Some(quiet) = self.unsaved_on_server.as_mut() {
            *quiet += 1;
            if *quiet >= PAUSE {
                self.save_to_server(cx);
            }
        }
    }

    fn keep(&mut self, cx: &mut Context<Self>) {
        let draft = self.draft(cx);
        match self.mail.update(cx, |mail, _| mail.keep_draft(&draft)) {
            Ok(()) => {
                self.unkept = false;
                self.unsaved_on_server = Some(0);
            }
            Err(error) => log::warn!("draft {} wasn't kept: {error}", draft.id),
        }
    }

    fn save_to_server(&mut self, cx: &mut Context<Self>) {
        self.unsaved_on_server = None;
        let draft = self.draft(cx);
        self.mail
            .update(cx, |mail, cx| mail.save_draft_to_server(draft, cx));
    }

    /// Keeps the draft, here and on the server, and closes the pane.
    pub fn close(&mut self, cx: &mut Context<Self>) {
        if self.unkept {
            self.keep(cx);
        }
        if self.unsaved_on_server.is_some() {
            self.save_to_server(cx);
        }
        cx.emit(Closed);
    }

    /// Asks when to send the draft, then sends it then.
    fn send_later(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        crate::later::pick(
            "Send at\u{2026}",
            "Schedule",
            move |at, window, cx| {
                this.update(cx, |this, cx| this.send(&[], Some(at), window, cx))
                    .ok();
            },
            window,
            cx,
        );
    }

    /// Sends the draft, at `at` if given, once the questions not in `confirmed` are answered.
    fn send(
        &mut self,
        confirmed: &[Check],
        at: Option<SystemTime>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let draft = self.draft(cx);
        let checks = match before_sending(&draft) {
            Ok(checks) => checks,
            Err(problem) => {
                window.push_notification(problem, cx);
                self.edit_recipients(window, cx);
                return;
            }
        };
        if let Some((problem, true)) = key_note(&draft, &self.keys) {
            window.push_notification(problem, cx);
            return;
        }
        if let Some(check) = checks.into_iter().find(|check| !confirmed.contains(check)) {
            let mut confirmed = confirmed.to_vec();
            confirmed.push(check);
            self.ask(check, confirmed, at, window, cx);
            return;
        }
        let id = draft.id;
        let handed_over = self.mail.update(cx, |mail, cx| match at {
            Some(at) => mail.schedule(draft, at, cx).map(|()| Duration::ZERO),
            None => mail.send(draft, cx),
        });
        match handed_over {
            Ok(window) => {
                cx.emit(Sent {
                    draft: id,
                    window,
                    scheduled: at,
                });
                cx.emit(Closed);
            }
            Err(error) => window.push_notification(format!("The message wasn't sent: {error}"), cx),
        }
    }

    fn ask(
        &mut self,
        check: Check,
        confirmed: Vec<Check>,
        at: Option<SystemTime>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (title, description, send) = match check {
            Check::NoSubject => (
                "Send without a subject?",
                "Recipients see \u{201c}(no subject)\u{201d} in their mail list.",
                "Send",
            ),
            Check::ForgottenAttachment => (
                "Send without an attachment?",
                "The message mentions an attachment, but no file is attached.",
                "Send anyway",
            ),
        };
        let this = cx.weak_entity();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let this = this.clone();
            let confirmed = confirmed.clone();
            alert
                .title(title)
                .description(description)
                .ok_text(send)
                .cancel_text("Keep editing")
                .show_cancel(true)
                .on_ok(move |_, window, cx| {
                    let (this, confirmed) = (this.clone(), confirmed.clone());
                    window.defer(cx, move |window, cx| {
                        this.update(cx, |this, cx| this.send(&confirmed, at, window, cx))
                            .ok();
                    });
                    true
                })
        });
    }

    fn discard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let this = this.clone();
            alert
                .title("Discard this draft?")
                .description("It is deleted here and from the server's Drafts.")
                .ok_text("Discard")
                .ok_variant(ButtonVariant::Danger)
                .cancel_text("Keep editing")
                .show_cancel(true)
                .on_ok(move |_, _, cx| {
                    this.update(cx, |this, cx| {
                        let (account, id) = (this.draft.account, this.draft.id);
                        this.unkept = false;
                        this.unsaved_on_server = None;
                        this.mail
                            .update(cx, |mail, cx| mail.discard_draft(account, id, cx));
                        cx.emit(Closed);
                    })
                    .ok();
                    true
                })
        });
    }

    fn pick_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Attach".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await {
                this.update_in(cx, |this, window, cx| this.attach(paths, window, cx))
                    .ok();
            }
        })
        .detach();
    }

    fn attach(&mut self, paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        for path in paths {
            let name = path.file_name().map_or_else(
                || path.display().to_string(),
                |name| name.to_string_lossy().into_owned(),
            );
            match std::fs::metadata(&path) {
                Ok(metadata) if metadata.is_file() => self.draft.attachments.push(AttachedFile {
                    path: path.display().to_string(),
                    name,
                    size: metadata.len(),
                }),
                Ok(_) => window
                    .push_notification(format!("{name} is a folder. Attach the files in it instead."), cx),
                Err(error) => window.push_notification(format!("{name} can't be attached: {error}"), cx),
            }
        }
        self.changed(cx);
    }

    fn remove_attachment(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.draft.attachments.len() {
            self.draft.attachments.remove(index);
            self.changed(cx);
        }
    }

    fn title(&self) -> &'static str {
        match self.draft.answers {
            None => "New message",
            Some((_, Answer::Reply)) => "Reply",
            Some((_, Answer::ReplyAll)) => "Reply all",
            Some((_, Answer::Forward)) => "Forward",
        }
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let space = cx.theme().spacing_tokens();
        let button = |id: &'static str, icon: IconName, label: &'static str, action: &dyn Action| {
            Button::new(id)
                .ghost()
                .small()
                .icon(Icon::new(icon))
                .accessibility_label(label)
                .tooltip_with_action(label, action, Some(KEY_CONTEXT))
        };
        let toggle =
            |id: &'static str, icon: IconName, label: &'static str, on: bool, action: &dyn Action| {
                let tooltip = if self.keys.own || on {
                    label
                } else {
                    "Generate a key in Settings to encrypt and sign"
                };
                Button::new(id)
                    .ghost()
                    .small()
                    .icon(Icon::new(icon))
                    .label(label)
                    .selected(on)
                    .toggled(on)
                    .disabled(!self.keys.own && !on)
                    .tooltip_with_action(tooltip, action, Some(KEY_CONTEXT))
            };
        h_flex()
            .px(space.xl)
            .pt(space.md)
            .gap(space.xs)
            .child(div().flex_1().text_role(TextRole::Title).child(self.title()))
            .child(
                toggle(
                    "compose-encrypt",
                    IconName::Lock,
                    "Encrypt",
                    self.draft.encrypt,
                    &ToggleEncrypt,
                )
                .on_click(cx.listener(|this, _, _, cx| this.toggle_encrypt(cx))),
            )
            .child(
                toggle(
                    "compose-sign",
                    IconName::ShieldCheck,
                    "Sign",
                    self.draft.sign,
                    &ToggleSign,
                )
                .on_click(cx.listener(|this, _, _, cx| this.toggle_sign(cx))),
            )
            .child(
                button(
                    "compose-attach",
                    IconName::Paperclip,
                    "Attach files",
                    &AttachFiles,
                )
                .on_click(cx.listener(|this, _, window, cx| this.pick_files(window, cx))),
            )
            .child(
                button("compose-discard", IconName::Trash, "Discard draft", &Discard)
                    .on_click(cx.listener(|this, _, window, cx| this.discard(window, cx))),
            )
            .child(
                button(
                    "compose-close",
                    IconName::Close,
                    "Close and keep the draft",
                    &Close,
                )
                .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
            )
            .child(
                button(
                    "compose-send-later",
                    IconName::CalendarClock,
                    "Send later",
                    &SendLater,
                )
                .on_click(cx.listener(|this, _, window, cx| this.send_later(window, cx))),
            )
            .child(
                Button::new("compose-send")
                    .primary()
                    .small()
                    .icon(Icon::new(IconName::Send))
                    .label("Send")
                    .tooltip_with_action("Send", &Send, Some(KEY_CONTEXT))
                    .on_click(cx.listener(|this, _, window, cx| this.send(&[], None, window, cx))),
            )
    }

    fn render_headers(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let row = |label: &'static str, field: gpui_kit::AnyElement| {
            h_flex()
                .gap(space.sm)
                .items_start()
                .child(
                    div()
                        .w(theme::compose_label_width())
                        .flex_none()
                        .pt(space.sm)
                        .text_role(TextRole::Chrome)
                        .text_color(theme.muted_foreground)
                        .child(label),
                )
                .child(div().flex_1().min_w_0().child(field))
        };
        let from =
            (self.mail.read(cx).accounts().len() > 1).then(|| mail_mime::display_address(&self.draft.from));
        if !self.expanded {
            let draft = self.draft(cx);
            let recipients = labels::recipients(
                draft.to.iter().chain(&draft.cc).chain(&draft.bcc),
                "No recipients yet",
            );
            let subject = labels::subject(Some(&draft.subject));
            return h_flex()
                .id("compose-header")
                .test_support()
                .mx(space.xl)
                .px(space.sm)
                .py(space.xs)
                .gap(space.sm)
                .rounded(theme.radius)
                .cursor_pointer()
                .hover(|style| style.bg(theme.list_hover))
                .text_role(TextRole::Chrome)
                .when_some(from, |header, from| {
                    header
                        .child(div().text_color(theme.muted_foreground).child("From"))
                        .child(div().flex_none().child(from))
                        .child(div().text_color(theme.muted_foreground).child("·"))
                })
                .child(div().text_color(theme.muted_foreground).child("To"))
                .child(div().min_w_0().truncate().child(recipients))
                .child(div().text_color(theme.muted_foreground).child("·"))
                .child(div().flex_1().min_w_0().truncate().child(subject))
                .on_click(cx.listener(|this, _, window, cx| this.edit_recipients(window, cx)))
                .into_any_element();
        }
        v_flex()
            .px(space.xl)
            .gap(space.sm)
            .when_some(from, |rows, from| {
                rows.child(row(
                    "From",
                    div()
                        .pt(space.sm)
                        .text_role(TextRole::Chrome)
                        .child(from)
                        .into_any_element(),
                ))
            })
            .child(row("To", self.to.clone().into_any_element()))
            .child(row("Cc", self.cc.clone().into_any_element()))
            .child(row("Bcc", self.bcc.clone().into_any_element()))
            .child(row(
                "Subject",
                div()
                    .id("compose-subject")
                    .test_support()
                    .child(Input::new(&self.subject))
                    .into_any_element(),
            ))
            .into_any_element()
    }

    fn render_key_note(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (note, blocks) = key_note(&self.draft(cx), &self.keys)?;
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        Some(
            h_flex()
                .id("compose-key-note")
                .test_support()
                .mx(space.xl)
                .gap(space.xs)
                .items_start()
                .text_role(TextRole::Chrome)
                .text_color(if blocks { theme.danger } else { theme.warning })
                .child(
                    h_flex()
                        .h(TextRole::Chrome.line_height())
                        .flex_none()
                        .child(Icon::new(IconName::TriangleAlert).small()),
                )
                .child(div().flex_1().min_w_0().child(note)),
        )
    }

    fn render_quote(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let quoted = self.draft.quoted.trim_start();
        if quoted.is_empty() {
            return None;
        }
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let shown: Vec<&str> = quoted.lines().take(QUOTE_LINES_SHOWN).collect();
        let more = quoted.lines().nth(QUOTE_LINES_SHOWN).is_some();
        Some(
            div()
                .id("compose-quote")
                .test_support()
                .flex_none()
                .max_h(theme::quote_height())
                .overflow_y_scroll()
                .p(space.sm)
                .rounded(theme.radius)
                .border_1()
                .border_color(theme.border)
                .text_role(TextRole::Chrome)
                .text_color(theme.muted_foreground)
                .child(shown.join("\n"))
                .when(more, |quote| quote.child("\u{2026}")),
        )
    }

    fn render_attachments(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        if self.draft.attachments.is_empty() {
            return None;
        }
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let (note, too_large) = attachments_note(self.draft.attachments.len(), self.draft.attachments_size());
        let chips = self.draft.attachments.iter().enumerate().map(|(index, file)| {
            Attachment::new()
                .id(SharedString::from(format!("compose-attachment-{index}")))
                .small()
                .media(AttachmentMedia::new().child(Icon::new(IconName::File)))
                .content(
                    AttachmentContent::new()
                        .title(AttachmentTitle::new(file.name.clone()))
                        .description(AttachmentDescription::new(format_size(file.size))),
                )
                .tooltip(file.path.clone())
                .on_remove(cx.listener(move |this, _, _, cx| this.remove_attachment(index, cx)))
        });
        Some(
            v_flex()
                .px(space.xl)
                .gap(space.xs)
                .child(AttachmentGroup::new("compose-attachments").children(chips))
                .child(
                    div()
                        .id("compose-attachments-size")
                        .test_support()
                        .text_role(TextRole::Meta)
                        .text_color(if too_large {
                            theme.warning
                        } else {
                            theme.muted_foreground
                        })
                        .child(note),
                ),
        )
    }
}

impl Render for Compose {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let space = cx.theme().spacing_tokens();
        v_flex()
            .id("compose")
            .test_support()
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus_handle)
            .size_full()
            .gap(space.md)
            .pb(space.md)
            .on_action(cx.listener(|this, _: &Send, window, cx| this.send(&[], None, window, cx)))
            .on_action(cx.listener(|this, _: &SendLater, window, cx| this.send_later(window, cx)))
            .on_action(cx.listener(|this, action: &Enter, window, cx| {
                if action.secondary {
                    this.send(&[], None, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &Close, _, cx| this.close(cx)))
            .on_action(cx.listener(|this, _: &Escape, _, cx| this.close(cx)))
            .on_action(cx.listener(|this, _: &AttachFiles, window, cx| this.pick_files(window, cx)))
            .on_action(cx.listener(|this, _: &Discard, window, cx| this.discard(window, cx)))
            .on_action(cx.listener(|this, _: &EditRecipients, window, cx| this.edit_recipients(window, cx)))
            .on_action(cx.listener(|this, _: &ToggleEncrypt, _, cx| this.toggle_encrypt(cx)))
            .on_action(cx.listener(|this, _: &ToggleSign, _, cx| this.toggle_sign(cx)))
            .drag_over::<ExternalPaths>(|style, _, _, cx| style.bg(cx.theme().drop_target))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                this.dragged_in = None;
                this.attach(paths.paths().to_vec(), window, cx);
            }))
            .on_drag_move(cx.listener(|this, event: &DragMoveEvent<ExternalPaths>, _, cx| {
                this.dragged_in = event
                    .bounds
                    .contains(&event.event.position)
                    .then(|| (event.bounds, event.drag(cx).paths().to_vec()));
            }))
            // GPUI drops only on a hovered element, and nothing is hovered while the last input was
            // a key. Files dragged in from another app move no pointer here, so after typing their
            // drop arrives as a mouse up outside.
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, event: &MouseUpEvent, window, cx| {
                    if let Some((bounds, paths)) = this.dragged_in.take()
                        && bounds.contains(&event.position)
                    {
                        cx.stop_active_drag(window);
                        this.attach(paths, window, cx);
                    }
                }),
            )
            .child(self.render_toolbar(cx))
            .child(self.render_headers(cx))
            .children(self.render_key_note(cx))
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .px(space.xl)
                    .gap(space.md)
                    .child(
                        div()
                            .id("compose-body")
                            .test_support()
                            .flex_1()
                            .min_h_0()
                            .child(Textarea::new(&self.body).h_full()),
                    )
                    .children(self.render_quote(cx)),
            )
            .children(self.render_attachments(cx))
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use engine::Address;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AnyWindowHandle, TestAppContext, WindowOptions};

    use super::*;

    fn draft() -> LocalDraft {
        LocalDraft {
            id: 1,
            account: AccountId(1),
            answers: None,
            from: Address {
                name: None,
                email: "ada@example.org".into(),
            },
            to: vec![Address {
                name: Some("Grace".into()),
                email: "grace@example.org".into(),
            }],
            cc: Vec::new(),
            bcc: Vec::new(),
            subject: "Slides".into(),
            text: "Here they are.".into(),
            quoted: String::new(),
            in_reply_to: None,
            references: Vec::new(),
            attachments: Vec::new(),
            sending: false,
            encrypt: false,
            sign: false,
        }
    }

    fn keys(own: bool, missing: &[&str]) -> KeyStatus {
        KeyStatus {
            own,
            encrypts: own,
            missing: missing.iter().map(|email| (*email).to_owned()).collect(),
            ..KeyStatus::default()
        }
    }

    fn unaccepted(missing: &[&str], unaccepted: &[&str]) -> KeyStatus {
        KeyStatus {
            unaccepted: unaccepted.iter().map(|email| (*email).to_owned()).collect(),
            ..keys(true, missing)
        }
    }

    #[test]
    fn a_draft_to_be_encrypted_to_a_key_not_yet_accepted_asks_to_accept_it() {
        let encrypted = LocalDraft {
            encrypt: true,
            ..grace_and_alan()
        };
        assert_eq!(
            key_note(&encrypted, &unaccepted(&["alan@example.org"], &["alan@example.org"])),
            Some((
                "The key found for alan@example.org isn't accepted yet. Accept it in Settings or turn off Encrypt."
                    .into(),
                true
            ))
        );
    }

    #[test]
    fn a_draft_with_a_key_not_yet_accepted_says_why_it_goes_out_unencrypted() {
        assert_eq!(
            key_note(
                &grace_and_alan(),
                &unaccepted(&["alan@example.org"], &["alan@example.org"])
            ),
            Some((
                "Won't be encrypted. The key found for alan@example.org isn't accepted yet.".into(),
                false
            ))
        );
    }

    fn signing_only() -> KeyStatus {
        KeyStatus {
            encrypts: false,
            ..keys(true, &[])
        }
    }

    fn grace_and_alan() -> LocalDraft {
        LocalDraft {
            cc: vec![Address {
                name: None,
                email: "alan@example.org".into(),
            }],
            ..draft()
        }
    }

    fn grace_bcc_alan() -> LocalDraft {
        LocalDraft {
            bcc: grace_and_alan().cc,
            ..draft()
        }
    }

    #[test]
    fn a_draft_is_protected_by_default_when_every_recipient_has_a_key() {
        assert!(protected_by_default(&keys(true, &[]), &grace_and_alan(), true));
    }

    #[test]
    fn a_draft_is_not_protected_by_default_without_every_key_or_the_setting() {
        assert_eq!(
            [
                protected_by_default(&keys(true, &["alan@example.org"]), &grace_and_alan(), true),
                protected_by_default(&keys(false, &[]), &grace_and_alan(), true),
                protected_by_default(
                    &keys(true, &[]),
                    &LocalDraft {
                        to: Vec::new(),
                        ..draft()
                    },
                    true
                ),
                protected_by_default(&keys(true, &[]), &grace_and_alan(), false),
                protected_by_default(&keys(true, &[]), &grace_bcc_alan(), true),
                protected_by_default(&signing_only(), &grace_and_alan(), true),
            ],
            [false; 6]
        );
    }

    #[test]
    fn a_draft_that_some_recipients_cannot_decrypt_warns_it_goes_out_unencrypted() {
        assert_eq!(
            key_note(&grace_and_alan(), &keys(true, &["alan@example.org"])),
            Some((
                "Won't be encrypted: there's no key for alan@example.org.".into(),
                false
            ))
        );
    }

    #[test]
    fn a_draft_to_be_encrypted_for_a_recipient_without_a_key_is_not_sent() {
        let encrypted = LocalDraft {
            encrypt: true,
            ..grace_and_alan()
        };
        assert_eq!(
            key_note(&encrypted, &keys(true, &["alan@example.org"])),
            Some((
                "No key for alan@example.org. Import it in Settings or turn off Encrypt.".into(),
                true
            ))
        );
    }

    #[test]
    fn a_draft_to_be_encrypted_with_bcc_recipients_is_not_sent() {
        let encrypted = LocalDraft {
            encrypt: true,
            bcc: grace_and_alan().cc,
            ..draft()
        };
        assert!(matches!(key_note(&encrypted, &keys(true, &[])), Some((_, true))));
    }

    #[test]
    fn plain_mail_to_people_without_keys_or_from_a_sender_without_one_has_no_note() {
        assert_eq!(
            [
                key_note(&draft(), &keys(true, &["grace@example.org"])),
                key_note(&grace_and_alan(), &keys(false, &["alan@example.org"])),
            ],
            [None, None]
        );
    }

    #[test]
    fn a_draft_to_be_encrypted_from_a_sender_without_a_key_is_not_sent() {
        let encrypted = LocalDraft {
            encrypt: true,
            ..draft()
        };
        assert_eq!(
            key_note(&encrypted, &keys(false, &[])),
            Some((
                "No key of yours for ada@example.org. Generate or import one in Settings, or turn off Encrypt."
                    .into(),
                true
            ))
        );
    }

    #[test]
    fn a_draft_to_be_encrypted_from_a_sender_whose_key_cannot_encrypt_is_not_sent() {
        let encrypted = LocalDraft {
            encrypt: true,
            ..draft()
        };
        assert_eq!(
            key_note(&encrypted, &signing_only()),
            Some((
                "Your key for ada@example.org can't encrypt. Import one that can in Settings, or turn off Encrypt."
                    .into(),
                true
            ))
        );
    }

    #[test]
    fn a_complete_draft_is_sent_without_asking() {
        assert_eq!(before_sending(&draft()), Ok(Vec::new()));
    }

    #[test]
    fn a_draft_without_recipients_or_with_a_wrong_address_is_not_sent() {
        let nobody = LocalDraft {
            to: Vec::new(),
            ..draft()
        };
        let wrong = LocalDraft {
            bcc: vec![Address {
                name: None,
                email: "grace at example.org".into(),
            }],
            ..draft()
        };
        assert_eq!(
            [before_sending(&nobody), before_sending(&wrong)],
            [
                Err("Add a recipient to send the message.".into()),
                Err("\u{201c}grace at example.org\u{201d} isn't an email address. Correct it to send the message.".into())
            ]
        );
    }

    #[test]
    fn an_empty_subject_and_a_mentioned_but_missing_attachment_are_asked_about_in_order() {
        let forgetful = LocalDraft {
            subject: " ".into(),
            text: "The slides are attached.".into(),
            ..draft()
        };
        let attached = LocalDraft {
            attachments: vec![AttachedFile {
                path: "/tmp/slides.pdf".into(),
                name: "slides.pdf".into(),
                size: 1,
            }],
            ..forgetful.clone()
        };
        assert_eq!(
            [before_sending(&forgetful), before_sending(&attached)],
            [
                Ok(vec![Check::NoSubject, Check::ForgottenAttachment]),
                Ok(vec![Check::NoSubject])
            ]
        );
    }

    /// A compose window on the draft `prepare` makes for the demo account.
    async fn opened(
        cx: &mut TestAppContext,
        prepare: impl FnOnce(&mut Mail, AccountId, &mut Context<Mail>) -> LocalDraft,
    ) -> (
        tempfile::TempDir,
        Entity<Mail>,
        AccountId,
        AnyWindowHandle,
        Entity<Compose>,
    ) {
        opened_with(cx, |_| {}, prepare).await
    }

    /// [`opened`], on a scratch profile `adjust` changes.
    async fn opened_with(
        cx: &mut TestAppContext,
        adjust: impl FnOnce(&mut crate::Profile),
        prepare: impl FnOnce(&mut Mail, AccountId, &mut Context<Mail>) -> LocalDraft,
    ) -> (
        tempfile::TempDir,
        Entity<Mail>,
        AccountId,
        AnyWindowHandle,
        Entity<Compose>,
    ) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::init(cx);
        });
        let directory = tempfile::tempdir().unwrap();
        let mut profile = crate::Profile::scratch(directory.path());
        adjust(&mut profile);
        let mail = cx.update(|cx| Mail::open(profile, cx)).unwrap();
        let (account, draft) = mail.update(cx, |mail, cx| {
            let account = crate::demo::seed(mail.store_mut(), 0).unwrap();
            mail.reload(cx);
            (account, prepare(mail, account, cx))
        });
        let shared = mail.clone();
        let opening = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| Compose::new(shared, draft, window, cx))
            })
        });
        let (window, compose) = opening.await.expect("open the compose window");
        (directory, mail, account, window, compose)
    }

    /// A compose window on a new draft of the demo account, with grace@ typed in To.
    async fn typed_in(
        cx: &mut TestAppContext,
    ) -> (
        tempfile::TempDir,
        Entity<Mail>,
        AccountId,
        AnyWindowHandle,
        Entity<Compose>,
    ) {
        let opened = opened(cx, |_, account, _| LocalDraft {
            account,
            to: Vec::new(),
            ..draft()
        })
        .await;
        cx.update_window(opened.3, |_, window, cx| {
            window.render_frame(cx);
            window.input("grace@example.org", cx);
        })
        .unwrap();
        cx.run_until_parked();
        opened
    }

    /// Gives ada a key of her own and sets auto-encrypt.
    fn ada_with_a_key(mail: &mut Mail, auto_encrypt: bool, cx: &mut Context<Mail>) {
        let ada = Address {
            name: None,
            email: "ada@example.org".into(),
        };
        mail.generate_key(&ada).unwrap();
        mail.change_settings(|settings| settings.auto_encrypt = auto_encrypt, cx)
            .unwrap();
    }

    /// Whether the compose pane encrypts and signs its draft.
    fn protection(compose: &Entity<Compose>, cx: &mut TestAppContext) -> (bool, bool) {
        cx.update(|cx| {
            let draft = &compose.read(cx).draft;
            (draft.encrypt, draft.sign)
        })
    }

    /// GnuPG's key for `Bob <bob@example.org>`.
    const BOB_KEY: &str = include_str!("../../pgp/tests/fixtures/bob.pub.asc");
    const BOB_WKD: &str = "/openpgpkey.example.org/.well-known/openpgpkey/example.org/hu/\
                           jycbiujnsxs47xrkethgtj69xuunurok?l=bob";

    fn bob() -> Address {
        Address {
            name: Some("Bob".into()),
            email: "bob@example.org".into(),
        }
    }

    /// A compose pane on a draft to `to`, whose keys are looked up on `server`, with the key
    /// lookup setting `find_keys`.
    async fn composing(
        cx: &mut TestAppContext,
        server: &fixture::HttpServer,
        find_keys: bool,
        to: Vec<Address>,
    ) -> (tempfile::TempDir, Entity<Mail>, AnyWindowHandle, Entity<Compose>) {
        cx.executor().allow_parking();
        let base = server.base();
        let (directory, mail, _, window, compose) = opened_with(
            cx,
            |profile| profile.keys = std::sync::Arc::new(mail_pgp::HttpsKeys::via(&base)),
            |mail, account, cx| {
                mail.change_settings(|settings| settings.find_keys = find_keys, cx)
                    .unwrap();
                LocalDraft {
                    account,
                    to,
                    ..draft()
                }
            },
        )
        .await;
        (directory, mail, window, compose)
    }

    /// Types `typed` in To, which the new draft starts in.
    fn add(cx: &mut TestAppContext, window: AnyWindowHandle, typed: &str) {
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.input(typed, cx);
        })
        .unwrap();
    }

    /// A compose pane on a new draft with bob@ added to it.
    async fn to_bob(
        cx: &mut TestAppContext,
        server: &fixture::HttpServer,
        find_keys: bool,
    ) -> (tempfile::TempDir, Entity<Mail>, AnyWindowHandle, Entity<Compose>) {
        let opened = composing(cx, server, find_keys, Vec::new()).await;
        add(cx, opened.2, "bob@example.org, ");
        opened
    }

    fn wait_until(cx: &mut TestAppContext, done: impl Fn(&App) -> bool) {
        for _ in 0..500 {
            cx.run_until_parked();
            if cx.update(|cx| done(cx)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("it never happened");
    }

    #[gpui_kit::test]
    async fn a_recipient_without_a_key_has_it_found_online_and_waiting_to_be_accepted(
        cx: &mut TestAppContext,
    ) {
        let bob_key = mail_pgp::PublicKey::from_armored(BOB_KEY).unwrap();
        let server = fixture::HttpServer::start(vec![(BOB_WKD.to_owned(), 200, bob_key.to_bytes().unwrap())]);
        let (_directory, mail, _window, compose) = to_bob(cx, &server, true).await;
        wait_until(cx, |cx| !compose.read(cx).keys.unaccepted.is_empty());
        let kept = cx.update(|cx| mail.read(cx).store().public_key("bob@example.org").unwrap());
        assert_eq!(
            kept.map(|kept| (kept.origin, kept.acceptance)),
            Some((engine::KeyOrigin::Wkd, engine::Acceptance::Undecided))
        );
    }

    #[gpui_kit::test]
    async fn an_address_without_a_key_online_is_not_looked_up_again_the_same_day(cx: &mut TestAppContext) {
        let server = fixture::HttpServer::start(Vec::new());
        let (_directory, mail, _window, _compose) = to_bob(cx, &server, true).await;
        wait_until(cx, |_| server.requested().len() == 3);
        let again = mail.update(cx, |mail, cx| mail.find_keys(vec!["bob@example.org".into()], cx));
        assert_eq!((again.await, server.requested().len()), (false, 3));
    }

    #[gpui_kit::test]
    async fn a_domain_that_redirects_its_wkd_counts_as_no_key_for_the_day(cx: &mut TestAppContext) {
        let direct = "/example.org/.well-known/openpgpkey/hu/jycbiujnsxs47xrkethgtj69xuunurok?l=bob";
        let server = fixture::HttpServer::start(vec![(direct.to_owned(), 302, Vec::new())]);
        let (_directory, mail, _window, _compose) = to_bob(cx, &server, true).await;
        wait_until(cx, |_| server.requested().len() == 3);
        let again = mail.update(cx, |mail, cx| mail.find_keys(vec!["bob@example.org".into()], cx));
        assert_eq!((again.await, server.requested().len()), (false, 3));
    }

    #[gpui_kit::test]
    async fn only_a_recipient_being_added_is_looked_up_not_those_the_draft_opened_with(
        cx: &mut TestAppContext,
    ) {
        let server = fixture::HttpServer::start(Vec::new());
        let (_directory, _mail, window, _compose) = composing(cx, &server, true, vec![bob()]).await;
        cx.run_until_parked();
        assert_eq!(server.requested(), Vec::<String>::new());
        add(cx, window, "carol@example.org, ");
        wait_until(cx, |_| server.requested().len() == 3);
        let requested = server.requested();
        assert!(
            requested
                .iter()
                .all(|path| path.contains("carol") && !path.contains("bob")),
            "{requested:?}"
        );
    }

    #[gpui_kit::test]
    async fn an_address_whose_lookup_failed_is_looked_up_again(cx: &mut TestAppContext) {
        let failing = [
            BOB_WKD,
            "/example.org/.well-known/openpgpkey/hu/jycbiujnsxs47xrkethgtj69xuunurok?l=bob",
            "/keys.openpgp.org/vks/v1/by-email/bob%40example.org",
        ];
        let server = fixture::HttpServer::start(
            failing
                .iter()
                .map(|path| ((*path).to_owned(), 500, Vec::new()))
                .collect(),
        );
        let (_directory, mail, _window, _compose) = composing(cx, &server, true, Vec::new()).await;
        let mut looked_up = Vec::new();
        for _ in 0..2 {
            let finding = mail.update(cx, |mail, cx| mail.find_keys(vec!["bob@example.org".into()], cx));
            looked_up.push(finding.await);
        }
        assert_eq!((looked_up, server.requested().len()), (vec![true, true], 6));
    }

    #[gpui_kit::test]
    async fn keys_are_not_looked_up_when_the_setting_is_off(cx: &mut TestAppContext) {
        let server = fixture::HttpServer::start(Vec::new());
        let (_directory, _mail, _window, compose) = to_bob(cx, &server, false).await;
        cx.run_until_parked();
        assert_eq!(
            (
                server.requested(),
                cx.update(|cx| compose.read(cx).keys.unknown.clone())
            ),
            (Vec::<String>::new(), vec!["bob@example.org".to_owned()])
        );
    }

    #[gpui_kit::test]
    async fn a_kept_draft_reopens_with_the_encrypt_and_sign_chosen_for_it(cx: &mut TestAppContext) {
        let (_directory, _mail, _account, _window, compose) = opened(cx, |mail, account, cx| {
            ada_with_a_key(mail, false, cx);
            let kept = LocalDraft {
                account,
                encrypt: true,
                ..draft()
            };
            mail.keep_draft(&kept).unwrap();
            kept
        })
        .await;
        assert_eq!(protection(&compose, cx), (true, false));
    }

    /// A draft of the demo account from ada to herself, so every recipient has a key once she does.
    fn to_ada(account: AccountId) -> LocalDraft {
        let draft = draft();
        LocalDraft {
            account,
            to: vec![draft.from.clone()],
            ..draft
        }
    }

    #[gpui_kit::test]
    async fn a_new_draft_to_recipients_who_all_have_keys_is_encrypted_and_signed(cx: &mut TestAppContext) {
        let (_directory, _mail, _account, _window, compose) = opened(cx, |mail, account, cx| {
            ada_with_a_key(mail, true, cx);
            to_ada(account)
        })
        .await;
        assert_eq!(protection(&compose, cx), (true, true));
    }

    #[gpui_kit::test]
    async fn a_kept_draft_with_encrypt_off_stays_unencrypted_though_every_recipient_has_a_key(
        cx: &mut TestAppContext,
    ) {
        let (_directory, _mail, _account, _window, compose) = opened(cx, |mail, account, cx| {
            ada_with_a_key(mail, true, cx);
            let kept = to_ada(account);
            mail.keep_draft(&kept).unwrap();
            kept
        })
        .await;
        assert_eq!(protection(&compose, cx), (false, false));
    }

    #[gpui_kit::test]
    async fn a_new_draft_that_starts_encrypted_stays_encrypted(cx: &mut TestAppContext) {
        let (_directory, _mail, _account, _window, compose) = opened(cx, |mail, account, cx| {
            ada_with_a_key(mail, true, cx);
            LocalDraft {
                account,
                encrypt: true,
                sign: true,
                ..draft()
            }
        })
        .await;
        assert_eq!(protection(&compose, cx), (true, true));
    }

    #[gpui_kit::test]
    async fn a_reply_to_encrypted_mail_from_a_sender_without_a_key_stays_encrypted_and_unsent(
        cx: &mut TestAppContext,
    ) {
        let (_directory, _mail, _account, _window, compose) = opened(cx, |_, account, _| LocalDraft {
            account,
            answers: Some((MessageId(1), Answer::Reply)),
            encrypt: true,
            sign: true,
            ..draft()
        })
        .await;
        let blocked = cx.update(|cx| {
            let compose = compose.read(cx);
            key_note(&compose.draft, &compose.keys).map(|(_, blocks)| blocks)
        });
        assert_eq!((protection(&compose, cx), blocked), ((true, false), Some(true)));
    }

    /// The draft whose save to the server is queued, if any.
    fn queued_save(mail: &Entity<Mail>, account: AccountId, cx: &mut TestAppContext) -> Option<u64> {
        let next = mail.update(cx, |mail, _| mail.store().next_action(account).unwrap());
        match next.map(|queued| queued.action) {
            Some(engine::Action::AppendDraft { draft, .. }) => Some(draft),
            _ => None,
        }
    }

    #[gpui_kit::test]
    async fn escape_closes_the_pane_and_keeps_the_draft_here_and_on_the_server(cx: &mut TestAppContext) {
        let (_directory, mail, account, window, compose) = typed_in(cx).await;
        let closed = Rc::new(Cell::new(false));
        cx.update(|cx| {
            let closed = closed.clone();
            cx.subscribe(&compose, move |_, _: &Closed, _| closed.set(true))
                .detach();
        });
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.press("escape", cx);
        })
        .unwrap();
        cx.run_until_parked();
        let kept = mail.update(cx, |mail, _| mail.draft_for(account, None));
        assert_eq!(
            (
                closed.get(),
                kept.map(|kept| kept.to),
                queued_save(&mail, account, cx)
            ),
            (
                true,
                Some(vec![Address {
                    name: None,
                    email: "grace@example.org".into()
                }]),
                Some(1)
            )
        );
    }

    #[gpui_kit::test]
    async fn a_pause_in_typing_saves_the_draft_to_the_server(cx: &mut TestAppContext) {
        let (_directory, mail, account, _window, _compose) = typed_in(cx).await;
        let mut saves = Vec::new();
        for _ in 0..=PAUSE {
            cx.executor().advance_clock(AUTOSAVE);
            cx.run_until_parked();
            saves.push(queued_save(&mail, account, cx));
        }
        let mut expected = vec![None; PAUSE as usize];
        expected.push(Some(1));
        assert_eq!(saves, expected);
    }

    #[test]
    fn sizes_read_in_bytes_kilobytes_and_megabytes() {
        assert_eq!(
            [1, 999, 1_500, 20_000_001].map(format_size),
            ["1 byte", "999 bytes", "2 KB", "20.0 MB"]
        );
    }

    #[test]
    fn attachments_over_20_mb_in_total_warn() {
        assert_eq!(
            [attachments_note(1, 20_000_000), attachments_note(3, 20_000_001)],
            [
                ("1 file, 20.0 MB".to_owned(), false),
                (
                    "3 files, 20.0 MB in total. Many mail servers refuse messages over 20.0 MB.".to_owned(),
                    true
                ),
            ]
        );
    }
}
