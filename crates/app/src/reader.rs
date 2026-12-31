//! The reader pane. HTML bodies are laid out by Blitz (`mail-render`) at the pane's width and
//! shown as tiles of pixels around the viewport with a hotspot over each link, or as simplified
//! Markdown when the user asks for it or Blitz fails (ADR-0004). Text on a page is selected,
//! copied and found through the laid-out document. Plain-text bodies are shown as they are, a few thousand
//! bytes of lines at a time, so only the lines on screen are laid out and painted.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use engine::{AccountId, Attendance, MailKey, MailboxId, MessageId};
use gpui_kit::assets::IconName;
use gpui_kit::base::{Selectable as _, TestTextExt as _};
use gpui_kit::component::attachment::{
    Attachment, AttachmentActions, AttachmentContent, AttachmentDescription, AttachmentGroup,
    AttachmentMedia, AttachmentStatus, AttachmentTitle,
};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Escape, Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::text::TextView;
use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable as _, Theme, ThemeStyled as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::{
    AnyElement, App, AppContext as _, Axis, ClickEvent, ClipboardItem, Context, Div, Entity, EventEmitter,
    FocusHandle, Focusable, FontWeight, Hsla, InteractiveElement, IntoElement, KeyboardButton, ListAlignment,
    ListOffset, ListState, MouseButton, MouseDownEvent, MouseMoveEvent, ObjectFit, ParentElement as _,
    Pixels, Point, Render, RenderImage, Rgba, Role, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _, Subscription, Task, TestSupportExt as _,
    Window, actions, canvas, div, fill, img, list, point, prelude::FluentBuilder as _, px, relative,
};
use image::RgbaImage;
use mail_mime::{Invitation, SanitizedHtml};
use mail_render::{Bytes, Document, FailedRemote, Found, Paper, Remote, Session, TILE_ROWS};
use mail_store::{IMPORTED, MessageTrust};

use crate::agents::seen_whole_body;
use crate::attachments::{self, Attachments, File};
use crate::commands::WINDOW_KEY_CONTEXT;
use crate::components::{
    Avatar, BodyNotice, EmptyState, Hint, Hinted as _, ReaderHeader, Trust, loading_bar,
};
use crate::mail::{Download, Transfer};
use crate::meeting::{ANSWERS, Card, answer_label};
use crate::sender_card::{Book, SenderCard};
use crate::sender_photos::{Listed, SenderPhoto};
use crate::settings;
use crate::texts::listed;
use crate::theme::{self, StyledText as _, TextRole};

actions!(
    reader,
    [
        ToggleRemoteContent,
        RetryRemoteContent,
        /// Loads what this message's limits on remote content stopped, under higher ones.
        LoadAllRemoteContent,
        ToggleSimplified,
        /// Shows or folds away the quoted history at the end of the message.
        ToggleQuoted,
        /// Loads remote content in this message and in all mail from its sender from now on.
        AlwaysLoadRemoteContent,
        /// Leaves the mailing list the message came from, once confirmed.
        Unsubscribe,
        AcceptInvitation,
        /// Answers the invitation with maybe.
        MaybeInvitation,
        DeclineInvitation,
        /// Hands the meeting the message invites to to the system's calendar app.
        OpenInCalendar,
        /// Copies the text selected in the message.
        CopySelection,
        /// Finds text in the message.
        FindInMessage,
        /// Opens the message after the shown one in its thread.
        NextInThread,
        /// Opens the message before the shown one in its thread.
        PreviousInThread,
        LineUp,
        LineDown,
        PageUp,
        /// Scrolls a page down, or at the end of the message opens the next one.
        PageDown,
        ScrollTop,
        ScrollBottom,
        /// Opens the next message of the list from the reader.
        NextMessage,
        /// Opens the previous message of the list from the reader.
        PreviousMessage,
        /// Opens the newest message of the selected thread from the reader.
        NewestMessage
    ]
);

pub(crate) const KEY_CONTEXT: &str = "Reader";
/// GPUI Kit's key context of a text field.
const FIELD_CONTEXT: &str = "Input";

/// The most bytes of a plain-text body laid out as one piece.
const PIECE: usize = 4096;

/// Tiles kept painted beyond the viewport, above and below it, while the reader is in use.
const OVERSCAN_TILES: u32 = 1;

/// How long the first frame of a window that is back from being minimised waits for the page.
const REPAINT: Duration = Duration::from_millis(50);
/// How long the tiles beyond the viewport are kept after the last scroll.
const IDLE: Duration = Duration::from_secs(5);

/// What the reader says with no message selected (docs/DESIGN.md, "States").
pub fn no_selection() -> SharedString {
    text!("reader.no_selection")
}

/// How much of the body's width each line's bar fills while it loads, a blank line between two
/// paragraphs.
const LOADING_LINES: [Option<f32>; 8] = [
    Some(1.),
    Some(0.94),
    Some(0.97),
    Some(0.62),
    None,
    Some(0.96),
    Some(0.9),
    Some(0.45),
];

/// What the reader shows with no message open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Placeholder {
    /// Nothing, when the list's own empty state says it all.
    Blank,
    /// No selection: [`no_selection`].
    Hint,
    /// Why the message selected can't open.
    Notice(SharedString),
}

/// How often the progress of downloading attachments is drawn.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(200);

/// How an HTML body is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BodyView {
    /// Laid out as the sender designed it.
    Original,
    /// Text, headings, lists and links only.
    Simplified,
}

/// A message's body, or why it isn't shown yet.
#[derive(Debug, Clone)]
pub enum Body {
    Fetching,
    /// Not downloaded, and there's no connection to download it on.
    Offline,
    /// Over the size limit, so not downloaded until the user asks.
    TooLarge,
    Failed(SharedString),
    /// Downloaded, and being read.
    Preparing,
    Html {
        html: Arc<SanitizedHtml>,
        /// The same body without the quoted history at its end, when it has one.
        unquoted: Option<Arc<SanitizedHtml>>,
    },
    Text {
        text: SharedString,
        /// Where the quoted history at its end starts, when it has one.
        quote_start: Option<usize>,
    },
    Empty,
}

/// What reading a downloaded message gives the reader.
#[derive(Debug, Clone)]
pub struct Parsed {
    pub body: Body,
    pub unsubscribe: Option<mail_mime::Unsubscribe>,
    pub invitation: Option<Arc<Invitation>>,
    /// Without previews.
    pub attachments: Attachments,
    /// Whether the history at the body's end surely holds none of the sender's own text.
    pub history_marked: bool,
    /// `None` when the body couldn't be read.
    pub trust: Option<Trust>,
}

impl From<Body> for Parsed {
    fn from(body: Body) -> Parsed {
        Parsed {
            body,
            unsubscribe: None,
            invitation: None,
            attachments: Attachments::default(),
            history_marked: false,
            trust: None,
        }
    }
}

impl Body {
    /// The readable part of a raw message: its HTML, sanitised, or else its plain text; how to
    /// leave the list it came from; and its attachments. Parses the message: call it off the UI
    /// thread.
    pub fn parse(raw: &[u8]) -> Parsed {
        Body::read(raw, mail_mime::parse(raw))
    }

    /// As [`Body::parse`], for `message` already parsed from `raw`.
    pub fn read(raw: &[u8], message: mail_mime::ParsedMessage) -> Parsed {
        let sanitized = |html: &str| Arc::new(mail_mime::sanitize_html(html, &message.attachments));
        let html = message.html.as_deref().map(|html| (sanitized(html), html));
        let attachments = Attachments::read(raw, &message, html.as_ref().map(|(sanitized, _)| &**sanitized));
        let (body, history) = match (html, message.text) {
            (Some((sanitized_html, html)), _) => {
                let history = mail_mime::html_history(html);
                let body = Body::Html {
                    html: sanitized_html,
                    unquoted: history.map(|history| sanitized(&html[..history.start])),
                };
                (body, history)
            }
            (None, Some(text)) if !text.trim().is_empty() => {
                let history = mail_mime::text_history(&text);
                let body = Body::Text {
                    quote_start: history.map(|history| history.start),
                    text: text.into(),
                };
                (body, history)
            }
            _ => (Body::Empty, None),
        };
        Parsed {
            body,
            unsubscribe: message.unsubscribe,
            invitation: message.invitation.map(Arc::from),
            attachments,
            history_marked: history.is_some_and(|history| history.marked),
            trust: None,
        }
    }

    /// Plain text without quoted history.
    pub fn text(text: impl Into<SharedString>) -> Body {
        Body::Text {
            text: text.into(),
            quote_start: None,
        }
    }

    fn waiting(&self) -> bool {
        matches!(
            self,
            Body::Fetching | Body::Offline | Body::TooLarge | Body::Failed(_) | Body::Preparing
        )
    }

    /// Whether there is quoted history to fold away.
    fn quotes(&self) -> bool {
        matches!(
            self,
            Body::Html {
                unquoted: Some(_),
                ..
            } | Body::Text {
                quote_start: Some(_),
                ..
            }
        )
    }

    /// The sentence shown in place of a body that isn't here yet, or has no text.
    pub fn notice(&self) -> Option<SharedString> {
        let notice = match self {
            Body::Fetching => text!("reader.downloading"),
            Body::Offline => text!("reader.not_downloaded_offline"),
            Body::TooLarge => text!("reader.too_large"),
            Body::Failed(error) => text!("reader.not_downloaded", error = error),
            Body::Empty => text!("reader.no_text"),
            Body::Preparing => text!("reader.rendering"),
            Body::Html { .. } | Body::Text { .. } => return None,
        };
        Some(notice)
    }
}

/// What the reader shows for one message.
#[derive(Debug, Clone)]
pub struct OpenMessage {
    pub key: MailKey,
    /// Also names the reader's elements. Unlike a UID it belongs to this message alone, in every
    /// mailbox, so no other message takes over the body's scroll position.
    pub message: MessageId,
    pub subject: SharedString,
    /// The sender's name, or their address when they give none.
    pub sender: SharedString,
    pub date: SharedString,
    /// The mailbox it is in, shown as a chip after the subject; empty where the list says it.
    pub folder: SharedString,
    /// Who it went to: "to me" or the recipients.
    pub recipients: SharedString,
    pub body: Body,
    /// The sender's address, which remote content can be always loaded for.
    pub sender_email: Option<SharedString>,
    /// Whether the sender's remote content loads without asking.
    pub loads_remote_content: bool,
    /// Whether the user has remote content load in all mail (`Settings::load_pictures`).
    pub load_pictures: bool,
    /// It is in Junk or marked junk: its remote content never loads, and a banner says so.
    pub junk: bool,
    /// It is imported mail in Junk, which has no Inbox to go back to: the banner offers no way out.
    pub imported_junk: bool,
    /// It is in Drafts: it is edited, not answered.
    pub draft: bool,
    pub unsubscribe: Option<mail_mime::Unsubscribe>,
    /// The meeting it invites to, changes or cancels.
    pub invitation: Option<Arc<Invitation>>,
    /// Read with the body, so empty until it is.
    pub attachments: Attachments,
    /// The messages of its thread in the mailbox, oldest first, when there are several; the
    /// reader stacks the others, collapsed, above and below it, so each can be opened.
    pub thread: Vec<ThreadEntry>,
    /// Its encryption and signature, once the body is read.
    pub trust: Option<Trust>,
}

impl OpenMessage {
    fn id(&self) -> (MailKey, MessageId) {
        (self.key, self.message)
    }

    /// It was encrypted. Decrypting gives no integrity check, so remote content could carry the
    /// plaintext out (EFAIL): it never loads.
    fn decrypted(&self) -> bool {
        self.trust.as_ref().is_some_and(|trust| trust.encrypted)
    }

    /// Encrypted mail, and junk, whose sender would learn that the address is read.
    fn never_loads_remote(&self) -> bool {
        self.junk || self.decrypted()
    }

    /// Imported mail asks each time, whatever was chosen for its sender.
    fn asks_each_time(&self) -> bool {
        self.key.account == IMPORTED
    }

    /// Whether its remote content loads without the user asking for it.
    fn loads_by_itself(&self) -> bool {
        !self.never_loads_remote() && (self.loads_remote_content || self.load_pictures)
    }
}

/// A message of the shown thread, as the reader lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadEntry {
    pub message: MessageId,
    pub mailbox: MailboxId,
    pub sender: SharedString,
    /// The sender's address, which picks the avatar's tint.
    pub address: SharedString,
    /// The start of its text, or its subject until that is here.
    pub snippet: SharedString,
    pub date: SharedString,
    pub unread: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReaderEvent {
    /// The user asked to download the shown message again after it failed.
    Retry { account: AccountId, message: MessageId },
    /// The user asked to download the shown message although it is over the size limit.
    DownloadAnyway { account: AccountId, message: MessageId },
    /// The user picked another message of the thread to read.
    Open(MessageId),
    /// The user asked for the next message of the list, or with `next` false the one before it.
    Step { next: bool },
    /// The user asked for the selected row again: the newest message of its thread.
    Newest,
    /// The user asked for mail from `sender` to load its remote content without asking, or with
    /// `load` false to ask again.
    LoadRemoteContentFrom { sender: SharedString, load: bool },
    /// The user said the shown message isn't junk.
    NotJunk(MailKey),
    /// The user asked to review the sender's key, which they haven't verified.
    ReviewKey,
    /// The user asked Homebase for the key that opens the shown message, or asked anew while it waits.
    GetKey(AccountId),
    /// The user asked to put the sender in the address book.
    AddContact {
        name: SharedString,
        address: SharedString,
    },
    /// The user asked for the setting that loads remote content in all mail.
    PicturesSetting,
    /// The user asked to leave the mailing list the shown message came from.
    Unsubscribe {
        key: MailKey,
        sender: SharedString,
        how: mail_mime::Unsubscribe,
    },
    /// The user answered the invitation the shown message holds.
    Answer(Attendance),
}

/// Writes an attachment of the shown message to a file. The window hands the reader one that asks
/// the mail.
pub type Downloader = Rc<dyn Fn(Download, &mut App) -> Task<Result<(), String>>>;

/// Finds the photo of an address on a message. The window hands the reader one that asks the mail.
type Photos = Rc<dyn Fn(Listed, &str, &mut App) -> Option<SenderPhoto>>;

/// Whether an address is in the address book. The window hands the reader one that asks the mail.
type AddressBook = Rc<dyn Fn(&str, &App) -> bool>;

