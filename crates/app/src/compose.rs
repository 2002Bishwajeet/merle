//! A message being written, in the pane under its original or in the panel of [`compose_panel`]
//! (docs/DESIGN.md, "Compose"; SPEC §3.6): To, Cc, Bcc and Subject, which an answer collapses into
//! one line until focused, the user's text above the quoted original, the attached files, the bar
//! that says in words whether it goes encrypted, and the checks before sending. The draft is kept in
//! the store every few seconds and saved to the server's Drafts once typing pauses and when the pane
//! closes.

mod link;
mod spelling;

use std::collections::HashSet;
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use engine::document::{Block, Style};
use engine::{
    AccountId, Answer, AttachedFile, ComposeCorner, Document, INLINE_TYPES, Identities, Identity,
    InlineImage, LARGE_ATTACHMENTS, LocalDraft, MessageId,
};
use gpui_kit::assets::IconName;
use gpui_kit::base::Selectable as _;
use gpui_kit::component::attachment::{
    Attachment, AttachmentContent, AttachmentDescription, AttachmentGroup, AttachmentMedia, AttachmentTitle,
};
use gpui_kit::component::button::{Button, ButtonGroup, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::input::{Enter, Escape, Input, InputEvent, InputState, Paste};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, FocusTrapElement as _, Icon, Sizable as _, WindowExt as _, h_flex,
    v_flex,
};
use gpui_kit::{
    Action, AnyElement, App, AppContext as _, ClipboardEntry, ClipboardItem, Context, DragMoveEvent, Entity,
    EventEmitter, ExternalPaths, FocusHandle, Focusable, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, PathPromptOptions, Pixels, Point, Render, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, TestSupportExt as _, Window, actions,
    div, prelude::FluentBuilder as _,
};
use jiff::tz::TimeZone;
use mail_service::compose::{Check, encrypt_offered, protected_by_default};
pub use mail_service::compose::{answer, editable, local_draft};
use mail_store::Store;

use crate::commands::FORMATS;
use crate::components::{DraggedIn, Hint, Hinted as _, TakesFiles, on_files};
use crate::compose_panel::{self, OpenDraft, Stands, StripEvent};
use crate::editor::Editor;
use crate::format;
use crate::mail::{Mail, MailEvent};
use crate::openpgp::KeyStatus;
use crate::reasons::said;
use crate::recipients::{RecipientEvent, RecipientInput};
use crate::settings;
use crate::spelling::Spelling;
use crate::texts::paragraph;
use crate::theme::{self, StyledText as _, TextRole};
use spelling::Typing;

actions!(
    compose,
    [
        /// Sends the draft, after asking about a missing subject or a forgotten attachment.
        Send,
        /// Asks when to send the draft, then schedules it, after the same questions as Send.
        SendLater,
        /// Folds the panel away, or closes the pane of an answer, keeping the draft. From Large it goes
        /// back to the panel.
        Close,
        /// Brings the next draft of the panel's strip to the front, or from the last one the first.
        NextDraft,
        /// Brings the draft before to the front, or from the first one the last.
        PreviousDraft,
        AttachFiles,
        /// Deletes the draft, after asking.
        Discard,
        /// Opens To, Cc, Bcc and Subject for editing.
        EditRecipients,
        /// Goes to From, to pick the identity the draft is sent as.
        ChooseFrom,
        /// Turns OpenPGP encryption on or off.
        ToggleEncrypt,
        /// Turns the OpenPGP signature on or off.
        ToggleSign,
        Bold,
        Italic,
        /// Makes the selected text a link.
        InsertLink,
        BulletedList,
        NumberedList,
        /// Writes this message in plain text, or with formatting.
        TogglePlainText
    ]
);

/// The questions to ask before sending `draft`, in order, or why it can't be sent.
fn before_sending(draft: &LocalDraft) -> Result<Vec<Check>, String> {
    mail_service::compose::before_sending(draft).map_err(said)
}

/// Which recipients' keys are missing, and why, as far as that is known, a sentence each.
fn lacking(keys: &KeyStatus) -> Vec<SharedString> {
    let lacking = mail_service::compose::lacking(keys);
    lacking.iter().map(|lack| said(lack).into()).collect()
}

/// The lines over the bottom bar, each with whether it stops the draft being sent.
struct Notes {
    lines: Vec<(SharedString, bool)>,
    /// The line the Sign button stands beside.
    about_sign: Option<usize>,
}

/// The lines about encryption and signing.
fn key_notes(draft: &LocalDraft, keys: &KeyStatus) -> Notes {
    let notes = mail_service::compose::key_notes(draft, keys);
    let lines = notes.lines.iter();
    Notes {
        lines: lines.map(|(note, blocks)| (said(note).into(), *blocks)).collect(),
        about_sign: notes.about_sign,
    }
}

pub(crate) const KEY_CONTEXT: &str = "Compose";
/// Formatting keys work in the message's text only.
pub(crate) const BODY_CONTEXT: &str = "ComposeBody";

fn format_label(format: Format) -> SharedString {
    match format {
        Format::Bold => text!("format.bold"),
        Format::Italic => text!("format.italic"),
        Format::Link => text!("format.link"),
        Format::Bullets => text!("format.bullets"),
        Format::Numbers => text!("format.numbers"),
    }
}

/// An image larger than this is attached rather than shown in the text, since the draft keeps a
/// shown one in memory and in the store.
const INLINE_MAX: u64 = 5_000_000;
/// How often the draft is kept in the store while it changes.
const AUTOSAVE: Duration = Duration::from_secs(3);
/// After this many autosaves without a change, typing has paused: the draft goes to the server.
const PAUSE: u32 = 3;
/// The quoted message is sent whole; the pane shows its beginning.
const QUOTE_LINES_SHOWN: usize = 200;

/// What the toolbar and the shortcuts do to the text of a rich draft.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Format {
    Bold,
    Italic,
    Link,
    Bullets,
    Numbers,
}

fn format_action(format: Format) -> Box<dyn Action> {
    match format {
        Format::Bold => Box::new(Bold),
        Format::Italic => Box::new(Italic),
        Format::Link => Box::new(InsertLink),
        Format::Bullets => Box::new(BulletedList),
        Format::Numbers => Box::new(NumberedList),
    }
}

fn fits_inline(bytes: usize) -> bool {
    u64::try_from(bytes).is_ok_and(|bytes| bytes <= INLINE_MAX)
}

/// `bytes` as an image for a rich draft's text, if it is a type mail clients show inline.
fn inline_image(name: String, content_type: &str, bytes: Vec<u8>) -> Option<InlineImage> {
    INLINE_TYPES.contains(&content_type).then(|| InlineImage {
        content_id: mail_mime::new_content_id(),
        name,
        content_type: content_type.to_owned(),
        data: bytes.into(),
    })
}

/// The user closed the draft, or discarded it; one sent has only [`Sent`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Closed;

/// The draft was discarded, which can't be undone; [`Closed`] follows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Discarded;

/// The user asked for Settings, to make or import a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenKeySettings;

/// The draft was handed over to be sent once `window` is over, or at `scheduled`; until then it
/// can be taken back. The pane is over with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sent {
    pub draft: u64,
    pub window: Duration,
    pub scheduled: Option<SystemTime>,
}

/// The line under `files` attachments and the `images` in the text, of `total` bytes, and
/// whether it warns that they are too large for many servers.
fn attachments_note(files: usize, images: bool, total: u64) -> (SharedString, bool) {
    let size = format::format_size(total);
    if total <= LARGE_ATTACHMENTS {
        let attached = match (files, images) {
            (0, _) => text!("compose.attached.images", size = size),
            (files, false) => plural!("compose.attached.files", files, size = size),
            (files, true) => plural!("compose.attached.files_images", files, size = size),
        };
        return (attached, false);
    }
    let attached = match (files, images) {
        (0, _) => text!("compose.attached.images_total", size = size),
        (files, false) => plural!("compose.attached.files_total", files, size = size),
        (files, true) => plural!("compose.attached.files_images_total", files, size = size),
    };
    let refused = text!(
        "compose.attached.refused",
        size = format::format_size(LARGE_ATTACHMENTS)
    );
    (paragraph(&[attached, refused]).into(), true)
}

/// Files for a draft, as the user brought them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum NewFiles {
    /// Picked with Attach.
    Attached(Vec<PathBuf>),
    /// Images dropped or pasted into the text.
    InText(Vec<PathBuf>),
}

/// The order in which one draft is written to the store: a write off the UI thread that comes after a later
/// one, or after the draft was sent or discarded, is given up.
#[derive(Default)]
struct Writes {
    asked: u64,
    /// Up to here they are given up, and what became of them no longer counts.
    given_up: u64,
    /// The latest that had its turn, held while one is made.
    done: Arc<Mutex<u64>>,
}

impl Writes {
    /// The turn of the next write, and the write, for off the UI thread: whether it still had its turn.
    fn later(
        &mut self,
        draft: LocalDraft,
    ) -> (
        u64,
        impl FnOnce(&mut Store) -> mail_store::Result<bool> + std::marker::Send + 'static,
    ) {
        self.asked += 1;
        let (turn, done) = (self.asked, self.done.clone());
        let write = move |store: &mut Store| {
            let mut done = done.lock().unwrap_or_else(PoisonError::into_inner);
            if *done > turn {
                return Ok(false);
            }
            store.put_draft(&draft)?;
            *done = turn;
            Ok(true)
        };
        (turn, write)
    }

    /// Gives up the writes asked for so far, once the one being made is over.
    fn give_up(&mut self) {
        self.asked += 1;
        self.given_up = self.asked;
        *self.done.lock().unwrap_or_else(PoisonError::into_inner) = self.asked;
    }
}

/// Where the text stood in the panel when the message went to Large.
struct InPanel {
    scroll: Point<Pixels>,
    selected: Range<usize>,
}