#[derive(Debug, Clone, Copy, PartialEq)]
struct Viewport {
    width: f32,
    scale: f32,
    /// How much larger than usual the text size draws: an HTML page is laid out that much
    /// narrower and painted that much larger.
    zoom: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Target {
    key: MailKey,
    viewport: Viewport,
    remote: Remote,
    quoted: bool,
}

/// A page laid out, with the zoom it was laid out for.
type Opened = Result<Option<(f32, mail_render::Page, Document)>, mail_render::Error>;

struct Page {
    target: Target,
    layout: mail_render::Page,
    document: Arc<Document>,
    /// The painted tiles, by index; only those `kept`.
    tiles: BTreeMap<u32, Arc<RenderImage>>,
    /// The tile on its way.
    painting: Option<u32>,
    /// Tiles painted, or on their way, before the selection's highlight over them changed.
    stale: BTreeSet<u32>,
    /// Every tile asked of the document, in order.
    #[cfg(test)]
    asked: Vec<u32>,
    /// The tiles the viewport shows.
    visible: Range<u32>,
    kept: Range<u32>,
    /// Screen pixels per pixel of the layout: the text size's, or 1 where that would cut the
    /// page off.
    zoom: f32,
}

/// What changes the selection, done in order on the page's document.
enum Gesture {
    Press(f32, f32),
    Drag(f32, f32),
    Find(String, usize),
}

type Selected = Result<(Option<Option<Found>>, Option<Range<f32>>), mail_render::Error>;

struct FindBar {
    input: Entity<InputState>,
    /// The match selected, once the query has been looked for.
    found: Option<Option<Found>>,
    _subscriptions: [Subscription; 2],
}

enum RemoteState {
    Blocked,
    Loading,
    Loaded,
    Failed(FailedRemote),
}

struct PlainText {
    text: SharedString,
    pieces: Rc<[Range<usize>]>,
    list: ListState,
    /// The rem the lines were last measured at; the list keeps their heights while its width stays.
    rem: Cell<Pixels>,
}

impl PlainText {
    fn new(text: SharedString) -> PlainText {
        let pieces: Rc<[Range<usize>]> = pieces(&text).into();
        let list = ListState::new(pieces.len(), ListAlignment::Top, theme::plain_text_overdraw());
        PlainText {
            text,
            pieces,
            list,
            rem: Cell::default(),
        }
    }
}

/// What printing takes from the reader.
pub(crate) struct Printable {
    pub(crate) message: MessageId,
    /// Its inline images, as far as they are here.
    pub(crate) images: Arc<[Option<Bytes>]>,
    /// The messages of its thread in the open mailbox, oldest first, when there are several.
    pub(crate) thread: Vec<MessageId>,
}

/// The selected message: its header, the remote content bar and its body.
pub struct Reader {
    message: Option<OpenMessage>,
    placeholder: Placeholder,
    view: BodyView,
    remote: Remote,
    /// Whether the quoted history at the end of the body is shown.
    quoted: bool,
    viewport: Option<Viewport>,
    page: Option<Page>,
    failure: Option<mail_render::Error>,
    markdown: Option<SharedString>,
    /// How tall the simplified text was last drawn: nothing while a long one is still parsed.
    simplified_height: Rc<Cell<Pixels>>,
    plain_text: Option<PlainText>,
    /// Whether the shown thread is flagged; `None` where a message can't be.
    flagged: Option<bool>,
    /// What the card of the shown message's invitation says.
    card: Option<Card>,
    /// Whether every message of a long thread is listed, rather than its first and last.
    unfolded: bool,
    older_scroll: ScrollHandle,
    newer_scroll: ScrollHandle,
    markdown_in_flight: bool,
    _markdown: Option<Task<()>>,
    render_in_flight: Option<Target>,
    _render: Option<Task<()>>,
    _idle: Option<Task<()>>,
    gestures: VecDeque<Gesture>,
    _gesture: Option<Task<()>>,
    /// Where the page's top left corner was last drawn, in the window.
    page_origin: Rc<Cell<Point<Pixels>>>,
    find: Option<FindBar>,
    /// The find bar's input, kept to notice it was dropped while focused.
    find_focus: Option<FocusHandle>,
    session: Session,
    /// Whether the user asked for all of the shown message's remote content.
    load_all: bool,
    /// What the page is painted on, from the theme.
    paper: Paper,
    focus_handle: FocusHandle,
    scroll: ScrollHandle,
    link_focus: Vec<FocusHandle>,
    revealed_link: Option<usize>,
    downloader: Option<Downloader>,
    photos: Option<Photos>,
    address_book: Option<AddressBook>,
    /// Whether the card about the sender is open.
    about_sender: bool,
    /// The attachments of the shown message being saved or opened, by index.
    downloading: HashMap<usize, Arc<Transfer>>,
    /// Whether the reader is drawn again now and then for the progress of downloads.
    showing_progress: bool,
    /// Where opened attachments are written, removed on quit.
    staging: Option<tempfile::TempDir>,
    /// Whether it shows an email that waits to be sent, which can't be answered.
    preview: bool,
    /// Whether Homebase is being asked for a key.
    asking_homebase: bool,
    _quitting: Subscription,
    _theme: Subscription,
}

impl EventEmitter<ReaderEvent> for Reader {}

impl Reader {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            message: None,
            placeholder: Placeholder::Hint,
            view: BodyView::Original,
            remote: Remote::Blocked,
            quoted: false,
            viewport: None,
            page: None,
            failure: None,
            markdown: None,
            simplified_height: Rc::default(),
            plain_text: None,
            flagged: None,
            card: None,
            unfolded: false,
            older_scroll: ScrollHandle::new(),
            newer_scroll: ScrollHandle::new(),
            markdown_in_flight: false,
            _markdown: None,
            render_in_flight: None,
            _render: None,
            _idle: None,
            gestures: VecDeque::new(),
            _gesture: None,
            page_origin: Rc::default(),
            find: None,
            find_focus: None,
            session: Session::default(),
            load_all: false,
            paper: paper(cx),
            focus_handle: cx.focus_handle().tab_stop(true),
            scroll: ScrollHandle::new(),
            link_focus: Vec::new(),
            revealed_link: None,
            downloader: None,
            photos: None,
            address_book: None,
            about_sender: false,
            downloading: HashMap::new(),
            showing_progress: false,
            staging: None,
            preview: false,
            asking_homebase: false,
            _quitting: cx.on_app_quit(|reader: &mut Reader, _| {
                reader.staging.take();
                async {}
            }),
            _theme: cx.observe_global::<Theme>(Self::theme_changed),
        }
    }

    /// A reader for the approval card of an email an agent asks to send, without Reply, Reply all
    /// and Forward: those answer the message open in the window's own reader.
    pub(crate) fn preview(cx: &mut Context<Self>) -> Self {
        Self {
            preview: true,
            ..Self::new(cx)
        }
    }

    /// Paints the page again on the paper of a theme that switched appearance.
    fn theme_changed(&mut self, cx: &mut Context<Self>) {
        let paper = paper(cx);
        if self.paper != paper {
            self.paper = paper;
            self.update_body(cx);
        }
    }

    pub fn set_downloader(&mut self, downloader: Downloader) {
        self.downloader = Some(downloader);
    }

    pub(crate) fn set_photos(&mut self, photos: Photos) {
        self.photos = Some(photos);
    }

    pub(crate) fn set_address_book(&mut self, address_book: AddressBook) {
        self.address_book = Some(address_book);
    }

    /// Shows `message`, with its quoted history folded and its remote content blocked unless it
    /// loads by itself. Shown again, its thread and whether its remote content loads are updated,
    /// and its body only if that was still on its way. A UID names one message only within one
    /// UIDVALIDITY, so a message under the same key but with another id is another message.
    pub fn show(&mut self, message: OpenMessage, cx: &mut Context<Self>) {
        if let Some(current) = self
            .message
            .as_mut()
            .filter(|current| current.id() == message.id())
        {
            let loaded_by_itself = current.loads_by_itself();
            current.subject = message.subject;
            current.sender = message.sender;
            current.recipients = message.recipients;
            if !current.folder.is_empty() && !message.folder.is_empty() {
                current.folder = message.folder;
            }
            current.date = message.date;
            current.thread = message.thread;
            current.junk = message.junk;
            current.imported_junk = message.imported_junk;
            current.load_pictures = message.load_pictures;
            let loads_by_itself = current.loads_by_itself();
            let drops_remote = current.junk && self.remote == Remote::Allowed;
            cx.notify();
            if current.body.waiting() {
                current.body = message.body;
                current.unsubscribe = message.unsubscribe;
                current.invitation = message.invitation;
                drop_previews(
                    std::mem::replace(&mut current.attachments, message.attachments),
                    cx,
                );
                self.update_body(cx);
            } else {
                drop_previews(message.attachments, cx);
            }
            if drops_remote || loads_by_itself != loaded_by_itself {
                self.start_remote(loads_by_itself);
                self.restart_session();
                self.update_body(cx);
            }
            return;
        }
        if let Some(at) = message
            .thread
            .iter()
            .position(|entry| entry.message == message.message)
        {
            self.older_scroll.scroll_to_item(at.saturating_sub(1));
            self.newer_scroll.scroll_to_item(0);
        }
        let same_thread = self
            .message
            .as_ref()
            .is_some_and(|shown| message.thread.iter().any(|entry| entry.message == shown.message));
        self.unfolded = self.unfolded && same_thread;
        self.start_remote(message.loads_by_itself());
        self.drop_previews(cx);
        self.downloading.clear();
        self.message = Some(message);
        self.card = None;
        self.about_sender = false;
        self.quoted = false;
        self.load_all = false;
        self.restart_session();
        self._render = None;
        self.render_in_flight = None;
        self.failure = None;
        self.markdown = None;
        self.plain_text = None;
        self.drop_page(cx);
        self.find = None;
        self.revealed_link = None;
        self.scroll = ScrollHandle::new();
        self.update_body(cx);
    }

    /// Puts what was read in place of the body of `message` under `key`, if that is still shown
    /// and its body still on its way.
    pub fn set_body(&mut self, key: MailKey, message: MessageId, parsed: Parsed, cx: &mut Context<Self>) {
        let shown = self.message.as_mut().filter(|shown| shown.id() == (key, message));
        match shown.filter(|message| message.body.waiting()) {
            Some(message) => {
                message.body = parsed.body;
                message.unsubscribe = parsed.unsubscribe;
                message.invitation = parsed.invitation;
                message.trust = parsed.trust;
                if message.trust.as_ref().is_some_and(|trust| trust.encrypted) {
                    message.loads_remote_content = false;
                    self.remote = Remote::Blocked;
                    self.session.cancel();
                    self.session = Session::default();
                }
                drop_previews(
                    std::mem::replace(&mut message.attachments, parsed.attachments),
                    cx,
                );
                self.update_body(cx);
            }
            None => drop_previews(parsed.attachments, cx),
        }
    }

    /// Shows what came of checking who `message` is from, if it is still shown.
    pub fn set_sender_trust(&mut self, message: MessageId, trust: MessageTrust, cx: &mut Context<Self>) {
        let shown = self.message.as_mut().filter(|shown| shown.message == message);
        if let Some(sender) = shown
            .and_then(|shown| shown.trust.as_mut())
            .and_then(|trust| trust.sender.as_mut())
        {
            sender.tier = trust.tier;
            sender.found = trust.authentication;
            cx.notify();
        }
    }

    /// Gives the attachments of `message` under `key` the previews [`attachments::previews`]
    /// decoded, if it is still shown.
    pub fn set_previews(
        &mut self,
        key: MailKey,
        message: MessageId,
        previews: Vec<(usize, Arc<RenderImage>)>,
        cx: &mut Context<Self>,
    ) {
        let mut files = self
            .message
            .as_mut()
            .filter(|shown| shown.id() == (key, message))
            .map(|shown| &mut shown.attachments.files);
        for (index, preview) in previews {
            match files.as_mut().and_then(|files| files.get_mut(index)) {
                Some(file) if file.preview.is_none() => file.preview = Some(preview),
                _ => cx.drop_image(preview, None),
            }
        }
        cx.notify();
    }

    /// Gives the body of `message` under `key` the inline images fetched for it, by index in its
    /// attachments, and lays it out again with them, if it is still shown.
    pub fn set_inline_images(
        &mut self,
        key: MailKey,
        message: MessageId,
        images: Vec<(usize, Bytes)>,
        cx: &mut Context<Self>,
    ) {
        let Some(shown) = self.message.as_mut().filter(|shown| shown.id() == (key, message)) else {
            return;
        };
        shown.attachments.fetched(images);
        self._render = None;
        self.render_in_flight = None;
        self.update_body_with(true, cx);
    }

    /// Shows no message, just `placeholder`.
    pub fn clear(&mut self, placeholder: Placeholder, cx: &mut Context<Self>) {
        self.drop_previews(cx);
        self.message = None;
        self.card = None;
        self.about_sender = false;
        self.plain_text = None;
        self.load_all = false;
        self.restart_session();
        self.placeholder = placeholder;
        self.drop_page(cx);
        self._render = None;
        self.render_in_flight = None;
        cx.notify();
    }

    /// Asks to open the message after the shown one in its thread, or with `next` false the one
    /// before it.
    pub fn open_in_thread(&mut self, next: bool, cx: &mut Context<Self>) {
        let Some(message) = &self.message else {
            return;
        };
        let thread = &message.thread;
        let Some(at) = thread.iter().position(|entry| entry.message == message.message) else {
            return;
        };
        let neighbour = if next {
            at.checked_add(1)
        } else {
            at.checked_sub(1)
        };
        if let Some(entry) = neighbour.and_then(|at| thread.get(at)) {
            cx.emit(ReaderEvent::Open(entry.message));
        }
    }

    /// The message on screen.
    pub fn key(&self) -> Option<MailKey> {
        self.message.as_ref().map(|message| message.key)
    }

    /// The message on screen, by key and id.
    pub fn shown(&self) -> Option<(MailKey, MessageId)> {
        self.message.as_ref().map(OpenMessage::id)
    }

    /// Whether the key that is missing is being asked for.
    pub(crate) fn set_asking_homebase(&mut self, asking: bool, cx: &mut Context<Self>) {
        self.asking_homebase = asking;
        cx.notify();
    }

    /// Has the shown message wait for its body again if no key opened it, now that there is another.
    pub(crate) fn read_again(&mut self, cx: &mut Context<Self>) {
        let closed =
            |message: &&mut OpenMessage| message.trust.as_ref().is_some_and(|trust| trust.missing_key);
        if let Some(message) = self.message.as_mut().filter(closed) {
            message.body = Body::Preparing;
            message.trust = None;
            self.markdown = None;
            self.plain_text = None;
            self.drop_page(cx);
            self.scroll = ScrollHandle::new();
            self.update_body(cx);
        }
    }

    /// Whether the shown message's body is still on its way.
    pub fn waits_for_body(&self) -> bool {
        self.message
            .as_ref()
            .is_some_and(|message| message.body.waiting())
    }

    /// Whether a Blitz layout, a tile's paint or a Markdown conversion is under way.
    pub fn rendering(&self) -> bool {
        self.render_in_flight.is_some()
            || self.markdown_in_flight
            || self.page.as_ref().is_some_and(|page| page.painting.is_some())
    }

    /// Allows remote content when the shown message `loads_by_itself`, else blocks it. It waits for
    /// the next draw: the row selected in the list of a one-pane window isn't opened yet, and its
    /// sender mustn't hear that it was.
    fn start_remote(&mut self, loads_by_itself: bool) {
        self.remote = if loads_by_itself {
            self.viewport = None;
            Remote::Allowed
        } else {
            Remote::Blocked
        };
    }

    /// Flips remote content, but only while the body that has it is on screen.
    pub fn toggle_remote_content(&mut self, cx: &mut Context<Self>) {
        if !self.has_remote_content() || self.never_loads_remote() {
            return;
        }
        self.remote = match self.remote {
            Remote::Blocked => Remote::Allowed,
            Remote::Allowed => Remote::Blocked,
        };
        self.restart_session();
        self.update_body(cx);
    }

    /// Loads remote content in this message and, from now on, in all mail from its sender; or
    /// with `load` false blocks it and asks again for the sender's mail.
    pub fn load_remote_content_from_sender(&mut self, load: bool, cx: &mut Context<Self>) {
        if load && self.never_loads_remote() {
            return;
        }
        let Some(message) = self.message.as_mut() else {
            return;
        };
        let Some(sender) = message.sender_email.clone().filter(|_| !message.asks_each_time()) else {
            return;
        };
        message.loads_remote_content = load;
        cx.emit(ReaderEvent::LoadRemoteContentFrom { sender, load });
        let remote = if load { Remote::Allowed } else { Remote::Blocked };
        if self.remote != remote {
            self.remote = remote;
            self.restart_session();
        }
        self.update_body(cx);
    }

    /// Shows or folds away the quoted history at the end of the body.
    pub fn toggle_quoted(&mut self, cx: &mut Context<Self>) {
        if !self.message.as_ref().is_some_and(|message| message.body.quotes()) {
            return;
        }
        self.quoted = !self.quoted;
        self.markdown = None;
        self.plain_text = None;
        self.scroll = ScrollHandle::new();
        self.update_body(cx);
    }

    /// Whether the quoted history at the end of the body is shown.
    pub fn shows_quoted(&self) -> bool {
        self.quoted
    }

    /// Asks to leave the mailing list the shown message came from.
    pub fn unsubscribe(&mut self, cx: &mut Context<Self>) {
        if let Some(message) = &self.message
            && let Some(how) = message.unsubscribe.clone()
        {
            cx.emit(ReaderEvent::Unsubscribe {
                key: message.key,
                sender: message.sender.clone(),
                how,
            });
        }
    }

    pub(crate) fn printable(&self) -> Option<Printable> {
        let message = self.message.as_ref()?;
        Some(Printable {
            message: message.message,
            images: message.attachments.images.clone(),
            thread: message.thread.iter().map(|entry| entry.message).collect(),
        })
    }

    /// The invitation the shown message holds, with the message and whether it was encrypted.
    pub fn invitation(&self) -> Option<(MailKey, MessageId, Arc<Invitation>, bool)> {
        let message = self.message.as_ref()?;
        let invitation = message.invitation.clone()?;
        Some((message.key, message.message, invitation, message.decrypted()))
    }

    pub fn card(&self) -> Option<&Card> {
        self.card.as_ref()
    }

    /// Shows `card` over the body.
    pub fn set_card(&mut self, card: Card, cx: &mut Context<Self>) {
        if self.card.as_ref() != Some(&card) {
            self.card = Some(card);
            cx.notify();
        }
    }

    fn restart_session(&mut self) {
        self.session.cancel();
        self.session = if self.load_all {
            Session::raised()
        } else {
            Session::default()
        };
    }

    /// Fetches the page's remote content again, after some of it failed to load.
    pub fn retry_remote_content(&mut self, cx: &mut Context<Self>) {
        if self.has_remote_content() && self.can_retry() {
            self.session.cancel();
            self.session = self.session.retrying();
            self.update_body_with(true, cx);
        }
    }

    /// Loads what the message's limits on remote content stopped, for this message only.
    pub fn load_all_remote_content(&mut self, cx: &mut Context<Self>) {
        if self.has_remote_content() && self.can_load_all() {
            self.load_all = true;
            self.session.cancel();
            self.session = self.session.raising();
            self.update_body_with(true, cx);
        }
    }

    /// Some remote content failed in a way that fetching again may mend.
    fn can_retry(&self) -> bool {
        matches!(self.remote_content_state(), RemoteState::Failed(failed) if failed.retryable() > 0)
    }

    /// The message's limits stopped some remote content, and they aren't raised yet.
    fn can_load_all(&self) -> bool {
        !self.load_all
            && matches!(self.remote_content_state(), RemoteState::Failed(failed) if failed.over_limit > 0)
    }

    fn never_loads_remote(&self) -> bool {
        self.message.as_ref().is_some_and(OpenMessage::never_loads_remote)
    }

    /// Whether the body as it is shown has remote content, loaded or not.
    fn has_remote_content(&self) -> bool {
        self.view == BodyView::Original
            && self.failure.is_none()
            && self.html().is_some_and(|html| !html.remote_resources.is_empty())
    }

    fn remote_content_state(&self) -> RemoteState {
        let loaded = self
            .page
            .as_ref()
            .filter(|page| page.target.remote == Remote::Allowed);
        match (self.remote, loaded) {
            (Remote::Blocked, _) => RemoteState::Blocked,
            (Remote::Allowed, None) => RemoteState::Loading,
            (Remote::Allowed, Some(page))
                if page.layout.failed_remote.total() > 0 && self.render_in_flight.is_some() =>
            {
                RemoteState::Loading
            }
            (Remote::Allowed, Some(page)) if page.layout.failed_remote.total() > 0 => {
                RemoteState::Failed(page.layout.failed_remote)
            }
            (Remote::Allowed, Some(_)) => RemoteState::Loaded,
        }
    }

    /// Whether the thread shown is flagged, for the star after its subject.
    pub(crate) fn set_flagged(&mut self, flagged: bool, cx: &mut Context<Self>) {
        self.flagged = Some(flagged);
        cx.notify();
    }

    pub fn toggle_simplified(&mut self, cx: &mut Context<Self>) {
        self.view = match self.view {
            BodyView::Original => BodyView::Simplified,
            BodyView::Simplified => BodyView::Original,
        };
        self.update_body(cx);
    }

    pub fn view(&self) -> BodyView {
        self.view
    }

    pub fn remote(&self) -> Remote {
        self.remote
    }

    /// Whether the body on screen is a Blitz page, as opposed to Markdown or nothing yet.
    pub fn shows_page(&self) -> bool {
        self.page.is_some() && self.view == BodyView::Original && self.failure.is_none()
    }

    /// The sentence shown in place of the body, while there is no body to show.
    pub fn notice(&self) -> Option<SharedString> {
        let Some(message) = &self.message else {
            return match &self.placeholder {
                Placeholder::Blank => None,
                Placeholder::Hint => Some(no_selection()),
                Placeholder::Notice(notice) => Some(notice.clone()),
            };
        };
        match &message.body {
            Body::Html { .. } if self.laying_out() => Body::Preparing.notice(),
            body => body.notice(),
        }
    }

    #[cfg(test)]
    pub(crate) fn body_html(&self) -> Option<&str> {
        match &self.message.as_ref()?.body {
            Body::Html { html, .. } => Some(&html.html),
            _ => None,
        }
    }

    /// Whether the HTML body of `message`, quoted history included, is on screen down to its end, or
    /// to where a page too long to lay out ends: laid out, painted and scrolled there, or without any
    /// text.
    pub(crate) fn shows_end(&self, message: MessageId) -> bool {
        let Some(shown) = self.message.as_ref().filter(|shown| shown.message == message) else {
            return false;
        };
        if matches!(shown.body, Body::Empty) {
            return true;
        }
        if self.notice().is_some() || (shown.body.quotes() && !self.quoted) {
            return false;
        }
        let (height, range) = (self.scroll.bounds().size.height, self.scroll.max_offset().y);
        let drawn = match &self.page {
            Some(page) if self.shows_page() => {
                let last = page.layout.tiles().saturating_sub(1);
                self.scroll_covers(page.layout.height * page.zoom)
                    && self.target() == Some(page.target)
                    && page
                        .visible
                        .clone()
                        .chain([last])
                        .all(|tile| page.tiles.contains_key(&tile))
            }
            _ => self.markdown.is_some(),
        };
        drawn && height > Pixels::ZERO && seen_whole_body(f32::from(self.scroll.offset().y), f32::from(range))
    }

    /// Whether the page on screen cuts part of the message off at its side, where no scrolling
    /// brings it into view.
    pub(crate) fn clips(&self) -> bool {
        self.shows_page() && self.page.as_ref().is_some_and(|page| page.layout.clipped)
    }

    /// Whether the page on screen is too long to lay out, and ends before the message does.
    pub(crate) fn truncates(&self) -> bool {
        self.shows_page() && self.page.as_ref().is_some_and(|page| page.layout.truncated)
    }

    /// Whether the original layout of an HTML body is still to come.
    fn laying_out(&self) -> bool {
        self.page.is_none() && self.view == BodyView::Original && self.failure.is_none()
    }

    /// Whether the body is on its way: downloading, being read or being laid out.
    fn loading(&self) -> bool {
        self.message.as_ref().is_some_and(|message| match &message.body {
            Body::Fetching | Body::Preparing => true,
            Body::Html { .. } => self.laying_out(),
            _ => false,
        })
    }

    /// The HTML on screen: without its quoted history unless that is shown.
    fn html(&self) -> Option<Arc<SanitizedHtml>> {
        match &self.message.as_ref()?.body {
            Body::Html {
                unquoted: Some(unquoted),
                ..
            } if !self.quoted => Some(unquoted.clone()),
            Body::Html { html, .. } => Some(html.clone()),
            _ => None,
        }
    }

    /// The plain text on screen: without its quoted history unless that is shown.
    fn text(&self) -> Option<SharedString> {
        match &self.message.as_ref()?.body {
            Body::Text {
                text,
                quote_start: Some(start),
            } if !self.quoted => Some(text[..*start].trim_end().to_owned().into()),
            Body::Text { text, .. } => Some(text.clone()),
            _ => None,
        }
    }

    fn target(&self) -> Option<Target> {
        Some(Target {
            key: self.key()?,
            viewport: self.viewport?,
            remote: self.remote,
            quoted: self.quoted,
        })
    }

    fn set_viewport(&mut self, viewport: Viewport, cx: &mut Context<Self>) {
        if self.viewport != Some(viewport) {
            self.viewport = Some(viewport);
            self.update_body(cx);
        }
    }

    fn update_body(&mut self, cx: &mut Context<Self>) {
        self.update_body_with(false, cx);
    }

    fn update_body_with(&mut self, force: bool, cx: &mut Context<Self>) {
        self.simplified_height.set(Pixels::ZERO);
        cx.notify();
        if self.plain_text.is_none()
            && let Some(text) = self.text()
        {
            self.plain_text = Some(PlainText::new(text));
        }
        let Some(html) = self.html() else {
            return;
        };
        if self.view == BodyView::Simplified || self.failure.is_some() {
            if self.markdown.is_none() && !self.markdown_in_flight {
                self.markdown_in_flight = true;
                let shown = (self.shown(), self.quoted);
                let cut = text!("reader.cut");
                let conversion = cx
                    .background_executor()
                    .spawn(async move { mail_render::to_markdown(&html.html, &cut) });
                self._markdown = Some(cx.spawn(async move |this, cx| {
                    let markdown = conversion.await;
                    this.update(cx, |this, cx| this.converted(shown, markdown, cx))
                        .ok();
                }));
            }
            return;
        }
        let Some(target) = self.target() else {
            return;
        };
        let page_is_current = self
            .page
            .as_ref()
            .is_some_and(|page| page.target == target && page.layout.paper == self.paper);
        let rendering_this_message = self
            .render_in_flight
            .is_some_and(|rendering| rendering.key == target.key);
        if (page_is_current && !force) || rendering_this_message {
            return;
        }
        self.render_in_flight = Some(target);
        let (session, paper) = (self.session.clone(), self.paper);
        let images = self
            .message
            .as_ref()
            .map_or_default(|message| message.attachments.images.clone());
        let render = cx.background_executor().spawn(async move {
            let Viewport { width, scale, zoom } = target.viewport;
            let open = |zoom: f32| {
                let (width, scale, remote) = (width / zoom, scale * zoom, target.remote);
                let opened = mail_render::open_on(&html, &images, width, scale, remote, paper, &session);
                opened.map(|opened| opened.map(|(layout, document)| (zoom, layout, document)))
            };
            match open(zoom) {
                // Nothing scrolls sideways, so larger text must not cut off more than usual.
                Ok(Some((_, layout, _))) if zoom > 1. && layout.clipped => open(1.),
                opened => opened,
            }
        });
        self._render = Some(cx.spawn(async move |this, cx| {
            let page = render.await;
            this.update(cx, |this, cx| this.rendered(target, page, cx)).ok();
        }));
    }

    fn converted(
        &mut self,
        converted: (Option<(MailKey, MessageId)>, bool),
        markdown: String,
        cx: &mut Context<Self>,
    ) {
        self.markdown_in_flight = false;
        if converted == (self.shown(), self.quoted) {
            self.markdown = Some(markdown.into());
        } else {
            self.update_body(cx);
        }
        cx.notify();
    }

    fn rendered(&mut self, target: Target, opened: Opened, cx: &mut Context<Self>) {
        self.render_in_flight = None;
        let shows_this_content = self.target().is_some_and(|now| {
            (now.key, now.remote, now.quoted) == (target.key, target.remote, target.quoted)
        });
        if shows_this_content {
            match opened {
                Ok(Some((zoom, layout, document))) => {
                    self.drop_page(cx);
                    let handles = self.link_focus.len().max(layout.links.len());
                    self.link_focus
                        .resize_with(handles, || cx.focus_handle().tab_stop(true));
                    self.page = Some(Page {
                        target,
                        layout,
                        document: Arc::new(document),
                        tiles: BTreeMap::new(),
                        painting: None,
                        stale: BTreeSet::new(),
                        #[cfg(test)]
                        asked: Vec::new(),
                        visible: 0..0,
                        kept: 0..0,
                        zoom,
                    });
                    self.show_tiles(0..1, cx);
                }
                Ok(None) => {}
                Err(error) => self.failure = Some(error),
            }
        }
        self.update_body(cx);
    }

    fn scroll_by(&mut self, delta: Pixels, cx: &mut Context<Self>) {
        match &self.plain_text {
            Some(plain_text) => plain_text.list.scroll_by(delta),
            None => {
                let offset = self.scroll.offset();
                self.scroll.set_offset(point(offset.x, offset.y - delta));
            }
        }
        cx.notify();
    }

    /// Whether the body is scrolled to its last line, or has nothing to scroll. Not while it loads.
    fn at_end(&self) -> bool {
        let Some(message) = &self.message else {
            return true;
        };
        if self.loading() {
            return false;
        }
        if let Some(plain_text) = &self.plain_text {
            let list = &plain_text.list;
            let last = list.item_count().saturating_sub(1);
            let bottom = list.viewport_bounds().bottom();
            return list
                .bounds_for_item(last)
                .is_some_and(|item| f32::from(item.bottom() - bottom) <= 0.5);
        }
        let drawn = match &self.page {
            Some(page) if self.shows_page() => self.scroll_covers(page.layout.height * page.zoom),
            _ => !matches!(message.body, Body::Html { .. }) || self.simplified_drawn(),
        };
        let range = self.scroll.max_offset().y;
        drawn && seen_whole_body(f32::from(self.scroll.offset().y), f32::from(range))
    }

    /// Whether the simplified text is converted and on screen. Without a letter or digit there may
    /// be nothing to draw.
    fn simplified_drawn(&self) -> bool {
        self.markdown.as_ref().is_some_and(|markdown| {
            self.simplified_height.get() > Pixels::ZERO || !markdown.contains(char::is_alphanumeric)
        })
    }

    /// Whether the scroll range takes in a page this tall. It is stale until the page's first frame.
    fn scroll_covers(&self, height: f32) -> bool {
        f32::from(self.scroll.max_offset().y + self.scroll.bounds().size.height) + 1. >= height
    }

    /// The focus and the keys that work whether or not a message is shown.
    fn reading<E: InteractiveElement>(&self, element: E, cx: &mut Context<Self>) -> E {
        element
            .track_focus(&self.focus_handle)
            .key_context(KEY_CONTEXT)
            .on_action(cx.listener(|_, _: &NextMessage, _, cx| {
                cx.emit(ReaderEvent::Step { next: true });
            }))
            .on_action(cx.listener(|_, _: &PreviousMessage, _, cx| {
                cx.emit(ReaderEvent::Step { next: false });
            }))
            .on_action(cx.listener(|this, _: &NewestMessage, window, cx| {
                if this.focus_handle.is_focused(window) {
                    cx.emit(ReaderEvent::Newest);
                } else {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, _: &PageDown, window, cx| this.page_down(window, cx)))
    }

    fn page_down(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.at_end() {
            cx.emit(ReaderEvent::Step { next: true });
        } else {
            self.scroll_by(self.page_height(window), cx);
        }
    }

    pub(crate) fn scroll_to_top(&mut self, cx: &mut Context<Self>) {
        match &self.plain_text {
            Some(plain_text) => plain_text.list.scroll_to(ListOffset::default()),
            None => self
                .scroll
                .set_offset(point(self.scroll.offset().x, Pixels::ZERO)),
        }
        cx.notify();
    }

    fn scroll_to_bottom(&mut self, cx: &mut Context<Self>) {
        match &self.plain_text {
            Some(plain_text) => plain_text.list.scroll_to_end(),
            None => self
                .scroll
                .set_offset(point(self.scroll.offset().x, -self.scroll.max_offset().y)),
        }
        cx.notify();
    }

    fn page_height(&self, window: &Window) -> Pixels {
        let height = match &self.plain_text {
            Some(plain_text) => plain_text.list.viewport_bounds().size.height,
            None => self.scroll.bounds().size.height,
        };
        (height - window.line_height()).max(window.line_height())
    }

    fn drawn_link_count(&self) -> usize {
        match &self.page {
            Some(page) if self.shows_page() => page.layout.links.len(),
            _ => 0,
        }
    }

    /// GPUI dispatches keys from the window root when the focused handle isn't drawn, which
    /// skips the Inbox and Reader key contexts.
    fn refocus_body_if_focus_hidden(&mut self, window: &mut Window, cx: &mut App) {
        let find_hidden = self.message.is_none() || self.find.is_none();
        let find = self.find_focus.as_ref().filter(|_| find_hidden);
        let hidden = &self.link_focus[self.drawn_link_count()..];
        if hidden.iter().chain(find).any(|focus| focus.is_focused(window)) {
            window.focus(&self.focus_handle, cx);
        }
        if self.find.is_none() {
            self.find_focus = None;
        }
    }

    fn reveal_focused_link(&mut self, window: &Window) {
        let focused = self.link_focus.iter().position(|focus| focus.is_focused(window));
        if focused == self.revealed_link {
            return;
        }
        self.revealed_link = focused;
        let rect = focused.and_then(|ix| self.page.as_ref()?.layout.links.get(ix)?.rects.first().copied());
        if let Some(rect) = rect {
            self.reveal(rect, window.line_height());
        }
    }

    fn page_zoom(&self) -> f32 {
        self.page.as_ref().map_or(1., |page| page.zoom)
    }

    /// Scrolls `rect` of the page into view with `room` around it.
    fn reveal(&self, rect: mail_render::Rect, room: Pixels) {
        let zoom = self.page_zoom();
        let offset = self.scroll.offset();
        let top = revealed_scroll_top(
            -offset.y,
            self.scroll.bounds().size.height,
            px(rect.y * zoom) - room,
            px((rect.y + rect.height) * zoom) + room,
        );
        self.scroll.set_offset(point(offset.x, -top));
    }

    /// GPUI keeps an image in its atlas until told to drop it.
    fn drop_page(&mut self, cx: &mut App) {
        for image in self
            .page
            .take()
            .into_iter()
            .flat_map(|page| page.tiles.into_values())
        {
            cx.drop_image(image, None);
        }
        self._idle = None;
        self.gestures.clear();
        self._gesture = None;
    }

    /// Keeps the tiles of `visible` and one each side of them painted, and after [`IDLE`]
    /// without another change only those of `visible`.
    fn show_tiles(&mut self, visible: Range<u32>, cx: &mut Context<Self>) {
        let Some(page) = &mut self.page else {
            return;
        };
        page.visible = visible.clone();
        let kept = visible.start.saturating_sub(OVERSCAN_TILES)
            ..(visible.end + OVERSCAN_TILES).min(page.layout.tiles());
        self.keep_tiles(kept, cx);
        self._idle = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(IDLE).await;
            this.update(cx, |this, cx| this.keep_tiles(visible, cx)).ok();
        }));
    }

    /// Frees the page's tiles while the window is minimised.
    pub(crate) fn drop_tiles(&mut self, cx: &mut Context<Self>) {
        self._idle = None;
        self.keep_tiles(0..0, cx);
    }

    /// Paints the tiles [`Reader::drop_tiles`] freed for the window's first frame, which waits
    /// [`REPAINT`] for them at most.
    pub(crate) fn restore_tiles(&mut self, cx: &mut Context<Self>) {
        let Some(page) = self.page.as_mut().filter(|page| page.kept.is_empty()) else {
            return;
        };
        let (document, visible) = (page.document.clone(), page.visible.clone());
        let tiles = visible.clone();
        let paint = cx.background_executor().spawn(async move {
            let paint = |index| Some((index, render_image(document.paint(index).ok()??)?));
            tiles.filter_map(paint).collect::<Vec<_>>()
        });
        if let Ok(tiles) = cx.foreground_executor().block_with_timeout(REPAINT, paint) {
            page.tiles.extend(tiles);
        }
        self.show_tiles(visible, cx);
        cx.notify();
    }

    /// The tiles the viewport shows and those held, while a page is on screen.
    #[cfg(test)]
    pub(crate) fn tiles_held(&self) -> Option<(Range<u32>, Vec<u32>)> {
        let page = self.page.as_ref()?;
        Some((page.visible.clone(), page.tiles.keys().copied().collect()))
    }

    /// Frees the tiles outside `kept` and paints those of it that aren't yet.
    fn keep_tiles(&mut self, kept: Range<u32>, cx: &mut Context<Self>) {
        let Some(page) = &mut self.page else {
            return;
        };
        page.tiles.retain(|index, image| {
            let keep = kept.contains(index);
            if !keep {
                cx.drop_image(image.clone(), None);
            }
            keep
        });
        page.stale.retain(|index| kept.contains(index));
        page.kept = kept;
        self.paint_next(cx);
    }

    /// Paints the next kept tile that is missing or stale, visible ones first, once none is on
    /// its way: a tile scrolled past before its turn is never painted, and only one paint at a
    /// time waits on the document.
    fn paint_next(&mut self, cx: &mut Context<Self>) {
        let Some(page) = self.page.as_mut().filter(|page| page.painting.is_none()) else {
            return;
        };
        let Some(index) = page.visible.clone().chain(page.kept.clone()).find(|index| {
            page.kept.contains(index) && (!page.tiles.contains_key(index) || page.stale.contains(index))
        }) else {
            return;
        };
        page.stale.remove(&index);
        page.painting = Some(index);
        #[cfg(test)]
        page.asked.push(index);
        let document = page.document.clone();
        let paint = cx.background_executor().spawn({
            let document = document.clone();
            async move { document.paint(index).map(|tile| tile.and_then(render_image)) }
        });
        cx.spawn(async move |this, cx| {
            let tile = paint.await;
            this.update(cx, |this, cx| this.painted(&document, index, tile, cx))
                .ok();
        })
        .detach();
    }

    fn painted(
        &mut self,
        document: &Arc<Document>,
        index: u32,
        tile: Result<Option<Arc<RenderImage>>, mail_render::Error>,
        cx: &mut Context<Self>,
    ) {
        let Some(page) = self
            .page
            .as_mut()
            .filter(|page| Arc::ptr_eq(&page.document, document))
        else {
            return;
        };
        page.painting = None;
        match tile {
            Ok(Some(image)) if page.kept.contains(&index) => {
                if let Some(old) = page.tiles.insert(index, image) {
                    cx.drop_image(old, None);
                }
            }
            Ok(_) => {}
            Err(error) => return self.renderer_failed(error, cx),
        }
        self.paint_next(cx);
        cx.notify();
    }

    /// Falls back to the simplified text once the page's document stops.
    fn renderer_failed(&mut self, error: mail_render::Error, cx: &mut Context<Self>) {
        self.failure = Some(error);
        self.update_body(cx);
    }

    /// Paints again the kept tiles that cover `rows` of the page.
    fn repaint(&mut self, rows: Range<f32>, cx: &mut Context<Self>) {
        let Some(page) = &mut self.page else {
            return;
        };
        let covering = tiles_covering(rows, page.layout.scale, page.layout.tiles());
        page.stale
            .extend(covering.filter(|index| page.tiles.contains_key(index) || page.painting == Some(*index)));
        self.paint_next(cx);
    }

    /// Changes the selection after the changes before it, a drag replacing the one waiting.
    fn gesture(&mut self, gesture: Gesture, cx: &mut Context<Self>) {
        if let (Gesture::Drag(..), Some(Gesture::Drag(..))) = (&gesture, self.gestures.back()) {
            self.gestures.pop_back();
        }
        self.gestures.push_back(gesture);
        self.next_gesture(cx);
    }

    fn next_gesture(&mut self, cx: &mut Context<Self>) {
        if self._gesture.is_some() {
            return;
        }
        let Some(page) = &self.page else {
            self.gestures.clear();
            return;
        };
        let Some(gesture) = self.gestures.pop_front() else {
            return;
        };
        let document = page.document.clone();
        let selected = cx.background_executor().spawn({
            let document = document.clone();
            async move {
                match gesture {
                    Gesture::Press(x, y) => document.press(x, y).map(|rows| (None, rows)),
                    Gesture::Drag(x, y) => document.drag(x, y).map(|rows| (None, rows)),
                    Gesture::Find(query, index) => document
                        .find(&query, index)
                        .map(|(found, rows)| (Some(found), rows)),
                }
            }
        });
        self._gesture = Some(cx.spawn(async move |this, cx| {
            let selected = selected.await;
            this.update(cx, |this, cx| this.selected(&document, selected, cx))
                .ok();
        }));
    }

    fn selected(&mut self, document: &Arc<Document>, selected: Selected, cx: &mut Context<Self>) {
        self._gesture = None;
        if self
            .page
            .as_ref()
            .is_some_and(|page| Arc::ptr_eq(&page.document, document))
        {
            match selected {
                Ok((found, rows)) => {
                    if let Some(rows) = rows {
                        self.repaint(rows, cx);
                    }
                    if let (Some(found), Some(find)) = (found, &mut self.find) {
                        find.found = Some(found);
                        if let Some(found) = found {
                            let room = px(found.rect.height * self.page_zoom());
                            self.reveal(found.rect, room);
                        }
                    }
                }
                Err(error) => self.renderer_failed(error, cx),
            }
        }
        self.next_gesture(cx);
        cx.notify();
    }

    fn on_page(&self, position: Point<Pixels>) -> (f32, f32) {
        let at = position - self.page_origin.get();
        let zoom = self.page_zoom();
        (f32::from(at.x) / zoom, f32::from(at.y) / zoom)
    }

    fn press(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle, cx);
        let (x, y) = self.on_page(event.position);
        self.gesture(Gesture::Press(x, y), cx);
    }

    fn drag(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if event.pressed_button == Some(MouseButton::Left) {
            let (x, y) = self.on_page(event.position);
            self.gesture(Gesture::Drag(x, y), cx);
        }
    }

    /// Puts the text selected on the page on the clipboard.
    pub fn copy_selection(&mut self, cx: &mut Context<Self>) {
        let Some(page) = self.page.as_ref().filter(|_| self.shows_page()) else {
            return;
        };
        let document = page.document.clone();
        let text = cx
            .background_executor()
            .spawn(async move { document.selected_text() });
        cx.spawn(async move |_, cx| {
            if let Ok(Some(text)) = text.await {
                cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string(text)));
            }
        })
        .detach();
    }

    /// Opens the find bar over the page, or focuses it.
    pub fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.shows_page() {
            return;
        }
        let find = self.find.get_or_insert_with(|| {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(text!("reader.find")));
            let subscriptions = [
                cx.subscribe_in(&input, window, Self::on_find_event),
                settings::on_change(window, cx, |this: &mut Self, window, cx| {
                    if let Some(find) = &this.find {
                        find.input.update(cx, |input, cx| {
                            input.set_placeholder(text!("reader.find"), window, cx);
                        });
                    }
                }),
            ];
            FindBar {
                input,
                found: None,
                _subscriptions: subscriptions,
            }
        });
        find.input.update(cx, |input, cx| input.focus(window, cx));
        self.find_focus = Some(find.input.focus_handle(cx));
        cx.notify();
    }

    fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find = None;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn on_find_event(
        &mut self,
        input: &Entity<InputState>,
        event: &InputEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let next = match event {
            InputEvent::Change => 0,
            InputEvent::PressEnter { .. } => self
                .find
                .as_ref()
                .and_then(|find| find.found.flatten())
                .map_or(0, |found| found.index + 1),
            InputEvent::Focus | InputEvent::Blur => return,
        };
        let query = input.read(cx).value().to_string();
        if let Some(find) = &mut self.find {
            find.found = None;
        }
        self.gesture(Gesture::Find(query, next), cx);
    }

    fn drop_previews(&mut self, cx: &mut App) {
        if let Some(message) = &mut self.message {
            drop_previews(std::mem::take(&mut message.attachments), cx);
        }
    }

    fn file(&self, index: usize) -> Option<&File> {
        self.message.as_ref()?.attachments.files.get(index)
    }

    /// Asks where to save the attachment at `index`, then writes it there.
    fn save(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(file) = self.file(index) else {
            return;
        };
        let chosen = cx.prompt_for_new_path(&attachments::download_dir(), Some(&file.name()));
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(to))) = chosen.await {
                this.update_in(cx, |this, window, cx| this.download(index, to, false, window, cx))
                    .ok();
            }
        })
        .detach();
    }

    /// Writes the attachment at `index` to a private directory and opens it in the system's
    /// default app.
    fn open(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self.file(index).filter(|file| file.opens()).map(File::name) else {
            return;
        };
        self.open_as(index, &name, window, cx);
    }

    /// Opens the calendar of the shown invitation in the system's calendar app.
    pub fn open_in_calendar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.card.as_ref().is_none_or(|card| !card.current) {
            return;
        }
        let mut files = self.message.iter().flat_map(|message| &message.attachments.files);
        if let Some(index) = files.position(|file| file.invitation) {
            self.open_as(index, "invite.ics", window, cx);
        }
    }

    fn open_as(&mut self, index: usize, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.downloading.contains_key(&index) {
            return;
        }
        match self.stage(name) {
            Ok(to) => self.download(index, to, true, window, cx),
            Err(error) => {
                window.push_notification(text!("attachment.cant_open", name = name, error = error), cx);
            }
        }
    }

    /// Stops downloading the attachment at `index`.
    fn cancel(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(transfer) = self.downloading.remove(&index) {
            transfer.cancel();
            cx.notify();
        }
    }

    fn stage(&mut self, name: &str) -> std::io::Result<PathBuf> {
        let staging = match self.staging.take() {
            Some(staging) => staging,
            None => attachments::staging()?,
        };
        attachments::staged(self.staging.insert(staging).path(), name)
    }

    fn download(
        &mut self,
        index: usize,
        to: PathBuf,
        open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(message), Some(downloader)) = (&self.message, self.downloader.clone()) else {
            return;
        };
        let Some(file) = message.attachments.files.get(index) else {
            return;
        };
        if self.downloading.contains_key(&index) {
            return;
        }
        let shown = message.message;
        let name = file.name();
        let wants_preview = file.is_image() && file.preview.is_none();
        let transfer = Arc::new(Transfer::default());
        let download = Download {
            account: message.key.account,
            message: shown,
            attachment: file.attachment.clone(),
            to: to.clone(),
            transfer: transfer.clone(),
        };
        self.downloading.insert(index, transfer.clone());
        self.show_progress(cx);
        let writing = downloader(download, cx);
        cx.spawn_in(window, async move |this, cx| {
            let written = writing.await;
            let preview = match &written {
                Ok(()) if wants_preview => {
                    let path = to.clone();
                    cx.background_executor()
                        .spawn(async move {
                            let file = std::fs::File::open(path).ok()?;
                            attachments::preview(std::io::BufReader::new(file))
                        })
                        .await
                }
                _ => None,
            };
            this.update_in(cx, |this, window, cx| {
                if this
                    .downloading
                    .get(&index)
                    .is_some_and(|current| Arc::ptr_eq(current, &transfer))
                {
                    this.downloading.remove(&index);
                }
                let file = this
                    .message
                    .as_mut()
                    .filter(|message| message.message == shown)
                    .and_then(|message| message.attachments.files.get_mut(index));
                match (file, preview) {
                    (Some(file), preview) => file.preview = file.preview.take().or(preview),
                    (None, Some(preview)) => cx.drop_image(preview, None),
                    (None, None) => {}
                }
                match written {
                    _ if transfer.cancelled() => {}
                    Ok(()) if open => cx.open_with_system(&to),
                    Ok(()) => window.push_notification(text!("attachment.saved", name = name), cx),
                    Err(error) => window.push_notification(
                        text!("attachment.not_downloaded", name = name, error = error),
                        cx,
                    ),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Draws the reader again now and then while attachments download, so their progress shows.
    fn show_progress(&mut self, cx: &mut Context<Self>) {
        if self.showing_progress {
            return;
        }
        self.showing_progress = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(PROGRESS_INTERVAL).await;
                let downloading = this.update(cx, |this, cx| {
                    cx.notify();
                    this.showing_progress = !this.downloading.is_empty();
                    this.showing_progress
                });
                if !downloading.unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
    }

    fn photo_of(&self, message: Listed, address: &str, cx: &mut App) -> Option<SenderPhoto> {
        self.photos.as_ref()?(message, address, cx)
    }

    /// The sender's avatar, which opens the card about them.
    fn render_avatar(&self, message: &OpenMessage, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let reader = cx.weak_entity();
        let listed = (message.key.mailbox, message.message);
        let address = message.sender_email.clone().unwrap_or_default();
        let kept = self
            .address_book
            .as_ref()
            .filter(|_| self.about_sender && !message.junk && !address.is_empty())
            .map(|address_book| address_book(&address, cx));
        SenderCard {
            name: message.sender.clone(),
            photo: self.photo_of(listed, &address, cx).filter(|_| !message.junk),
            book: kept.map(|kept| match kept {
                true => Book::Kept,
                false => {
                    let (name, address) = (message.sender.clone(), address.clone());
                    let reader = reader.clone();
                    Book::Offered(Rc::new(move |cx| {
                        let (name, address) = (name.clone(), address.clone());
                        reader
                            .update(cx, |_, cx| cx.emit(ReaderEvent::AddContact { name, address }))
                            .ok();
                    }))
                }
            }),
            address,
        }
        .avatar(
            self.about_sender,
            move |open, cx| {
                reader
                    .update(cx, |reader, cx| {
                        reader.about_sender = open;
                        cx.notify();
                    })
                    .ok();
            },
            cx,
        )
    }

    fn render_header(&self, message: &OpenMessage, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let avatar = (!self.preview).then(|| self.render_avatar(message, cx));
        let earlier = self.render_collapsed(message, true, cx);
        let space = cx.theme().spacing_tokens();
        let account = message.key.account;
        let star = self.flagged.map(|flagged| {
            let (icon, label) = match flagged {
                true => (IconName::StarFill, text!("reader.unflag")),
                false => (IconName::Star, text!("reader.flag")),
            };
            Button::new("flag-thread")
                .ghost()
                .size(theme::control_height())
                .mr(-space.sm)
                .icon(Icon::new(icon))
                .accessibility_label(label.clone())
                .toggled(flagged)
                .hint(
                    Hint::new(label).key(&crate::inbox::ToggleFlag, WINDOW_KEY_CONTEXT),
                    cx,
                )
                .on_click(|_, window, cx| window.dispatch_action(Box::new(crate::inbox::ToggleFlag), cx))
        });
        let header = ReaderHeader::new(
            message.subject.clone(),
            message.sender.clone(),
            message.date.clone(),
        )
        .address(message.sender_email.clone().unwrap_or_default())
        .recipients(message.recipients.clone())
        .on_review_key(cx.listener(|_, _, _, cx| cx.emit(ReaderEvent::ReviewKey)))
        .on_get_key(
            match self.asking_homebase {
                true => text!("homebase.getting_key"),
                false => text!("homebase.get_key"),
            },
            cx.listener(move |_, _, _, cx| cx.emit(ReaderEvent::GetKey(account))),
        )
        .when(!message.folder.is_empty(), |header| {
            header.folder(message.folder.clone())
        })
        .when_some(star, ReaderHeader::controls)
        .when_some(avatar, ReaderHeader::avatar)
        .when_some(earlier, ReaderHeader::earlier)
        .when_some(message.trust.clone(), ReaderHeader::trust)
        .when(message.unsubscribe.is_some(), |header| {
            header.on_unsubscribe(cx.listener(|this, _, _, cx| this.unsubscribe(cx)))
        });
        column()
            .id("reader-header")
            .test_support()
            .pt(space.lg + space.xs)
            .pb(space.xl)
            .child(header)
    }

    /// The line over the body (docs/DESIGN.md, "Reader"): what became of its remote images, and
    /// at the end how the body is shown.
    fn render_note_bar(&self, message: &OpenMessage, cx: &Context<Self>) -> Option<impl IntoElement> {
        let remote = self.render_remote_bar(message, cx);
        let laid_out = matches!(message.body, Body::Html { .. });
        if remote.is_none() && !laid_out && !message.body.quotes() {
            return None;
        }
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let beside_note = remote.is_some();
        let view = |id: &'static str, label: SharedString, view: BodyView, hint: SharedString| {
            let shown = self.view == view;
            Button::new(id)
                .ghost()
                .small()
                .rounded(theme::chip_radius())
                .label(label)
                .text_color(theme.muted_foreground)
                .when(shown, |button| {
                    button.text_color(theme.foreground).bg(match theme.is_dark() {
                        true => theme.border,
                        false => theme.background,
                    })
                })
                .selected(shown)
                .toggled(shown)
                .hint(
                    Hint::new(hint)
                        .key(&ToggleSimplified, WINDOW_KEY_CONTEXT)
                        .beside_label(true),
                    cx,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.view != view {
                        this.toggle_simplified(cx);
                    }
                }))
        };
        let quoted = message.body.quotes().then(|| {
            Button::new("toggle-quoted")
                .ghost()
                .small()
                .icon(Icon::new(IconName::TextQuote))
                .accessibility_label(text!("reader.quoted"))
                .when(!beside_note, |button| button.label(text!("reader.quoted")))
                .selected(self.quoted)
                .toggled(self.quoted)
                .hint(
                    Hint::new(text!("reader.quoted_hint"))
                        .key(&ToggleQuoted, WINDOW_KEY_CONTEXT)
                        .beside_label(!beside_note),
                    cx,
                )
                .on_click(cx.listener(|this, _, _, cx| this.toggle_quoted(cx)))
        });
        let views = laid_out.then(|| {
            h_flex()
                .id("body-view")
                .test_support()
                .role(Role::Group)
                .aria_label(text!("reader.view"))
                .flex_shrink_0()
                .p(theme::segment_inset())
                .rounded(theme.radius)
                .bg(theme.muted)
                .child(view(
                    "show-original",
                    text!("reader.original"),
                    BodyView::Original,
                    text!("reader.original_hint"),
                ))
                .child(view(
                    "show-simplified",
                    text!("reader.simplified"),
                    BodyView::Simplified,
                    text!("reader.simplified_hint"),
                ))
        });
        Some(
            column().pb(space.lg).child(
                h_flex()
                    .id("note-bar")
                    .test_support()
                    .min_h(theme::remote_bar_height())
                    .flex_wrap()
                    .gap(space.sm)
                    .child(h_flex().flex_1().children(remote))
                    .children(quoted)
                    .children(views),
            ),
        )
    }

    /// The image previews in a row that scrolls sideways and the other attachments wrapped below,
    /// each with Save and, unless it is a program, Open; while one downloads, how far it got and
    /// Stop.
    fn render_attachments(&self, message: &OpenMessage, cx: &Context<Self>) -> Option<impl IntoElement> {
        let laid_out = self.view == BodyView::Original && self.failure.is_none();
        let files: Vec<_> = message
            .attachments
            .files
            .iter()
            .enumerate()
            .filter(|(_, file)| !(file.inline.is_some() && laid_out))
            .filter(|(_, file)| !(file.invitation && self.card.is_some()))
            .collect();
        if files.is_empty() {
            return None;
        }
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let card = |(index, file): (usize, &File)| {
            let name = file.name();
            let previewed = file.preview.is_some();
            let transfer = self.downloading.get(&index);
            let button = |id: &'static str, icon: IconName, name: SharedString| {
                Button::new(SharedString::from(format!("{id}-{index}")))
                    .ghost()
                    .xsmall()
                    .icon(Icon::new(icon))
                    .accessibility_label(name.clone())
                    .hint(Hint::new(name), cx)
            };
            let actions = match transfer {
                Some(_) => vec![
                    button(
                        "cancel-attachment",
                        IconName::Close,
                        text!("attachment.stop", name = name),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.cancel(index, cx))),
                ],
                None => {
                    let save = button(
                        "save-attachment",
                        IconName::Download,
                        text!("attachment.save", name = name),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| this.save(index, window, cx)));
                    let open = file.opens().then(|| {
                        button(
                            "open-attachment",
                            IconName::ExternalLink,
                            text!("attachment.open", name = name),
                        )
                        .on_click(cx.listener(move |this, _, window, cx| this.open(index, window, cx)))
                    });
                    std::iter::once(save).chain(open).collect()
                }
            };
            let media = match &file.preview {
                Some(preview) => AttachmentMedia::new().src(preview.clone()),
                None => AttachmentMedia::new().child(Icon::new(file.icon())),
            };
            let size = file.attachment.size as u64;
            Attachment::new()
                .id(SharedString::from(format!("attachment-{index}")))
                .when(previewed, |card| card.axis(Axis::Vertical))
                .when_some(transfer, |card, transfer| {
                    match progress(transfer.written(), size) {
                        Some(percent) => card.status(AttachmentStatus::Uploading).progress(percent),
                        None => card.status(AttachmentStatus::Processing),
                    }
                })
                .media(media)
                .content(
                    AttachmentContent::new()
                        .title(AttachmentTitle::new(name))
                        .description(AttachmentDescription::new(file.description()).tabular_figures()),
                )
                .actions(
                    AttachmentActions::new()
                        .when(previewed, |actions| {
                            actions
                                .p(theme::preview_actions_inset())
                                .rounded(theme.radius)
                                .border_1()
                                .border_color(theme.border)
                                .bg(theme.background)
                        })
                        .children(actions),
                )
        };
        let (previews, others): (Vec<_>, Vec<_>) =
            files.into_iter().partition(|(_, file)| file.preview.is_some());
        let id = message.message.0;
        let row = |name: &'static str, files: Vec<(usize, &File)>| {
            (!files.is_empty()).then(|| {
                AttachmentGroup::new((name, id))
                    .with_edge_fade(theme.background)
                    .children(files.into_iter().map(&card))
            })
        };
        Some(
            v_flex()
                .id(("attachments", id))
                .test_support()
                .w_full()
                .max_w(theme::reader_column_width())
                .px(theme::reader_inset())
                .pb(space.md)
                .gap(space.xs)
                .children(row("attachment-previews", previews))
                .children(row("attachment-files", others).map(gpui_kit::Styled::flex_wrap)),
        )
    }

    /// The thread's other messages before the shown one (`older`) or after it, folded to a line
    /// each that opens it; the middle of a long thread is one line that lists it.
    fn render_collapsed(
        &self,
        message: &OpenMessage,
        older: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let at = message
            .thread
            .iter()
            .position(|entry| entry.message == message.message)?;
        let (side, id, scroll) = if older {
            (0..at, "older-messages", &self.older_scroll)
        } else {
            (at + 1..message.thread.len(), "newer-messages", &self.newer_scroll)
        };
        if side.is_empty() {
            return None;
        }
        let hidden = match self.unfolded {
            true => 0..0,
            false => folded_away(message.thread.len(), &side),
        };
        let (inset, edge) = (cx.theme().spacing_tokens().md, cx.theme().border);
        let line = || div().mx(inset).border_b_1().border_color(edge);
        let rows: Vec<_> = side
            .filter(|at| *at == hidden.start || !hidden.contains(at))
            .map(|at| {
                let row = match hidden.contains(&at) {
                    true => self.render_more(hidden.len(), cx).into_any_element(),
                    false => {
                        let entry = &message.thread[at];
                        let photo = self.photo_of((entry.mailbox, entry.message), &entry.address, cx);
                        render_fold(entry, photo, cx).into_any_element()
                    }
                };
                v_flex()
                    .flex_shrink_0()
                    .when(!older, |stack| stack.child(line()))
                    .child(row)
                    .when(older, |stack| stack.child(line()))
            })
            .collect();
        Some(
            div()
                .relative()
                .flex_shrink_0()
                .mx(-inset)
                .child(
                    v_flex()
                        .id(id)
                        .role(Role::List)
                        .aria_label(if older {
                            text!("reader.earlier")
                        } else {
                            text!("reader.later")
                        })
                        .max_h(theme::thread_list_height())
                        .overflow_y_scroll()
                        .track_scroll(scroll)
                        .children(rows),
                )
                .vertical_scrollbar(scroll)
                .into_any_element(),
        )
    }

    fn render_more(&self, hidden: usize, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        Button::new("more-messages")
            .ghost()
            .w_full()
            .h(theme::form_control_height())
            .px(space.md)
            .rounded(theme.radius_lg)
            .child(
                h_flex()
                    .w_full()
                    .gap(space.lg)
                    .text_color(theme.muted_foreground)
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .w(theme::avatar_size())
                            .justify_center()
                            .child(Icon::new(IconName::Ellipsis).small()),
                    )
                    .child(plural!("reader.more_messages", hidden)),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.unfolded = true;
                cx.notify();
            }))
    }

    /// Notes where the page is drawn, and asks for the tiles the viewport has moved onto.
    fn tile_probe(&self, page: &Page, cx: &Context<Self>) -> impl IntoElement {
        let (origin, scroll, reader) = (
            self.page_origin.clone(),
            self.scroll.clone(),
            cx.entity().downgrade(),
        );
        // Physical pixels per logical one of the window, which the scroll is in.
        let scale = page.layout.scale / page.zoom;
        let (shown, tiles) = (page.visible.clone(), page.layout.tiles());
        canvas(
            move |bounds, _, cx| {
                origin.set(bounds.origin);
                let viewport = scroll.bounds();
                let top = f32::from(viewport.top() - bounds.top());
                let visible = tiles_covering(top..top + f32::from(viewport.size.height), scale, tiles);
                if visible != shown {
                    cx.defer(move |cx| {
                        reader
                            .update(cx, |reader, cx| reader.show_tiles(visible, cx))
                            .ok();
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }

    /// What the find bar says of its query: which match is selected, or that there is none.
    fn find_result(&self, cx: &App) -> Option<SharedString> {
        let find = self.find.as_ref()?;
        match find.found {
            Some(Some(found)) => Some(text!(
                "reader.find_at",
                index = found.index + 1,
                total = found.total
            )),
            Some(None) if !find.input.read(cx).value().is_empty() => Some(text!("reader.find_none")),
            _ => None,
        }
    }

    fn render_find_bar(&self, cx: &Context<Self>) -> Option<impl IntoElement> {
        let find = self.find.as_ref()?;
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let result = self.find_result(cx);
        Some(
            h_flex()
                .id("find-bar")
                .test_support()
                .w_full()
                .max_w(theme::reader_column_width())
                .px(theme::reader_inset())
                .mb(space.md)
                .gap(space.sm)
                .on_action(cx.listener(|this, _: &Escape, window, cx| this.close_find(window, cx)))
                .child(
                    div().flex_1().child(
                        Input::new(&find.input)
                            .small()
                            .prefix(Icon::new(IconName::Search).small())
                            .aria_label(text!("reader.find")),
                    ),
                )
                .children(result.map(|result| {
                    div()
                        .id("find-result")
                        .test_support()
                        .text_role(TextRole::Chrome)
                        .text_color(theme.muted_foreground)
                        .child(result)
                }))
                .child(
                    Button::new("close-find")
                        .ghost()
                        .small()
                        .icon(Icon::new(IconName::Close))
                        .accessibility_label(text!("reader.close_find"))
                        .hint(
                            Hint::new(text!("reader.close_find")).key(&Escape, FIELD_CONTEXT),
                            cx,
                        )
                        .on_click(cx.listener(|this, _, window, cx| this.close_find(window, cx))),
                ),
        )
    }

    /// The line over junk mail (docs/DESIGN.md, "Junk banner"): "This looks like junk · Not junk".
    fn render_junk_bar(&self, message: &OpenMessage, cx: &Context<Self>) -> Option<impl IntoElement> {
        if !message.junk {
            return None;
        }
        let key = message.key;
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        Some(
            column().pb(space.md).child(
                h_flex()
                    .id("junk-bar")
                    .test_support()
                    .h(theme::remote_bar_height())
                    .px(space.sm)
                    .gap(space.xs)
                    .rounded(theme.radius)
                    .bg(theme.muted)
                    .text_role(TextRole::Chrome)
                    .text_color(theme.foreground)
                    .child(Icon::new(IconName::OctagonAlert).small())
                    .child(div().min_w_0().truncate().child(text!("reader.looks_like_junk")))
                    .when(!message.imported_junk, |bar| {
                        bar.child(div().flex_shrink_0().child("·")).child(
                            Button::new("not-junk-banner")
                                .ghost()
                                .small()
                                .label(text!("action.not_junk"))
                                .hint(
                                    Hint::new(text!("action.mark_not_junk"))
                                        .key(&crate::inbox::NotJunk, WINDOW_KEY_CONTEXT)
                                        .beside_label(true),
                                    cx,
                                )
                                .on_click(cx.listener(move |_, _, _, cx| cx.emit(ReaderEvent::NotJunk(key)))),
                        )
                    }),
            ),
        )
    }

    /// The card of the invitation the message holds (docs/DESIGN.md, "Invitation").
    fn render_card(&self, cx: &Context<Self>) -> Option<impl IntoElement> {
        let card = self.card.as_ref()?;
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let fact = |fact: &SharedString| div().line_clamp(2).child(fact.clone());
        let facts = [&card.when, &card.repeats, &card.place, &card.people];
        let facts_and_notes: Vec<_> = facts.into_iter().flatten().chain(&card.notes).cloned().collect();
        let leaf = card.leaf.as_ref().map(|(month, day)| {
            v_flex()
                .flex_shrink_0()
                .w(theme::leaf_width())
                .items_center()
                .rounded(theme.radius)
                .border_1()
                .border_color(theme.border)
                .child(
                    div()
                        .w_full()
                        .rounded_t(theme.radius)
                        .bg(theme.muted)
                        .text_center()
                        .text_role(TextRole::Meta)
                        .text_color(theme.muted_foreground)
                        .child(month.clone()),
                )
                .child(div().text_role(TextRole::Subject).child(day.clone()))
        });
        let facts = v_flex()
            .flex_1()
            .min_w_0()
            .text_role(TextRole::Chrome)
            .text_color(theme.muted_foreground)
            .child(
                div()
                    .text_role(TextRole::PaneTitle)
                    .text_color(theme.foreground)
                    .line_clamp(2)
                    .child(card.title.clone()),
            )
            .children(card.when.as_ref().map(|when| {
                fact(when)
                    .text_role(TextRole::List)
                    .when(card.cancelled, gpui_kit::Styled::line_through)
                    .when(!card.cancelled, |when| when.text_color(theme.foreground))
            }))
            .children(
                [&card.repeats, &card.place, &card.people]
                    .into_iter()
                    .flatten()
                    .map(fact),
            );
        let notes = card.notes.iter().map(|note| {
            let icon = match card.cancelled {
                true => IconName::CircleX,
                false => IconName::Info,
            };
            h_flex()
                .items_start()
                .gap(space.sm)
                .text_role(TextRole::Chrome)
                .child(
                    h_flex()
                        .flex_shrink_0()
                        .h(TextRole::Chrome.line_height())
                        .child(Icon::new(icon).small()),
                )
                .child(fact(note).min_w_0())
        });
        let answers = card.answers.is_some().then_some(ANSWERS).into_iter().flatten();
        let answers = answers.map(|(answer, name)| {
            let given = card.answer == Some(answer);
            Button::new(SharedString::from(format!("answer-{name}")))
                .outline()
                .h(theme::control_height())
                .label(answer_label(answer))
                .toggled(given)
                .selected(given)
                .when(given, |button| button.icon(Icon::new(IconName::Check)))
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(ReaderEvent::Answer(answer))))
        });
        Some(
            column().pb(space.lg).child(
                v_flex()
                    .id("invitation")
                    .test_support()
                    .role(Role::Group)
                    .aria_label(text!("meeting.card", title = card.title))
                    .aria_description(facts_and_notes.join(". "))
                    .max_w(theme::reader_text_width())
                    .p(space.lg)
                    .gap(space.md)
                    .rounded(theme.radius_lg)
                    .border_1()
                    .border_color(theme.border)
                    .child(h_flex().items_start().gap(space.lg).children(leaf).child(facts))
                    .children(notes)
                    .children(card.answers.as_ref().map(|to| {
                        div()
                            .id("answer-goes-to")
                            .test_support()
                            .role(Role::Status)
                            .aria_label(to.clone())
                            .text_role(TextRole::Chrome)
                            .child(to.clone())
                    }))
                    .when(card.current, |rows| {
                        let open = Button::new("open-in-calendar")
                            .h(theme::control_height())
                            .icon(Icon::new(IconName::CalendarPlus))
                            .label(text!("meeting.open_in_calendar"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_in_calendar(window, cx);
                            }));
                        let open = match card.answers {
                            Some(_) => open.ghost(),
                            None => open.outline(),
                        };
                        rows.child(h_flex().flex_wrap().gap(space.sm).children(answers).child(open))
                    }),
            ),
        )
    }

    /// What the note bar says of remote images (docs/DESIGN.md, "Remote-content bar"): "Images
    /// blocked · Load · Always for this sender". Nothing while they load in all mail, unless some
    /// were blocked or failed.
    fn render_remote_bar(&self, message: &OpenMessage, cx: &Context<Self>) -> Option<impl IntoElement> {
        if !self.has_remote_content() {
            return None;
        }
        let state = self.remote_content_state();
        let in_all_mail = message.load_pictures;
        if in_all_mail && matches!(state, RemoteState::Loading | RemoteState::Loaded) {
            return None;
        }
        let sender = message.sender_email.clone();
        let decrypted = message.decrypted();
        let never = message.never_loads_remote();
        let asks_each_time = message.asks_each_time();
        let always = message.loads_remote_content && !in_all_mail && self.remote == Remote::Allowed;
        let text = match (&state, &sender) {
            (RemoteState::Blocked, _) if decrypted => text!("remote.never_encrypted"),
            (RemoteState::Blocked, _) if never => text!("remote.never_junk"),
            (RemoteState::Blocked, _) => text!("remote.blocked"),
            (RemoteState::Loading, _) => text!("remote.loading"),
            (RemoteState::Loaded, Some(sender)) if always => {
                text!("remote.always_from", sender = sender)
            }
            (RemoteState::Loaded, _) => text!("remote.loaded"),
            (RemoteState::Failed(failed), _) => failed_text(*failed),
        };
        let why = match (decrypted, never) {
            (true, _) => Some(text!("remote.tampered")),
            (false, true) => Some(text!("remote.tells_sender")),
            (false, false) => None,
        };
        let blocked = matches!(state, RemoteState::Blocked);
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let dot = || div().flex_shrink_0().child("·");
        let button = |id: &'static str, label: SharedString, name: &SharedString| {
            Button::new(id)
                .ghost()
                .small()
                .label(label)
                .accessibility_label(name.clone())
        };
        let key = |name: SharedString, action: &dyn gpui_kit::Action| {
            Hint::new(name).key(action, WINDOW_KEY_CONTEXT).beside_label(true)
        };
        Some(
            h_flex()
                .id("remote-bar")
                .test_support()
                .h(theme::remote_bar_height())
                .gap(space.xs)
                .text_role(TextRole::Chrome)
                .text_color(theme.muted_foreground)
                .child(Icon::new(IconName::ImageOff).small())
                .child(
                    div()
                        .id("remote-bar-text")
                        .test_support()
                        .min_w(theme::remote_text_min_width())
                        .pr(space.sm)
                        .truncate()
                        .child(text)
                        .when_some(why, |text, why| text.tooltip(Hint::new(why).view())),
                )
                .when(self.can_retry(), |bar| {
                    let name = text!("remote.retry_long");
                    bar.child(dot()).child(
                        button("retry-remote-content", text!("remote.retry"), &name)
                            .hint(key(name, &RetryRemoteContent), cx)
                            .on_click(cx.listener(|this, _, _, cx| this.retry_remote_content(cx))),
                    )
                })
                .when(self.can_load_all(), |bar| {
                    let name = text!("remote.load_all_long");
                    bar.child(dot()).child(
                        button("load-all-remote-content", text!("remote.load_all"), &name)
                            .hint(key(name, &LoadAllRemoteContent), cx)
                            .on_click(cx.listener(|this, _, _, cx| this.load_all_remote_content(cx))),
                    )
                })
                .when(!always && !never, |bar| {
                    let (label, name) = if blocked {
                        (text!("remote.load"), text!("remote.load_long"))
                    } else {
                        (text!("remote.block"), text!("remote.block_long"))
                    };
                    bar.child(dot()).child(
                        button("toggle-remote-content", label, &name)
                            .hint(key(name, &ToggleRemoteContent), cx)
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_remote_content(cx))),
                    )
                })
                .when(
                    sender.is_some() && blocked && !never && !in_all_mail && !asks_each_time,
                    |bar| {
                        let name = text!("remote.always_sender");
                        let shortened = message.body.quotes();
                        let label = match shortened {
                            true => text!("remote.always"),
                            false => name.clone(),
                        };
                        bar.child(dot()).child(
                            button("always-load-remote-content", label, &name)
                                .hint(
                                    Hint::new(name)
                                        .key(&AlwaysLoadRemoteContent, WINDOW_KEY_CONTEXT)
                                        .beside_label(!shortened),
                                    cx,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.load_remote_content_from_sender(true, cx);
                                })),
                        )
                    },
                )
                .when(always, |bar| {
                    bar.child(dot()).child(
                        button(
                            "ask-remote-content",
                            text!("remote.ask_each_time"),
                            &text!("remote.ask_each_time"),
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.load_remote_content_from_sender(false, cx);
                        })),
                    )
                })
                .when(!never && !asks_each_time && !self.preview, |bar| {
                    let leads = text!("remote.all_mail");
                    bar.child(
                        Button::new("pictures-setting")
                            .ghost()
                            .small()
                            .icon(Icon::new(IconName::Settings))
                            .accessibility_label(leads.clone())
                            .hint(Hint::new(leads), cx)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(ReaderEvent::PicturesSetting))),
                    )
                }),
        )
    }

    /// The bar at the reader's foot: Reply, Reply all and Forward, or Edit for a draft
    /// (docs/DESIGN.md, "Reply"), each dispatching the window's action. A line parts it from the message only while more of that
    /// is beneath.
    fn render_reply(&self, draft: bool, cx: &Context<Self>) -> impl IntoElement {
        let space = cx.theme().spacing_tokens();
        let button =
            |id: &'static str, icon: IconName, label: SharedString, action: &dyn gpui_kit::Action| {
                let action = action.boxed_clone();
                Button::new(id)
                    .icon(Icon::new(icon))
                    .label(label.clone())
                    .h(theme::control_height())
                    .hint(
                        Hint::new(label)
                            .key(action.as_ref(), WINDOW_KEY_CONTEXT)
                            .beside_label(true),
                        cx,
                    )
                    .on_click(move |_, window, cx| window.dispatch_action(action.boxed_clone(), cx))
            };
        let row = h_flex().id("reply-actions").test_support().gap(space.sm);
        let row = match draft {
            true => row.child(
                button(
                    "edit-draft",
                    IconName::SquarePen,
                    text!("action.edit_draft"),
                    &crate::inbox::EditDraft,
                )
                .outline(),
            ),
            false => row
                .child(
                    button(
                        "reply",
                        IconName::Reply,
                        text!("action.reply"),
                        &crate::inbox::Reply,
                    )
                    .outline(),
                )
                .child(
                    button(
                        "reply-all",
                        IconName::ReplyAll,
                        text!("action.reply_all"),
                        &crate::inbox::ReplyAll,
                    )
                    .ghost(),
                )
                .child(
                    button(
                        "forward",
                        IconName::Forward,
                        text!("action.forward"),
                        &crate::inbox::Forward,
                    )
                    .ghost(),
                ),
        };
        let (line, body, lines) = (
            cx.theme().border,
            self.scroll.clone(),
            self.plain_text.as_ref().map(|text| text.list.clone()),
        );
        // Read as it is painted, once the body above has been laid out.
        let edge = canvas(
            |_, _, _| (),
            move |bounds, (), window, _| {
                let (offset, end) = match &lines {
                    Some(list) => (
                        list.scroll_px_offset_for_scrollbar().y,
                        list.max_offset_for_scrollbar().y,
                    ),
                    None => (body.offset().y, body.max_offset().y),
                };
                if end + offset >= theme::hairline() {
                    window.paint_quad(fill(bounds, line));
                }
            },
        );
        v_flex()
            .flex_shrink_0()
            .h(theme::reader_footer_height())
            .child(edge.w_full().h(theme::hairline()))
            .child(column().flex_1().flex().items_center().child(row))
    }

    fn render_body(&self, message: &OpenMessage, window: &Window, cx: &Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let space = cx.theme().spacing_tokens();
        let id = message.message.0;
        if self.loading() {
            return self.render_loading(id, cx).into_any_element();
        }
        if let Some(notice) = self.notice() {
            let notice = BodyNotice::new(("body-notice", id), notice);
            if !matches!(message.body, Body::TooLarge) {
                return notice.into_any_element();
            }
            let download = ReaderEvent::DownloadAnyway {
                account: message.key.account,
                message: message.message,
            };
            return notice
                .on_download(cx.listener(move |_, _, _, cx| cx.emit(download.clone())))
                .into_any_element();
        }
        if let (BodyView::Simplified, _) | (_, Some(_)) = (self.view, &self.failure) {
            let markdown = self.markdown.clone().unwrap_or_default();
            let height = self.simplified_height.clone();
            return v_flex()
                .w_full()
                .gap(space.md)
                .when(self.failure.is_some(), |body| {
                    body.child(
                        div()
                            .text_role(TextRole::Chrome)
                            .text_color(muted)
                            .child(text!("reader.layout_failed")),
                    )
                })
                .child(
                    div()
                        .id(("simplified-text", id))
                        .relative()
                        .child(
                            TextView::markdown(("markdown", id), markdown)
                                .selectable(true)
                                .link(|link, _| {
                                    mail_render::opens_externally(&link.url).then(|| link.clone())
                                }),
                        )
                        .child(
                            canvas(
                                move |bounds, _, _| height.set(bounds.size.height),
                                |_, _, _, _| {},
                            )
                            .absolute()
                            .size_full(),
                        )
                        .test_support(),
                )
                .into_any_element();
        }
        match &self.page {
            Some(page) => v_flex()
                .gap(space.md)
                .child(
                    render_page_element(page, id, &self.link_focus, window, cx)
                        .when(page.layout.own_colours, |page| page.mb(space.md))
                        .child(self.tile_probe(page, cx))
                        .on_mouse_down(MouseButton::Left, cx.listener(Self::press))
                        .on_mouse_move(cx.listener(|this, event, _, cx| this.drag(event, cx))),
                )
                .when(page.layout.truncated && !self.preview, |body| {
                    body.child(
                        div()
                            .id(("truncated-notice", id))
                            .text_role(TextRole::Chrome)
                            .text_color(muted)
                            .aria_label(text!("reader.truncated"))
                            .child(text!("reader.truncated"))
                            .test_support(),
                    )
                })
                .into_any_element(),
            None => div().into_any_element(),
        }
    }
}

impl Reader {
    /// The body's final layout with each line a flat bar at the body's text size, the element
    /// `("body-loading", id)` labelled with what it waits for.
    fn render_loading(&self, id: u64, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        v_flex()
            .id(("body-loading", id))
            .test_support()
            .aria_label(self.notice().unwrap_or_default())
            .w_full()
            .max_w(theme::reader_text_width())
            .children(LOADING_LINES.iter().enumerate().map(|(index, share)| {
                h_flex()
                    .id(("body-loading-line", index))
                    .test_support()
                    .w_full()
                    .h(TextRole::Reader.line_height())
                    .children(share.map(|share| loading_bar(TextRole::Reader, theme).w(relative(share))))
            }))
    }

    /// A body that didn't download, in place of the body, with Retry.
    fn render_failed(&self, message: &OpenMessage, cx: &Context<Self>) -> EmptyState {
        let retry = ReaderEvent::Retry {
            account: message.key.account,
            message: message.message,
        };
        EmptyState::error(
            self.notice().unwrap_or_default(),
            "retry-download",
            cx.listener(move |_, _, _, cx| cx.emit(retry.clone())),
        )
    }
}

impl Focusable for Reader {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for Reader {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.refocus_body_if_focus_hidden(window, cx);
        let Some(message) = self.message.clone() else {
            return self
                .reading(v_flex(), cx)
                .flex_1()
                .min_w_0()
                .children(match &self.placeholder {
                    Placeholder::Blank => None,
                    Placeholder::Hint => Some(EmptyState::quiet(no_selection())),
                    Placeholder::Notice(notice) => Some(EmptyState::empty(notice.clone())),
                });
        };
        let reader = cx.entity().downgrade();
        let viewport = self.viewport;
        let width_probe = canvas(
            move |bounds, window, cx| {
                let measured = Viewport {
                    width: f32::from(bounds.size.width).floor(),
                    scale: window.scale_factor(),
                    zoom: theme::zoom(window),
                };
                if viewport != Some(measured) {
                    cx.defer(move |cx| {
                        reader
                            .update(cx, |reader, cx| reader.set_viewport(measured, cx))
                            .ok();
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();
        let id = message.message.0;
        self.reveal_focused_link(window);
        let body = div()
            .id(("message-body", id))
            .test_support()
            .role(Role::Document)
            .aria_label(message.subject.clone())
            .when(self.shows_page(), |body| {
                body.aria_description(text!("reader.laid_out"))
            })
            .on_action(cx.listener(|this, _: &CopySelection, _, cx| this.copy_selection(cx)))
            .on_action(cx.listener(|this, _: &LineUp, window, cx| {
                this.scroll_by(-window.line_height(), cx);
            }))
            .on_action(cx.listener(|this, _: &LineDown, window, cx| {
                this.scroll_by(window.line_height(), cx);
            }))
            .on_action(cx.listener(|this, _: &PageUp, window, cx| {
                this.scroll_by(-this.page_height(window), cx);
            }))
            .on_action(cx.listener(|this, _: &ScrollTop, _, cx| this.scroll_to_top(cx)))
            .on_action(cx.listener(|this, _: &ScrollBottom, _, cx| this.scroll_to_bottom(cx)))
            .size_full();
        let body = self.reading(body, cx);
        let body = match (&message.body, &self.plain_text) {
            (Body::Failed(_), _) => body.child(self.render_failed(&message, cx)),
            (_, Some(plain_text)) => body.child(render_plain_text(plain_text, id, window, cx)),
            (_, None) => body.overflow_y_scroll().track_scroll(&self.scroll).child(
                column().pb(cx.theme().spacing_tokens().xl).child(
                    div()
                        .id(("message-content", id))
                        .relative()
                        .w_full()
                        .max_w(theme::reader_text_width())
                        .text_role(TextRole::Reader)
                        .child(width_probe)
                        .child(self.render_body(&message, window, cx))
                        .test_support(),
                ),
            ),
        };
        v_flex()
            .flex_1()
            .h_full()
            .min_w_0()
            .min_h_0()
            .child(self.render_header(&message, cx))
            .children(self.render_junk_bar(&message, cx))
            .children(self.render_card(cx))
            .children(self.render_note_bar(&message, cx))
            .children(self.render_attachments(&message, cx))
            .children(self.render_find_bar(cx))
            .child(
                v_flex()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(body)
                    .when(self.plain_text.is_none(), |frame| {
                        frame.vertical_scrollbar(&self.scroll)
                    }),
            )
            .children(
                self.render_collapsed(&message, false, cx)
                    .map(|newer| column().flex_shrink_0().child(newer)),
            )
            .when(!self.preview, |reader| {
                reader.child(self.render_reply(message.draft, cx))
            })
    }
}

/// A block of the reader: inset from the pane's sides, so the header, the bars, the body and the
/// reply buttons share one column at most [`theme::reader_column_width`] wide.
fn column() -> Div {
    div()
        .w_full()
        .max_w(theme::reader_column_width())
        .px(theme::reader_inset())
}

/// Which messages on the `side` of the one open a thread of `len` hides behind one line: over
/// four, all but its first and its last two, unless that is a single message.
fn folded_away(len: usize, side: &Range<usize>) -> Range<usize> {
    let middle = side.start.max(1)..side.end.min(len.saturating_sub(2));
    match len > 4 && middle.len() > 1 {
        true => middle,
        false => 0..0,
    }
}

/// A folded message of the thread: who wrote it, how it starts and when. A click opens it.
fn render_fold(entry: &ThreadEntry, photo: Option<SenderPhoto>, cx: &Context<Reader>) -> impl IntoElement {
    let theme = cx.theme();
    let space = theme.spacing_tokens();
    let id = entry.message;
    Button::new(("thread-message", id.0))
        .ghost()
        .w_full()
        .h(theme::fold_height())
        .px(space.md)
        .rounded(theme.radius_lg)
        .accessibility_label(format!("{}, {}", entry.sender, entry.date))
        .child(
            h_flex()
                .w_full()
                .gap(space.lg)
                .child(Avatar::new(&entry.sender, &entry.address).photo(photo.map(|found| found.photo)))
                .child(
                    div()
                        .flex_shrink_0()
                        .max_w(relative(0.5))
                        .truncate()
                        .font_weight(match entry.unread {
                            true => FontWeight::SEMIBOLD,
                            false => FontWeight::MEDIUM,
                        })
                        .child(entry.sender.clone()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_role(TextRole::Chrome)
                        .text_color(theme.muted_foreground)
                        .child(entry.snippet.clone()),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_role(TextRole::Meta)
                        .text_color(theme.muted_foreground)
                        .child(entry.date.clone()),
                ),
        )
        .on_click(cx.listener(move |_, _, _, cx| cx.emit(ReaderEvent::Open(id))))
}

fn render_plain_text(plain_text: &PlainText, id: u64, window: &Window, cx: &App) -> impl IntoElement {
    if plain_text.rem.replace(window.rem_size()) != window.rem_size() {
        plain_text.list.remeasure();
    }
    let space = cx.theme().spacing_tokens();
    let (text, pieces) = (plain_text.text.clone(), plain_text.pieces.clone());
    let lines = list(plain_text.list.clone(), move |index, _, _| {
        let piece = pieces.get(index).cloned().unwrap_or_default();
        let text = div()
            .id(("text-piece", index))
            .text_role(TextRole::Reader)
            .child(SharedString::from(text[piece.clone()].to_owned()))
            .test_support()
            .test_text(text[piece].to_owned());
        column()
            .child(div().max_w(theme::reader_text_width()).child(text))
            .into_any_element()
    })
    .size_full()
    .pb(space.xl);
    div()
        .id(("plain-text", id))
        .relative()
        .size_full()
        .child(lines)
        .vertical_scrollbar(&plain_text.list)
        .test_support()
}

/// `text` cut into pieces of whole lines, each at most [`PIECE`] bytes, without the line break
/// between two pieces. A longer line is cut where a piece fills up.
fn pieces(text: &str) -> Vec<Range<usize>> {
    let mut pieces = Vec::new();
    let mut piece: Option<Range<usize>> = None;
    let mut start = 0;
    for line in text.split('\n') {
        let mut line = start..start + line.len();
        start = line.end + 1;
        if let Some(open) = &mut piece {
            if line.end - open.start <= PIECE {
                open.end = line.end;
                continue;
            }
            pieces.extend(piece.take());
        }
        while line.len() > PIECE {
            let cut = text.floor_char_boundary(line.start + PIECE);
            pieces.push(line.start..cut);
            line.start = cut;
        }
        piece = Some(line);
    }
    pieces.extend(piece);
    pieces
}

fn revealed_scroll_top(scroll_top: Pixels, height: Pixels, top: Pixels, bottom: Pixels) -> Pixels {
    if top < scroll_top {
        top
    } else if bottom > scroll_top + height {
        (bottom - height).min(top)
    } else {
        scroll_top
    }
}

fn render_page_element(
    page: &Page,
    id: u64,
    link_focus: &[FocusHandle],
    window: &Window,
    cx: &App,
) -> gpui_kit::Div {
    let (layout, zoom) = (&page.layout, page.zoom);
    let hotspots = layout
        .links
        .iter()
        .zip(link_focus)
        .flat_map(|(link, focus)| {
            let focus_visible = focus.is_focused(window) && window.last_input_was_keyboard();
            link.rects.iter().enumerate().map(move |(rect_index, rect)| {
                (link, (rect_index == 0).then_some(focus), focus_visible, rect)
            })
        })
        .enumerate()
        .map(|(index, (link, focus, focus_visible, rect))| {
            let href = link.href.clone();
            let label = if link.text.is_empty() {
                link.href.clone()
            } else {
                link.text.clone()
            };
            div()
                .id(("link", index))
                .test_support()
                .when_some(focus, gpui_kit::InteractiveElement::track_focus)
                .absolute()
                .left(px(rect.x * zoom))
                .top(px(rect.y * zoom))
                .w(px(rect.width * zoom))
                .h(px(rect.height * zoom))
                .cursor_pointer()
                .role(Role::Link)
                .aria_label(label)
                .when(focus_visible, |hotspot| hotspot.focus_ring_style(window, cx))
                .tooltip(Hint::new(link.href.clone()).view())
                .on_click(move |event, _, cx| {
                    if !matches!(event, ClickEvent::Keyboard(click) if click.button == KeyboardButton::Space)
                    {
                        cx.open_url(&href);
                    }
                })
        });
    let scale = layout.scale / zoom;
    let width = px(layout.width * zoom);
    let theme = cx.theme();
    div()
        .relative()
        .w(width)
        .h(px(layout.height * zoom))
        .when(layout.own_colours, |page| {
            let around = theme.spacing_tokens().md;
            page.mt(around).child(
                div()
                    .absolute()
                    .inset(-around)
                    .rounded(theme.radius_lg)
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme::paper()),
            )
        })
        .child(
            div()
                .id(("page", id))
                .relative()
                .size_full()
                .overflow_hidden()
                .children(page.tiles.iter().map(|(&index, image)| {
                    img(image.clone())
                        .absolute()
                        .left_0()
                        .top(px((index * TILE_ROWS) as f32 / scale))
                        .w(width)
                        .h(px(image.size(0).height.0 as f32 / scale))
                        .object_fit(ObjectFit::Fill)
                }))
                .test_support(),
        )
        .children(hotspots)
}

/// The tiles of a page `tiles` tall, `scale` physical pixels per logical one, that cover `rows`
/// (logical pixels): at least one.
#[allow(clippy::cast_sign_loss)] // guard: clamped to at least zero, and a float cast saturates
fn tiles_covering(rows: Range<f32>, scale: f32, tiles: u32) -> Range<u32> {
    let tile = TILE_ROWS as f32 / scale;
    let first = ((rows.start.max(0.) / tile) as u32).min(tiles.saturating_sub(1));
    let end = ((rows.end / tile).ceil() as u32).min(tiles).max(first + 1);
    first..end
}

fn failed_text(failed: FailedRemote) -> SharedString {
    let total = failed.total();
    match failed {
        FailedRemote { unreachable, .. } if unreachable == total => plural!("remote.unreachable", total),
        FailedRemote { timed_out, .. } if timed_out == total => plural!("remote.timed_out", total),
        FailedRemote { refused, .. } if refused == total => plural!("remote.refused", total),
        FailedRemote { unavailable, .. } if unavailable == total => plural!("remote.unavailable", total),
        FailedRemote { over_limit, .. } if over_limit == total => plural!("remote.over_limit", total),
        FailedRemote { too_large, .. } if too_large == total => plural!("remote.too_large", total),
        FailedRemote {
            unreachable,
            timed_out,
            refused,
            unavailable,
            over_limit,
            too_large,
        } => {
            let of_them = [
                (unreachable > 0).then(|| plural!("remote.of_them.unreachable", unreachable)),
                (timed_out > 0).then(|| plural!("remote.of_them.timed_out", timed_out)),
                (refused > 0).then(|| plural!("remote.of_them.refused", refused)),
                (unavailable > 0).then(|| plural!("remote.of_them.unavailable", unavailable)),
                (over_limit > 0).then(|| plural!("remote.of_them.over_limit", over_limit)),
                (too_large > 0).then(|| plural!("remote.of_them.too_large", too_large)),
            ];
            let reasons = listed(of_them.into_iter().flatten()).unwrap_or_default();
            plural!("remote.mixed", total, reasons = reasons)
        }
    }
}

/// In a dark theme the page takes its background and text colour; in a light one it stays white,
/// as email is written for.
fn paper(cx: &App) -> Paper {
    match cx.try_global::<Theme>() {
        Some(theme) if theme.is_dark() => Paper::Dark {
            background: channels(theme.background),
            text: channels(theme.foreground),
        },
        _ => Paper::White,
    }
}

fn channels(colour: Hsla) -> [u8; 3] {
    let [r, g, b, _] = u32::from(Rgba::from(colour)).to_be_bytes();
    [r, g, b]
}

fn render_image(tile: mail_render::Tile) -> Option<Arc<RenderImage>> {
    RgbaImage::from_raw(tile.width, tile.height, tile.rgba).map(attachments::render_image)
}

/// How far a download of `size` bytes got once `written` were written, in percent, below 100
/// until it is done; `None` when its size is unknown.
fn progress(written: u64, size: u64) -> Option<f32> {
    (size > 0).then(|| (written as f32 * 100. / size as f32).min(99.))
}

fn drop_previews(attachments: Attachments, cx: &mut App) {
    for preview in attachments.files.into_iter().filter_map(|file| file.preview) {
        cx.drop_image(preview, None);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::cell::{Cell, RefCell};
    use std::io::{Read as _, Write as _};
    use std::net::TcpListener;
    use std::rc::Rc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn entry(uid: u32, unread: bool) -> ThreadEntry {
        ThreadEntry {
            message: MessageId(uid.into()),
            mailbox: MailboxId(1),
            sender: "Ada Lovelace".into(),
            address: "ada@example.org".into(),
            snippet: "Noon at the usual place?".into(),
            date: "12:00".into(),
            unread,
        }
    }

    #[test]
    fn a_long_thread_folds_to_its_first_its_last_two_and_the_open_message() {
        let hidden =
            |len: usize, open: usize| [folded_away(len, &(0..open)), folded_away(len, &(open + 1..len))];
        assert_eq!(
            [hidden(4, 3), hidden(6, 5), hidden(9, 4), hidden(5, 0)],
            [[0..0, 0..0], [1..4, 0..0], [1..4, 5..7], [0..0, 1..3]]
        );
    }

    mod too_large {
        use super::*;

        #[gpui_kit::test]
        async fn a_too_large_message_is_downloaded_when_the_user_asks(cx: &mut TestAppContext) {
            cx.update(gpui_kit::init);
            let (window, reader) = open_reader(cx, message(3, Body::TooLarge)).await;
            let asked = Rc::new(Cell::new(None));
            cx.update(|cx| {
                let asked = asked.clone();
                cx.subscribe(&reader, move |_, event: &ReaderEvent, _| {
                    asked.set(Some(event.clone()));
                })
                .detach();
            });
            cx.update_window(window, |_, window, cx| window.click("download-anyway", cx))
                .unwrap();
            cx.run_until_parked();
            assert_eq!(
                asked.take(),
                Some(ReaderEvent::DownloadAnyway {
                    account: AccountId(1),
                    message: MessageId(3)
                })
            );
        }
    }

    use engine::{MailboxId, Uid};
    use gpui_kit::component::ThemeMode;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        AnyWindowHandle, Bounds, Entity, InputEvent as _, KeyContext, OperatingSystem, ScrollDelta,
        ScrollEvent, TestAppContext, WindowBounds, WindowOptions, point,
    };

    use super::*;

    fn themed(mode: ThemeMode, cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            theme::init(cx);
            Theme::change(mode, None, cx);
        });
    }

    fn reader_showing(cx: &mut TestAppContext, html_body: &str) -> Entity<Reader> {
        let message = html(1, html_body, Vec::new());
        let reader = cx.new(Reader::new);
        reader.update(cx, |reader, cx| {
            reader.show(message, cx);
            reader.set_viewport(VIEWPORT, cx);
        });
        cx.run_until_parked();
        reader
    }

    fn painted_on(cx: &mut TestAppContext, reader: &Entity<Reader>) -> Option<Paper> {
        cx.update(|cx| reader.read(cx).page.as_ref().map(|page| page.layout.paper))
    }

    #[gpui_kit::test]
    async fn the_dark_paper_is_the_theme_background_and_text(cx: &mut TestAppContext) {
        themed(ThemeMode::Dark, cx);
        let reader = reader_showing(
            cx,
            r#"<p style="margin:0;font-size:40px;line-height:40px">MMMM</p><div style="height:20px"></div>"#,
        );
        let (tile, background, text) = cx.update(|cx| {
            let page = reader.read(cx).page.as_ref().expect("a page");
            let theme = cx.theme();
            (
                page.document.paint(0),
                channels(theme.background),
                channels(theme.foreground),
            )
        });
        let tile = tile.expect("paints").expect("a tile");
        let pixel = |x: u32, y: u32| {
            let at = usize::try_from((y * tile.width + x) * 4).unwrap();
            [tile.rgba[at], tile.rgba[at + 1], tile.rgba[at + 2]]
        };
        let near = |rgb: [u8; 3]| rgb.iter().zip(text).all(|(&a, b)| a.abs_diff(b) <= 2);
        let glyphs = (0..40).flat_map(|y| (0..150).map(move |x| (x, y)));
        assert_eq!(
            (pixel(590, 50), glyphs.into_iter().any(|(x, y)| near(pixel(x, y)))),
            (background, true)
        );
    }

    #[gpui_kit::test]
    async fn switching_appearance_draws_the_open_message_again(cx: &mut TestAppContext) {
        themed(ThemeMode::Light, cx);
        let reader = reader_showing(cx, "<p>Hello</p>");
        let light = painted_on(cx, &reader);
        cx.update(|cx| Theme::change(ThemeMode::Dark, None, cx));
        cx.run_until_parked();
        let dark = painted_on(cx, &reader);
        let expected = cx.update(|cx| Paper::Dark {
            background: channels(cx.theme().background),
            text: channels(cx.theme().foreground),
        });
        assert_eq!((light, dark), (Some(Paper::White), Some(expected)));
    }

    const VIEWPORT: Viewport = Viewport {
        width: 600.,
        scale: 1.,
        zoom: 1.,
    };

    fn key(uid: u32) -> MailKey {
        MailKey {
            account: AccountId(1),
            mailbox: MailboxId(1),
            uid: Uid::new(uid).unwrap(),
        }
    }

    pub(crate) fn message(uid: u32, body: Body) -> OpenMessage {
        OpenMessage {
            key: key(uid),
            message: MessageId(uid.into()),
            subject: "Weekly Digest".into(),
            sender: "Example News".into(),
            date: "18:00".into(),
            folder: "Inbox".into(),
            recipients: "to me".into(),
            body,
            sender_email: Some("news@example.com".into()),
            loads_remote_content: false,
            load_pictures: false,
            junk: false,
            imported_junk: false,
            draft: false,
            unsubscribe: None,
            invitation: None,
            attachments: Attachments::default(),
            thread: Vec::new(),
            trust: None,
        }
    }

    /// Corpus newsletter `index` (0 to 4) as message `index + 1`.
    fn newsletter(index: usize) -> OpenMessage {
        message(
            index as u32 + 1,
            Body::parse(crate::demo::NEWSLETTERS[index]).body,
        )
    }

    fn html(uid: u32, html: &str, remote_resources: Vec<String>) -> OpenMessage {
        let html = SanitizedHtml {
            html: html.to_owned(),
            remote_resources,
            ..SanitizedHtml::default()
        };
        message(
            uid,
            Body::Html {
                html: Arc::new(html),
                unquoted: None,
            },
        )
    }

    /// A message with `count` remote images, each its own URL under `url`.
    fn many_images(uid: u32, url: &str, count: usize) -> OpenMessage {
        let images: String = (0..count)
            .map(|n| format!(r#"<img src="remote:{n}" width="4" height="4">"#))
            .collect();
        html(uid, &images, (0..count).map(|n| format!("{url}?{n}")).collect())
    }

    impl Reader {
        /// The shown message's trust, and whether its body has remote content.
        pub(crate) fn trust_and_remote_content(&self) -> (Option<&Trust>, bool) {
            let trust = self.message.as_ref().and_then(|message| message.trust.as_ref());
            (trust, self.has_remote_content())
        }
    }

    pub(crate) fn missing_image_server() -> (String, Arc<AtomicUsize>) {
        answering_image_server("404 Not Found", &[])
    }

    /// Answers every request with `status` and `body`.
    fn answering_image_server(status: &'static str, body: &'static [u8]) -> (String, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/pixel.png", listener.local_addr().unwrap());
        let requests = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&requests);
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                count.fetch_add(1, Ordering::SeqCst);
                let _ = stream.read(&mut [0; 4096]);
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(body);
            }
        });
        (url, requests)
    }