pub struct Compose {
    mail: Entity<Mail>,
    /// The draft apart from what its fields hold.
    draft: LocalDraft,
    from: FocusHandle,
    to: Entity<RecipientInput>,
    cc: Entity<RecipientInput>,
    bcc: Entity<RecipientInput>,
    subject: Entity<InputState>,
    body: Entity<Editor>,
    spelling: Entity<Spelling>,
    /// Where the user is typing: the word there isn't finished.
    typing: Option<Typing>,
    /// To, Cc, Bcc and Subject are open for editing rather than summed up in one line.
    expanded: bool,
    /// Cc and Bcc have their rows, once asked for or holding addresses.
    cc_shown: bool,
    bcc_shown: bool,
    /// The formatting buttons are out over the bottom bar.
    formatting: bool,
    /// The quoted message shows under the text: not while the original is in view above the pane.
    quote_shown: bool,
    /// Changed since it was last kept in the store.
    unkept: bool,
    /// How often it changed, for a write to tell whether it did since.
    changes: u64,
    writes: Writes,
    /// The store has it, or had it.
    kept: bool,
    /// Kept in the store since it was last saved to the server: the autosaves since then.
    unsaved_on_server: Option<u32>,
    /// The autosaves in a row that couldn't keep it; the second is reported.
    failed_keeps: u32,
    /// The time of day it was last kept at.
    saved: Option<String>,
    /// Why the last Send didn't go, until the recipients change.
    problem: Option<String>,
    dragged_in: DraggedIn,
    /// They are over the message's text, where images go inline.
    over_text: bool,
    /// The keys there are for the sender and the recipients.
    keys: KeyStatus,
    /// The user turned Encrypt or Sign on or off, so recipients no longer decide.
    protection_chosen: bool,
    /// The recipients not to look up online: those the draft opened with, and those added since
    /// whose keys were asked for. Only an address being added is looked up.
    looked_up: HashSet<String>,
    stands: Stands,
    /// Where the text stood before that, unless the draft was brought to the front in Large.
    in_panel: Option<InPanel>,
    /// The drafts in the panel's strip, this one among them.
    tabs: Vec<OpenDraft>,
    /// What had the focus here last, for it to come back to.
    left_at: Option<FocusHandle>,
    focus_handle: FocusHandle,
    _autosave: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<Closed> for Compose {}
impl EventEmitter<Discarded> for Compose {}
impl EventEmitter<Sent> for Compose {}
impl EventEmitter<OpenKeySettings> for Compose {}
impl EventEmitter<StripEvent> for Compose {}

impl Focusable for Compose {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Compose {
    /// Opens `draft`. A reply starts in its text with the headers summed up; anything else
    /// starts in To. A draft kept before, or one that starts encrypted, keeps its Encrypt and
    /// Sign; the keys decide them for a new one. Only a new draft drops Sign for want of a key.
    pub fn new(mail: Entity<Mail>, draft: LocalDraft, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let kept = mail
            .read(cx)
            .store()
            .draft_state(draft.id)
            .ok()
            .flatten()
            .is_some();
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
            let mut subject = InputState::new(window, cx).placeholder(text!("mail.subject"));
            subject.set_value(draft.subject.clone(), window, cx);
            subject
        });
        let body = cx.new(|cx| {
            let mut body = Editor::new(
                draft.text.clone(),
                draft.plain,
                text!("compose.message"),
                window,
                cx,
            );
            body.show_images(&draft.inline, cx);
            body
        });
        let mut subscriptions = vec![settings::on_change(window, cx, |this: &mut Self, window, cx| {
            this.subject.update(cx, |subject, cx| {
                subject.set_placeholder(text!("mail.subject"), window, cx);
            });
            this.body.update(cx, |body, cx| {
                body.set_placeholder(text!("compose.message"), cx);
            });
        })];
        for field in [&to, &cc, &bcc] {
            subscriptions.push(
                cx.subscribe_in(
                    field,
                    window,
                    |this, _, event: &RecipientEvent, _, cx| match event {
                        RecipientEvent::Changed => {
                            this.recheck_problem(cx);
                            this.check_keys(cx);
                            this.changed(cx);
                        }
                        RecipientEvent::Focused => this.expand(cx),
                    },
                ),
            );
        }
        subscriptions.push(
            cx.subscribe_in(
                &subject,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => this.typed(window, cx),
                    InputEvent::Focus => this.expand(cx),
                    InputEvent::PressEnter { .. } | InputEvent::Blur => {}
                },
            ),
        );
        subscriptions.push(
            cx.subscribe_in(
                &body,
                window,
                |this, body, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => {
                        this.draft.plain = body.read(cx).is_plain();
                        this.typed(window, cx);
                    }
                    InputEvent::Focus => {
                        this.expanded = this.is_new();
                        cx.notify();
                    }
                    InputEvent::PressEnter { .. } | InputEvent::Blur => {}
                },
            ),
        );
        let spelling = cx.new(|cx| Spelling::new(mail.clone(), cx));
        subscriptions.push(cx.observe(&spelling, |this, _, cx| this.underline_misspelt(cx)));
        subscriptions.push(cx.observe_in(&subject, window, |this, _, window, cx| {
            this.caret_moved(window, cx);
        }));
        subscriptions.push(cx.observe_in(&body, window, |this, _, window, cx| {
            this.caret_moved(window, cx);
        }));
        subscriptions.push(cx.observe_global::<gpui_kit::component::Theme>(Self::underline_misspelt));
        subscriptions.push(cx.subscribe_in(
            &mail,
            window,
            |this, _, event: &MailEvent, window, cx| match event {
                MailEvent::KeysLookedUp => this.refresh_keys(cx),
                MailEvent::FilesWaiting(draft) if *draft == this.draft.id => this.take_files(window, cx),
                _ => {}
            },
        ));
        subscriptions.push(cx.on_release(|this, cx| this.flush(cx).detach()));
        subscriptions.push(cx.on_app_quit(|this, cx| this.flush(cx)));
        let autosave = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(AUTOSAVE).await;
                let Ok(saving) = this.update(cx, Compose::autosave) else {
                    break;
                };
                saving.await;
            }
        });
        let stands = match draft.answers {
            None => Stands::Panel(ComposeCorner::default()),
            Some(_) => Stands::Reader,
        };
        let answering =
            matches!(draft.answers, Some((_, Answer::Reply | Answer::ReplyAll))) && !draft.to.is_empty();
        let looked_up = draft
            .recipients()
            .into_iter()
            .map(|address| address.email)
            .collect();
        let (cc_shown, bcc_shown) = (!draft.cc.is_empty(), !draft.bcc.is_empty());
        let mut compose = Self {
            mail,
            draft,
            from: cx.focus_handle(),
            to,
            cc,
            bcc,
            subject,
            body,
            spelling,
            typing: None,
            expanded: !answering,
            cc_shown,
            bcc_shown,
            formatting: false,
            quote_shown: true,
            unkept: false,
            changes: 0,
            writes: Writes::default(),
            kept,
            unsaved_on_server: None,
            failed_keeps: 0,
            saved: None,
            problem: None,
            dragged_in: None,
            over_text: false,
            keys: KeyStatus::default(),
            protection_chosen,
            looked_up,
            stands,
            in_panel: None,
            tabs: Vec::new(),
            left_at: None,
            focus_handle: cx.focus_handle(),
            _autosave: autosave,
            _subscriptions: subscriptions,
        };
        compose.check_spelling(cx);
        compose.check_keys(cx);
        if !kept && !compose.keys.own {
            compose.draft.sign = false;
        }
        if answering {
            compose.body.update(cx, |body, cx| body.focus(window, cx));
        } else {
            compose.to.update(cx, |to, cx| to.focus(window, cx));
        }
        compose.take_files(window, cx);
        compose
    }

    /// The draft as its fields stand, with the images it still shows.
    pub fn draft(&self, cx: &App) -> LocalDraft {
        let text = self.body.read(cx).document().clone();
        let inline = self.shown_images(&text).cloned().collect();
        LocalDraft {
            quoted: self.draft.quoted.clone(),
            quoted_html: self.draft.quoted_html.clone(),
            written_html: self.written_html(&text).to_owned(),
            inline,
            text,
            ..self.headers(cx)
        }
    }

    /// The HTML an agent wrote, while `text` is still the plain text made from it: once the user
    /// changes that, their text is what goes.
    fn written_html(&self, text: &Document) -> &str {
        if !self.draft.plain && *text == self.draft.text {
            &self.draft.written_html
        } else {
            ""
        }
    }

    /// The images the draft, with `text` typed, still shows: in the text or an agent's HTML, or
    /// in the quoted original it answers or forwards, which a plain draft quotes as text.
    fn shown_images<'a>(&'a self, text: &'a Document) -> impl Iterator<Item = &'a InlineImage> {
        let quoted_html = if self.draft.plain {
            ""
        } else {
            &self.draft.quoted_html
        };
        mail_mime::shown_images(&self.draft.inline, text, self.written_html(text), quoted_html)
    }

    /// The draft without its text, quote and images: cheap enough for every frame.
    fn headers(&self, cx: &App) -> LocalDraft {
        let draft = &self.draft;
        LocalDraft {
            id: draft.id,
            account: draft.account,
            answers: draft.answers,
            from: draft.from.clone(),
            to: self.to.read(cx).addresses(cx),
            cc: self.cc.read(cx).addresses(cx),
            bcc: self.bcc.read(cx).addresses(cx),
            subject: self.subject.read(cx).value().to_string(),
            text: Document::default(),
            plain: draft.plain,
            quoted: String::new(),
            quoted_html: String::new(),
            written_html: String::new(),
            inline: Vec::new(),
            in_reply_to: draft.in_reply_to.clone(),
            references: draft.references.clone(),
            attachments: draft.attachments.clone(),
            sending: draft.sending,
            encrypt: draft.encrypt,
            sign: draft.sign,
        }
    }

    /// Keeps a refusal true to the recipients. While an address is still being typed, a new one
    /// is not said.
    fn recheck_problem(&mut self, cx: &mut Context<Self>) {
        let Some(said) = self.problem.take() else {
            return;
        };
        let typing = [&self.to, &self.cc, &self.bcc].into_iter().any(|field| {
            let field = field.read(cx);
            field.addresses(cx).len() > field.finished().len()
        });
        self.problem = before_sending(&self.headers(cx))
            .err()
            .filter(|problem| !typing || *problem == said);
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        self.unkept = true;
        self.changes += 1;
        self.check_spelling(cx);
        self.underline_misspelt(cx);
        cx.notify();
    }

    /// Looks up the keys for the draft's addresses and, unless the user chose, encrypts and signs
    /// it when they allow. A draft whose protection was chosen keeps it whatever keys there are,
    /// until the user turns it off, so it never goes out with less.
    fn check_keys(&mut self, cx: &mut Context<Self>) {
        let draft = self.headers(cx);
        self.look_up_keys(&draft, cx);
        let auto_encrypt = self.mail.read(cx).settings().auto_encrypt;
        if !self.protection_chosen {
            let protect = protected_by_default(&self.keys, &draft, auto_encrypt);
            self.draft.encrypt = protect;
            self.draft.sign = protect && self.keys.own;
        }
        self.find_keys(cx);
    }

    fn look_up_keys(&mut self, draft: &LocalDraft, cx: &mut Context<Self>) {
        let recipients = draft.recipients();
        self.keys = self
            .mail
            .update(cx, |mail, _| mail.key_status(&draft.from.email, &recipients));
    }

    /// Looks up online the keys of the recipients added without one, typed in full rather than
    /// still being typed, then has the keys checked again: by the editor the draft has by then, as
    /// this one may be gone.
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
        let mail = self.mail.downgrade();
        cx.spawn(async move |_, cx| {
            if finding.await {
                mail.update(cx, |_, cx| cx.emit(MailEvent::KeysLookedUp)).ok();
            }
        })
        .detach();
    }

    /// Checks the keys again, once they may have changed. Encrypt and Sign that this turns on or
    /// off are kept in the store, so the draft reopens as it was last shown.
    pub fn refresh_keys(&mut self, cx: &mut Context<Self>) {
        let before = (self.draft.encrypt, self.draft.sign);
        self.check_keys(cx);
        if (self.draft.encrypt, self.draft.sign) != before {
            self.changed(cx);
        }
        cx.notify();
    }

    fn toggle_encrypt(&mut self, cx: &mut Context<Self>) {
        if encrypt_offered(&self.keys) || self.draft.encrypt {
            self.protection_chosen = true;
            self.draft.encrypt = !self.draft.encrypt;
            self.changed(cx);
        }
    }

    fn toggle_sign(&mut self, cx: &mut Context<Self>) {
        if self.keys.own || self.draft.sign {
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

    /// Opens the fields while one of them has focus and, in an answer, sums them up once the text
    /// has it, however the focus got there.
    fn follow_focus(&mut self, window: &Window, cx: &App) {
        if self.focus_handle.contains_focused(window, cx) {
            self.left_at = window.focused(cx);
        }
        if self.body.focus_handle(cx).is_focused(window) {
            self.expanded = self.is_new();
        } else if self.from.is_focused(window)
            || self.subject.focus_handle(cx).is_focused(window)
            || [&self.to, &self.cc, &self.bcc]
                .iter()
                .any(|field| field.read(cx).is_focused(window, cx))
        {
            self.expanded = true;
        }
    }

    pub fn draft_id(&self) -> u64 {
        self.draft.id
    }

    /// The original this draft answers or forwards.
    pub fn answers(&self) -> Option<MessageId> {
        self.draft.answers.map(|(message, _)| message)
    }

    /// The original this draft answers or forwards, and which of the two.
    pub(crate) fn answering(&self) -> Option<(MessageId, Answer)> {
        self.draft.answers
    }

    /// It answers and forwards nothing.
    pub(crate) fn is_new(&self) -> bool {
        self.draft.answers.is_none()
    }

    /// It is one of the drafts of the strip: a new message, or a reply that is in the panel.
    pub(crate) fn in_strip(&self) -> bool {
        self.is_new() || self.floats()
    }

    pub(crate) fn stands(&self) -> Stands {
        self.stands
    }

    /// Has it stand elsewhere. The caller draws it there.
    pub(crate) fn stand(&mut self, stands: Stands) {
        self.stands = stands;
        // No original is in view over a panel.
        self.quote_shown |= self.floats();
    }

    /// Whether the message stands in the panel over the window, and not in the sheet.
    pub(crate) fn floats(&self) -> bool {
        self.stands != Stands::Reader
    }

    pub(crate) fn is_large(&self) -> bool {
        matches!(self.stands, Stands::Large(_))
    }

    /// The drafts in the strip, as of its last render.
    pub(crate) fn tabs(&self) -> &[OpenDraft] {
        &self.tabs
    }

    pub(crate) fn show_tabs(&mut self, tabs: Vec<OpenDraft>) {
        self.tabs = tabs;
    }

    /// What the strip calls the message: its subject, once it has one.
    pub(crate) fn name(&self, cx: &App) -> SharedString {
        let subject = self.subject.read(cx).value();
        if subject.trim().is_empty() {
            self.title()
        } else {
            subject
        }
    }

    /// The message as the panel's strip knows it.
    pub(crate) fn as_open(&self, cx: &App) -> OpenDraft {
        let untouched = self.is_blank() && !self.is_new();
        OpenDraft {
            id: self.draft.id,
            account: self.draft.account,
            name: self.name(cx),
            blank: self.is_blank().then(|| self.draft.to.clone()),
            protection_chosen: self.protection_chosen,
            answers: self.draft.answers,
            untouched: untouched.then(|| Rc::new(self.draft.clone())),
        }
    }

    #[cfg(test)]
    pub(crate) fn body(&self) -> &Entity<Editor> {
        &self.body
    }

    /// Puts the focus back where it last was here, or else in the text.
    pub(crate) fn focus_where_left(&self, window: &mut Window, cx: &mut Context<Self>) {
        let here = |left: &&FocusHandle| self.focus_handle.contains(left, window);
        match self.left_at.clone().as_ref().filter(here) {
            Some(left) => left.focus(window, cx),
            None => self.body.update(cx, |body, cx| body.focus(window, cx)),
        }
    }

    /// Goes on with a draft brought back to the front as it `was`: its recipients decide on Encrypt and
    /// Sign unless the user had, and the caret is at the end of its text.
    pub(crate) fn resume(&mut self, was: &OpenDraft, window: &mut Window, cx: &mut Context<Self>) {
        self.protection_chosen = was.protection_chosen;
        self.refresh_keys(cx);
        if self.is_blank() {
            return;
        }
        self.body.update(cx, |body, cx| {
            body.move_to_end(cx);
            body.focus(window, cx);
        });
    }

    pub(crate) fn focus_text(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.body.update(cx, |body, cx| body.focus(window, cx));
    }

    /// Takes the panel to Large, or back. The text wraps at another width in Large, so what was in
    /// view is put back there, unless the caret has moved: then the text keeps that in view.
    pub(crate) fn toggle_large(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.stands = match self.stands {
            Stands::Panel(corner) => Stands::Large(corner),
            Stands::Large(corner) => Stands::Panel(corner),
            Stands::Reader => return,
        };
        let body = self.body.read(cx);
        let selected = body.selected_range();
        if self.is_large() {
            self.in_panel = Some(InPanel {
                scroll: body.scroll_offset(),
                selected,
            });
            if !self.focus_handle.contains_focused(window, cx) {
                self.focus_where_left(window, cx);
            }
        } else if let Some(before) = self.in_panel.take()
            && before.selected == selected
        {
            self.body
                .update(cx, |body, cx| body.set_scroll_offset(before.scroll, cx));
        }
        cx.notify();
    }

    /// Esc: back to the panel from Large, else folded away, or closed with the draft of an answer kept.
    fn step_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_large() {
            self.toggle_large(window, cx);
        } else if self.in_strip() {
            cx.emit(StripEvent::Fold);
        } else {
            self.ask_close(window, cx);
        }
    }

    fn step_draft(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.in_strip() {
            cx.emit(StripEvent::Step { forward });
        }
    }

    /// Nobody has written in it, so nothing of it is kept.
    pub(crate) fn is_blank(&self) -> bool {
        !self.kept && !self.unkept
    }

    /// The store has it as it stands.
    pub(crate) fn is_kept(&self) -> bool {
        self.kept && !self.unkept
    }

    /// There is typing in it that the store doesn't have.
    pub(crate) fn is_unkept(&self) -> bool {
        self.unkept
    }

    /// A new message of `account` to nobody yet, which nobody has written in.
    pub fn is_untouched_new(&self, account: AccountId) -> bool {
        self.draft.account == account && self.is_new() && self.is_blank() && self.draft.to.is_empty()
    }

    /// Shows the quoted message under the text, or leaves it to the original in view above.
    pub fn show_quote(&mut self, shown: bool) {
        self.quote_shown = shown;
    }

    /// Opens the Cc or Bcc row and puts the caret in it.
    fn show_copy_row(&mut self, bcc: bool, window: &mut Window, cx: &mut Context<Self>) {
        let field = if bcc {
            self.bcc_shown = true;
            &self.bcc
        } else {
            self.cc_shown = true;
            &self.cc
        };
        field.update(cx, |field, cx| field.focus(window, cx));
        self.expanded = true;
        cx.notify();
    }

    pub(crate) fn edit_recipients(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.expand(cx);
        self.to.update(cx, |to, cx| to.focus(window, cx));
    }

    fn choose_from(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.picks_from(cx) {
            self.expand(cx);
            self.from.focus(window, cx);
        }
    }

    /// The identities the draft's account sends as.
    fn identities(&self, cx: &App) -> Vec<Identity> {
        self.mail
            .read(cx)
            .identities(self.draft.account)
            .map_or_else(Vec::new, Identities::all)
    }

    /// Whether there is an identity to send the draft as other than the one it has.
    fn picks_from(&self, cx: &App) -> bool {
        let from = &self.draft.from.email;
        self.identities(cx)
            .iter()
            .any(|identity| !identity.email.eq_ignore_ascii_case(from))
    }

    /// Sends the draft as `identity`: its address now, its signature and Reply-To as it goes.
    fn send_as(&mut self, identity: &Identity, cx: &mut Context<Self>) {
        self.draft.from = identity.address();
        self.check_keys(cx);
        self.changed(cx);
    }

    /// The task is done once the draft is kept, or couldn't be.
    fn autosave(&mut self, cx: &mut Context<Self>) -> Task<()> {
        if self.unkept {
            let keeping = self.keep(cx);
            return cx.spawn(async move |this, cx| {
                if let Err(problem) = keeping.await {
                    this.update(cx, |this, cx| {
                        if this.failed_keeps == 2 {
                            this.report(&problem, cx);
                        }
                    })
                    .ok();
                }
            });
        }
        if let Some(quiet) = self.unsaved_on_server.as_mut() {
            *quiet += 1;
            if *quiet >= PAUSE {
                self.save_to_server(cx).detach();
            }
        }
        Task::ready(())
    }

    /// Keeps the draft in the store as it stands now, off the UI thread. What is typed meanwhile is still
    /// to be kept.
    pub(crate) fn keep(&mut self, cx: &mut Context<Self>) -> Task<Result<(), String>> {
        let changes = self.changes;
        let (turn, write) = self.writes.later(self.draft(cx));
        let writing = self.mail.read(cx).on_own_store(cx, write);
        cx.spawn(async move |this, cx| {
            let written = writing.await;
            this.update(cx, |this, cx| {
                if turn <= this.writes.given_up {
                    return Ok(());
                }
                cx.notify();
                match written {
                    Ok(true) => this.kept_as_of(changes),
                    Ok(false) => {}
                    Err(problem) => {
                        this.failed_keeps += 1;
                        return Err(problem);
                    }
                }
                Ok(())
            })
            .unwrap_or(Ok(()))
        })
    }

    /// [`Self::keep`] at once, for when the editor goes and nothing can wait for it.
    fn keep_now(&mut self, cx: &mut App) -> Result<(), String> {
        self.writes.give_up();
        let draft = self.draft(cx);
        if let Err(problem) = self.mail.update(cx, |mail, _| mail.keep_draft(&draft)) {
            self.failed_keeps += 1;
            return Err(problem);
        }
        self.kept_as_of(self.changes);
        Ok(())
    }

    /// The store has the draft as it was after `changes` changes.
    fn kept_as_of(&mut self, changes: u64) {
        self.saved = Some(format::time(SystemTime::now(), &TimeZone::system()));
        self.unkept &= self.changes != changes;
        self.kept = true;
        self.unsaved_on_server = Some(0);
        self.failed_keeps = 0;
    }

    fn report(&self, problem: &str, cx: &mut App) {
        let problem = text!("compose.not_saved", problem = problem);
        self.mail
            .update(cx, |_, cx| cx.emit(MailEvent::Problem(problem.into())));
    }

    fn save_to_server(&mut self, cx: &mut App) -> Task<()> {
        self.unsaved_on_server = None;
        let draft = self.draft(cx);
        self.mail
            .update(cx, |mail, cx| mail.queue_draft_for_server(draft, cx))
    }

    /// Keeps the draft here and starts saving it to the server, as far as it isn't already: the
    /// task is done once the save is queued. Whatever doesn't get queued, the next start saves.
    fn flush(&mut self, cx: &mut App) -> Task<()> {
        if self.unkept
            && let Err(problem) = self.keep_now(cx)
        {
            self.report(&problem, cx);
        }
        if self.unsaved_on_server.is_some() {
            self.save_to_server(cx)
        } else {
            Task::ready(())
        }
    }

    /// Keeps the draft, here and on the server, for its editor to go.
    pub(crate) fn put_away(&mut self, cx: &mut Context<Self>) {
        self.flush(cx).detach();
    }

    /// [`Self::put_away`], and closes the pane.
    fn close(&mut self, cx: &mut Context<Self>) {
        self.put_away(cx);
        cx.emit(Closed);
    }

    /// [`Self::close`] as the user asks for it, once the draft is kept off the UI thread: one that can't be
    /// saved is closed only once they say so.
    pub(crate) fn ask_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.unkept {
            self.close(cx);
            return;
        }
        let keeping = self.keep(cx);
        cx.spawn_in(window, async move |this, cx| {
            let kept = keeping.await;
            this.update_in(cx, |this, window, cx| match kept {
                Ok(()) => this.ask_close(window, cx),
                Err(_) => this.ask_unsaved(window, cx),
            })
            .ok();
        })
        .detach();
    }

    /// Asks whether to close the draft, which can't be saved, without it.
    pub(crate) fn ask_unsaved(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let this = this.clone();
            alert
                .title(text!("compose.ask.unsaved"))
                .description(text!("compose.ask.unsaved_note"))
                .ok_text(text!("compose.ask.close_anyway"))
                .ok_variant(ButtonVariant::Danger)
                .cancel_text(text!("compose.ask.keep_editing"))
                .show_cancel(true)
                .on_ok(move |_, _, cx| {
                    this.update(cx, Self::close).ok();
                    true
                })
        });
    }

    /// Asks when to send the draft, then sends it then.
    fn send_later(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        crate::later::pick(
            text!("compose.send_at"),
            text!("compose.schedule"),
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
                self.problem = Some(problem);
                cx.notify();
                self.edit_recipients(window, cx);
                return;
            }
        };
        self.look_up_keys(&draft, cx);
        if let Some((problem, _)) = key_notes(&draft, &self.keys)
            .lines
            .into_iter()
            .find(|(_, blocks)| *blocks)
        {
            window.push_notification(problem, cx);
            cx.notify();
            return;
        }
        if let Some(check) = checks.into_iter().find(|check| !confirmed.contains(check)) {
            let mut confirmed = confirmed.to_vec();
            confirmed.push(check);
            self.ask(check, confirmed, at, window, cx);
            return;
        }
        let id = draft.id;
        self.writes.give_up();
        let handed_over = self.mail.update(cx, |mail, cx| match at {
            Some(at) => mail.schedule(draft, at, cx).map(|()| Duration::ZERO),
            None => mail.send(draft, cx),
        });
        match handed_over {
            Ok(window) => {
                self.unkept = false;
                self.unsaved_on_server = None;
                cx.emit(Sent {
                    draft: id,
                    window,
                    scheduled: at,
                });
            }
            Err(error) => window.push_notification(text!("compose.not_sent", error = error), cx),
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
                text!("compose.ask.no_subject"),
                text!("compose.ask.no_subject_note"),
                text!("compose.send"),
            ),
            Check::ForgottenAttachment => (
                text!("compose.ask.no_attachment"),
                text!("compose.ask.no_attachment_note"),
                text!("compose.ask.send_anyway"),
            ),
        };
        let this = cx.weak_entity();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let this = this.clone();
            let confirmed = confirmed.clone();
            alert
                .title(title.clone())
                .description(description.clone())
                .ok_text(send.clone())
                .cancel_text(text!("compose.ask.keep_editing"))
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
                .title(text!("compose.ask.discard"))
                .description(text!("compose.ask.discard_note"))
                .ok_text(text!("compose.ask.discard_button"))
                .ok_variant(ButtonVariant::Danger)
                .cancel_text(text!("compose.ask.keep_editing"))
                .show_cancel(true)
                .on_ok(move |_, _, cx| {
                    this.update(cx, |this, cx| {
                        let (account, id) = (this.draft.account, this.draft.id);
                        this.unkept = false;
                        this.unsaved_on_server = None;
                        this.writes.give_up();
                        this.mail
                            .update(cx, |mail, cx| mail.discard_draft(account, id, cx));
                        cx.emit(Discarded);
                        cx.emit(Closed);
                    })
                    .ok();
                    true
                })
        });
    }

    fn pick_files(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(text!("compose.attach_button")),
        });
        let (mail, draft) = (self.mail.downgrade(), self.draft.id);
        cx.spawn(async move |_, cx| {
            if let Ok(Ok(Some(paths))) = picked.await {
                mail.update(cx, |mail, cx| {
                    mail.bring_files(draft, NewFiles::Attached(paths), cx);
                })
                .ok();
            }
        })
        .detach();
    }

    /// Takes the files that wait for the draft.
    fn take_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let waiting = self
            .mail
            .update(cx, |mail, _| mail.files_waiting.remove(&self.draft.id));
        for files in waiting.unwrap_or_default() {
            match files {
                NewFiles::Attached(paths) => self.attach(paths, window, cx),
                NewFiles::InText(paths) => self.drop_into_text(paths, window, cx),
            }
        }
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
                    kept: None,
                }),
                Ok(_) => window.push_notification(text!("attachment.is_folder", name = name), cx),
                Err(error) => {
                    window.push_notification(text!("attachment.cant_attach", name = name, error = error), cx);
                }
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

    /// Applies `format` to the selection in the text of a rich draft.
    fn format(&mut self, format: Format, window: &mut Window, cx: &mut Context<Self>) {
        if self.draft.plain {
            return;
        }
        self.body.update(cx, |body, cx| {
            match format {
                Format::Bold => body.toggle_style(Style::Bold, cx),
                Format::Italic => body.toggle_style(Style::Italic, cx),
                Format::Bullets => body.toggle_block(Block::Bullet, cx),
                Format::Numbers => body.toggle_block(Block::Number, cx),
                Format::Link => link::edit(&cx.entity(), body.link(), window, cx),
            }
            if format != Format::Link {
                body.focus(window, cx);
            }
        });
    }

    /// Switches between plain text and formatting. The text loses its formatting on the way to plain text, which
    /// undo brings back.
    fn toggle_plain(&mut self, cx: &mut Context<Self>) {
        let plain = !self.draft.plain;
        self.body.update(cx, |body, cx| body.set_plain(plain, cx));
    }

    /// Puts pasted images into the text of a rich draft; whether there were any.
    fn paste(&mut self, item: &ClipboardItem, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.draft.plain {
            return false;
        }
        let mut images = Vec::new();
        let mut files = Vec::new();
        let mut refused = false;
        for entry in item.entries() {
            match entry {
                ClipboardEntry::Image(image) if !fits_inline(image.bytes.len()) => {
                    refused = true;
                    window.push_notification(
                        text!("compose.pasted_too_large", size = format::format_size(INLINE_MAX)),
                        cx,
                    );
                }
                ClipboardEntry::Image(image) => {
                    let content_type = image.format.mime_type();
                    let name = format!("image.{}", content_type.trim_start_matches("image/"));
                    images.extend(inline_image(name, content_type, image.bytes.clone()));
                }
                ClipboardEntry::ExternalPaths(paths) => files.extend(paths.paths().iter().cloned()),
                ClipboardEntry::String(_) => {}
            }
        }
        if images.is_empty() && files.is_empty() {
            return refused;
        }
        self.show_images(images, window, cx);
        self.drop_into_text(files, window, cx);
        true
    }

    /// Shows the images among `paths` in the text of a rich draft, read off the UI thread, and
    /// attaches the other files and the images too large to show.
    fn drop_into_text(&mut self, paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let (images, mut files): (Vec<PathBuf>, Vec<PathBuf>) = paths.into_iter().partition(|path| {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            !self.draft.plain && INLINE_TYPES.contains(&mail_mime::content_type(&name))
        });
        let (images, large): (Vec<PathBuf>, Vec<PathBuf>) = images
            .into_iter()
            .partition(|path| std::fs::metadata(path).map_or(true, |file| file.len() <= INLINE_MAX));
        for path in &large {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            window.push_notification(
                text!(
                    "compose.image_too_large",
                    name = name,
                    size = format::format_size(INLINE_MAX)
                ),
                cx,
            );
        }
        files.extend(large);
        if !files.is_empty() {
            self.attach(files, window, cx);
        }
        if images.is_empty() {
            return;
        }
        let (mail, draft) = (self.mail.downgrade(), self.draft.id);
        let paths = images.clone();
        let reading = cx.background_spawn(async move {
            images
                .into_iter()
                .map(|path| {
                    let name = path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned();
                    std::fs::read(&path)
                        .map(|bytes| inline_image(name.clone(), mail_mime::content_type(&name), bytes))
                        .map_err(|error| text!("attachment.cant_add", name = name, error = error))
                })
                .collect::<Vec<_>>()
        });
        cx.spawn_in(window, async move |this, cx| {
            let read = reading.await;
            let shown = this.update_in(cx, |this, window, cx| {
                let mut images = Vec::new();
                for image in read {
                    match image {
                        Ok(image) => images.extend(image),
                        Err(problem) => window.push_notification(problem, cx),
                    }
                }
                this.show_images(images, window, cx);
            });
            if shown.is_err() {
                mail.update(cx, |mail, cx| {
                    mail.bring_files(draft, NewFiles::InText(paths), cx);
                })
                .ok();
            }
        })
        .detach();
    }

    /// Adds `images` to the draft and shows them in its text where the caret is.
    fn show_images(&mut self, images: Vec<InlineImage>, window: &mut Window, cx: &mut Context<Self>) {
        if images.is_empty() {
            return;
        }
        let mut shown = Document::default();
        for image in &images {
            let end = shown.as_str().len();
            shown.replace(end..end, &Document::image(&image.content_id, &image.name));
            let end = shown.as_str().len();
            shown.replace(end..end, &"\n".into());
        }
        self.draft.inline.extend(images);
        self.body.update(cx, |body, cx| {
            body.insert(&shown, cx);
            body.show_images(&self.draft.inline, cx);
            body.focus(window, cx);
        });
        // At once, rather than with the next autosave: closing or sending then has no image left to write, which
        // it does on the UI thread.
        self.keep(cx).detach();
    }

    fn title(&self) -> SharedString {
        match self.draft.answers {
            None => text!("compose.title.new"),
            Some((_, Answer::Reply)) => text!("compose.title.reply"),
            Some((_, Answer::ReplyAll)) => text!("compose.title.reply_all"),
            Some((_, Answer::Forward)) => text!("compose.title.forward"),
        }
    }

    /// The panel's strip, or the title of a reply under its message with the way to the panel and Close
    /// at its right.
    fn render_title(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        if self.in_strip() {
            return compose_panel::strip(self, window, cx).into_any_element();
        }
        let space = cx.theme().spacing_tokens();
        h_flex()
            .px(space.xl)
            .pt(space.md)
            .gap(space.xs)
            .child(div().flex_1().text_role(TextRole::PaneTitle).child(self.title()))
            .child(
                Button::new("compose-pop-out")
                    .ghost()
                    .small()
                    .icon(Icon::new(IconName::PictureInPicture2))
                    .accessibility_label(text!("compose.pop_out"))
                    .hint(Hint::new(text!("compose.pop_out")), cx)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(StripEvent::PopOut))),
            )
            .child(
                Button::new("compose-close")
                    .ghost()
                    .small()
                    .icon(Icon::new(IconName::Close))
                    .accessibility_label(text!("compose.close"))
                    .hint(Hint::new(text!("compose.close")).key(&Close, KEY_CONTEXT), cx)
                    .on_click(cx.listener(|this, _, window, cx| this.ask_close(window, cx))),
            )
            .into_any_element()
    }

    /// What the lock's tooltip says: what being encrypted means, or why it isn't.
    fn encrypt_tooltip(&self) -> SharedString {
        let encrypt = self.draft.encrypt;
        if !encrypt && !encrypt_offered(&self.keys) && !self.keys.own {
            return text!("compose.encrypt.needs_key");
        }
        let offers_sign = self.keys.own && !encrypt && !self.draft.sign;
        let state = match (self.keys.missing.is_empty(), encrypt) {
            (true, true) => return text!("compose.encrypt.on"),
            (true, false) if !offers_sign => return text!("compose.encrypt.off"),
            (_, false) => text!("compose.encrypt.off_because"),
            (false, true) => text!("compose.encrypt.cant_yet"),
        };
        let sentences: Vec<_> = [state]
            .into_iter()
            .chain(lacking(&self.keys))
            .chain(offers_sign.then(|| text!("compose.encrypt.right_click")))
            .collect();
        paragraph(&sentences).into()
    }

    /// When the draft was saved, or that it couldn't be.
    fn render_saved(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        let theme = cx.theme();
        let (words, colour) = if self.failed_keeps > 0 {
            (text!("compose.unsaved"), theme.danger)
        } else {
            (
                text!("compose.saved", when = self.saved.as_ref()?),
                theme.muted_foreground,
            )
        };
        Some(
            div()
                .id("compose-saved")
                .test_support()
                .aria_label(words.clone())
                .flex_none()
                .whitespace_nowrap()
                .text_role(TextRole::Meta)
                .text_color(colour)
                .child(words),
        )
    }

    /// The word's menu: signing, which the word doesn't speak of.
    fn sign_menu(
        &self,
        cx: &Context<Self>,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + use<> {
        let this = cx.weak_entity();
        move |menu, _, cx| {
            let Some(compose) = this.upgrade() else {
                return menu;
            };
            let compose = compose.read(cx);
            let (signed, offered) = (compose.draft.sign, compose.keys.own || compose.draft.sign);
            let this = this.clone();
            menu.item(
                PopupMenuItem::new(text!("compose.sign.this"))
                    .checked(signed)
                    .disabled(!offered)
                    .on_click(move |_, _, cx| {
                        this.update(cx, Self::toggle_sign).ok();
                    }),
            )
        }
    }

    /// Send with its split arrow for Send later, attach, formatting, the lock with whether the
    /// message goes encrypted, and at the far right when it was saved and Discard.
    fn render_bottom_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let (word, lock, colour) = if self.draft.encrypt {
            (text!("compose.encrypted"), IconName::Lock, theme.success)
        } else {
            (
                text!("compose.encrypt.off"),
                IconName::LockOpen,
                theme.muted_foreground,
            )
        };
        h_flex()
            .id("compose-bar")
            .test_support()
            .flex_none()
            .h(theme::compose_bar_height())
            .px(space.xl)
            .gap(space.xs)
            .child(
                ButtonGroup::new("compose-send-group")
                    .child(
                        Button::new("compose-send")
                            .primary()
                            .icon(Icon::new(IconName::Send))
                            .label(text!("compose.send"))
                            .hint(
                                Hint::new(text!("compose.send"))
                                    .key(&Send, KEY_CONTEXT)
                                    .beside_label(true),
                                cx,
                            )
                            .on_click(cx.listener(|this, _, window, cx| this.send(&[], None, window, cx))),
                    )
                    .child(
                        Button::new("compose-send-later")
                            .primary()
                            .icon(Icon::new(IconName::ChevronUp))
                            .accessibility_label(text!("compose.send_later"))
                            .hint(
                                Hint::new(text!("compose.send_later")).key(&SendLater, KEY_CONTEXT),
                                cx,
                            )
                            .on_click(cx.listener(|this, _, window, cx| this.send_later(window, cx))),
                    ),
            )
            .child(
                Button::new("compose-attach")
                    .ghost()
                    .small()
                    .icon(Icon::new(IconName::Paperclip))
                    .accessibility_label(text!("compose.attach"))
                    .hint(
                        Hint::new(text!("compose.attach")).key(&AttachFiles, KEY_CONTEXT),
                        cx,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.pick_files(cx))),
            )
            .child(
                Button::new("compose-formatting")
                    .ghost()
                    .small()
                    .icon(Icon::new(IconName::ALargeSmall))
                    .accessibility_label(text!("compose.formatting"))
                    .selected(self.formatting)
                    .toggled(self.formatting)
                    .hint(Hint::new(text!("compose.formatting")), cx)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.formatting = !this.formatting;
                        cx.notify();
                    })),
            )
            .child(
                Button::new("compose-encrypt")
                    .ghost()
                    .small()
                    .flex_none()
                    .accessibility_label(word.clone())
                    .toggled(self.draft.encrypt)
                    .child(Icon::new(lock).small().text_color(colour))
                    .child(div().whitespace_nowrap().text_color(colour).child(word))
                    .disabled(!encrypt_offered(&self.keys) && !self.draft.encrypt)
                    .hint(
                        Hint::new(self.encrypt_tooltip()).key(&ToggleEncrypt, KEY_CONTEXT),
                        cx,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_encrypt(cx)))
                    .context_menu(self.sign_menu(cx)),
            )
            .child(div().flex_1())
            .children(self.render_saved(cx))
            .child(
                Button::new("compose-discard")
                    .ghost()
                    .small()
                    .icon(Icon::new(IconName::Trash))
                    .accessibility_label(text!("compose.discard"))
                    .hint(Hint::new(text!("compose.discard")).key(&Discard, KEY_CONTEXT), cx)
                    .on_click(cx.listener(|this, _, window, cx| this.discard(window, cx))),
            )
    }

    /// The recipients and the subject, as the collapsed header line shows them.
    fn summed_up(&self, cx: &App) -> (String, String) {
        let draft = self.headers(cx);
        (
            format::recipients(&draft.recipients()),
            format::subject(Some(&draft.subject)),
        )
    }

    fn render_headers(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let picks_from = self.picks_from(cx);
        let from = (picks_from || self.mail.read(cx).accounts().len() > 1)
            .then(|| mail_mime::display_address(&self.draft.from));
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        if !self.expanded {
            let (recipients, subject) = self.summed_up(cx);
            let summary = match &from {
                Some(from) => text!(
                    "compose.summary_from",
                    from = from,
                    recipients = recipients,
                    subject = subject
                ),
                None => text!("compose.summary", recipients = recipients, subject = subject),
            };
            return h_flex()
                .id("compose-header")
                .test_support()
                .role(Role::Button)
                .aria_label(summary)
                .mx(space.xl)
                .py(space.sm)
                .gap(space.sm)
                .border_b_1()
                .border_color(theme.border)
                .cursor_pointer()
                .text_role(TextRole::List)
                .when_some(from, |header, from| {
                    header
                        .child(div().text_color(theme.muted_foreground).child(text!("mail.from")))
                        .child(div().flex_none().child(from))
                        .child(div().text_color(theme.muted_foreground).child("·"))
                })
                .child(div().text_color(theme.muted_foreground).child(text!("mail.to")))
                .child(div().min_w_0().truncate().child(recipients))
                .child(div().text_color(theme.muted_foreground).child("·"))
                .child(div().flex_1().min_w_0().truncate().child(subject))
                .on_click(cx.listener(|this, _, window, cx| this.edit_recipients(window, cx)))
                .into_any_element();
        }
        let labels = [
            text!("mail.from"),
            text!("mail.to"),
            text!("mail.cc"),
            text!("mail.bcc"),
            text!("mail.subject"),
        ];
        let label_width = theme::compose_label_width()
            .to_pixels(window.rem_size())
            .max(theme::widest_label(labels, window));
        let row = |label: SharedString, focused: bool, field: AnyElement| {
            h_flex()
                .gap(space.sm)
                .min_h(theme::compose_row_height())
                .border_b_1()
                .border_color(if focused { theme.ring } else { theme.border })
                .child(
                    div()
                        .w(label_width)
                        .flex_none()
                        .text_role(TextRole::List)
                        .text_color(theme.muted_foreground)
                        .child(label),
                )
                .child(div().flex_1().min_w_0().child(field))
        };
        let copy_toggle = |id: &'static str, label: SharedString, name: SharedString, shown: bool| {
            (!shown).then(|| {
                Button::new(id)
                    .ghost()
                    .small()
                    .label(label)
                    .accessibility_label(name)
            })
        };
        let focused = |field: &Entity<RecipientInput>| field.read(cx).is_focused(window, cx);
        let to = row(
            text!("mail.to"),
            focused(&self.to),
            self.to.clone().into_any_element(),
        )
        .children(
            copy_toggle(
                "compose-show-cc",
                text!("mail.cc"),
                text!("compose.add_cc"),
                self.cc_shown,
            )
            .map(|cc| cc.on_click(cx.listener(|this, _, window, cx| this.show_copy_row(false, window, cx)))),
        )
        .children(
            copy_toggle(
                "compose-show-bcc",
                text!("mail.bcc"),
                text!("compose.add_bcc"),
                self.bcc_shown,
            )
            .map(|bcc| bcc.on_click(cx.listener(|this, _, window, cx| this.show_copy_row(true, window, cx)))),
        );
        v_flex()
            .px(space.xl)
            .when_some(from, |rows, from| {
                let from = if picks_from {
                    self.render_from(&from, cx).into_any_element()
                } else {
                    div().child(from).into_any_element()
                };
                rows.child(row(text!("mail.from"), false, from))
            })
            .child(to)
            .when(self.cc_shown, |rows| {
                rows.child(row(
                    text!("mail.cc"),
                    focused(&self.cc),
                    self.cc.clone().into_any_element(),
                ))
            })
            .when(self.bcc_shown, |rows| {
                rows.child(row(
                    text!("mail.bcc"),
                    focused(&self.bcc),
                    self.bcc.clone().into_any_element(),
                ))
            })
            .child(row(
                text!("mail.subject"),
                self.subject.focus_handle(cx).is_focused(window),
                div()
                    .id("compose-subject")
                    .test_support()
                    .child(
                        Input::new(&self.subject)
                            .appearance(false)
                            .context_menu(Self::subject_menu(cx)),
                    )
                    .into_any_element(),
            ))
            .into_any_element()
    }

    /// The address the draft is sent from, which opens a menu of the account's identities.
    fn render_from(&self, from: &str, cx: &Context<Self>) -> impl IntoElement + use<> {
        let this = cx.weak_entity();
        Button::new("compose-from")
            .ghost()
            .small()
            .ml(-cx.theme().spacing_tokens().sm)
            .max_w_full()
            .track_focus(&self.from)
            .label(from.to_owned())
            .dropdown_caret(true)
            .accessibility_label(text!("compose.from", from = from))
            .hint(
                Hint::new(text!("compose.choose_from"))
                    .key(&ChooseFrom, KEY_CONTEXT)
                    .beside_label(true),
                cx,
            )
            .dropdown_menu(move |menu, _, cx| {
                let Some(compose) = this.upgrade() else {
                    return menu;
                };
                let compose = compose.read(cx);
                let from = &compose.draft.from.email;
                compose.identities(cx).into_iter().fold(menu, |menu, identity| {
                    let this = this.clone();
                    menu.item(
                        PopupMenuItem::new(mail_mime::display_address(&identity.address()))
                            .checked(identity.email.eq_ignore_ascii_case(from))
                            .on_click(move |_, _, cx| {
                                this.update(cx, |this, cx| this.send_as(&identity, cx)).ok();
                            }),
                    )
                })
            })
    }

    /// The signature the draft goes out with, under its text.
    fn render_signature(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let identity = self
            .mail
            .read(cx)
            .identities(self.draft.account)?
            .sending_from(&self.draft.from.email);
        let signature = SharedString::from(
            mail_mime::signature(self.body.read(cx).document().as_str(), &identity).to_owned(),
        );
        if signature.is_empty() {
            return None;
        }
        let theme = cx.theme();
        Some(
            div()
                .id("compose-signature")
                .test_support()
                .aria_label(text!("compose.signature", signature = signature))
                .flex_none()
                .max_h(theme::quote_height())
                .overflow_y_scroll()
                .mx(theme.spacing_tokens().xl)
                .pl(theme::text_inset())
                .text_role(TextRole::List)
                .text_color(theme.muted_foreground)
                .child(signature),
        )
    }

    /// The formatting buttons of a rich draft, and the switch to plain text.
    fn render_formatting(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        if !self.formatting {
            return None;
        }
        let space = cx.theme().spacing_tokens();
        let plain = self.draft.plain;
        let formats = FORMATS.map(|(format, _, id, icon)| {
            let label = format_label(format);
            Button::new(id)
                .ghost()
                .small()
                .icon(Icon::new(icon))
                .accessibility_label(label.clone())
                .hint(Hint::new(label).key(&*format_action(format), BODY_CONTEXT), cx)
                .on_click(cx.listener(move |this, _, window, cx| this.format(format, window, cx)))
        });
        Some(
            h_flex()
                .id("compose-format-bar")
                .test_support()
                .px(space.xl)
                .gap(space.xs)
                .when(!plain, |row| row.children(formats))
                .child(div().flex_1())
                .children(self.render_spelling(cx))
                .child(
                    Button::new("compose-plain")
                        .ghost()
                        .small()
                        .label(text!("compose.plain"))
                        .selected(plain)
                        .toggled(plain)
                        .hint(
                            Hint::new(text!("compose.plain"))
                                .key(&TogglePlainText, KEY_CONTEXT)
                                .beside_label(true),
                            cx,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_plain(cx))),
                ),
        )
    }

    /// [`key_notes`], and a line where the signature differs from what the bar's word says: a
    /// signed message that isn't encrypted, or an encrypted one that a key could sign.
    fn notes(&self, draft: &LocalDraft) -> Notes {
        let mut notes = key_notes(draft, &self.keys);
        let differs = match (draft.encrypt, draft.sign) {
            (true, false) => Some(text!("compose.key.sign_off")),
            (false, true) => Some(text!("compose.key.only_signed")),
            _ => None,
        };
        if let Some(line) = differs.filter(|_| self.keys.own) {
            notes.about_sign = Some(notes.lines.len());
            notes.lines.push((line, false));
        }
        notes
    }

    fn render_key_notes(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let Notes {
            mut lines,
            about_sign,
        } = self.notes(&self.headers(cx));
        lines.extend(self.problem.clone().map(|problem| (problem.into(), true)));
        if lines.is_empty() {
            return None;
        }
        let space = cx.theme().spacing_tokens();
        let mut open_settings = self.keys.lapsed.then(|| {
            Button::new("compose-key-settings")
                .ghost()
                .small()
                .flex_none()
                .label(text!("compose.open_settings"))
                .on_click(cx.listener(|_, _, _, cx| cx.emit(OpenKeySettings)))
        });
        let sign = if self.draft.sign {
            text!("compose.sign.turn_off")
        } else {
            text!("compose.sign.turn_on")
        };
        let mut sign_toggle = Some(
            Button::new("compose-sign")
                .ghost()
                .small()
                .flex_none()
                .label(sign.clone())
                .hint(
                    Hint::new(sign).key(&ToggleSign, KEY_CONTEXT).beside_label(true),
                    cx,
                )
                .on_click(cx.listener(|this, _, _, cx| this.toggle_sign(cx))),
        );
        let theme = cx.theme();
        let rows = lines.into_iter().enumerate().map(|(row, (note, blocks))| {
            let sign_toggle = (about_sign == Some(row)).then(|| sign_toggle.take()).flatten();
            h_flex()
                .gap(space.xs)
                .items_start()
                .text_color(if blocks { theme.danger } else { theme.warning })
                .child(
                    h_flex()
                        .h(TextRole::Chrome.line_height())
                        .flex_none()
                        .child(Icon::new(IconName::TriangleAlert).small()),
                )
                .child(div().flex_1().min_w_0().child(note))
                .children(sign_toggle)
                .children(open_settings.take())
        });
        Some(
            v_flex()
                .id("compose-key-note")
                .test_support()
                .mx(space.xl)
                .gap(space.xs)
                .text_role(TextRole::Chrome)
                .children(rows),
        )
    }

    /// What becomes of the formatting and images of a draft an agent wrote as HTML, whose plain
    /// text is what the pane shows.
    fn formatting_note(&self, cx: &App) -> Option<SharedString> {
        if self.draft.written_html.is_empty() {
            return None;
        }
        Some(if self.written_html(self.body.read(cx).document()).is_empty() {
            text!("compose.agent_formatting_dropped")
        } else {
            text!("compose.agent_formatting")
        })
    }

    fn render_formatting_note(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let note = self.formatting_note(cx)?;
        let theme = cx.theme();
        Some(
            div()
                .id("compose-formatting-note")
                .test_support()
                .mx(theme.spacing_tokens().xl)
                .text_role(TextRole::Chrome)
                .text_color(theme.muted_foreground)
                .child(note),
        )
    }

    fn render_quote(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let quoted = self.draft.quoted.trim_start();
        if quoted.is_empty() || !self.quote_shown {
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
                .min_h_0()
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

    /// The note on what the message carries, counting only the images the text or quote still
    /// shows.
    fn size_note(&self, cx: &App) -> (SharedString, bool) {
        let shown = self.shown_images(self.body.read(cx).document());
        let carries = LocalDraft {
            inline: shown.cloned().collect(),
            ..self.headers(cx)
        };
        let (files, images) = (carries.attachments.len(), !carries.inline.is_empty());
        attachments_note(files, images, carries.attachments_size())
    }

    fn render_attachments(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (note, too_large) = self.size_note(cx);
        if self.draft.attachments.is_empty() && !too_large {
            return None;
        }
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let chips = self.draft.attachments.iter().enumerate().map(|(index, file)| {
            Attachment::new()
                .id(SharedString::from(format!("compose-attachment-{index}")))
                .small()
                .media(AttachmentMedia::new().child(Icon::new(IconName::File)))
                .content(
                    AttachmentContent::new()
                        .title(AttachmentTitle::new(file.name.clone()))
                        .description(
                            AttachmentDescription::new(format::format_size(file.size)).tabular_figures(),
                        ),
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

impl TakesFiles for Compose {
    fn dragged_in(&mut self) -> &mut DraggedIn {
        &mut self.dragged_in
    }

    /// Files dropped on the pane: into the text when they are over it, else attached.
    fn dropped(&mut self, paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.over_text) {
            self.drop_into_text(paths, window, cx);
        } else {
            self.attach(paths, window, cx);
        }
    }
}

impl Render for Compose {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.follow_focus(window, cx);
        let space = cx.theme().spacing_tokens();
        let content = v_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .mx_auto()
            .gap(space.md)
            .when(self.is_large(), |content| {
                content.max_w(theme::compose_large_text_width().to_pixels(window.rem_size()) + space.xl * 2.)
            })
            .child(self.render_headers(window, cx))
            .child(
                div()
                    .id("compose-body")
                    .test_support()
                    .key_context(BODY_CONTEXT)
                    .flex_1()
                    .min_h(theme::compose_body_min_height())
                    .px(space.xl)
                    .on_drag_move(cx.listener(|this, event: &DragMoveEvent<ExternalPaths>, _, _| {
                        this.over_text = event.bounds.contains(&event.event.position);
                    }))
                    .capture_action(cx.listener(|this, _: &Paste, window, cx| {
                        if let Some(item) = cx.read_from_clipboard()
                            && this.paste(&item, window, cx)
                        {
                            cx.stop_propagation();
                        }
                    }))
                    .on_mouse_down(MouseButton::Right, cx.listener(Self::body_menu))
                    .child(self.body.clone()),
            )
            .children(self.render_signature(cx))
            .children(
                self.render_quote(cx)
                    .map(|quote| v_flex().min_h_0().px(space.xl).child(quote)),
            )
            .children(self.render_attachments(cx))
            .children(self.render_key_notes(cx))
            .children(self.render_formatting_note(cx))
            .children(self.render_formatting(cx))
            .child(self.render_bottom_bar(cx));
        let pane = v_flex()
            .id("compose")
            .test_support()
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus_handle)
            .size_full()
            .when(!self.in_strip(), |pane| pane.gap(space.md))
            .on_action(cx.listener(|this, _: &Send, window, cx| this.send(&[], None, window, cx)))
            .on_action(cx.listener(|this, _: &SendLater, window, cx| this.send_later(window, cx)))
            .on_action(cx.listener(|this, action: &Enter, window, cx| {
                if action.secondary {
                    this.send(&[], None, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &Close, window, cx| this.step_back(window, cx)))
            .on_action(cx.listener(|this, _: &Escape, window, cx| this.step_back(window, cx)))
            .on_action(cx.listener(|this, _: &NextDraft, _, cx| this.step_draft(true, cx)))
            .on_action(cx.listener(|this, _: &PreviousDraft, _, cx| this.step_draft(false, cx)))
            .on_action(cx.listener(|this, _: &AttachFiles, _, cx| this.pick_files(cx)))
            .on_action(cx.listener(|this, _: &Discard, window, cx| this.discard(window, cx)))
            .on_action(cx.listener(|this, _: &EditRecipients, window, cx| this.edit_recipients(window, cx)))
            .on_action(cx.listener(|this, _: &ChooseFrom, window, cx| this.choose_from(window, cx)))
            .on_action(cx.listener(|this, _: &ToggleEncrypt, _, cx| this.toggle_encrypt(cx)))
            .on_action(cx.listener(|this, _: &ToggleSign, _, cx| this.toggle_sign(cx)))
            .on_action(cx.listener(|this, _: &Bold, window, cx| this.format(Format::Bold, window, cx)))
            .on_action(cx.listener(|this, _: &Italic, window, cx| this.format(Format::Italic, window, cx)))
            .on_action(cx.listener(|this, _: &InsertLink, window, cx| this.format(Format::Link, window, cx)))
            .on_action(cx.listener(|this, _: &BulletedList, window, cx| {
                this.format(Format::Bullets, window, cx);
            }))
            .on_action(cx.listener(|this, _: &NumberedList, window, cx| {
                this.format(Format::Numbers, window, cx);
            }))
            .on_action(cx.listener(Self::show_text_menu))
            .on_action(cx.listener(Self::correct_word))
            .on_action(cx.listener(Self::add_to_dictionary))
            .on_action(cx.listener(Self::ignore_word))
            .on_action(cx.listener(|this, _: &TogglePlainText, _, cx| this.toggle_plain(cx)))
            .drag_over::<ExternalPaths>(|style, _, _, cx| style.bg(cx.theme().drop_target))
            .child(self.render_title(window, cx))
            .child(content);
        let pane = on_files(pane, cx);
        if self.floats() {
            pane.focus_trap("compose", &self.focus_handle).into_any_element()
        } else {
            pane.into_any_element()
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;
    use std::sync::mpsc;

    use engine::Address;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AnyWindowHandle, Bounds, Pixels, TestAppContext, WindowOptions};

    use super::*;
    use crate::editor::Drawn;
    use crate::keys::{self, PLAIN_TEXT as PLAIN_TEXT_KEY};

    const SELECT_ALL: &str = crate::keys::command!("a");

    /// The text of the new-message draft reopening finds.
    fn reopened_text(mail: &Entity<Mail>, account: AccountId, cx: &mut TestAppContext) -> Option<String> {
        mail.update(cx, |mail, _| mail.draft_for(account, None))
            .map(|draft| draft.text.as_str().to_owned())
    }

    #[gpui_kit::test]
    async fn closing_the_window_within_a_second_of_typing_keeps_the_text_for_reopening(
        cx: &mut TestAppContext,
    ) {
        let (_directory, mail, account, window, compose) = written("See you at nine", cx).await;
        drop(compose);
        cx.executor().advance_clock(Duration::from_millis(900));
        cx.update_window(window, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
        assert_eq!(
            reopened_text(&mail, account, cx).as_deref(),
            Some("See you at nine")
        );
    }

    #[gpui_kit::test]
    async fn quitting_within_a_second_of_typing_keeps_the_text_for_reopening(cx: &mut TestAppContext) {
        let (_directory, mail, account, _window, _compose) = written("See you at nine", cx).await;
        cx.executor().advance_clock(Duration::from_millis(900));
        cx.quit();
        cx.run_until_parked();
        assert_eq!(
            reopened_text(&mail, account, cx).as_deref(),
            Some("See you at nine")
        );
    }

    #[gpui_kit::test]
    async fn closing_the_window_before_typing_pauses_queues_the_save_to_the_server(cx: &mut TestAppContext) {
        let (_directory, mail, account, window, compose) = typed_in(cx).await;
        drop(compose);
        cx.update_window(window, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
        assert_eq!(queued_save(&mail, account, cx), Some(1));
    }

    #[gpui_kit::test]
    async fn a_second_failed_keep_of_the_draft_is_reported(cx: &mut TestAppContext) {
        let (_directory, mail, _account, window, _compose) = opened(cx, |_, _, _| LocalDraft {
            account: AccountId(999),
            to: Vec::new(),
            ..draft()
        })
        .await;
        let problems = Rc::new(Cell::new(0));
        cx.update(|cx| {
            let problems = problems.clone();
            cx.subscribe(&mail, move |_, event: &MailEvent, _| {
                if matches!(event, MailEvent::Problem(_)) {
                    problems.set(problems.get() + 1);
                }
            })
            .detach();
        });
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.input("grace@example.org", cx);
        })
        .unwrap();
        let mut reported = Vec::new();
        for _ in 0..2 {
            cx.executor().advance_clock(AUTOSAVE);
            cx.run_until_parked();
            reported.push(problems.get());
        }
        assert_eq!(reported, [0, 1]);
    }

    pub(super) fn draft() -> LocalDraft {
        let ada = Address {
            name: None,
            email: "ada@example.org".into(),
        };
        LocalDraft {
            to: vec![Address {
                name: Some("Grace".into()),
                email: "grace@example.org".into(),
            }],
            subject: "Slides".into(),
            text: "Here they are.".into(),
            plain: true,
            ..LocalDraft::new(1, AccountId(1), ada)
        }
    }

    fn ada_with_a_lapsed_key(mail: &mut Mail, cx: &mut Context<Mail>) {
        mail_pgp::testing::TestKey::new(&["ada@example.org"])
            .certify(1, Some(10))
            .save(&mut crate::openpgp::Keys(mail.store_mut()));
        mail.change_settings(|settings| settings.auto_encrypt = true, cx)
            .unwrap();
    }

    fn shown_notes(compose: &Entity<Compose>, cx: &mut TestAppContext) -> Vec<(String, bool)> {
        cx.update(|cx| {
            let compose = compose.read(cx);
            let lines = compose.notes(&compose.draft).lines;
            lines
                .into_iter()
                .map(|(line, warns)| (line.into(), warns))
                .collect()
        })
    }

    #[gpui_kit::test]
    async fn a_new_draft_from_a_lapsed_key_says_so_once_and_leads_to_settings(cx: &mut TestAppContext) {
        let (_directory, _mail, _account, window, compose) = opened(cx, |mail, account, cx| {
            ada_with_a_lapsed_key(mail, cx);
            to_ada(account)
        })
        .await;
        let asked = Rc::new(Cell::new(false));
        cx.update(|cx| {
            let asked = asked.clone();
            cx.subscribe(&compose, move |_, _: &OpenKeySettings, _| asked.set(true))
                .detach();
        });
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.click("compose-key-settings", cx);
        })
        .unwrap();
        cx.run_until_parked();
        let notes = shown_notes(&compose, cx);
        assert!(notes.len() == 1 && notes[0].0.contains("has expired or was revoked"));
        assert_eq!((protection(&compose, cx), asked.get()), ((false, false), true));
    }

    #[gpui_kit::test]
    async fn a_reopened_draft_with_sign_on_says_its_key_has_lapsed(cx: &mut TestAppContext) {
        let (_directory, _mail, _account, _window, compose) = opened(cx, |mail, account, cx| {
            ada_with_a_lapsed_key(mail, cx);
            let kept = LocalDraft {
                sign: true,
                ..to_ada(account)
            };
            mail.keep_draft(&kept).unwrap();
            kept
        })
        .await;
        let notes = shown_notes(&compose, cx);
        assert!(notes.len() == 1 && notes[0].1 && notes[0].0.contains("has expired or was revoked"));
    }

    #[gpui_kit::test]
    async fn a_reply_started_without_a_usable_key_says_it_goes_out_unsigned(cx: &mut TestAppContext) {
        let (_directory, mail, _account, _window, compose) = opened(cx, |mail, account, cx| {
            ada_with_a_lapsed_key(mail, cx);
            LocalDraft {
                answers: Some((MessageId(1), Answer::Reply)),
                encrypt: true,
                sign: true,
                ..to_ada(account)
            }
        })
        .await;
        mail.update(cx, |mail, cx| ada_with_a_key(mail, true, cx));
        cx.update(|cx| compose.update(cx, Compose::refresh_keys));
        let unsigned = (
            "Sign is off: this message goes out encrypted but not signed.".to_owned(),
            false,
        );
        assert_eq!(
            (protection(&compose, cx), shown_notes(&compose, cx)),
            ((true, false), vec![unsigned.clone()])
        );
        cx.update(|cx| compose.update(cx, Compose::toggle_sign));
        assert_eq!(shown_notes(&compose, cx), Vec::new());
        cx.update(|cx| compose.update(cx, Compose::toggle_sign));
        assert_eq!(shown_notes(&compose, cx), vec![unsigned]);
    }

    #[gpui_kit::test]
    async fn the_sign_button_is_not_placed_by_an_address_with_sign_in_it(cx: &mut TestAppContext) {
        let (_directory, _mail, _account, _window, compose) = opened(cx, |mail, account, cx| {
            ada_with_a_key(mail, false, cx);
            LocalDraft {
                to: vec![Address {
                    name: None,
                    email: "Signe@example.org".into(),
                }],
                encrypt: true,
                ..to_ada(account)
            }
        })
        .await;
        let (first, beside_sign) = cx.update(|cx| {
            let compose = compose.read(cx);
            let notes = compose.notes(&compose.draft);
            let beside_sign = notes.about_sign.map(|row| notes.lines[row].0.clone());
            (notes.lines[0].0.clone(), beside_sign)
        });
        assert!(first.contains("Signe@example.org"), "{first}");
        assert_eq!(
            beside_sign.as_deref(),
            Some("Sign is off: this message goes out encrypted but not signed.")
        );
    }

    #[gpui_kit::test]
    async fn a_draft_encrypted_but_not_signed_says_so_however_sign_went_off(cx: &mut TestAppContext) {
        let (_directory, _mail, _account, _window, compose) = opened(cx, |mail, account, cx| {
            ada_with_a_key(mail, false, cx);
            to_ada(account)
        })
        .await;
        let unsigned = (
            "Sign is off: this message goes out encrypted but not signed.".to_owned(),
            false,
        );
        cx.update(|cx| compose.update(cx, Compose::toggle_encrypt));
        assert_eq!(
            (protection(&compose, cx), shown_notes(&compose, cx)),
            ((true, false), vec![unsigned.clone()])
        );
        cx.update(|cx| {
            compose.update(cx, |compose, cx| {
                compose.toggle_sign(cx);
                compose.toggle_encrypt(cx);
                compose.toggle_sign(cx);
                compose.toggle_encrypt(cx);
            });
        });
        assert_eq!(
            (protection(&compose, cx), shown_notes(&compose, cx)),
            ((true, false), vec![unsigned])
        );
    }

    #[gpui_kit::test]
    async fn a_key_made_while_a_draft_is_open_saves_the_protection_it_turns_on(cx: &mut TestAppContext) {
        let (_directory, mail, _account, _window, compose) = opened(cx, |mail, account, cx| {
            ada_with_a_lapsed_key(mail, cx);
            to_ada(account)
        })
        .await;
        let stored = |cx: &mut TestAppContext| {
            cx.update(|cx| {
                let id = compose.read(cx).draft.id;
                let kept = mail.read(cx).store().draft(id).unwrap().unwrap();
                (kept.encrypt, kept.sign)
            })
        };
        autosaved(cx, &compose);
        let before = stored(cx);
        mail.update(cx, |mail, cx| ada_with_a_key(mail, true, cx));
        cx.update(|cx| {
            compose.update(cx, |compose, cx| {
                compose.refresh_keys(cx);
                compose.close(cx);
            });
        });
        assert_eq!((before, stored(cx)), ((false, false), (true, true)));
    }

    /// A compose window on the draft `prepare` makes for the demo account.
    pub(super) async fn opened(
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
        let (window, compose) = compose_window(cx, &mail, draft).await;
        (directory, mail, account, window, compose)
    }

    async fn compose_window(
        cx: &mut TestAppContext,
        mail: &Entity<Mail>,
        draft: LocalDraft,
    ) -> (AnyWindowHandle, Entity<Compose>) {
        let shared = mail.clone();
        let opening = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| Compose::new(shared, draft, window, cx))
            })
        });
        opening.await.expect("open the compose window")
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
    const BOB_DIRECT_WKD: &str =
        "/example.org/.well-known/openpgpkey/hu/jycbiujnsxs47xrkethgtj69xuunurok?l=bob";
    const BOB_KEYSERVER: &str = "/keys.openpgp.org/vks/v1/by-email/bob%40example.org";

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

    /// Keys online that answer each request with `key`, once it is let go.
    struct HeldKeys {
        let_go: Mutex<mpsc::Receiver<()>>,
        key: Vec<u8>,
    }

    impl mail_pgp::KeyClient for HeldKeys {
        fn get(&self, _: &str) -> mail_pgp::Result<Option<Vec<u8>>> {
            if let Ok(let_go) = self.let_go.lock() {
                let_go.recv().ok();
            }
            Ok(Some(self.key.clone()))
        }
    }

    #[gpui_kit::test]
    async fn a_key_found_after_its_draft_was_switched_away_from_and_back_reaches_the_new_editor(
        cx: &mut TestAppContext,
    ) {
        cx.executor().allow_parking();
        let bob_key = mail_pgp::PublicKey::from_armored(BOB_KEY).unwrap();
        let (let_go, held) = mpsc::channel();
        let keys = HeldKeys {
            let_go: Mutex::new(held),
            key: bob_key.to_bytes().unwrap(),
        };
        let (_directory, mail, _account, window, before) = opened_with(
            cx,
            |profile| profile.keys = Arc::new(keys),
            |mail, account, cx| {
                mail.change_settings(|settings| settings.find_keys = true, cx)
                    .unwrap();
                LocalDraft {
                    account,
                    to: Vec::new(),
                    ..draft()
                }
            },
        )
        .await;
        add(cx, window, "bob@example.org, ");
        cx.run_until_parked();
        let after = cx
            .update_window(window, |_, window, cx| {
                before.update(cx, |before, cx| before.flush(cx).detach());
                let id = before.read(cx).draft_id();
                let kept = mail.read(cx).store().draft(id).unwrap().expect("kept");
                cx.new(|cx| Compose::new(mail.clone(), kept, window, cx))
            })
            .unwrap();
        cx.run_until_parked();
        assert_eq!(cx.update(|cx| after.read(cx).keys.unknown.len()), 1);
        let_go.send(()).unwrap();
        wait_until(cx, |cx| after.read(cx).keys.unaccepted == ["bob@example.org"]);
    }

    /// Looks bob@ up twice in a row with the fixture answering `routes`: whether each looked him
    /// up, and how many requests were sent in all.
    async fn bob_looked_up_twice(cx: &mut TestAppContext, routes: &[(&str, u16)]) -> (Vec<bool>, usize) {
        let server = fixture::HttpServer::start(
            routes
                .iter()
                .map(|(path, status)| ((*path).to_owned(), *status, Vec::new()))
                .collect(),
        );
        let (_directory, mail, _window, _compose) = composing(cx, &server, true, Vec::new()).await;
        let mut looked_up = Vec::new();
        for _ in 0..2 {
            let finding = mail.update(cx, |mail, cx| mail.find_keys(vec!["bob@example.org".into()], cx));
            looked_up.push(finding.await);
        }
        (looked_up, server.requested().len())
    }

    #[gpui_kit::test]
    async fn an_address_without_a_key_is_looked_up_once_a_day_and_one_whose_lookup_failed_again(
        cx: &mut TestAppContext,
    ) {
        let redirecting: &[(&str, u16)] = &[(BOB_DIRECT_WKD, 302)];
        let refusing: &[(&str, u16)] = &[(BOB_WKD, 403), (BOB_DIRECT_WKD, 403), (BOB_KEYSERVER, 404)];
        let failing: &[(&str, u16)] = &[(BOB_WKD, 500), (BOB_DIRECT_WKD, 500), (BOB_KEYSERVER, 500)];
        for (name, routes, looked_up, requests) in [
            ("no key", [].as_slice(), [true, false], 3),
            ("a redirected WKD", redirecting, [true, false], 3),
            ("a refused WKD", refusing, [true, false], 3),
            ("a failed lookup", failing, [true, true], 6),
        ] {
            assert_eq!(
                bob_looked_up_twice(cx, routes).await,
                (looked_up.to_vec(), requests),
                "{name}"
            );
        }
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
    async fn a_failed_key_lookup_is_logged_without_the_address(cx: &mut TestAppContext) {
        let profile = tempfile::tempdir().unwrap();
        mail_service::diagnostics::start("merle", profile.path());
        let routes = [(BOB_WKD, 500), (BOB_DIRECT_WKD, 500), (BOB_KEYSERVER, 500)];
        bob_looked_up_twice(cx, &routes).await;
        let log = std::fs::read_to_string(profile.path().join("logs/merle.log")).unwrap();
        assert!(
            log.contains("key couldn't be looked up") && !log.contains("bob"),
            "{log}"
        );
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
            key_notes(&compose.draft, &compose.keys)
                .lines
                .iter()
                .any(|(_, blocks)| *blocks)
        });
        assert_eq!((protection(&compose, cx), blocked), ((true, false), true));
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
    async fn close_closes_the_pane_and_keeps_the_draft_here_and_on_the_server(cx: &mut TestAppContext) {
        let (_directory, mail, account, window, compose) = typed_in(cx).await;
        let closed = Rc::new(Cell::new(false));
        cx.update(|cx| {
            let closed = closed.clone();
            cx.subscribe(&compose, move |_, _: &Closed, _| closed.set(true))
                .detach();
        });
        press(window, &["escape"], cx);
        cx.run_until_parked();
        assert!(!closed.get(), "Esc only folds it");
        cx.update_window(window, |_, window, cx| window.click("compose-close", cx))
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

    /// A compose window on a new rich draft with `text` typed into its body, which has focus.
    pub(super) async fn written(
        text: &str,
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
            text: Document::default(),
            plain: false,
            ..draft()
        })
        .await;
        let compose = opened.4.clone();
        cx.update_window(opened.3, |_, window, cx| {
            let body = compose.read(cx).body.clone();
            body.update(cx, |body, cx| body.focus(window, cx));
            window.render_frame(cx);
            window.input(text, cx);
        })
        .unwrap();
        cx.run_until_parked();
        opened
    }

    pub(super) fn press(window: AnyWindowHandle, keys: &[&str], cx: &mut TestAppContext) {
        cx.update_window(window, |_, window, cx| {
            for key in keys {
                window.press(key, cx);
                window.render_frame(cx);
            }
        })
        .unwrap();
        cx.run_until_parked();
    }

    pub(super) fn written_text(compose: &Entity<Compose>, cx: &mut TestAppContext) -> String {
        cx.update(|cx| compose.read(cx).draft(cx).text.as_str().to_owned())
    }

    #[gpui_kit::test]
    async fn formatting_keys_format_the_selected_text(cx: &mut TestAppContext) {
        let (_directory, _mail, _account, window, compose) = written("milk", cx).await;
        let [bold, italic, list] = [Format::Bold, Format::Italic, Format::Bullets].map(key_of);
        press(window, &[SELECT_ALL, bold, list, "end", "enter", italic], cx);
        type_text(window, "eggs", cx);
        let draft = cx.update(|cx| compose.read(cx).draft(cx));
        assert_eq!(draft.text.as_str(), "milk\neggs");
        assert_eq!(
            mail_mime::document_to_html(&draft.text),
            "<ul>\n<li><strong>milk</strong></li>\n<li><strong><em>eggs</em></strong></li>\n</ul>\n"
        );
    }

    fn key_of(format: Format) -> &'static str {
        FORMATS.iter().find(|row| row.0 == format).map_or("", |row| row.1)
    }

    fn type_text(window: AnyWindowHandle, text: &str, cx: &mut TestAppContext) {
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.input(text, cx);
        })
        .unwrap();
        cx.run_until_parked();
    }

    /// What the body draws.
    fn drawn(window: AnyWindowHandle, compose: &Entity<Compose>, cx: &mut TestAppContext) -> Vec<Drawn> {
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            compose.read(cx).body.read(cx).drawn()
        })
        .unwrap()
    }

    #[gpui_kit::test]
    async fn an_inserted_link_shows_its_text_as_a_link(cx: &mut TestAppContext) {
        let (_directory, _mail, _account, window, compose) = written("See ", cx).await;
        let link = key_of(Format::Link);
        press(window, &[link], cx);
        type_text(window, "the notes", cx);
        press(window, &["tab"], cx);
        type_text(window, "example.org/notes", cx);
        press(window, &["enter"], cx);
        let linked = |text: &str| Drawn::Text {
            text: text.to_owned(),
            bold: false,
            italic: false,
            link: true,
        };
        let shown = drawn(window, &compose, cx);
        assert_eq!(shown.last(), Some(&linked("the notes")));
        let html = |cx: &mut TestAppContext| {
            let draft = cx.update(|cx| compose.read(cx).draft(cx));
            mail_mime::document_to_html(&draft.text)
        };
        assert_eq!(
            html(cx),
            "<p>See <a href=\"https://example.org/notes\">the notes</a></p>\n"
        );

        // The same key on a link changes it, and no address takes it off. The question opens once the key was
        // handled, so each key goes on its own.
        for key in [link, SELECT_ALL, "backspace", "enter"] {
            press(window, &[key], cx);
        }
        assert_eq!(html(cx), "<p>See the notes</p>\n");
    }

    #[gpui_kit::test]
    async fn a_link_on_an_image_keeps_the_image(cx: &mut TestAppContext) {
        let (_directory, _mail, _account, window, compose) = written("", cx).await;
        let image = gpui_kit::Image::from_bytes(gpui_kit::ImageFormat::Png, png());
        cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_image(&image)));
        press(window, &[crate::keys::command!("v"), "backspace", SELECT_ALL], cx);
        press(window, &[key_of(Format::Link)], cx);
        type_text(window, "example.org", cx);
        press(window, &["enter"], cx);
        let draft = cx.update(|cx| compose.read(cx).draft(cx));
        assert!(shows_its_image(&draft, "\u{fffc}"));
        let linked = draft.text.link_at(0);
        assert_eq!(linked, Some((0..3, "https://example.org")));
    }

    /// A PNG 40 pixels wide and 20 high.
    fn png() -> Vec<u8> {
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::new(40, 20)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        png.into_inner()
    }

    #[gpui_kit::test]
    async fn a_pasted_image_shows_in_the_text(cx: &mut TestAppContext) {
        let (_directory, _mail, _account, window, compose) = written("See ", cx).await;
        let image = gpui_kit::Image::from_bytes(gpui_kit::ImageFormat::Png, png());
        cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_image(&image)));
        press(window, &[crate::keys::command!("v")], cx);
        type_text(window, "below", cx);
        let shown = drawn(window, &compose, cx);
        let text = |text: &str| Drawn::Text {
            text: text.to_owned(),
            bold: false,
            italic: false,
            link: false,
        };
        let picture = Drawn::Image {
            decoded: true,
            size: gpui_kit::size(40., 20.).map(Pixels::from),
        };
        assert_eq!(shown, [text("See "), picture, text("below")]);
    }

    #[gpui_kit::test]
    async fn an_image_is_written_off_the_ui_thread_as_it_is_pasted_and_as_undo_brings_it_back(
        cx: &mut TestAppContext,
    ) {
        let (_directory, mail, _account, window, compose) = written("See ", cx).await;
        let id = cx.update(|cx| compose.read(cx).draft_id());
        // The draft and its images, as the store has them.
        let kept = |cx: &mut TestAppContext| {
            let draft = cx.update(|cx| mail.read(cx).store().draft(id).unwrap());
            draft.map(|draft| (draft.text.images().count(), draft.inline.len()))
        };
        let image = gpui_kit::Image::from_bytes(gpui_kit::ImageFormat::Png, png());
        cx.update_window(window, |_, window, cx| {
            compose.update(cx, |compose, cx| {
                compose.paste(&ClipboardItem::new_image(&image), window, cx)
            });
        })
        .unwrap();
        assert_eq!(kept(cx), None, "nothing is written on the UI thread");
        cx.run_until_parked();
        assert_eq!(kept(cx), Some((1, 1)));

        press(window, &[SELECT_ALL, "backspace"], cx);
        autosaved(cx, &compose);
        assert_eq!(kept(cx), Some((0, 0)));
        press(window, &[keys::UNDO], cx);
        cx.update(|cx| compose.update(cx, Compose::autosave).detach());
        assert_eq!(kept(cx), Some((0, 0)), "nothing is written on the UI thread");
        cx.run_until_parked();
        assert_eq!(kept(cx), Some((1, 1)));
        assert!(cx.update(|cx| compose.read(cx).is_kept()));
    }

    #[gpui_kit::test]
    async fn the_headers_of_an_answer_sum_up_while_its_text_has_focus_and_a_new_messages_stay(
        cx: &mut TestAppContext,
    ) {
        let (_directory, _mail, _account, window, compose) =
            opened(cx, |_, account, _| LocalDraft { account, ..draft() }).await;
        let mut expanded = Vec::new();
        for answers in [None, Some((MessageId(1), Answer::Forward))] {
            for in_text in [true, false] {
                cx.update_window(window, |_, window, cx| {
                    compose.update(cx, |compose, cx| {
                        compose.draft.answers = answers;
                        if in_text {
                            compose.body.update(cx, |body, cx| body.focus(window, cx));
                        } else {
                            compose.edit_recipients(window, cx);
                        }
                    });
                    window.render_frame(cx);
                })
                .unwrap();
                cx.run_until_parked();
                expanded.push(cx.update(|cx| compose.read(cx).expanded));
            }
        }
        assert_eq!(expanded, [true, true, false, true]);
    }

    #[gpui_kit::test]
    async fn plain_text_drops_the_formatting_marks(cx: &mut TestAppContext) {
        let (_directory, _mail, _account, window, compose) = written("Hi Ada", cx).await;
        press(window, &[SELECT_ALL, key_of(Format::Bold), PLAIN_TEXT_KEY], cx);
        let draft = cx.update(|cx| compose.read(cx).draft(cx));
        assert_eq!((draft.text, draft.plain), ("Hi Ada".into(), true));
        press(window, &[crate::keys::UNDO], cx);
        let draft = cx.update(|cx| compose.read(cx).draft(cx));
        assert_eq!((draft.text.is_formatted(), draft.plain), (true, false));
    }

    /// Whether `draft` reads `text` and shows its one image there.
    fn shows_its_image(draft: &LocalDraft, text: &str) -> bool {
        let shown: Vec<&str> = draft.text.images().collect();
        let carried: Vec<&str> = draft
            .inline
            .iter()
            .map(|image| image.content_id.as_str())
            .collect();
        draft.text.as_str() == text && shown.len() == 1 && shown == carried
    }

    #[gpui_kit::test]
    async fn a_pasted_image_goes_into_the_text_and_out_with_it_and_autosave_shares_image_bytes(
        cx: &mut TestAppContext,
    ) {
        let (_directory, _mail, _account, window, compose) = written("See ", cx).await;
        let image = gpui_kit::Image::from_bytes(gpui_kit::ImageFormat::Png, b"png".to_vec());
        cx.update_window(window, |_, window, cx| {
            compose.update(cx, |compose, cx| {
                compose.paste(&ClipboardItem::new_image(&image), window, cx);
                compose.keep_now(cx).expect("the draft is kept");
            });
        })
        .unwrap();
        let (pasted, shared) = cx.update(|cx| {
            let compose = compose.read(cx);
            let pasted = compose.draft(cx);
            let shared = std::sync::Arc::ptr_eq(&compose.draft.inline[0].data, &pasted.inline[0].data);
            (pasted, shared)
        });
        let text_shows_it = shows_its_image(&pasted, "See \u{fffc}\n");
        press(window, &[SELECT_ALL, "backspace"], cx);
        let deleted = cx.update(|cx| compose.read(cx).draft(cx));
        assert_eq!(
            (
                text_shows_it,
                shared,
                &*pasted.inline[0].data,
                deleted.inline.len()
            ),
            (true, true, b"png".as_slice(), 0)
        );
    }

    #[gpui_kit::test]
    async fn a_save_under_way_is_given_up_for_a_later_one_and_for_a_send(cx: &mut TestAppContext) {
        for sends in [false, true] {
            let (_directory, mail, _account, window, compose) = written("See you at nine", cx).await;
            compose.update(cx, |compose, cx| compose.keep(cx).detach());
            cx.update_window(window, |_, window, cx| window.input(" sharp", cx))
                .unwrap();
            cx.update_window(window, |_, window, cx| {
                compose.update(cx, |compose, cx| match sends {
                    true => compose.send(&[], None, window, cx),
                    false => compose.keep_now(cx).expect("the draft is kept"),
                });
            })
            .unwrap();
            cx.run_until_parked();
            let id = cx.update(|cx| compose.read(cx).draft_id());
            let kept = mail.update(cx, |mail, _| mail.store().draft(id).unwrap().unwrap());
            assert_eq!(
                (kept.text.as_str(), kept.sending),
                ("See you at nine sharp", sends)
            );
        }
    }

    #[gpui_kit::test]
    async fn files_that_come_once_the_editor_is_gone_are_in_the_drafts_next_one(cx: &mut TestAppContext) {
        let (directory, mail, _account, window, compose) = written("See ", cx).await;
        let [notes, chart] = ["notes.txt", "chart.png"].map(|name| {
            let path = directory.path().join(name);
            std::fs::write(&path, name).unwrap();
            path
        });
        let draft = cx
            .update_window(window, |_, window, cx| {
                compose.update(cx, |compose, cx| {
                    compose.pick_files(cx);
                    compose.drop_into_text(vec![chart], window, cx);
                    compose.draft(cx)
                })
            })
            .unwrap();
        drop(compose);
        cx.update_window(window, |_, window, _| window.remove_window())
            .unwrap();
        cx.simulate_path_prompt_response(|_| Some(vec![notes]));
        cx.run_until_parked();

        let (_window, reopened) = compose_window(cx, &mail, draft).await;
        cx.run_until_parked();
        let names = cx.update(|cx| {
            let draft = reopened.read(cx).draft(cx);
            let attached = draft.attachments.into_iter().map(|file| file.name);
            attached
                .chain(draft.inline.into_iter().map(|image| image.name))
                .collect::<Vec<_>>()
        });
        assert_eq!(names, ["notes.txt", "chart.png"]);
    }

    #[gpui_kit::test]
    async fn quoted_cid_images_stay_with_a_reply_whose_text_shows_none(cx: &mut TestAppContext) {
        let (_directory, _mail, _account, _window, compose) = opened(cx, |_, account, _| LocalDraft {
            account,
            answers: Some((MessageId(1), Answer::Reply)),
            plain: false,
            quoted_html: "<blockquote><img src=\"cid:logo@x\"></blockquote>".into(),
            inline: vec![InlineImage {
                content_id: "logo@x".into(),
                name: "logo.png".into(),
                content_type: "image/png".into(),
                data: b"png".as_slice().into(),
            }],
            ..draft()
        })
        .await;
        let draft = cx.update(|cx| compose.read(cx).draft(cx));
        assert_eq!(
            draft
                .inline
                .iter()
                .map(|image| image.content_id.as_str())
                .collect::<Vec<_>>(),
            ["logo@x"]
        );
    }

    #[gpui_kit::test]
    async fn a_plain_draft_leaves_out_the_images_only_its_quote_shows(cx: &mut TestAppContext) {
        let (_directory, _mail, _account, _window, compose) = opened(cx, |_, account, _| LocalDraft {
            account,
            answers: Some((MessageId(1), Answer::Reply)),
            plain: true,
            quoted_html: "<blockquote><img src=\"cid:logo@x\"></blockquote>".into(),
            inline: vec![InlineImage {
                content_id: "logo@x".into(),
                name: "logo.png".into(),
                content_type: "image/png".into(),
                data: b"png".as_slice().into(),
            }],
            ..draft()
        })
        .await;
        cx.update(|cx| {
            let compose = compose.read(cx);
            assert_eq!(compose.draft(cx).inline, []);
            assert!(!compose.size_note(cx).0.contains("3 bytes"));
        });
    }

    /// A compose window on a draft an agent wrote as HTML with an inline image, as the owner opens
    /// it from Drafts.
    async fn agent_draft(
        cx: &mut TestAppContext,
    ) -> (
        tempfile::TempDir,
        Entity<Mail>,
        AccountId,
        AnyWindowHandle,
        Entity<Compose>,
    ) {
        opened(cx, |mail, account, _| {
            let mut written = LocalDraft {
                id: 0,
                account,
                text: "The 14th.\n\n[image: chart]".into(),
                plain: false,
                written_html: AGENT_HTML.into(),
                inline: vec![InlineImage {
                    content_id: "chart@x".into(),
                    name: "chart.png".into(),
                    content_type: "image/png".into(),
                    data: b"png".as_slice().into(),
                }],
                ..draft()
            };
            let store = mail.store_mut();
            store
                .put_agent_draft(&mut written, "claude-code", "draft@x")
                .unwrap();
            store.draft(written.id).unwrap().unwrap()
        })
        .await
    }

    const AGENT_HTML: &str = "<p>The <b>14th</b>.</p><img src=\"cid:chart@x\" alt=\"chart\">";

    #[gpui_kit::test]
    async fn an_agents_draft_is_sent_with_its_html_and_inline_image(cx: &mut TestAppContext) {
        let (_directory, mail, _account, window, compose) = agent_draft(cx).await;
        let (id, note) = cx.update(|cx| {
            let compose = compose.read(cx);
            (compose.draft.id, compose.formatting_note(cx))
        });
        cx.update_window(window, |_, window, cx| {
            compose.update(cx, |compose, cx| compose.send(&[], None, window, cx));
        })
        .unwrap();
        let (handed_over, sent) = cx.update(|cx| {
            let store = mail.read(cx).store();
            (
                store.draft_state(id).unwrap().map(|(sending, _)| sending),
                store.draft(id).unwrap().unwrap(),
            )
        });
        assert_eq!(
            (
                handed_over,
                sent.written_html.as_str(),
                sent.inline.len(),
                note.is_some_and(|note| note.starts_with("Goes out with")),
            ),
            (Some(true), AGENT_HTML, 1, true)
        );
    }

    #[gpui_kit::test]
    async fn changing_an_agents_text_drops_its_html_and_says_so(cx: &mut TestAppContext) {
        let (_directory, _mail, _account, window, compose) = agent_draft(cx).await;
        cx.update_window(window, |_, window, cx| {
            let body = compose.read(cx).body.clone();
            body.update(cx, |body, cx| body.focus(window, cx));
            window.render_frame(cx);
            window.input("Hi. ", cx);
        })
        .unwrap();
        cx.run_until_parked();
        let (draft, note) = cx.update(|cx| {
            let compose = compose.read(cx);
            (compose.draft(cx), compose.formatting_note(cx))
        });
        assert_eq!(
            (
                draft.text.as_str().contains("Hi. "),
                draft.written_html.as_str(),
                draft.inline.len(),
                note.is_some_and(|note| note.contains("are dropped")),
            ),
            (true, "", 0, true)
        );
    }

    #[gpui_kit::test]
    async fn the_size_note_leaves_out_images_deleted_from_the_text(cx: &mut TestAppContext) {
        let (directory, _mail, _account, window, compose) = written("See ", cx).await;
        let file = directory.path().join("notes.txt");
        std::fs::write(&file, b"notes").unwrap();
        let image = gpui_kit::Image::from_bytes(gpui_kit::ImageFormat::Png, b"png".to_vec());
        cx.update_window(window, |_, window, cx| {
            compose.update(cx, |compose, cx| {
                compose.paste(&ClipboardItem::new_image(&image), window, cx);
                compose.dropped(vec![file], window, cx);
            });
        })
        .unwrap();
        cx.run_until_parked();
        let pasted = cx.update(|cx| compose.read(cx).size_note(cx).0);
        press(window, &[SELECT_ALL, "backspace"], cx);
        let deleted = cx.update(|cx| compose.read(cx).size_note(cx).0);
        assert_eq!(
            (pasted.as_str(), deleted.as_str()),
            ("1 file and images, 8 bytes", "1 file, 5 bytes")
        );
    }

    #[gpui_kit::test]
    async fn an_image_dropped_over_the_text_shows_in_it_and_one_dropped_elsewhere_is_attached(
        cx: &mut TestAppContext,
    ) {
        let (directory, _mail, _account, window, compose) = written("See ", cx).await;
        let small = directory.path().join("chart.png");
        let large = directory.path().join("photo.png");
        std::fs::write(&small, b"png").unwrap();
        std::fs::write(&large, vec![0; usize::try_from(INLINE_MAX).unwrap() + 1]).unwrap();
        let drop = |paths: Vec<PathBuf>, over_text: bool, cx: &mut TestAppContext| {
            cx.update_window(window, |_, window, cx| {
                compose.update(cx, |compose, cx| {
                    compose.over_text = over_text;
                    compose.dropped(paths, window, cx);
                });
            })
            .unwrap();
            cx.run_until_parked();
            cx.update(|cx| compose.read(cx).draft(cx))
        };
        let over_text = drop(vec![small.clone()], true, cx);
        let elsewhere = drop(vec![small], false, cx);
        let too_large = drop(vec![large], true, cx);
        let names = |draft: &LocalDraft| {
            draft
                .attachments
                .iter()
                .map(|file| file.name.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            (
                shows_its_image(&over_text, "See \u{fffc}\n"),
                over_text.attachments.len(),
                names(&elsewhere),
                (names(&too_large), too_large.inline.len()),
            ),
            (
                true,
                0,
                vec!["chart.png".to_owned()],
                (vec!["chart.png".to_owned(), "photo.png".to_owned()], 1)
            )
        );
    }

    #[gpui_kit::test]
    async fn a_pasted_image_too_large_to_show_is_refused(cx: &mut TestAppContext) {
        let (_directory, _mail, _account, window, compose) = written("See ", cx).await;
        let bytes = vec![0; usize::try_from(INLINE_MAX).unwrap() + 1];
        let image = gpui_kit::Image::from_bytes(gpui_kit::ImageFormat::Png, bytes);
        let handled = cx
            .update_window(window, |_, window, cx| {
                compose.update(cx, |compose, cx| {
                    compose.paste(&ClipboardItem::new_image(&image), window, cx)
                })
            })
            .unwrap();
        let draft = cx.update(|cx| compose.read(cx).draft(cx));
        assert_eq!(
            (handled, draft.text.as_str(), draft.inline.len()),
            (true, "See ", 0)
        );
    }

    #[test]
    fn attachments_over_20_mb_in_total_warn() {
        assert_eq!(
            [
                attachments_note(1, false, 20_000_000),
                attachments_note(3, false, 20_000_001),
                attachments_note(0, true, 40_000_000),
                attachments_note(1, true, 1_000),
            ],
            [
                ("1 file, 20.0 MB".into(), false),
                (
                    "3 files, 20.0 MB in total. Many mail servers refuse messages over 20.0 MB.".into(),
                    true
                ),
                (
                    "Images, 40.0 MB in total. Many mail servers refuse messages over 20.0 MB.".into(),
                    true
                ),
                ("1 file and images, 1 KB".into(), false),
            ]
        );
    }

    #[gpui_kit::test]
    async fn a_kept_draft_to_be_signed_waits_for_a_usable_key_and_then_goes_out_signed(
        cx: &mut TestAppContext,
    ) {
        for encrypt in [false, true] {
            let (_directory, mail, _account, window, compose) = opened(cx, |mail, account, _| {
                mail_pgp::testing::TestKey::new(&["ada@example.org"])
                    .certify(1, Some(10))
                    .save(&mut crate::openpgp::Keys(mail.store_mut()));
                let kept = LocalDraft {
                    encrypt,
                    sign: true,
                    ..to_ada(account)
                };
                mail.keep_draft(&kept).unwrap();
                kept
            })
            .await;
            let id = cx.update(|cx| compose.read(cx).draft.id);
            let send = |cx: &mut TestAppContext| {
                cx.update_window(window, |_, window, cx| {
                    compose.update(cx, |compose, cx| compose.send(&[], None, window, cx));
                })
                .unwrap();
                cx.update(|cx| {
                    let kept = mail.read(cx).store().draft(id).unwrap().unwrap();
                    (kept.sending, kept.encrypt, kept.sign)
                })
            };
            let blocked = (protection(&compose, cx), send(cx));
            mail.update(cx, |mail, cx| ada_with_a_key(mail, false, cx));
            assert_eq!(
                (blocked, send(cx)),
                (((encrypt, true), (false, encrypt, true)), (true, encrypt, true))
            );
        }
    }

    /// The label of the element `id`, and where it is, if it is on screen.
    fn shown(
        cx: &mut TestAppContext,
        window: AnyWindowHandle,
        id: &'static str,
    ) -> Option<(Option<String>, Bounds<Pixels>)> {
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window
                .try_find(id)
                .map(|element| (element.label().map(str::to_owned), element.bounds()))
        })
        .unwrap()
    }

    fn label(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) -> Option<String> {
        shown(cx, window, id).and_then(|(label, _)| label)
    }

    fn autosaved(cx: &mut TestAppContext, compose: &Entity<Compose>) {
        cx.update(|cx| {
            compose.update(cx, |compose, cx| {
                compose.changed(cx);
                compose.autosave(cx).detach();
            });
        });
        cx.run_until_parked();
    }

    const BAR: [&str; 7] = [
        "compose-send",
        "compose-send-later",
        "compose-attach",
        "compose-formatting",
        "compose-encrypt",
        "compose-saved",
        "compose-discard",
    ];

    /// Where everything in the bar is, after checking that it stands left to right in order, on
    /// one line and inside the bar.
    fn bar(cx: &mut TestAppContext, window: AnyWindowHandle) -> Vec<Bounds<Pixels>> {
        let (_, bar) = shown(cx, window, "compose-bar").expect("the bar");
        let parts = BAR.map(|id| shown(cx, window, id).expect(id).1);
        for (part, id) in parts.iter().zip(BAR) {
            assert!(
                part.left() >= bar.left()
                    && part.right() <= bar.right()
                    && part.top() >= bar.top()
                    && part.bottom() <= bar.bottom(),
                "{id} is cut off: {part:?} in {bar:?}"
            );
            assert!(
                (part.center().y - bar.center().y).abs() <= theme::hairline(),
                "{id} is off the line: {part:?} in {bar:?}"
            );
        }
        for (pair, ids) in parts.windows(2).zip(BAR.windows(2)) {
            assert!(
                pair[0].right() <= pair[1].left() + theme::hairline(),
                "{ids:?}: {pair:?}"
            );
        }
        parts.to_vec()
    }

    #[gpui_kit::test]
    async fn the_bar_is_send_attach_formatting_the_word_then_the_saved_time_and_discard(
        cx: &mut TestAppContext,
    ) {
        let (_directory, _mail, _account, window, compose) =
            opened(cx, |_, account, _| to_ada(account)).await;
        assert_eq!(shown(cx, window, "compose-saved"), None);
        autosaved(cx, &compose);
        let parts = bar(cx, window);
        let (word, saved) = (parts[4], parts[5]);
        assert!(
            saved.left() - word.right() > word.size.width,
            "{word:?} {saved:?}"
        );
        assert!(shown(cx, window, "compose-sign").is_none());
    }

    #[gpui_kit::test]
    async fn the_word_follows_a_recipient_without_a_key_and_its_tooltip_names_them(cx: &mut TestAppContext) {
        let (_directory, _mail, _account, window, compose) = opened(cx, |mail, account, cx| {
            ada_with_a_key(mail, true, cx);
            mail.change_settings(|settings| settings.find_keys = false, cx)
                .unwrap();
            to_ada(account)
        })
        .await;
        let before = label(cx, window, "compose-encrypt");
        add(cx, window, "bob@example.org, ");
        cx.run_until_parked();
        let tooltip = cx.update(|cx| compose.read(cx).encrypt_tooltip());
        assert_eq!(
            (
                before.as_deref(),
                label(cx, window, "compose-encrypt").as_deref(),
                tooltip.as_str()
            ),
            (
                Some("Encrypted"),
                Some("Not encrypted"),
                "Not encrypted. No key for bob@example.org. Right-click to sign."
            )
        );
        cx.update(|cx| compose.update(cx, Compose::toggle_encrypt));
        assert_eq!(
            cx.update(|cx| compose.read(cx).encrypt_tooltip()),
            "Can't be encrypted yet. No key for bob@example.org."
        );
    }

    #[gpui_kit::test]
    async fn the_word_is_what_is_sent(cx: &mut TestAppContext) {
        for (clicked, word) in [(false, "Encrypted"), (true, "Not encrypted")] {
            let (_directory, mail, _account, window, compose) = opened(cx, |mail, account, cx| {
                ada_with_a_key(mail, true, cx);
                to_ada(account)
            })
            .await;
            if clicked {
                cx.update_window(window, |_, window, cx| {
                    window.render_frame(cx);
                    window.click("compose-encrypt", cx);
                })
                .unwrap();
            }
            let said = label(cx, window, "compose-encrypt");
            let id = cx.update(|cx| compose.read(cx).draft.id);
            cx.update_window(window, |_, window, cx| {
                compose.update(cx, |compose, cx| compose.send(&[], None, window, cx));
            })
            .unwrap();
            let left = mail.update(cx, |mail, _| {
                let draft = mail.store().draft(id).unwrap().unwrap();
                assert!(draft.sending);
                let built = mail_service::approval::built(mail.store(), &draft).unwrap();
                let message = crate::openpgp::outgoing(mail.store_mut(), &built, &draft).unwrap();
                String::from_utf8_lossy(&message).into_owned()
            });
            assert_eq!(
                (
                    said.as_deref(),
                    left.contains("multipart/encrypted"),
                    left.contains("Here they are.")
                ),
                (Some(word), !clicked, clicked),
                "{left}"
            );
        }
    }

    #[gpui_kit::test]
    async fn a_failed_save_says_not_saved_and_closing_asks_first(cx: &mut TestAppContext) {
        for (account, fails) in [(None, false), (Some(AccountId(999)), true)] {
            let (_directory, _mail, _account, window, compose) = opened(cx, move |_, own, _| LocalDraft {
                account: account.unwrap_or(own),
                ..to_ada(own)
            })
            .await;
            let closed = Rc::new(Cell::new(false));
            cx.update(|cx| {
                let closed = closed.clone();
                cx.subscribe(&compose, move |_, _: &Closed, _| closed.set(true))
                    .detach();
            });
            autosaved(cx, &compose);
            let said = label(cx, window, "compose-saved").unwrap();
            assert_eq!(said == "Not saved", fails, "{said}");
            assert_eq!(said.starts_with("Saved "), !fails, "{said}");
            autosaved(cx, &compose);
            let asked = |cx: &mut TestAppContext| {
                cx.run_until_parked();
                cx.update_window(window, |_, window, cx| window.has_active_dialog(cx))
                    .unwrap()
            };
            press(window, &["escape"], cx);
            assert_eq!((asked(cx), closed.get()), (false, false), "Esc only folds it");
            cx.update_window(window, |_, window, cx| window.click("compose-close", cx))
                .unwrap();
            assert_eq!((asked(cx), closed.get()), (fails, !fails));
        }
    }

    #[gpui_kit::test]
    async fn a_plain_message_can_be_signed_from_the_words_menu(cx: &mut TestAppContext) {
        let (_directory, _mail, _account, window, compose) = opened(cx, |mail, account, cx| {
            ada_with_a_key(mail, false, cx);
            to_ada(account)
        })
        .await;
        assert_eq!(protection(&compose, cx), (false, false));
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.right_click("compose-encrypt", cx);
        })
        .unwrap();
        cx.run_until_parked();
        // Up from an open menu picks its last item.
        press(window, &["up"], cx);
        press(window, &["enter"], cx);
        assert_eq!(
            (protection(&compose, cx), shown_notes(&compose, cx)),
            (
                (false, true),
                vec![("Signed, but not encrypted.".to_owned(), false)]
            )
        );
    }

    #[gpui_kit::test]
    async fn typing_a_recipient_after_a_refusal_says_nothing_new(cx: &mut TestAppContext) {
        let (_directory, _mail, _account, window, compose) = opened(cx, |_, account, _| LocalDraft {
            account,
            to: Vec::new(),
            ..draft()
        })
        .await;
        cx.update_window(window, |_, window, cx| {
            compose.update(cx, |compose, cx| compose.send(&[], None, window, cx));
        })
        .unwrap();
        let refused = cx.update(|cx| compose.read(cx).problem.clone());
        add(cx, window, "b");
        cx.run_until_parked();
        assert_eq!(
            (
                refused.is_some(),
                cx.update(|cx| compose.read(cx).problem.clone())
            ),
            (true, None)
        );
    }

    #[gpui_kit::test]
    async fn a_refused_recipient_is_said_in_a_line_over_the_bar(cx: &mut TestAppContext) {
        let (_directory, _mail, _account, window, compose) = opened(cx, |_, account, _| LocalDraft {
            to: vec![Address {
                name: None,
                email: "grace at example.org".into(),
            }],
            ..to_ada(account)
        })
        .await;
        cx.update_window(window, |_, window, cx| {
            compose.update(cx, |compose, cx| compose.send(&[], None, window, cx));
        })
        .unwrap();
        let problem = cx.update(|cx| compose.read(cx).problem.clone());
        let (_, note) = shown(cx, window, "compose-key-note").expect("the line");
        let (_, bar) = shown(cx, window, "compose-bar").expect("the bar");
        assert!(problem.is_some_and(|problem| problem.contains("isn't an email address")));
        assert!(note.bottom() <= bar.top(), "{note:?} {bar:?}");
    }

    #[gpui_kit::test]
    async fn a_refusal_stays_when_sending_turns_the_typed_address_into_a_chip(cx: &mut TestAppContext) {
        let (_directory, _mail, _account, window, compose) = opened(cx, |mail, account, cx| {
            // A lookup would wake the test from a thread of its own.
            mail.change_settings(|settings| settings.find_keys = false, cx)
                .unwrap();
            LocalDraft { account, ..draft() }
        })
        .await;
        // A field says that it was left only in the active window.
        cx.update_window(window, |_, window, _| window.activate_window())
            .unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| {
            compose.update(cx, |compose, cx| compose.show_copy_row(false, window, cx));
            window.render_frame(cx);
            window.input("carol", cx);
        })
        .unwrap();
        press(window, &[keys::SEND], cx);
        let chips = cx.update(|cx| compose.read(cx).cc.read(cx).finished().len());
        assert_eq!(chips, 1);
        let (_, note) = shown(cx, window, "compose-key-note").expect("the line");
        let (_, bar) = shown(cx, window, "compose-bar").expect("the bar");
        assert!(note.bottom() <= bar.top(), "{note:?} {bar:?}");
    }

    #[gpui_kit::test]
    async fn at_560_px_nothing_in_the_bar_wraps_or_is_cut_off(cx: &mut TestAppContext) {
        let (_directory, _mail, _account, window, compose) = opened(cx, |mail, account, cx| {
            let largest = engine::Settings {
                text_size: engine::TextSize::Largest,
                ..engine::Settings::default()
            };
            theme::apply(&largest, cx);
            ada_with_a_key(mail, false, cx);
            to_ada(account)
        })
        .await;
        cx.simulate_window_resize(window, theme::compose_narrow_window_size());
        autosaved(cx, &compose);
        for word in ["Not encrypted", "Encrypted"] {
            assert_eq!(label(cx, window, "compose-encrypt").as_deref(), Some(word));
            bar(cx, window);
            cx.update(|cx| compose.update(cx, Compose::toggle_encrypt));
        }
    }

    #[gpui_kit::test]
    async fn sign_can_be_turned_off_on_a_draft_no_key_can_sign(cx: &mut TestAppContext) {
        let (_directory, _mail, _account, window, compose) = opened(cx, |mail, account, _| {
            let kept = LocalDraft {
                sign: true,
                ..to_ada(account)
            };
            mail.keep_draft(&kept).unwrap();
            kept
        })
        .await;
        let note = |cx: &mut TestAppContext| {
            cx.update(|cx| {
                let compose = compose.read(cx);
                key_notes(&compose.draft, &compose.keys).lines
            })
        };
        let blocked = note(cx);
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.click("compose-sign", cx);
        })
        .unwrap();
        assert_eq!(
            (blocked, protection(&compose, cx), note(cx)),
            (
                vec![(
                    "No key of yours can sign for ada@example.org. Generate or import one in Settings, or turn off Sign."
                        .into(),
                    true
                )],
                (false, false),
                Vec::new()
            )
        );
    }
}