    pub(crate) async fn open_reader(
        cx: &mut TestAppContext,
        message: OpenMessage,
    ) -> (AnyWindowHandle, Entity<Reader>) {
        let opening = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| {
                cx.new(|cx| {
                    let mut reader = Reader::new(cx);
                    reader.show(message, cx);
                    reader
                })
            })
        });
        let (window, reader) = opening.await.expect("open the reader window");
        settle(cx, window);
        (window, reader)
    }

    /// The demo Inbox in a window opened with `options`, and its reader.
    async fn open_inbox(
        cx: &mut TestAppContext,
        options: WindowOptions,
    ) -> (tempfile::TempDir, AnyWindowHandle, Entity<Reader>) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::init(cx);
        });
        let directory = tempfile::tempdir().unwrap();
        let profile = crate::Profile::scratch(directory.path());
        let mut store = mail_store::Store::open(&profile.database, &profile.key).unwrap();
        crate::demo::seed(&mut store, 0).unwrap();
        drop(store);
        let mail = cx.update(|cx| crate::Mail::open(profile, cx)).unwrap();
        let opening = cx.update(|cx| {
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| crate::Inbox::new(mail, window, cx))
            })
        });
        let (window, inbox) = opening.await.expect("open the inbox window");
        cx.run_until_parked();
        let reader = cx.update(|cx| inbox.read(cx).reader().clone());
        (directory, window, reader)
    }

    struct InboxWindow {
        _directory: tempfile::TempDir,
        window: AnyWindowHandle,
        reader: Entity<Reader>,
        requests: Arc<AtomicUsize>,
    }

    impl InboxWindow {
        /// The demo Inbox, its reader showing a message whose one remote image fails to load.
        async fn open(cx: &mut TestAppContext) -> InboxWindow {
            Self::showing(cx, "503 Service Unavailable", 1).await
        }

        /// The demo Inbox, its reader showing a message with `images` remote images, each
        /// answered with `status`.
        async fn showing(cx: &mut TestAppContext, status: &'static str, images: usize) -> InboxWindow {
            let (directory, window, reader) = open_inbox(cx, WindowOptions::default()).await;
            let (url, requests) = answering_image_server(status, b"not an image");
            reader.update(cx, |reader, cx| {
                reader.show(many_images(999_999, &url, images), cx);
            });
            InboxWindow {
                _directory: directory,
                window,
                reader,
                requests,
            }
        }

        fn failed(&self, cx: &mut TestAppContext) -> Option<FailedRemote> {
            cx.update(|cx| match self.reader.read(cx).remote_content_state() {
                RemoteState::Failed(failed) => Some(failed),
                _ => None,
            })
        }

        fn offers(&self, id: &'static str, cx: &mut TestAppContext) -> bool {
            cx.update_window(self.window, |_, window, cx| {
                window.render_frame(cx);
                window.try_find(id).is_some()
            })
            .unwrap()
        }

        fn press(&self, key: &str, cx: &mut TestAppContext) -> Remote {
            cx.update_window(self.window, |_, window, cx| {
                window.render_frame(cx);
                window.press(key, cx);
            })
            .unwrap();
            cx.run_until_parked();
            cx.update(|cx| self.reader.read(cx).remote())
        }
    }

    #[gpui_kit::test]
    async fn a_decrypted_message_makes_no_network_request(cx: &mut TestAppContext) {
        themed(ThemeMode::Light, cx);
        let mut requested = Vec::new();
        for encrypted in [true, false] {
            let (url, requests) = missing_image_server();
            let (shown, mut parsed) = decrypted_from_always_sender(url);
            parsed.trust = Some(Trust {
                encrypted,
                ..Trust::default()
            });
            let (window, reader) = open_reader(cx, shown).await;
            reader.update(cx, |reader, cx| reader.set_body(key(1), MessageId(1), parsed, cx));
            settle(cx, window);
            requested.push(requests.load(Ordering::SeqCst));
        }
        assert_eq!(requested, [0, 1], "encrypted, then the unencrypted control");
    }

    #[gpui_kit::test]
    async fn a_decrypted_message_refuses_to_load_remote_content_when_asked(cx: &mut TestAppContext) {
        let (shown, parsed) = decrypted_from_always_sender("http://127.0.0.1:9/a.png".into());
        themed(ThemeMode::Light, cx);
        let (_window, reader) = open_reader(cx, shown).await;
        let refused = reader.update(cx, |reader, cx| {
            reader.set_body(key(1), MessageId(1), parsed, cx);
            let arrived = reader.remote();
            reader.toggle_remote_content(cx);
            reader.load_remote_content_from_sender(true, cx);
            let saved = reader
                .message
                .as_ref()
                .map(|message| message.loads_remote_content);
            (arrived, reader.remote(), saved)
        });
        assert_eq!(refused, (Remote::Blocked, Remote::Blocked, Some(false)));
    }

    #[gpui_kit::test]
    async fn junk_never_loads_remote_content(cx: &mut TestAppContext) {
        let (url, requests) = missing_image_server();
        themed(ThemeMode::Light, cx);
        let shown = |junk| OpenMessage {
            junk,
            loads_remote_content: true,
            ..html(
                1,
                r#"<img src="remote:0" width="40" height="40">"#,
                vec![url.clone()],
            )
        };
        let (_window, reader) = open_reader(cx, shown(true)).await;
        let opened = cx.update(|cx| reader.read(cx).remote());
        let asked = reader.update(cx, |reader, cx| {
            reader.toggle_remote_content(cx);
            let toggled = reader.remote();
            reader.load_remote_content_from_sender(true, cx);
            [toggled, reader.remote()]
        });
        cx.run_until_parked();
        assert_eq!(
            (opened, asked, requests.load(Ordering::SeqCst)),
            (Remote::Blocked, [Remote::Blocked; 2], 0)
        );
        let marked = [false, true].map(|junk| {
            reader.update(cx, |reader, cx| reader.show(shown(junk), cx));
            cx.run_until_parked();
            cx.update(|cx| reader.read(cx).remote())
        });
        assert_eq!(
            marked,
            [Remote::Allowed, Remote::Blocked],
            "marked while it is shown"
        );
    }

    /// A message with one remote image, in the reader of a user who has pictures load in all mail.
    fn always_loaded(uid: u32, url: String) -> OpenMessage {
        OpenMessage {
            load_pictures: true,
            ..html(uid, r#"<img src="remote:0" width="40" height="40">"#, vec![url])
        }
    }

    #[gpui_kit::test]
    async fn always_loading_pictures_shows_no_bar_until_something_is_blocked_or_fails(
        cx: &mut TestAppContext,
    ) {
        themed(ThemeMode::Light, cx);
        let (url, requests) = answering_image_server("200 OK", b"not an image");
        let (window, reader) = open_reader(cx, always_loaded(1, url)).await;
        let offers = |cx: &mut TestAppContext| {
            cx.run_until_parked();
            cx.update_window(window, |_, window, cx| {
                window.render_frame(cx);
                [
                    "remote-bar",
                    "toggle-remote-content",
                    "always-load-remote-content",
                    "retry-remote-content",
                ]
                .map(|id| window.try_find(id).is_some())
            })
            .unwrap()
        };
        let loaded = (
            cx.update(|cx| reader.read(cx).remote()),
            requests.load(Ordering::SeqCst),
            offers(cx),
        );
        reader.update(cx, super::Reader::toggle_remote_content);
        let blocked = (cx.update(|cx| reader.read(cx).remote()), offers(cx));
        let (url, _) = answering_image_server("503 Service Unavailable", &[]);
        reader.update(cx, |reader, cx| reader.show(always_loaded(2, url), cx));
        offers(cx);
        let failed = offers(cx);
        assert_eq!(loaded, (Remote::Allowed, 1, [false; 4]));
        assert_eq!(blocked, (Remote::Blocked, [true, true, false, false]));
        assert_eq!(failed, [true, true, false, true]);
    }

    #[gpui_kit::test]
    async fn the_quoted_text_toggle_leaves_the_remote_content_bar_its_words(cx: &mut TestAppContext) {
        themed(ThemeMode::Light, cx);
        let raw = "Content-Type: text/html\r\n\r\n<p>Hello</p>\
                   <img src=\"http://127.0.0.1:9/a.png\" width=\"40\" height=\"40\">\
                   <div class=\"gmail_quote\"><div class=\"gmail_attr\">Ada wrote:</div>\
                   <blockquote>Hi</blockquote></div>\r\n";
        let reply = message(1, Body::parse(raw.as_bytes()).body);
        let (window, _reader) = open_reader(cx, reply).await;
        let words = |cx: &mut TestAppContext, share: f32| {
            let mut size = theme::window_size();
            size.width *= share;
            cx.simulate_window_resize(window, size);
            cx.run_until_parked();
            cx.update_window(window, |_, window, cx| {
                window.render_frame(cx);
                assert!(window.try_find("toggle-quoted").is_some());
                window.find("remote-bar-text").bounds().size.width
            })
            .unwrap()
        };
        let uncut = words(cx, 0.8);
        // What the sidebar and the list leave the reader of a new window.
        assert_eq!(words(cx, 0.498), uncut);
    }

    #[gpui_kit::test]
    async fn tracking_pixels_stay_dropped_whether_merle_asks_or_always_loads(cx: &mut TestAppContext) {
        themed(ThemeMode::Light, cx);
        for load_pictures in [false, true] {
            let (pixel, tracked) = answering_image_server("200 OK", b"not an image");
            let (picture, loaded) = answering_image_server("200 OK", b"not an image");
            let raw = format!(
                "Content-Type: text/html\r\n\r\n<p>Hello</p><img src=\"{picture}\" width=\"40\" height=\"40\">\
                 <img src=\"{pixel}\" width=\"1\" height=\"1\">\r\n"
            );
            let shown = OpenMessage {
                load_pictures,
                ..message(1, Body::parse(raw.as_bytes()).body)
            };
            let (_window, reader) = open_reader(cx, shown).await;
            if !load_pictures {
                reader.update(cx, super::Reader::toggle_remote_content);
            }
            cx.run_until_parked();
            assert_eq!(
                (tracked.load(Ordering::SeqCst), loaded.load(Ordering::SeqCst)),
                (0, 1),
                "load_pictures: {load_pictures}"
            );
        }
    }

    #[gpui_kit::test]
    async fn junk_and_encrypted_mail_load_nothing_with_pictures_always_loaded(cx: &mut TestAppContext) {
        themed(ThemeMode::Light, cx);
        let (url, requests) = missing_image_server();
        let marked = |junk| OpenMessage {
            junk,
            ..always_loaded(2, url.clone())
        };
        let (_window, reader) = open_reader(cx, marked(true)).await;
        let remote = |cx: &mut TestAppContext| {
            cx.run_until_parked();
            cx.update(|cx| reader.read(cx).remote())
        };
        let in_junk = remote(cx);
        let (preparing, parsed) = decrypted_from_always_sender(url.clone());
        let encrypted = |load_pictures| OpenMessage {
            load_pictures,
            loads_remote_content: false,
            ..preparing.clone()
        };
        reader.update(cx, |reader, cx| {
            reader.show(encrypted(true), cx);
            reader.set_body(key(1), MessageId(1), parsed, cx);
        });
        let decrypted = remote(cx);
        for load_pictures in [false, true] {
            reader.update(cx, |reader, cx| reader.show(encrypted(load_pictures), cx));
        }
        let turned_on = remote(cx);
        let asked = requests.load(Ordering::SeqCst);
        assert_eq!(
            (in_junk, decrypted, turned_on, asked),
            (Remote::Blocked, Remote::Blocked, Remote::Blocked, 0)
        );
        reader.update(cx, |reader, cx| reader.show(marked(false), cx));
        let before = remote(cx);
        reader.update(cx, |reader, cx| reader.show(marked(true), cx));
        assert_eq!((before, remote(cx)), (Remote::Allowed, Remote::Blocked));
    }

    #[gpui_kit::test]
    async fn pictures_load_by_themselves_only_once_the_message_is_drawn(cx: &mut TestAppContext) {
        let (url, requests) = missing_image_server();
        let reader = cx.new(Reader::new);
        reader.update(cx, |reader, cx| {
            reader.show(html(1, "<p>Hello</p>", Vec::new()), cx);
            reader.set_viewport(VIEWPORT, cx);
            reader.show(always_loaded(2, url), cx);
        });
        cx.run_until_parked();
        let selected = requests.load(Ordering::SeqCst);
        reader.update(cx, |reader, cx| reader.set_viewport(VIEWPORT, cx));
        cx.run_until_parked();
        assert_eq!((selected, requests.load(Ordering::SeqCst)), (0, 1));
    }

    #[gpui_kit::test]
    async fn junk_shows_a_banner_whose_button_says_it_is_not(cx: &mut TestAppContext) {
        themed(ThemeMode::Light, cx);
        let plain = |junk| OpenMessage {
            junk,
            ..html(1, "<p>You won a prize</p>", Vec::new())
        };
        let (window, reader) = open_reader(cx, plain(false)).await;
        let banner = |cx: &mut TestAppContext| {
            cx.update_window(window, |_, window, cx| {
                window.render_frame(cx);
                window.try_find("junk-bar").is_some()
            })
            .unwrap()
        };
        let on_good = banner(cx);
        reader.update(cx, |reader, cx| reader.show(plain(true), cx));
        let on_junk = banner(cx);
        let asked = Rc::new(std::cell::Cell::new(None));
        let heard = asked.clone();
        let _listening = cx.update(|cx| {
            cx.subscribe(&reader, move |_, event: &ReaderEvent, _| {
                if let ReaderEvent::NotJunk(key) = event {
                    heard.set(Some(*key));
                }
            })
        });
        cx.update_window(window, |_, window, cx| window.click("not-junk-banner", cx))
            .unwrap();
        cx.run_until_parked();
        assert_eq!((on_good, on_junk, asked.get()), (false, true, Some(key(1))));
    }

    /// A message from a sender set to always load remote content, whose body arrives decrypted.
    fn decrypted_from_always_sender(url: String) -> (OpenMessage, Parsed) {
        let mut shown = message(1, Body::Preparing);
        shown.loads_remote_content = true;
        let arrived = html(1, r#"<img src="remote:0" width="40" height="40">"#, vec![url]);
        let parsed = Parsed {
            trust: Some(Trust {
                encrypted: true,
                ..Trust::default()
            }),
            ..arrived.body.into()
        };
        (shown, parsed)
    }

    #[gpui_kit::test]
    async fn pressing_i_toggles_remote_content_and_shift_i_retries_what_failed(cx: &mut TestAppContext) {
        let inbox = InboxWindow::open(cx).await;
        let pressed =
            ["i", "shift-i", "i"].map(|key| (inbox.press(key, cx), inbox.requests.load(Ordering::SeqCst)));
        assert_eq!(
            pressed,
            [(Remote::Allowed, 1), (Remote::Allowed, 2), (Remote::Blocked, 2)]
        );
    }

    #[gpui_kit::test]
    async fn retry_is_offered_only_for_failures_worth_retrying(cx: &mut TestAppContext) {
        let inbox = InboxWindow::showing(cx, "410 Gone", 1).await;
        inbox.press("i", cx);
        let gone = inbox.offers("retry-remote-content", cx);
        inbox.press("shift-i", cx);
        let asked = inbox.requests.load(Ordering::SeqCst);
        let (url, _) = answering_image_server("429 Too Many Requests", &[]);
        inbox.reader.update(cx, |reader, cx| {
            reader.show(many_images(999_998, &url, 1), cx);
        });
        cx.run_until_parked();
        inbox.press("i", cx);
        let busy = inbox.offers("retry-remote-content", cx);
        assert_eq!((gone, asked, busy), (false, 1, true));
    }

    #[gpui_kit::test]
    async fn load_all_loads_what_the_message_caps_stopped_for_this_message_only(cx: &mut TestAppContext) {
        let inbox = InboxWindow::showing(cx, "200 OK", 70).await;
        inbox.press("i", cx);
        let capped = (
            inbox.failed(cx).map(|failed| failed.over_limit),
            inbox.offers("load-all-remote-content", cx),
        );
        inbox.press("shift-l", cx);
        let raised = (inbox.failed(cx), inbox.offers("load-all-remote-content", cx));
        let requests = inbox.requests.load(Ordering::SeqCst);
        assert_eq!(requests, 70, "no served image is asked for again");
        let (url, _) = answering_image_server("200 OK", b"not an image");
        inbox.reader.update(cx, |reader, cx| {
            reader.show(many_images(999_998, &url, 70), cx);
        });
        cx.run_until_parked();
        inbox.press("i", cx);
        let next = inbox.failed(cx).map(|failed| failed.over_limit);
        assert_eq!((capped, raised, next), ((Some(6), true), (None, false), Some(6)));

        inbox.press(crate::keys::PALETTE, cx);
        cx.update_window(inbox.window, |_, window, cx| window.input("Load all remote", cx))
            .unwrap();
        cx.run_until_parked();
        inbox.press("enter", cx);
        assert_eq!(inbox.failed(cx), None, "loaded from the command palette");

        let (before, after, load_all) = inbox.reader.update(cx, |reader, cx| {
            let before = reader.session.clone();
            reader.clear(Placeholder::Blank, cx);
            (before, reader.session.clone(), reader.load_all)
        });
        let html = SanitizedHtml::default();
        let cancelled = [before, after].map(|session| {
            let renders = mail_render::open(&html, &[], 100., 1., Remote::Blocked, &session);
            matches!(renders, Ok(None))
        });
        assert_eq!(
            (cancelled, load_all),
            ([true, false], false),
            "clearing the reader releases its session"
        );
    }

    #[gpui_kit::test]
    async fn load_all_lasts_when_the_user_goes_back_to_asking_and_to_always_again(cx: &mut TestAppContext) {
        let inbox = InboxWindow::showing(cx, "200 OK", 0).await;
        let (url, _) = answering_image_server("200 OK", b"not an image");
        let show = |load_pictures, cx: &mut TestAppContext| {
            inbox.reader.update(cx, |reader, cx| {
                let shown = OpenMessage {
                    load_pictures,
                    ..many_images(999_998, &url, 70)
                };
                reader.show(shown, cx);
            });
            inbox.offers("remote-bar", cx);
            cx.run_until_parked();
            let failed = inbox.failed(cx).map(|failed| failed.over_limit);
            (cx.update(|cx| inbox.reader.read(cx).remote()), failed)
        };
        let capped = show(true, cx);
        inbox.press("shift-l", cx);
        let raised = inbox.failed(cx);
        let asking = show(false, cx);
        let always = show(true, cx);
        let loaded = cx.update(|cx| {
            let state = inbox.reader.read(cx).remote_content_state();
            matches!(state, RemoteState::Loaded)
        });
        assert_eq!((capped, raised), ((Remote::Allowed, Some(6)), None));
        assert_eq!(
            (asking.0, always.0, loaded),
            (Remote::Blocked, Remote::Allowed, true)
        );
    }

    async fn click_simplified_link(cx: &mut TestAppContext, href: &str) -> Option<String> {
        let opening = cx.update(|cx| {
            let message = html(
                1,
                &format!(r#"<p><a href="{href}">Verify your account</a></p>"#),
                Vec::new(),
            );
            gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| {
                cx.new(|cx| {
                    let mut reader = Reader::new(cx);
                    reader.show(message, cx);
                    reader.toggle_simplified(cx);
                    reader
                })
            })
        });
        let (window, _) = opening.await.expect("open the reader window");
        for _ in 0..3 {
            cx.run_until_parked();
            cx.update_window(window, |_, window, cx| window.render_frame(cx))
                .unwrap();
        }
        cx.update_window(window, |_, window, cx| {
            let space = cx.theme().spacing_tokens();
            window.click_at(("simplified-text", 1u64), point(space.xs, space.sm), cx);
        })
        .unwrap();
        cx.opened_url()
    }

    #[gpui_kit::test]
    async fn the_simplified_text_opens_only_web_and_mail_links(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let ssh = click_simplified_link(cx, "ssh://attacker.example").await;
        let https = click_simplified_link(cx, "https://example.com/").await;
        assert_eq!((ssh, https.as_deref()), (None, Some("https://example.com/")));
    }

    fn revealed(scroll_top: f32, height: f32, top: f32, bottom: f32) -> f32 {
        f32::from(revealed_scroll_top(
            px(scroll_top),
            px(height),
            px(top),
            px(bottom),
        ))
    }

    #[test]
    fn a_focused_link_is_scrolled_to_only_as_far_as_it_takes_to_show_it() {
        for (name, revealed, expected) in [
            ("visible", revealed(100., 500., 200., 220.), 100.),
            ("above", revealed(100., 500., 40., 60.), 40.),
            ("below", revealed(100., 500., 900., 920.), 420.),
            ("taller than the view", revealed(0., 500., 900., 1600.), 900.),
        ] {
            assert_eq!(revealed, expected, "{name}");
        }
    }

    const FAR_APART_LINKS: &str = r#"<p><a href="https://example.com/near">Near</a></p>
        <div style="height:1500px"></div>
        <p><a href="https://example.com/far">Far</a></p>"#;

    async fn focused_reader(cx: &mut TestAppContext, html: &str) -> AnyWindowHandle {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::init(cx);
        });
        let (window, reader) = open_reader(cx, self::html(1, html, Vec::new())).await;
        cx.update_window(window, |_, window, cx| {
            reader.focus_handle(cx).focus(window, cx);
            window.render_frame(cx);
        })
        .unwrap();
        window
    }

    #[gpui_kit::test]
    async fn tabbing_to_a_link_below_the_fold_scrolls_it_into_view(cx: &mut TestAppContext) {
        let window = focused_reader(cx, FAR_APART_LINKS).await;
        let (focused, visible) = cx
            .update_window(window, |_, window, cx| {
                window.press("tab", cx);
                window.press("tab", cx);
                let body = window.find(("message-body", 1u64)).bounds();
                let far = window.find(("link", 1usize));
                let far_bounds = far.bounds();
                (
                    far.focused(),
                    far_bounds.top() >= body.top() && far_bounds.bottom() <= body.bottom(),
                )
            })
            .unwrap();
        assert_eq!((focused, visible), (Some(true), true));
    }

    #[gpui_kit::test]
    async fn space_on_a_focused_link_scrolls_instead_of_opening_it(cx: &mut TestAppContext) {
        let window = focused_reader(cx, FAR_APART_LINKS).await;
        let (before, after) = cx
            .update_window(window, |_, window, cx| {
                window.press("tab", cx);
                let before = window.find(("link", 0usize)).bounds().top();
                window.press("space", cx);
                (before, window.find(("link", 0usize)).bounds().top())
            })
            .unwrap();
        assert_eq!((cx.opened_url(), after < before), (None, true));
    }

    fn shown(cx: &mut TestAppContext, reader: &Entity<Reader>) -> Option<Target> {
        cx.update(|cx| reader.read(cx).page.as_ref().map(|page| page.target))
    }

    #[gpui_kit::test]
    async fn a_screen_reader_hears_the_key_of_simplified_view_and_the_notice_names_none(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::init(cx);
        });
        let (window, _) =
            open_reader(cx, html(1, r#"<div style="height:300000px"></div>"#, Vec::new())).await;
        let (key, notice, hint) = cx
            .update_window(window, |_, window, _| {
                let context = KeyContext::parse(crate::commands::WINDOW_KEY_CONTEXT).unwrap();
                let binding = window
                    .highest_precedence_binding_for_action_in_context(&ToggleSimplified, context)
                    .expect("Simplified view has a key");
                (
                    binding.keystrokes()[0].inner().unparse(OperatingSystem::Linux),
                    window.find(("truncated-notice", 1u64)).label().map(str::to_owned),
                    window
                        .find(("message-body", 1u64))
                        .description()
                        .map(str::to_owned),
                )
            })
            .unwrap();
        let (notice, hint) = (notice.unwrap().to_lowercase(), hint.unwrap().to_lowercase());
        assert!(!notice.contains(&key), "{key}: {notice}");
        assert!(hint.contains(&format!("press {key} ")), "{key}: {hint}");
    }

    #[test]
    fn a_message_without_text_is_empty() {
        let raw = b"Content-Type: text/plain\r\n\r\n  \r\n";
        assert!(matches!(Body::parse(raw).body, Body::Empty));
    }

    #[gpui_kit::test]
    async fn each_waiting_body_says_why(cx: &mut TestAppContext) {
        let reader = cx.new(Reader::new);
        let mut notices = Vec::new();
        let bodies = [
            Body::Fetching,
            Body::Offline,
            Body::Failed("timed out".into()),
            Body::Preparing,
            Body::Empty,
            Body::TooLarge,
        ];
        for (uid, body) in (1..).zip(bodies) {
            reader.update(cx, |reader, cx| reader.show(message(uid, body), cx));
            notices.push(cx.update(|cx| reader.read(cx).notice().unwrap()));
        }
        assert_eq!(
            notices,
            [
                "Downloading the message…",
                "Not downloaded – you're offline.",
                "The message didn't download: timed out",
                "Rendering the message…",
                "This message has no text.",
                "This message is too large to download automatically.",
            ]
        );
    }

    #[gpui_kit::test]
    async fn a_parsed_body_replaces_only_a_body_still_on_its_way(cx: &mut TestAppContext) {
        let reader = cx.new(Reader::new);
        let notices = reader.update(cx, |reader, cx| {
            reader.show(message(1, Body::Preparing), cx);
            reader.set_body(key(1), MessageId(1), Body::text("Hello").into(), cx);
            let arrived = reader.notice();
            reader.set_body(key(1), MessageId(1), Body::Empty.into(), cx);
            reader.set_body(key(2), MessageId(2), Body::Empty.into(), cx);
            let kept = reader.notice();
            reader.show(message(3, Body::Fetching), cx);
            reader.show(message(3, Body::text("Hello")), cx);
            [arrived, kept, reader.notice()]
        });
        assert_eq!(notices, [None, None, None]);
    }

    /// After a UIDVALIDITY change the server may give its UIDs to other messages.
    fn renumbered(uid: u32, stored: u64, subject: &str, body: Body) -> OpenMessage {
        OpenMessage {
            message: MessageId(stored),
            subject: subject.to_owned().into(),
            ..message(uid, body)
        }
    }

    /// `demo::PHOTOS` as message 3, its previews decoded.
    fn photos_message() -> OpenMessage {
        let raw = crate::demo::PHOTOS;
        let Parsed {
            body,
            mut attachments,
            ..
        } = Body::parse(raw);
        for (index, preview) in attachments::previews(raw, &attachments.to_preview()) {
            attachments.files[index].preview = Some(preview);
        }
        OpenMessage {
            attachments,
            ..message(3, body)
        }
    }

    /// The reader on `demo::PHOTOS`, with a downloader that writes `CSV` to the file asked for,
    /// and the downloads it was asked for.
    async fn photos(
        cx: &mut TestAppContext,
    ) -> (AnyWindowHandle, Entity<Reader>, Rc<RefCell<Vec<Download>>>) {
        const CSV: &[u8] = b"day,place\n";
        cx.update(gpui_kit::init);
        let (window, reader) = open_reader(cx, photos_message()).await;
        let asked = Rc::new(RefCell::new(Vec::new()));
        let downloads = asked.clone();
        reader.update(cx, |reader, _| {
            reader.set_downloader(Rc::new(move |download: Download, _: &mut App| {
                let written = std::fs::write(&download.to, CSV).map_err(|error| error.to_string());
                downloads.borrow_mut().push(download);
                Task::ready(written)
            }));
        });
        (window, reader, asked)
    }

    fn click(cx: &mut TestAppContext, window: AnyWindowHandle, id: &str) {
        let id = SharedString::from(id.to_owned());
        cx.update_window(window, |_, window, cx| window.click(id, cx))
            .unwrap();
        cx.run_until_parked();
    }

    fn found(cx: &mut TestAppContext, window: AnyWindowHandle, id: &str) -> bool {
        let id = SharedString::from(id.to_owned());
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.try_find(id).is_some()
        })
        .unwrap()
    }

    #[gpui_kit::test]
    async fn every_attachment_can_be_saved_and_all_but_a_program_opened(cx: &mut TestAppContext) {
        let (window, reader, _) = photos(cx).await;
        let offered = [
            "save-attachment-0",
            "open-attachment-0",
            "save-attachment-1",
            "save-attachment-4",
            "open-attachment-4",
        ]
        .map(|id| found(cx, window, id));
        assert_eq!(offered, [true, true, true, true, false]);

        let laid_out = found(cx, window, "save-attachment-5");
        reader.update(cx, super::Reader::toggle_simplified);
        cx.run_until_parked();
        let previewed = cx.update(|cx| {
            reader
                .read(cx)
                .file(5)
                .is_some_and(|file| file.inline.is_some() && file.preview.is_some())
        });
        assert_eq!(
            (laid_out, found(cx, window, "save-attachment-5"), previewed),
            (false, true, true),
            "the inline banner, listed only while the body is simplified"
        );
    }

    #[gpui_kit::test]
    async fn the_inline_banner_is_listed_last_and_the_photos_have_previews(cx: &mut TestAppContext) {
        let OpenMessage {
            body, attachments, ..
        } = photos_message();
        let listed: Vec<_> = attachments
            .files
            .iter()
            .map(|file| (file.name(), file.inline.is_some(), file.preview.is_some()))
            .collect();
        let expected = [
            ("lisbon-sunset.jpg", false, true),
            ("harbour.png", false, true),
            ("weekend-plan.csv", false, false),
            ("agenda.pdf", false, false),
            ("sync-photos.sh", false, false),
        ]
        .map(|(name, inline, preview)| (name.to_owned(), inline, preview));
        assert_eq!(listed[..5], expected);
        assert!(listed[5].1 && listed.len() == 6, "{listed:?}");
        assert!(matches!(body, Body::Html { .. }));
        assert!(attachments.images[0].is_some());
        cx.update(|cx| drop_previews(attachments, cx));
    }

    #[gpui_kit::test]
    async fn inline_images_fetched_later_reach_the_body_still_shown(cx: &mut TestAppContext) {
        let raw = crate::demo::PHOTOS;
        let mut parsed = mail_mime::parse(raw);
        let html = mail_mime::sanitize_html(parsed.html.as_deref().unwrap_or_default(), &parsed.attachments);
        let banner = html.inline[0];
        parsed.attachments[banner].stored = false;
        let attachments = Attachments::read(raw, &parsed, Some(&html));
        let body = Body::Html {
            html: Arc::new(html),
            unquoted: None,
        };
        let reader = cx.new(Reader::new);
        let images = reader.update(cx, |reader, cx| {
            reader.show(
                OpenMessage {
                    attachments,
                    ..message(3, body)
                },
                cx,
            );
            let image = || vec![(5, Bytes::from_static(b"banner"))];
            let missing = reader.message.as_ref().unwrap().attachments.images[banner].is_none();
            reader.set_inline_images(key(4), MessageId(4), image(), cx);
            let elsewhere = reader.message.as_ref().unwrap().attachments.images[banner].is_some();
            reader.set_inline_images(key(3), MessageId(3), image(), cx);
            let shown = reader.message.as_ref().unwrap().attachments.images[banner].clone();
            (missing, elsewhere, shown)
        });
        assert_eq!(images, (true, false, Some(Bytes::from_static(b"banner"))));
    }

    #[gpui_kit::test]
    async fn previews_of_a_message_no_longer_shown_are_dropped(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let raw = crate::demo::PHOTOS;
        let Parsed {
            body, attachments, ..
        } = Body::parse(raw);
        let previews = attachments::previews(raw, &attachments.to_preview());
        let (_, reader) = open_reader(
            cx,
            OpenMessage {
                attachments,
                ..message(3, body)
            },
        )
        .await;
        reader.update(cx, |reader, cx| {
            reader.set_previews(key(4), MessageId(4), previews.clone(), cx);
            assert!(reader.file(0).is_some_and(|file| file.preview.is_none()));
            reader.set_previews(key(3), MessageId(3), previews, cx);
            assert!(reader.file(0).is_some_and(|file| file.preview.is_some()));
        });
    }

    #[gpui_kit::test]
    async fn save_writes_the_attachment_where_the_user_chose(cx: &mut TestAppContext) {
        let (window, _, asked) = photos(cx).await;
        let directory = tempfile::tempdir().unwrap();
        let chosen = directory.path().join("plan.csv");
        click(cx, window, "save-attachment-2");
        let to = chosen.clone();
        cx.simulate_new_path_selection(move |_| Some(to));
        cx.run_until_parked();
        let asked = asked.borrow();
        assert_eq!(
            (asked.len(), asked[0].attachment.name.as_deref(), &asked[0].to),
            (1, Some("weekend-plan.csv"), &chosen)
        );
        assert_eq!(std::fs::read(chosen).unwrap(), b"day,place\n");
    }

    #[gpui_kit::test]
    async fn open_hands_a_private_copy_to_the_system(cx: &mut TestAppContext) {
        let (window, _, asked) = photos(cx).await;
        click(cx, window, "open-attachment-3");
        let opened = cx.opened_path().unwrap();
        assert_eq!(
            (opened.file_name(), Some(&opened)),
            (
                Some(std::ffi::OsStr::new("agenda.pdf")),
                asked.borrow().first().map(|download| &download.to)
            )
        );
        let staged = opened.exists();
        cx.quit();
        assert_eq!((staged, opened.parent().unwrap().exists()), (true, false));
    }

    #[gpui_kit::test]
    async fn open_in_calendar_hands_over_an_ics_file(cx: &mut TestAppContext) {
        let (window, reader, asked) = photos(cx).await;
        let Parsed {
            body,
            invitation,
            attachments,
            ..
        } = Body::parse(crate::demo::INVITATION);
        let part = invitation.as_ref().unwrap().part.clone();
        reader.update(cx, |reader, cx| {
            let invited = OpenMessage {
                invitation,
                attachments,
                ..message(4, body)
            };
            reader.show(invited, cx);
        });
        cx.run_until_parked();
        assert!(
            found(cx, window, "open-attachment-1"),
            "without a card it is a file"
        );
        reader.update(cx, |reader, cx| {
            let card = Card {
                current: true,
                ..Card::default()
            };
            reader.set_card(card, cx);
        });
        cx.run_until_parked();
        assert!(!found(cx, window, "open-attachment-0") && !found(cx, window, "open-attachment-1"));
        click(cx, window, "open-in-calendar");
        let opened = cx.opened_path().unwrap();
        assert_eq!(
            (opened.file_name(), asked.borrow()[0].attachment.part.clone()),
            (Some(std::ffi::OsStr::new("invite.ics")), part)
        );
    }

    /// The reader on `demo::PHOTOS` with a downloader that never finishes, and the transfers it
    /// was handed.
    async fn stalled(
        cx: &mut TestAppContext,
    ) -> (AnyWindowHandle, Entity<Reader>, Rc<RefCell<Vec<Arc<Transfer>>>>) {
        cx.update(gpui_kit::init);
        let (window, reader) = open_reader(cx, photos_message()).await;
        let transfers = Rc::new(RefCell::new(Vec::new()));
        let handed = transfers.clone();
        reader.update(cx, |reader, _| {
            reader.set_downloader(Rc::new(move |download: Download, cx: &mut App| {
                handed.borrow_mut().push(download.transfer);
                cx.background_executor().spawn(std::future::pending())
            }));
        });
        (window, reader, transfers)
    }

    #[gpui_kit::test]
    async fn a_download_on_its_way_can_be_stopped(cx: &mut TestAppContext) {
        let (window, reader, transfers) = stalled(cx).await;
        click(cx, window, "open-attachment-3");
        cx.update_window(window, |_, window, cx| {
            reader.update(cx, |reader, cx| reader.open(3, window, cx));
        })
        .unwrap();
        let staging = cx.update(|cx| reader.read(cx).staging.as_ref().unwrap().path().to_owned());
        let staged = std::fs::read_dir(staging).unwrap().count();
        assert_eq!(staged, 1, "opening again mid-download");
        let stoppable = found(cx, window, "cancel-attachment-3");
        click(cx, window, "cancel-attachment-3");
        let downloading = cx.update(|cx| reader.read(cx).downloading.contains_key(&3));
        assert_eq!(
            (
                stoppable,
                transfers.borrow()[0].cancelled(),
                downloading,
                found(cx, window, "open-attachment-3")
            ),
            (true, true, false, true)
        );
    }

    #[test]
    fn progress_stays_below_done_until_the_download_ends() {
        assert_eq!(
            [
                progress(0, 200),
                progress(50, 200),
                progress(400, 200),
                progress(10, 0)
            ],
            [Some(0.), Some(25.), Some(99.), None]
        );
    }

    #[gpui_kit::test]
    async fn another_message_under_the_uid_on_screen_replaces_it(cx: &mut TestAppContext) {
        let reader = cx.new(Reader::new);
        reader.update(cx, |reader, cx| {
            reader.show(renumbered(1, 1, "Lunch", Body::text("Noon?")), cx);
            reader.show(renumbered(1, 2, "Invoice", Body::Fetching), cx);
        });
        let shown = cx.update(|cx| {
            let reader = reader.read(cx);
            let message = reader.message.as_ref().unwrap();
            (message.message, message.subject.clone(), reader.waits_for_body())
        });
        assert_eq!(shown, (MessageId(2), "Invoice".into(), true));
    }

    #[gpui_kit::test]
    async fn a_body_parsed_for_another_message_under_the_same_uid_is_dropped(cx: &mut TestAppContext) {
        let reader = cx.new(Reader::new);
        let waiting = reader.update(cx, |reader, cx| {
            reader.show(renumbered(1, 2, "Invoice", Body::Preparing), cx);
            reader.set_body(key(1), MessageId(1), Body::text("Noon?").into(), cx);
            reader.waits_for_body()
        });
        assert!(waiting);
    }

    #[gpui_kit::test]
    async fn the_thread_is_listed_and_kept_up_to_date_while_its_message_is_shown(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let mut shown = message(2, Body::text("Hello"));
        shown.thread = vec![entry(1, true), entry(2, false)];
        let (window, reader) = open_reader(cx, shown.clone()).await;
        shown.thread[0].unread = false;
        shown.body = Body::Fetching;
        reader.update(cx, |reader, cx| reader.show(shown, cx));
        let thread = cx.update(|cx| {
            let message = reader.read(cx).message.clone().unwrap();
            (message.thread[0].unread, message.body.waiting())
        });
        let listed = cx
            .update_window(window, |_, window, _| {
                window.try_find(("thread-message", 1u64)).is_some()
            })
            .unwrap();
        assert_eq!((thread, listed), ((false, false), true));
    }

    #[gpui_kit::test]
    async fn the_shown_message_takes_its_words_in_the_language_it_is_shown_again_in(cx: &mut TestAppContext) {
        let reader = cx.new(Reader::new);
        reader.update(cx, |reader, cx| {
            let opened = OpenMessage {
                folder: "Drafts".into(),
                ..message(1, Body::text("Hello"))
            };
            reader.show(opened, cx);
            let translated = OpenMessage {
                subject: "(kein Betreff)".into(),
                sender: "Unbekannt".into(),
                folder: "Entwürfe".into(),
                recipients: "an mich".into(),
                ..message(1, Body::Preparing)
            };
            reader.show(translated, cx);
        });
        let words = cx.update(|cx| {
            let shown = reader.read(cx).message.as_ref().expect("a shown message");
            [&shown.subject, &shown.sender, &shown.folder, &shown.recipients].map(ToString::to_string)
        });
        assert_eq!(words, ["(kein Betreff)", "Unbekannt", "Entwürfe", "an mich"]);
    }

    #[gpui_kit::test]
    async fn a_shown_body_is_kept_when_the_same_message_is_shown_again(cx: &mut TestAppContext) {
        let reader = cx.new(Reader::new);
        reader.update(cx, |reader, cx| {
            reader.show(message(1, Body::text("Hello")), cx);
            reader.show(message(1, Body::Fetching), cx);
        });
        assert!(!cx.update(|cx| reader.read(cx).waits_for_body()));
    }

    #[gpui_kit::test]
    async fn a_text_body_read_again_with_its_key_replaces_the_ciphertext(cx: &mut TestAppContext) {
        let reader = cx.new(Reader::new);
        let mut closed = message(1, Body::text("-----BEGIN PGP MESSAGE-----"));
        closed.trust = Some(Trust {
            missing_key: true,
            ..Trust::default()
        });
        reader.update(cx, |reader, cx| {
            reader.show(closed, cx);
            reader.read_again(cx);
            reader.show(message(1, Body::Preparing), cx);
            reader.set_body(key(1), MessageId(1), Body::text("Noon?").into(), cx);
        });
        let shown = reader.read_with(cx, |reader, _| {
            let plain_text = reader.plain_text.as_ref();
            plain_text.map(|plain_text| plain_text.text.to_string())
        });
        assert_eq!(shown.as_deref(), Some("Noon?"));
    }

    #[gpui_kit::test]
    async fn retry_asks_for_the_shown_message_again(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (window, reader) = open_reader(cx, message(3, Body::Failed("timed out".into()))).await;
        let retried = Rc::new(Cell::new(None));
        cx.update(|cx| {
            let retried = retried.clone();
            cx.subscribe(&reader, move |_, event: &ReaderEvent, _| {
                retried.set(Some(event.clone()));
            })
            .detach();
        });
        cx.update_window(window, |_, window, cx| window.click("retry-download", cx))
            .unwrap();
        cx.run_until_parked();
        assert_eq!(
            retried.take(),
            Some(ReaderEvent::Retry {
                account: AccountId(1),
                message: MessageId(3)
            })
        );
    }

    #[gpui_kit::test]
    async fn a_failed_render_falls_back_to_the_simplified_text(cx: &mut TestAppContext) {
        let reader = cx.new(|cx| {
            let mut reader = Reader::new(cx);
            reader.show(newsletter(0), cx);
            reader.viewport = Some(VIEWPORT);
            reader
        });
        let target = Target {
            key: key(1),
            viewport: VIEWPORT,
            remote: Remote::Blocked,
            quoted: false,
        };
        reader.update(cx, |reader, cx| {
            reader.rendered(target, Err(mail_render::Error("boom".into())), cx);
        });
        cx.run_until_parked();
        let (page, markdown) =
            cx.update(|cx| (reader.read(cx).shows_page(), reader.read(cx).markdown.clone()));
        assert!(
            !page && markdown.is_some_and(|markdown| markdown.contains("This week in Rust mail clients")),
            "{page}"
        );
    }

    fn deep_html(word: &str) -> Body {
        let depth = 10_000;
        Body::Html {
            html: Arc::new(mail_mime::sanitize_html(
                &format!("{}{word}{}", "<div>".repeat(depth), "</div>".repeat(depth)),
                &[],
            )),
            unquoted: None,
        }
    }

    fn markdown(cx: &mut TestAppContext, reader: &Entity<Reader>) -> Option<String> {
        cx.update(|cx| {
            reader
                .read(cx)
                .markdown
                .as_ref()
                .map(std::string::ToString::to_string)
        })
    }

    #[gpui_kit::test]
    async fn the_simplified_view_converts_a_deeply_nested_body_in_the_background(cx: &mut TestAppContext) {
        let reader = cx.new(Reader::new);
        reader.update(cx, |reader, cx| {
            reader.show(message(1, deep_html("hostile")), cx);
            reader.toggle_simplified(cx);
        });
        let before = markdown(cx, &reader);
        cx.run_until_parked();
        assert_eq!(
            (before, markdown(cx, &reader).as_deref()),
            (None, Some("hostile"))
        );
    }

    #[gpui_kit::test]
    async fn switching_messages_mid_conversion_converts_the_new_one(cx: &mut TestAppContext) {
        for (name, uid) in [("another UID", 2), ("the same UID, renumbered", 1)] {
            let reader = cx.new(Reader::new);
            reader.update(cx, |reader, cx| {
                reader.show(renumbered(1, 10, "First", deep_html("first")), cx);
                reader.toggle_simplified(cx);
                reader.show(renumbered(uid, 11, "Second", deep_html("second")), cx);
            });
            cx.run_until_parked();
            assert_eq!(markdown(cx, &reader).as_deref(), Some("second"), "{name}");
        }
    }

    #[gpui_kit::test]
    async fn showing_the_quote_mid_conversion_converts_the_body_with_it(cx: &mut TestAppContext) {
        let sanitized = |html: &str| Arc::new(mail_mime::sanitize_html(html, &[]));
        let body = Body::Html {
            html: sanitized("<p>Sure.</p><blockquote type=cite>Lunch?</blockquote>"),
            unquoted: Some(sanitized("<p>Sure.</p>")),
        };
        let reader = cx.new(Reader::new);
        reader.update(cx, |reader, cx| {
            reader.show(message(1, body), cx);
            reader.toggle_simplified(cx);
            reader.toggle_quoted(cx);
        });
        cx.run_until_parked();
        assert!(
            markdown(cx, &reader).is_some_and(|markdown| markdown.contains("Lunch?")),
            "{:?}",
            markdown(cx, &reader)
        );
    }

    #[gpui_kit::test]
    async fn the_next_message_renders_without_waiting_for_the_last(cx: &mut TestAppContext) {
        let reader = cx.new(Reader::new);
        reader.update(cx, |reader, cx| {
            reader.show(newsletter(0), cx);
            reader.set_viewport(VIEWPORT, cx);
            reader.show(newsletter(1), cx);
        });
        let rendering = cx.update(|cx| reader.read(cx).render_in_flight.map(|target| target.key));
        cx.run_until_parked();
        assert_eq!(
            (rendering, shown(cx, &reader).map(|target| target.key)),
            (Some(key(2)), Some(key(2)))
        );
    }

    #[gpui_kit::test]
    async fn the_same_uid_in_another_mailbox_is_another_message(cx: &mut TestAppContext) {
        let reader = cx.new(Reader::new);
        let mut archived = message(1, Body::Fetching);
        archived.key.mailbox = MailboxId(2);
        reader.update(cx, |reader, cx| {
            reader.show(message(1, Body::text("Hello")), cx);
            reader.show(archived, cx);
        });
        assert!(cx.update(|cx| reader.read(cx).waits_for_body()));
    }

    struct Pane(Entity<Reader>);

    impl Render for Pane {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            v_flex().size_full().child(self.0.clone())
        }
    }

    #[gpui_kit::test]
    async fn a_message_under_the_uid_of_the_last_one_opens_at_the_top(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let long = |stored: u64, mailbox: u64| OpenMessage {
            message: MessageId(stored),
            key: MailKey {
                mailbox: MailboxId(mailbox),
                ..key(12)
            },
            ..message(12, Body::text("A line of the message\n".repeat(400)))
        };
        let reader = cx.new(|cx| {
            let mut reader = Reader::new(cx);
            reader.show(long(1, 1), cx);
            reader
        });
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                Default::default(),
                theme::window_size(),
            ))),
            ..Default::default()
        };
        let shown = reader.clone();
        let opening = cx.update(|cx| gpui_kit::open_window(options, cx, |_, cx| cx.new(|_| Pane(shown))));
        let (window, _) = opening.await.expect("open the reader window");
        let settle = |cx: &mut TestAppContext| {
            for _ in 0..3 {
                cx.run_until_parked();
                cx.update_window(window, |_, window, cx| window.render_frame(cx))
                    .unwrap();
            }
        };
        let top = |cx: &mut TestAppContext| {
            cx.update_window(window, |_, window, _| {
                window.find(("text-piece", 0usize)).bounds().origin.y
            })
            .unwrap()
        };
        settle(cx);
        let unscrolled = top(cx);
        cx.update_window(window, |_, window, cx| {
            let text = window.find(("plain-text", 1u64)).bounds();
            let scroll = ScrollEvent {
                position: text.center(),
                delta: ScrollDelta::Lines(point(0., -15.)),
                ..Default::default()
            };
            window.dispatch_event(scroll.to_platform_input(), cx);
        })
        .unwrap();
        settle(cx);
        let scrolled = top(cx);
        reader.update(cx, |reader, cx| reader.show(long(2, 2), cx));
        settle(cx);
        assert_eq!((scrolled < unscrolled, top(cx)), (true, unscrolled));
    }

    /// `shown` alone in a window the app's size, with the focus in the reader and the app's keys
    /// bound.
    async fn open_reading(cx: &mut TestAppContext, shown: OpenMessage) -> (AnyWindowHandle, Entity<Reader>) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::init(cx);
        });
        let reader = cx.new(|cx| {
            let mut reader = Reader::new(cx);
            reader.show(shown, cx);
            reader
        });
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                Default::default(),
                theme::window_size(),
            ))),
            ..Default::default()
        };
        let pane = reader.clone();
        let opening = cx.update(|cx| gpui_kit::open_window(options, cx, |_, cx| cx.new(|_| Pane(pane))));
        let (window, _) = opening.await.expect("open the reader window");
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            reader.focus_handle(cx).focus(window, cx);
        })
        .unwrap();
        (window, reader)
    }

    fn long_text() -> OpenMessage {
        message(1, Body::text("A line of the message\n".repeat(400)))
    }

    /// Presses `key`, then answers with the line at the top of the plain text, as its piece and
    /// how far that is scrolled, and where the last piece ends once it is laid out.
    fn text_after(
        cx: &mut TestAppContext,
        window: AnyWindowHandle,
        reader: &Entity<Reader>,
        key: &str,
    ) -> ((usize, Pixels), Option<Pixels>) {
        cx.update_window(window, |_, window, cx| {
            window.press(key, cx);
            window.render_frame(cx);
            let list = &reader.read(cx).plain_text.as_ref().unwrap().list;
            let top = list.logical_scroll_top();
            let last = list.bounds_for_item(list.item_count() - 1);
            (
                (top.item_ix, top.offset_in_item),
                last.map(|last| last.bottom().round()),
            )
        })
        .unwrap()
    }

    #[gpui_kit::test]
    async fn home_returns_a_plain_text_body_from_its_end_to_its_top(cx: &mut TestAppContext) {
        let (window, reader) = open_reading(cx, long_text()).await;
        let (end, _) = text_after(cx, window, &reader, "end");
        let (home, _) = text_after(cx, window, &reader, "home");
        let top = (0, Pixels::ZERO);
        assert_eq!((end > top, home), (true, top));
    }

    #[gpui_kit::test]
    async fn space_reads_a_plain_text_body_to_its_end_before_the_next_message(cx: &mut TestAppContext) {
        let (window, reader) = open_reading(cx, long_text()).await;
        let events = events(cx, &reader);
        let (_, end) = text_after(cx, window, &reader, "end");
        text_after(cx, window, &reader, "home");
        let mut read_to = None;
        for _ in 0..100 {
            let (_, now) = text_after(cx, window, &reader, "space");
            if !events.borrow().is_empty() {
                break;
            }
            read_to = now;
        }
        assert!(end.is_some());
        assert_eq!(
            (events.take(), read_to),
            (vec![ReaderEvent::Step { next: true }], end)
        );
    }

    pub(crate) fn settle(cx: &mut TestAppContext, window: AnyWindowHandle) {
        for _ in 0..4 {
            cx.run_until_parked();
            cx.update_window(window, |_, window, cx| window.render_frame(cx))
                .unwrap();
        }
    }

    /// Whether `key` asks for the next message, pressed without running the work in progress.
    fn leaves(
        cx: &mut TestAppContext,
        window: AnyWindowHandle,
        events: &RefCell<Vec<ReaderEvent>>,
        key: &str,
    ) -> bool {
        cx.update_window(window, |_, window, cx| {
            window.press(key, cx);
            window.render_frame(cx);
        })
        .unwrap();
        events.take().contains(&ReaderEvent::Step { next: true })
    }

    #[gpui_kit::test]
    async fn space_leaves_an_html_message_only_at_its_end_in_either_view(cx: &mut TestAppContext) {
        let long = |uid| html(uid, &"<p>A line of the message</p>".repeat(400), Vec::new());
        let (window, reader) = open_reading(cx, long(1)).await;
        let events = events(cx, &reader);
        let read = |cx: &mut TestAppContext| {
            settle(cx, window);
            ["space", "end", "space"].map(|key| leaves(cx, window, &events, key))
        };
        let original = read(cx);

        reader.update(cx, |reader, cx| {
            reader.toggle_simplified(cx);
            reader.show(long(2), cx);
        });
        let unconverted = leaves(cx, window, &events, "space");
        while cx.update(|cx| reader.read(cx).markdown.is_none()) {
            assert!(cx.executor().tick(), "the conversion never ends");
        }
        let undrawn = cx.update(|cx| reader.read(cx).simplified_height.get()) == Pixels::ZERO;
        let unparsed = leaves(cx, window, &events, "space");
        let simplified = read(cx);

        assert_eq!((unconverted, undrawn, unparsed), (false, true, false));
        assert_eq!([original, simplified], [[false, false, true]; 2]);
    }

    #[gpui_kit::test]
    async fn space_leaves_a_simplified_message_without_any_text(cx: &mut TestAppContext) {
        let (window, reader) = open_reading(cx, long_text()).await;
        let events = events(cx, &reader);
        reader.update(cx, super::Reader::toggle_simplified);
        let left = [
            (2, r#"<a href="https://example.com/"><img src="remote:0"></a>"#),
            (3, "<h1><img></h1>"),
        ]
        .map(|(uid, body)| {
            reader.update(cx, |reader, cx| reader.show(html(uid, body, Vec::new()), cx));
            settle(cx, window);
            leaves(cx, window, &events, "space")
        });
        assert_eq!(left, [true, true]);
    }

    #[gpui_kit::test]
    async fn a_long_plain_text_body_lays_out_only_the_lines_on_screen(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let log = "cron: backup finished in 4 s\n".repeat(50_000);
        let reader = cx.new(|cx| {
            let mut reader = Reader::new(cx);
            reader.show(message(9, Body::text(log)), cx);
            reader
        });
        let pieces = cx.update(|cx| reader.read(cx).plain_text.as_ref().unwrap().pieces.len());
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                Default::default(),
                theme::window_size(),
            ))),
            ..Default::default()
        };
        let opening = cx.update(|cx| gpui_kit::open_window(options, cx, |_, cx| cx.new(|_| Pane(reader))));
        let (window, _) = opening.await.expect("open the reader window");
        cx.run_until_parked();
        let laid_out = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                (
                    window.try_find(("text-piece", 0usize)).is_some(),
                    window.try_find(("text-piece", pieces - 1)).is_some(),
                )
            })
            .unwrap();
        assert_eq!((pieces > 100, laid_out), (true, (true, false)));
    }

    #[test]
    fn plain_text_is_cut_into_pieces_of_whole_lines_and_a_long_line_where_a_piece_fills_up() {
        let text = format!("short\n{}\nend", "€".repeat(2000));
        let pieces: Vec<_> = pieces(&text).into_iter().map(|piece| &text[piece]).collect();
        assert_eq!(
            pieces,
            [
                "short".to_owned(),
                "€".repeat(PIECE / 3),
                format!("{}\nend", "€".repeat(2000 - PIECE / 3))
            ]
        );
    }

    #[gpui_kit::test]
    async fn the_next_and_previous_message_of_the_thread_are_asked_for_and_none_past_its_ends(
        cx: &mut TestAppContext,
    ) {
        let mut shown = message(2, Body::text("Hello"));
        shown.thread = vec![entry(1, true), entry(2, false), entry(3, true)];
        let reader = cx.new(|cx| {
            let mut reader = Reader::new(cx);
            reader.show(shown, cx);
            reader
        });
        let opened = Rc::new(RefCell::new(Vec::new()));
        cx.update(|cx| {
            let opened = opened.clone();
            cx.subscribe(&reader, move |_, event: &ReaderEvent, _| {
                opened.borrow_mut().push(event.clone());
            })
            .detach();
        });
        reader.update(cx, |reader, cx| {
            reader.open_in_thread(true, cx);
            reader.open_in_thread(false, cx);
        });
        let mut oldest = message(1, Body::text("Hi"));
        oldest.thread = vec![entry(1, false), entry(2, false)];
        reader.update(cx, |reader, cx| {
            reader.show(oldest, cx);
            reader.open_in_thread(false, cx);
        });
        assert_eq!(
            opened.take(),
            [ReaderEvent::Open(MessageId(3)), ReaderEvent::Open(MessageId(1))]
        );
    }

    #[gpui_kit::test]
    async fn a_page_with_remote_content_is_not_shown_once_it_is_blocked(cx: &mut TestAppContext) {
        let reader = cx.new(|cx| {
            let mut reader = Reader::new(cx);
            reader.show(newsletter(0), cx);
            reader.viewport = Some(VIEWPORT);
            reader
        });
        let target = Target {
            key: key(1),
            viewport: VIEWPORT,
            remote: Remote::Allowed,
            quoted: false,
        };
        let html = SanitizedHtml {
            html: "<p>Hello</p>".to_owned(),
            ..SanitizedHtml::default()
        };
        let opened = mail_render::open(
            &html,
            &[],
            VIEWPORT.width,
            1.,
            Remote::Allowed,
            &Session::default(),
        );
        let opened = opened.map(|opened| opened.map(|(layout, document)| (1., layout, document)));
        reader.update(cx, |reader, cx| reader.rendered(target, opened, cx));
        assert_eq!(shown(cx, &reader), None);
    }

    fn reader_with_remote_image(cx: &mut TestAppContext) -> (Entity<Reader>, Arc<AtomicUsize>) {
        let (url, requests) = answering_image_server("503 Service Unavailable", &[]);
        let message = html(1, r#"<img src="remote:0" width="40" height="40">"#, vec![url]);
        let reader = cx.new(Reader::new);
        reader.update(cx, |reader, cx| {
            reader.show(message, cx);
            reader.set_viewport(VIEWPORT, cx);
        });
        cx.run_until_parked();
        (reader, requests)
    }

    #[gpui_kit::test]
    async fn loading_remote_content_renders_the_page_again_with_it(cx: &mut TestAppContext) {
        let (reader, requests) = reader_with_remote_image(cx);
        let blocked = (
            shown(cx, &reader).map(|target| target.remote),
            requests.load(Ordering::SeqCst),
        );
        reader.update(cx, super::Reader::toggle_remote_content);
        let loading = |cx: &App| matches!(reader.read(cx).remote_content_state(), RemoteState::Loading);
        assert!(cx.update(|cx| loading(cx)));
        cx.run_until_parked();
        assert!(!cx.update(|cx| loading(cx)));
        let allowed = (
            shown(cx, &reader).map(|target| target.remote),
            requests.load(Ordering::SeqCst),
        );
        assert_eq!(
            (blocked, allowed),
            ((Some(Remote::Blocked), 0), (Some(Remote::Allowed), 1))
        );
    }

    #[gpui_kit::test]
    async fn remote_content_stays_blocked_while_the_bar_is_hidden(cx: &mut TestAppContext) {
        let (reader, requests) = reader_with_remote_image(cx);
        reader.update(cx, super::Reader::toggle_simplified);
        reader.update(cx, super::Reader::toggle_remote_content);
        reader.update(cx, super::Reader::toggle_simplified);
        cx.run_until_parked();
        assert_eq!(
            (
                cx.update(|cx| reader.read(cx).remote()),
                requests.load(Ordering::SeqCst)
            ),
            (Remote::Blocked, 0)
        );
    }

    #[gpui_kit::test]
    async fn a_message_without_remote_content_ignores_the_toggle(cx: &mut TestAppContext) {
        let reader = cx.new(Reader::new);
        reader.update(cx, |reader, cx| {
            reader.show(html(1, "<p>Hello</p>", Vec::new()), cx);
            reader.toggle_remote_content(cx);
        });
        assert_eq!(cx.update(|cx| reader.read(cx).remote()), Remote::Blocked);
    }

    #[gpui_kit::test]
    async fn retry_fetches_again_what_the_image_host_could_not_send(cx: &mut TestAppContext) {
        let (reader, requests) = reader_with_remote_image(cx);
        reader.update(cx, super::Reader::toggle_remote_content);
        cx.run_until_parked();
        let failed = cx.update(|cx| matches!(reader.read(cx).remote_content_state(), RemoteState::Failed(failed) if failed.unavailable == 1));
        let first = requests.load(Ordering::SeqCst);
        reader.update(cx, super::Reader::retry_remote_content);
        let page_kept = cx.update(|cx| reader.read(cx).page.is_some());
        let retrying = cx.update(|cx| matches!(reader.read(cx).remote_content_state(), RemoteState::Loading));
        cx.run_until_parked();
        assert_eq!(
            (
                failed,
                page_kept,
                retrying,
                first,
                requests.load(Ordering::SeqCst)
            ),
            (true, true, true, 1, 2)
        );
    }

    #[gpui_kit::test]
    async fn a_failed_render_has_no_bar_so_the_toggle_is_ignored(cx: &mut TestAppContext) {
        let (reader, _) = reader_with_remote_image(cx);
        reader.update(cx, |reader, cx| {
            reader.failure = Some(mail_render::Error("boom".to_owned()));
            reader.toggle_remote_content(cx);
        });
        assert_eq!(cx.update(|cx| reader.read(cx).remote()), Remote::Blocked);
    }

    #[gpui_kit::test]
    async fn remote_content_is_blocked_again_for_the_next_message(cx: &mut TestAppContext) {
        let (reader, _) = reader_with_remote_image(cx);
        reader.update(cx, super::Reader::toggle_remote_content);
        reader.update(cx, |reader, cx| reader.show(newsletter(1), cx));
        assert_eq!(cx.update(|cx| reader.read(cx).remote()), Remote::Blocked);
    }

    #[gpui_kit::test]
    async fn resizing_lays_the_page_out_again_without_fetching_again(cx: &mut TestAppContext) {
        let (reader, requests) = reader_with_remote_image(cx);
        reader.update(cx, super::Reader::toggle_remote_content);
        cx.run_until_parked();
        reader.update(cx, |reader, cx| {
            reader.set_viewport(
                Viewport {
                    width: 400.,
                    scale: 1.,
                    zoom: 1.,
                },
                cx,
            );
        });
        cx.run_until_parked();
        assert_eq!(
            (
                shown(cx, &reader).map(|target| target.viewport.width),
                requests.load(Ordering::SeqCst)
            ),
            (Some(400.), 1)
        );
    }

    #[gpui_kit::test]
    async fn showing_another_message_cancels_the_renders_of_the_last(cx: &mut TestAppContext) {
        let reader = cx.new(Reader::new);
        let first_session = reader.update(cx, |reader, cx| {
            reader.show(newsletter(0), cx);
            reader.session.clone()
        });
        reader.update(cx, |reader, cx| {
            reader.show(newsletter(1), cx);
            reader.set_viewport(VIEWPORT, cx);
        });
        cx.run_until_parked();
        let html = SanitizedHtml {
            html: "<p>Hello</p>".to_owned(),
            ..SanitizedHtml::default()
        };
        let first_renders = mail_render::open(&html, &[], 100., 1., Remote::Blocked, &first_session);
        assert_eq!(
            (
                matches!(first_renders, Ok(None)),
                shown(cx, &reader).map(|target| target.key)
            ),
            (true, Some(key(2)))
        );
    }

    #[test]
    fn the_tiles_covering_rows_are_at_least_one_and_never_past_the_last() {
        let tile = TILE_ROWS as f32;
        assert_eq!(
            [
                tiles_covering(0.0..tile, 1., 10),
                tiles_covering(tile * 1.5..tile * 3.5, 1., 10),
                tiles_covering(tile..tile, 2., 10),
                tiles_covering(-50.0..tile * 20., 1., 10),
                tiles_covering(tile * 30.0..tile * 31., 1., 10),
            ],
            [0..1, 1..4, 2..3, 0..10, 9..10]
        );
    }

    /// Draws `window` and runs its tasks until no layout or tile paint of `reader` is under way.
    fn settle_tiles(cx: &mut TestAppContext, window: AnyWindowHandle, reader: &Entity<Reader>) {
        for _ in 0..100 {
            cx.run_until_parked();
            cx.update_window(window, |_, window, cx| window.render_frame(cx))
                .unwrap();
            if !cx.update(|cx| reader.read(cx).rendering()) {
                return;
            }
        }
        panic!("still rendering");
    }

    /// The page's scale, the tiles the viewport shows, those held and their bytes.
    fn held_tiles(cx: &mut TestAppContext, reader: &Entity<Reader>) -> (f32, Range<u32>, Vec<u32>, usize) {
        cx.update(|cx| {
            let page = reader.read(cx).page.as_ref().expect("a page");
            let bytes = page
                .tiles
                .values()
                .map(|image| {
                    let size = image.size(0);
                    size.width.0.unsigned_abs() as usize * size.height.0.unsigned_abs() as usize * 4
                })
                .sum();
            (
                page.layout.scale,
                page.visible.clone(),
                page.tiles.keys().copied().collect(),
                bytes,
            )
        })
    }

    #[gpui_kit::test]
    async fn an_html_page_follows_the_text_size(cx: &mut TestAppContext) {
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                Default::default(),
                theme::window_size(),
            ))),
            ..Default::default()
        };
        let (_directory, window, reader) = open_inbox(cx, options).await;
        let body = r#"<div style="height:400px;padding-left:40px;background:#eef"><a href="https://example.com">Hello</a></div>"#;
        reader.update(cx, |reader, cx| reader.show(html(1, body, Vec::new()), cx));
        // The page's height, then where its link stands on it and how wide it is.
        let measured = |cx: &mut TestAppContext| {
            settle_tiles(cx, window, &reader);
            let sizes = cx
                .update_window(window, |_, window, _| {
                    let page = window.find(("page", 1u64)).bounds();
                    let link = window.find(("link", 0usize)).bounds();
                    [page.size.height, link.left() - page.left(), link.size.width].map(f32::from)
                })
                .unwrap();
            (sizes, held_tiles(cx, &reader).0)
        };
        let (sizes, scale) = measured(cx);
        cx.update(|cx| {
            let settings = engine::Settings {
                text_size: engine::TextSize::Largest,
                ..engine::Settings::default()
            };
            theme::apply(&settings, cx);
            cx.refresh_windows();
        });
        let (larger, painted_at) = measured(cx);
        assert_eq!((scale, painted_at), (2., 2.5));
        assert!(
            sizes
                .iter()
                .zip(larger)
                .all(|(from, to)| (to / from - 1.25).abs() < 0.05),
            "{sizes:?} to {larger:?}"
        );
    }

    #[gpui_kit::test]
    async fn html_that_larger_text_would_cut_off_is_laid_out_at_the_usual_size(cx: &mut TestAppContext) {
        let body = r#"<div style="width:600px;height:40px;background:#eef">Hello</div>"#;
        let reader = cx.new(|cx| {
            let mut reader = Reader::new(cx);
            reader.show(html(1, body, Vec::new()), cx);
            reader
        });
        let viewport = Viewport {
            width: 640.,
            scale: 1.,
            zoom: 1.25,
        };
        reader.update(cx, |reader, cx| reader.set_viewport(viewport, cx));
        cx.run_until_parked();
        let laid_out = cx.update(|cx| {
            let page = reader.read(cx).page.as_ref();
            page.map(|page| (page.zoom, page.layout.clipped))
        });
        assert_eq!(laid_out, Some((1., false)));
    }

    #[gpui_kit::test]
    async fn a_drag_selects_the_text_under_the_pointer_at_a_larger_text_size(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::init(cx);
        });
        let (window, reader) = open_reader(cx, html(1, SELECTABLE, Vec::new())).await;
        // Drags from the start of the line to `reach` pixels into it, and copies.
        let dragged = |cx: &mut TestAppContext, reach: f32| {
            settle_tiles(cx, window, &reader);
            cx.update_window(window, |_, window, cx| {
                let page = window.find(("page", 1u64)).bounds();
                let line = page.center().y;
                let inset = 1.;
                window.drag(
                    point(page.left() + px(inset), line),
                    point(page.left() + px(reach), line),
                    cx,
                );
            })
            .unwrap();
            cx.run_until_parked();
            copy(cx, window)
        };
        let usual = dragged(cx, 80.);
        cx.update(|cx| {
            let settings = engine::Settings {
                text_size: engine::TextSize::Largest,
                ..engine::Settings::default()
            };
            theme::apply(&settings, cx);
            cx.refresh_windows();
        });
        let larger = dragged(cx, 100.);
        assert!(
            usual.as_deref().is_some_and(|text| text.starts_with("Hel")),
            "{usual:?}"
        );
        assert_eq!(larger, usual);
    }

    #[gpui_kit::test]
    async fn a_long_newsletter_holds_the_tiles_by_the_viewport_and_only_the_visible_once_idle(
        cx: &mut TestAppContext,
    ) {
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                Default::default(),
                theme::window_size(),
            ))),
            ..Default::default()
        };
        let (_directory, window, reader) = open_inbox(cx, options).await;
        let items = r#"<p style="margin:0;padding:24px;background:#eef">This week's news, a line or two about it.</p>"#
            .repeat(200);
        let newsletter = format!(r#"<div style="max-width:600px;margin:auto">{items}</div>"#);
        reader.update(cx, |reader, cx| reader.show(html(1, &newsletter, Vec::new()), cx));
        settle_tiles(cx, window, &reader);
        reader.update(cx, |reader, cx| reader.scroll_by(Pixels::from(5000.), cx));
        settle_tiles(cx, window, &reader);
        let (scale, visible, scrolled, bytes) = held_tiles(cx, &reader);
        cx.executor().advance_clock(IDLE);
        settle_tiles(cx, window, &reader);
        let (_, _, idle, _) = held_tiles(cx, &reader);
        assert_eq!(
            (
                scale,
                visible.start > 1,
                scrolled == (visible.start - 1..visible.end + 1).collect::<Vec<_>>(),
                bytes <= 16 << 20,
                idle == visible.clone().collect::<Vec<_>>()
            ),
            (2., true, true, true, true),
            "visible {visible:?}, held {scrolled:?} ({bytes} bytes), idle {idle:?}"
        );
    }

    #[gpui_kit::test]
    async fn the_first_frame_after_restoring_has_the_page(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        // Plenty of steps, so that the wait for the page isn't cut short.
        cx.executor().set_block_on_ticks(100_000..=100_000);
        let (window, reader) =
            open_reader(cx, html(1, r#"<div style="height:3000px"></div>"#, Vec::new())).await;
        reader.update(cx, |reader, cx| reader.scroll_by(Pixels::from(1000.), cx));
        settle_tiles(cx, window, &reader);
        let (_, before, ..) = held_tiles(cx, &reader);
        reader.update(cx, super::Reader::drop_tiles);
        cx.executor().advance_clock(IDLE);
        settle_tiles(cx, window, &reader);
        let (_, _, dropped, _) = held_tiles(cx, &reader);
        let restored = reader.update(cx, |reader, cx| {
            reader.restore_tiles(cx);
            let page = reader.page.as_ref().expect("a page");
            (
                page.visible.clone(),
                page.tiles.keys().copied().collect::<Vec<_>>(),
            )
        });
        assert!(before.start > 0, "{before:?}");
        assert_eq!(
            (dropped, restored),
            (Vec::new(), (before.clone(), before.collect()))
        );
    }

    #[gpui_kit::test]
    async fn a_fling_paints_only_the_tiles_it_stops_at_visible_ones_first(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (window, reader) =
            open_reader(cx, html(1, r#"<div style="height:30000px"></div>"#, Vec::new())).await;
        settle_tiles(cx, window, &reader);
        let page = |cx: &mut TestAppContext| {
            cx.update(|cx| {
                let page = reader.read(cx).page.as_ref().expect("a page");
                (
                    TILE_ROWS as f32 / page.layout.scale,
                    page.visible.clone(),
                    page.asked.clone(),
                )
            })
        };
        reader.update(cx, |reader, _| {
            reader.page.as_mut().expect("a page").asked.clear();
        });
        let (tile, ..) = page(cx);
        let mut first = None;
        for start in (55..=150).step_by(5) {
            cx.update_window(window, |_, window, cx| {
                let offset = point(Pixels::ZERO, Pixels::from(-(start as f32) * tile));
                reader.update(cx, |reader, _| reader.scroll.set_offset(offset));
                window.render_frame(cx);
            })
            .unwrap();
            first.get_or_insert(page(cx).1.start);
        }
        cx.run_until_parked();
        let (_, visible, asked) = page(cx);
        let expected: Vec<u32> = first
            .into_iter()
            .chain(visible.clone())
            .chain([visible.start - 1, visible.end])
            .collect();
        assert_eq!((visible.start > 140, asked), (true, expected));
    }

    #[gpui_kit::test]
    async fn quoted_history_is_folded_until_asked_for(cx: &mut TestAppContext) {
        let raw = b"Content-Type: text/plain; charset=utf-8\r\n\r\nSounds good.\r\n\r\nOn Mon, Bob wrote:\r\n> Lunch?\r\n";
        let reader = cx.new(Reader::new);
        reader.update(cx, |reader, cx| {
            reader.show(message(1, Body::parse(raw).body), cx);
        });
        let text = |cx: &mut TestAppContext| {
            cx.update(|cx| {
                let plain_text = reader.read(cx).plain_text.as_ref();
                plain_text.map(|plain_text| plain_text.text.to_string())
            })
        };
        let folded = text(cx);
        reader.update(cx, super::Reader::toggle_quoted);
        let shown = text(cx);
        assert_eq!(
            (
                folded.as_deref(),
                shown.is_some_and(|text| text.contains("> Lunch?"))
            ),
            (Some("Sounds good."), true)
        );
    }

    const SELECTABLE: &str = r#"<p style="margin:0;font-size:20px">Hello there world</p>"#;

    /// A reader showing `html`, with the text of its first line dragged across.
    async fn selected_page(cx: &mut TestAppContext, html: &str) -> (AnyWindowHandle, Entity<Reader>) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::init(cx);
        });
        let (window, reader) = open_reader(cx, self::html(1, html, Vec::new())).await;
        cx.update_window(window, |_, window, cx| {
            let page = window.find(("page", 1u64)).bounds();
            let (line, inset) = (page.center().y, page.size.height / 4.);
            window.drag(
                point(page.left() + inset, line),
                point(page.right() - inset, line),
                cx,
            );
        })
        .unwrap();
        cx.run_until_parked();
        (window, reader)
    }

    fn copy(cx: &mut TestAppContext, window: AnyWindowHandle) -> Option<String> {
        cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string("kept".into())));
        cx.update_window(window, |_, window, cx| window.press(crate::inbox::COPY_KEY, cx))
            .unwrap();
        cx.run_until_parked();
        cx.update(|cx| cx.read_from_clipboard())
            .and_then(|item| item.text())
    }

    #[gpui_kit::test]
    async fn dragging_across_the_page_and_copying_puts_the_text_on_the_clipboard(cx: &mut TestAppContext) {
        let (window, _) = selected_page(cx, SELECTABLE).await;
        assert_eq!(copy(cx, window).as_deref(), Some("Hello there world"));
    }

    #[gpui_kit::test]
    async fn copying_in_the_simplified_view_leaves_the_hidden_pages_selection_alone(cx: &mut TestAppContext) {
        let (window, reader) = selected_page(cx, SELECTABLE).await;
        reader.update(cx, super::Reader::toggle_simplified);
        cx.run_until_parked();
        assert_eq!(copy(cx, window).as_deref(), Some("kept"));
    }

    #[gpui_kit::test]
    async fn find_counts_the_matches_and_enter_moves_to_the_next(cx: &mut TestAppContext) {
        let (window, reader) =
            selected_page(cx, r#"<p style="margin:0">An apple.</p><p>Another Apple.</p>"#).await;
        let result = |cx: &mut TestAppContext| cx.update(|cx| reader.read(cx).find_result(cx));
        cx.update_window(window, |_, window, cx| {
            reader.update(cx, |reader, cx| reader.open_find(window, cx));
            window.render_frame(cx);
            window.input("apple", cx);
        })
        .unwrap();
        cx.run_until_parked();
        let first = result(cx);
        cx.update_window(window, |_, window, cx| window.press("enter", cx))
            .unwrap();
        cx.run_until_parked();
        assert_eq!(
            (first.as_deref(), result(cx).as_deref()),
            (Some("1 of 2"), Some("2 of 2"))
        );
    }

    #[gpui_kit::test]
    async fn dropping_a_focused_find_bar_gives_focus_back_to_the_reader(cx: &mut TestAppContext) {
        for leave in [
            (|reader, cx| reader.show(message(2, Body::text("Another")), cx))
                as fn(&mut Reader, &mut Context<Reader>),
            |reader, cx| reader.clear(Placeholder::Hint, cx),
        ] {
            let (window, reader) = selected_page(cx, "<p>An apple.</p>").await;
            let focused = cx
                .update_window(window, |_, window, cx| {
                    reader.update(cx, |reader, cx| reader.open_find(window, cx));
                    window.render_frame(cx);
                    reader.update(cx, leave);
                    window.render_frame(cx);
                    reader.focus_handle(cx).is_focused(window)
                })
                .unwrap();
            assert!(focused);
        }
    }

    fn events(cx: &mut TestAppContext, reader: &Entity<Reader>) -> Rc<RefCell<Vec<ReaderEvent>>> {
        let events = Rc::new(RefCell::new(Vec::new()));
        cx.update(|cx| {
            let events = events.clone();
            cx.subscribe(reader, move |_, event: &ReaderEvent, _| {
                events.borrow_mut().push(event.clone());
            })
            .detach();
        });
        events
    }

    #[gpui_kit::test]
    async fn always_loading_a_senders_remote_content_loads_it_here_too(cx: &mut TestAppContext) {
        let reader = cx.new(Reader::new);
        let events = events(cx, &reader);
        reader.update(cx, |reader, cx| {
            reader.show(newsletter(0), cx);
            reader.load_remote_content_from_sender(true, cx);
        });
        assert_eq!(
            (cx.update(|cx| reader.read(cx).remote()), events.take()),
            (
                Remote::Allowed,
                vec![ReaderEvent::LoadRemoteContentFrom {
                    sender: "news@example.com".into(),
                    load: true
                }]
            )
        );
    }

    #[gpui_kit::test]
    async fn a_sender_that_always_loads_opens_allowed_and_offers_to_ask_again(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (url, _) = missing_image_server();
        let mut message = html(1, r#"<img src="remote:0" width="40" height="40">"#, vec![url]);
        message.loads_remote_content = true;
        let (window, reader) = open_reader(cx, message).await;
        let buttons = cx
            .update_window(window, |_, window, _| {
                (
                    window.try_find("ask-remote-content").is_some(),
                    window.try_find("always-load-remote-content").is_some(),
                )
            })
            .unwrap();
        assert_eq!(
            (cx.update(|cx| reader.read(cx).remote()), buttons),
            (Remote::Allowed, (true, false))
        );
    }

    #[gpui_kit::test]
    async fn unsubscribing_asks_to_leave_the_list_the_message_offers(cx: &mut TestAppContext) {
        let reader = cx.new(Reader::new);
        let events = events(cx, &reader);
        let how = mail_mime::Unsubscribe::OneClick("https://lists.example.com/u/1".into());
        let mut offering = message(1, Body::text("Hello"));
        offering.unsubscribe = Some(how.clone());
        reader.update(cx, |reader, cx| {
            reader.show(message(2, Body::text("No list")), cx);
            reader.unsubscribe(cx);
            reader.show(offering, cx);
            reader.unsubscribe(cx);
        });
        assert_eq!(
            events.take(),
            [ReaderEvent::Unsubscribe {
                key: key(1),
                sender: "Example News".into(),
                how
            }]
        );
    }

    #[test]
    fn the_bar_says_what_happened_to_images_in_plain_words() {
        let none = FailedRemote::default;
        let texts = [
            FailedRemote {
                unreachable: 1,
                ..none()
            },
            FailedRemote {
                timed_out: 2,
                ..none()
            },
            FailedRemote { refused: 2, ..none() },
            FailedRemote {
                unavailable: 1,
                ..none()
            },
            FailedRemote {
                over_limit: 16,
                ..none()
            },
            FailedRemote {
                too_large: 1,
                ..none()
            },
            FailedRemote {
                timed_out: 1,
                refused: 2,
                ..none()
            },
        ]
        .map(failed_text);
        assert_eq!(
            texts,
            [
                "1 image could not be reached. Check your connection, then retry.",
                "2 images took too long to load. Retry in a moment.",
                "The image host refused 2 images.",
                "The image host couldn't send 1 image. Retry in a moment.",
                "16 images weren't loaded because this message has too many.",
                "1 image wasn't loaded because it's too large.",
                "3 images did not load: 1 took too long, 2 refused by the image host."
            ]
        );
    }
}
