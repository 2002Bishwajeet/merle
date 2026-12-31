//! The main window: accounts and their mailboxes, the message list with search, and the reader
//! or the compose pane, all read from the local store and refreshed as the sync workers change it
//! (SPEC §3.3–3.6).

use std::cmp::Reverse;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use engine::trust::AuthStatus;
use engine::{
    AccountId, Action as MailAction, Address, Answer, Attendance, BookContact, Category, DEFAULT_LIST_WIDTH,
    Density, Error, Flags, Identities, LocalDraft, MailKey, MailboxId, MailboxRole, MessageId, Messages,
    Protocol, Query, ReplyPlace, ServerHit, ServerSearch, StoreMode, ThreadId, Uid, UidValidity, Undo,
};
use gpui_kit::assets::IconName;
use gpui_kit::base::InteractiveElementExt as _;
use gpui_kit::base::actions::Confirm;
use gpui_kit::base::{HandleEdge, ResizeHandleState, TestTextExt as _, resize_handle};
use gpui_kit::component::attachment::{
    Attachment, AttachmentContent, AttachmentDescription, AttachmentGroup, AttachmentMedia, AttachmentTitle,
};
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::input::{Escape, Input, InputEvent, InputState};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::list::{List, ListEvent, ListState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::separator::Separator;
use gpui_kit::component::sidebar::{Sidebar, SidebarGroup, SidebarItem, SidebarMenu, SidebarMenuItem};
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{
    ActiveTheme as _, Collapsible, Disableable as _, Icon, IndexPath, Placement, Sizable as _,
    WindowExt as _, h_flex, v_flex,
};
use gpui_kit::{
    Anchor, AnyElement, App, AppContext as _, Axis, Bounds, Context, DispatchPhase, DragMoveEvent, ElementId,
    Entity, FocusHandle, Focusable as _, FontWeight, Hsla, InteractiveElement as _, IntoElement,
    ListAlignment, ListSizingBehavior, MouseButton, MouseDownEvent, MouseEvent, MouseMoveEvent,
    ParentElement, Pixels, Render, ScrollEvent, ScrollHandle, SharedString, StatefulInteractiveElement as _,
    Styled, Subscription, Task, TestSupportExt as _, WeakEntity, Window, WindowVisibility, actions, canvas,
    div, list, point, prelude::FluentBuilder as _, uniform_list,
};
use jiff::tz::TimeZone;
use mail_store::{
    AgentSend, DeletedTab, Departure, FormerCategory, IMPORTED, Order, Store, StoredMessage, ThreadRow,
};

use crate::account_menu::account_button;
use crate::account_page::{AccountPage, AccountPageEvent, Purpose};
use crate::account_trouble::{Fix, Trouble};
use crate::address_book::{ContactsEvent, ContactsScreen};
use crate::agents;
use crate::attachments::{self, Attachments};
use crate::bulk;
use crate::commands::{self, WINDOW_KEY_CONTEXT, When};
use crate::components::{
    Avatar, Count, DraggedIn, EmptyState, FetchBar, FetchLine, Hint, Hinted as _, MailboxRow, SyncStrip,
    TakesFiles, ToastMessage, ToolbarButton, dismiss_undo_toast, mark, on_files, status_toast, toast_text,
    undo_toast, with_message, with_offer, wordmark,
};
use crate::compose::{self, Closed, Compose, Discarded, OpenKeySettings, Sent};
use crate::compose_panel::{self, DraggedPanel, Motion, OpenDrafts, Stands, StripEvent};
use crate::format;
use crate::import_dialog;
use crate::inbox_tabs::CarriedOver;
use crate::inbox_tabs::EditTabs;
use crate::keyboard_sheet;
use crate::mail::{AccountState, BodyState, InDrafts, Mail, MailEvent, ServerPage, Status, SyncProgress};
use crate::meeting::Card;
use crate::memory;
use crate::onboarding::{Onboarding, OnboardingEvent};
use crate::openpgp::Protection;
use crate::palette::{self, Entry, Run};
use crate::photo_dialog;
use crate::photo_question;
use crate::print;
use crate::quiet::{NoMatch, Quiet, QuietPage};
use crate::reader::{
    self, AcceptInvitation, AlwaysLoadRemoteContent, Body, DeclineInvitation, FindInMessage,
    LoadAllRemoteContent, MaybeInvitation, NextInThread, OpenInCalendar, OpenMessage, Parsed, Placeholder,
    PreviousInThread, Printable, Reader, ReaderEvent, RetryRemoteContent, ThreadEntry, ToggleQuoted,
    ToggleRemoteContent, ToggleSimplified, Unsubscribe,
};
use crate::reasons::said;
use crate::settings::{self, Area, CloseSettings, SettingsEvent, SettingsScreen, category_name};
use crate::tab_editor::{TabEditor, TabEditorEvent};
use crate::texts::in_english;
use crate::theme::{self, StyledText as _, TextRole};
use crate::thread_list::{self, DraftState, Dragged, Empty, RowButton, Rows, ThreadList};
use crate::unsubscribe;

#[cfg(test)]
pub(crate) use crate::keys::COPY as COPY_KEY;

actions!(
    inbox,
    [
        /// Moves the selected thread to the account's Archive mailbox.
        Archive,
        /// Moves the selected thread to the account's Trash mailbox, or deletes it for good there.
        Delete,
        /// Deletes everything in Trash for good.
        EmptyTrash,
        /// Marks the selected thread as junk and moves it to the Junk mailbox.
        Junk,
        /// Marks the selected thread as not junk, and moves it from Junk to the Inbox.
        NotJunk,
        ToggleFlag,
        ToggleRead,
        /// Marks or unmarks the selected thread, to act on several at once.
        ToggleCheck,
        /// Marks every thread listed.
        SelectAll,
        /// Picks the mailbox to move the marked threads, or the selected one, to.
        MoveTo,
        /// Marks every message of the shown mailbox as read.
        MarkAllRead,
        NewFolder,
        RenameFolder,
        DeleteFolder,
        FocusSearch,
        /// Looks for new mail in every mailbox of every account now.
        CheckForMail,
        /// Turns the notifications of new mail off, or back on.
        ToggleDoNotDisturb,
        /// Pauses the notifications of new mail until tomorrow morning.
        PauseUntilTomorrow,
        /// Ends the pause of the notifications.
        ResumeNotifications,
        /// Asks each account's server for more messages matching the search, 25 at a time.
        SearchOnServer,
        OpenPalette,
        /// Opens the sheet that lists the keys.
        ShowKeyboard,
        AddAccount,
        /// Brings in the mail another app keeps in files.
        ImportMail,
        FocusMessageList,
        /// Goes round the list, the reader and the message being written.
        FocusNextPane,
        NewMessage,
        /// Takes the panel of a new message to the other bottom corner, where it opens from now on.
        MoveCompose,
        Reply,
        ReplyAll,
        Forward,
        /// Opens the draft shown in Drafts for editing.
        EditDraft,
        /// Prints the message shown.
        PrintMessage,
        /// Prints every message of the thread shown, oldest first.
        PrintConversation,
        /// Saves the message shown as a PDF.
        SavePdf,
        OpenSettings,
        /// Opens the address book in the place of the mail.
        OpenContacts,
        /// Takes back the last archive, delete, flag or read change, or the send still in its
        /// undo-send window.
        UndoLast,
        /// Hides the selected thread, or the marked ones, until a time you pick, when they come
        /// back unread.
        Snooze,
        /// Brings the selected snoozed thread, or the marked ones, back now.
        Unsnooze,
        ShowSnoozed,
        ShowScheduled,
        /// Sends the email an agent asks to send, as shown in its approval card.
        ApproveAgentSend,
        /// Drops the email an agent asks to send, and tells the agent.
        RejectAgentSend
    ]
);

pub(crate) const LIST_KEY_CONTEXT: &str = "MessageList";
/// The undo-send windows the palette offers, in seconds: 5 to 30, never off (docs/prior-art/flectar.md §2.3).
const UNDO_SEND_CHOICES: [u32; 6] = [5, 10, 15, 20, 25, 30];
const SEARCH_RESULTS: usize = 200;
const MARK_READ_AFTER: Duration = Duration::from_millis(500);

pub(crate) fn init(cx: &mut App) {
    // Before any binding: Esc ends a drag and does nothing else, whatever has the focus.
    cx.intercept_keystrokes(|event, window, cx| {
        if event.keystroke.key == "escape" && cx.stop_active_drag(window) {
            cx.stop_propagation();
        }
    })
    .detach();
}

/// What the dialog asking for a folder name shows, and the names of `account`'s other folders it
/// can't take.
struct FolderPrompt {
    title: SharedString,
    ok: SharedString,
    initial: String,
    account: AccountId,
    /// The path a folder of this name goes under, up to and with the last separator.
    parent: String,
    taken: Vec<String>,
}

/// A thread to act on, with the account and messages it has in its mailbox.
type Target = (ThreadRow, AccountId, Messages);

/// What the list shows while there is no search: one mailbox, or every account's mailbox of a
/// role listed together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Place {
    Mailbox(MailboxId),
    Unified(MailboxRole),
}

impl Place {
    fn lists(self, mailbox: &MailboxEntry) -> bool {
        match self {
            Place::Mailbox(id) => mailbox.id == id,
            Place::Unified(role) => mailbox.role == Some(role),
        }
    }
}

/// The roles whose mailboxes the sidebar lists together across accounts, in its order.
const UNIFIED: [MailboxRole; 3] = [MailboxRole::Inbox, MailboxRole::Sent, MailboxRole::Drafts];

/// What a mailbox's sidebar row counts (docs/DESIGN.md, "Counts"): the unread mail of an Inbox
/// and of the user's folders, every draft, and nothing in the mailboxes mail is only kept in.
fn sidebar_count(role: Option<MailboxRole>, unread: usize, total: usize) -> Count {
    match role {
        None | Some(MailboxRole::Inbox) => Count::Unread(unread),
        Some(MailboxRole::Drafts) => Count::Total(total),
        Some(MailboxRole::Sent | MailboxRole::Archive | MailboxRole::Trash | MailboxRole::Junk) => {
            Count::None
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Listing {
    Nothing,
    /// With the category shown of an Inbox whose mail has several.
    Place(Place, Option<Category>),
    Search(String),
    Snoozed,
    Scheduled,
    LocalDrafts,
}

/// A list of every account's mail kept here rather than in a mailbox (#23).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LocalView {
    Snoozed,
    Scheduled,
    /// The drafts of the accounts with no Drafts mailbox to list them in.
    Drafts,
}

impl LocalView {
    /// What its row's id names it by, in every language.
    fn key(self) -> &'static str {
        match self {
            LocalView::Snoozed => "Snoozed",
            LocalView::Scheduled => "Scheduled",
            LocalView::Drafts => "Local drafts",
        }
    }

    fn label(self) -> SharedString {
        match self {
            LocalView::Snoozed => text!("sidebar.snoozed"),
            LocalView::Scheduled => text!("sidebar.scheduled"),
            LocalView::Drafts => text!("sidebar.local_drafts"),
        }
    }

    fn icon(self) -> IconName {
        match self {
            LocalView::Snoozed => IconName::AlarmClock,
            LocalView::Scheduled => IconName::CalendarClock,
            LocalView::Drafts => role_icon(Some(MailboxRole::Drafts)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct MailboxEntry {
    account: AccountId,
    id: MailboxId,
    name: String,
    role: Option<MailboxRole>,
    spare_role: Option<MailboxRole>,
    delimiter: Option<char>,
    uid_validity: Option<UidValidity>,
    /// How much of it is here while sync has older messages of it to fetch ([`Mail::history`]).
    history: Option<SyncProgress>,
    unread: usize,
    /// Every message it holds and every draft kept only here, counted for Drafts alone.
    total: usize,
}

impl MailboxEntry {
    /// What it holds, as [`engine::Mailbox::purpose`] says; `role` is where mail is filed.
    fn purpose(&self) -> Option<MailboxRole> {
        self.role.or(self.spare_role)
    }

    /// The role's name, whatever the server calls the mailbox ("Sent Items" is "Sent").
    fn label(&self) -> String {
        self.role
            .map_or_else(|| self.name.clone(), |role| role_name(role).into())
    }

    /// What its row's id names it by, in every language.
    fn key(&self) -> &str {
        match self.role {
            Some(role) => role_key(role),
            None => &self.name,
        }
    }

    fn icon(&self) -> IconName {
        role_icon(self.role)
    }

    /// Whether the user can go to it: the Archive, Junk and Trash of imported mail only once they hold some.
    fn is_listed(&self) -> bool {
        self.account != IMPORTED || self.role.is_none() || self.total > 0
    }

    /// Its [`MailboxEntry::history`], once the server said how much it holds.
    fn history_count(&self) -> Option<&SyncProgress> {
        self.history.as_ref().filter(|history| history.total > 0)
    }

    fn order(&self) -> (usize, String) {
        let rank = match self.role {
            Some(MailboxRole::Inbox) => 0,
            Some(MailboxRole::Sent) => 1,
            Some(MailboxRole::Drafts) => 2,
            Some(MailboxRole::Archive) => 3,
            Some(MailboxRole::Junk) => 4,
            Some(MailboxRole::Trash) => 5,
            None => 6,
        };
        (rank, self.name.to_lowercase())
    }
}

/// "Search on server" for the search typed: what the servers found so far, and each account's
/// search to go on with.
struct ServerResults {
    text: String,
    /// Out of here while a page of them is fetched.
    searches: Vec<(AccountId, ServerSearch)>,
    hits: Vec<ServerHit>,
    /// No server could be reached the last time.
    offline: bool,
    fetching: Option<Task<()>>,
}

/// What [`UndoLast`] takes back.
enum Undoable {
    /// One gesture's changes, a batch for each account and mailbox.
    Change(Vec<Undo>),
    /// What the rules did to a folder.
    Rules(Vec<Undo>),
    /// The draft waiting out its undo-send window.
    Send(u64),
    /// The draft scheduled to be sent later.
    Scheduled(u64),
    /// The answer to the invitation a message holds, by its account and draft, waiting out its undo-send window.
    Answer(AccountId, u64, MessageId),
    /// Threads just snoozed, by account and mailbox.
    Snooze(Vec<(AccountId, MailboxId, ThreadId)>),
    Filed(FiledUnder),
    Tab(DeletedTab),
}

/// Mail just moved to a category.
#[derive(Clone)]
struct FiledUnder {
    category: Category,
    /// Where it was, by account.
    from: Vec<(AccountId, Vec<FormerCategory>)>,
    /// The sender whose mail always goes there now, and where the user had it go before.
    always: Option<(String, Option<Category>)>,
}

/// The tab editor in the reader's place.
struct EditingTabs {
    editor: Entity<TabEditor>,
    /// The message to go back to, and whether it covered the list.
    before: Option<MessageId>,
    reading: bool,
    _events: Subscription,
}

/// The main window: mailboxes, the message list and the selected message.
pub struct Inbox {
    mail: Entity<Mail>,
    mailboxes: Vec<MailboxEntry>,
    local_drafts: usize,
    current: Option<Place>,
    /// The tab chosen over an Inbox's list.
    pub(crate) category: Category,
    /// The focus of the tab shown, whichever it is.
    pub(crate) tabs_focus: FocusHandle,
    pub(crate) carried: CarriedOver,
    /// Shown instead of the current mailbox.
    local: Option<LocalView>,
    pub(crate) listing: Listing,
    /// No message matched every word of the search, so it lists those with any of them.
    any_word: bool,
    /// The last letter of the folder shown left while it was shown.
    emptied: bool,
    /// The account whose Retry was pressed and what was wrong with it, until its sync gets somewhere
    /// or gives up.
    retrying: Option<(AccountId, Status)>,
    list: Entity<ListState<ThreadList>>,
    reader: Entity<Reader>,
    search: Entity<InputState>,
    server: Option<ServerResults>,
    /// The page that adds or changes an account, on the sheet in place of the mail or the
    /// settings it was opened from.
    setup: Option<(Entity<AccountPage>, Subscription)>,
    /// The account just added, whose Inbox shows as soon as the server lists it.
    awaited_inbox: Option<AccountId>,
    /// The first launch, shown while the profile has no account and after the first is added,
    /// until Open inbox.
    onboarding: Option<Entity<Onboarding>>,
    /// Shown instead of the mail until closed.
    settings: Option<Entity<SettingsScreen>>,
    /// The address book, in the place of the list and the reader until closed.
    contacts: Option<Entity<ContactsScreen>>,
    tab_editor: Option<EditingTabs>,
    zone: TimeZone,
    parsing: Option<((MailKey, MessageId), Task<()>)>,
    /// Homebase being asked for a key that a message needs.
    getting_key: Option<Task<()>>,
    /// The message of the selected thread the reader shows. It stays there when newer mail joins
    /// the thread, until the user opens another or asks for the thread again.
    opened: Option<MessageId>,
    marking_read: Option<Task<()>>,
    /// The user moved mail away, so the message the next refresh shows in its place is read.
    moved_on: bool,
    /// Whether any row was marked when the list last changed.
    marked: bool,
    /// The message being written: an answer in the sheet, under its original, and a new message in
    /// the panel over the window or in the sheet.
    compose: Option<Entity<Compose>>,
    /// The new messages that are open: the one in front, and those only its strip names.
    pub(crate) open_drafts: OpenDrafts,
    /// On the strip of the drafts folded away, and on its first draft.
    pub(crate) folded_focus: FocusHandle,
    pub(crate) first_folded: FocusHandle,
    /// The reader had the focus after the list last did.
    read_last: bool,
    /// Where the panel stands, as of the last render.
    pub(crate) panel_place: Option<Bounds<Pixels>>,
    pub(crate) panel_dragged: DraggedPanel,
    /// The panel was opened with the pointer, so it rises into place.
    pub(crate) panel_rises: bool,
    /// The panel on its way out, folded with the pointer.
    sinking: Option<Sinking>,
    /// How far the agent-send card is scrolled: Approve waits for the end of the text.
    agent_scroll: ScrollHandle,
    /// The send `agent_scroll` belongs to, so a different card starts at the top, unseen.
    agent_scroll_for: Option<u64>,
    /// A new message's panel has lain over the card since it was last taken back to its top.
    agent_card_covered: bool,
    compose_events: Vec<Subscription>,
    /// The reply last seen under its message, which goes to the strip once another is shown there.
    reply_under: Option<u64>,
    /// Keeping the draft in front, or reading the one to come, before another takes its place.
    leaving: Option<Task<()>>,
    /// The read of the draft beside the one just closed. The panel's place is held for it.
    coming: Option<Task<()>>,
    /// Reading the message to answer before the compose pane opens.
    opening: Option<Task<()>>,
    /// Making the pages of what is printed.
    printing: Option<Task<()>>,
    last_undo: Option<Undoable>,
    /// Ends the undo-send window of the last send.
    send_window: Option<Task<()>>,
    /// The HTML email an agent asks to send, for the approval card.
    agent_preview: Option<AgentPreview>,
    /// Ends the drawing of a row collapsing out of the list.
    collapse: Option<Task<()>>,
    /// Below the one-pane width, the reader is open over the list.
    reading: bool,
    /// The window is narrower than one pane's width, as of the last render.
    pub(crate) one_pane: bool,
    /// The list column's width in pixels as saved while its edge is dragged, until
    /// the drop saves it.
    dragging_list: Option<u32>,
    account_button: FocusHandle,
    /// Files another app's drag holds over the window, to import the mail in them.
    dragged_in: DraggedIn,
    /// Gives back what the window draws with, while it is hidden.
    hidden: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

/// A panel folded with the pointer, while it sinks away.
struct Sinking {
    panel: Entity<Compose>,
    place: Bounds<Pixels>,
    _gone: Task<()>,
}

/// The HTML email of the send that waits for approval, laid out by a reader of its own as the
/// reader lays out received mail.
struct AgentPreview {
    send: u64,
    /// Those it was built with: a signature changed since is in what goes out.
    identities: Identities,
    reader: Entity<Reader>,
    /// Its plain-text part is shown instead.
    plain_text: bool,
    _building: Task<()>,
    /// Draws the card again as the reader renders and scrolls: Approve waits for it.
    _drawing: Subscription,
}

impl AgentPreview {
    /// The note for HTML on screen that no scrolling shows whole: it is approved from its plain
    /// text.
    fn cut_off(&self, cx: &App) -> Option<SharedString> {
        let reader = self.reader.read(cx);
        if self.plain_text {
            None
        } else if reader.truncates() {
            Some(text!("approve.truncated"))
        } else {
            reader.clips().then(|| text!("approve.clipped"))
        }
    }
}

/// What dragging the list column's edge carries.
#[derive(Clone)]
struct ResizeList;

impl Render for ResizeList {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        gpui_kit::Empty
    }
}

impl Inbox {
    pub fn new(mail: Entity<Mail>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let inbox = cx.weak_entity();
        let row_menu = move |rows: Vec<ThreadRow>, menu, cx: &mut App| match inbox.upgrade() {
            Some(inbox) => Self::fill_row_menu(&inbox, &rows, menu, cx),
            None => menu,
        };
        let inbox = cx.weak_entity();
        let row_buttons = move |row: &ThreadRow, cx: &App| {
            inbox
                .upgrade()
                .map_or_default(|inbox| inbox.read(cx).row_buttons(row))
        };
        let inbox = cx.weak_entity();
        let on_row_button = move |button, row, window: &mut Window, cx: &mut App| {
            inbox
                .update(cx, |inbox, cx| inbox.on_row_button(button, row, window, cx))
                .ok();
        };
        let list = ThreadList::new(mail.clone(), row_menu, row_buttons, on_row_button);
        let list = cx.new(|cx| ListState::new(list, window, cx));
        list.update(cx, |list, cx| {
            list.delegate_mut().focus = Some(list.focus_handle(cx));
        });
        let (downloads, photos, kept) = (mail.downgrade(), mail.downgrade(), mail.downgrade());
        let reader = cx.new(|cx| {
            let mut reader = Reader::new(cx);
            reader.set_downloader(Rc::new(move |download, cx| {
                downloads
                    .update(cx, |mail, cx| mail.download(download, cx))
                    .unwrap_or_else(|error| Task::ready(Err(error.to_string())))
            }));
            reader.set_photos(Rc::new(move |message, address, cx| {
                photos
                    .update(cx, |mail, cx| mail.sender_photo(message, address, cx))
                    .ok()
                    .flatten()
            }));
            reader.set_address_book(Rc::new(move |address, cx| {
                kept.upgrade()
                    .is_some_and(|mail| mail.read(cx).in_address_book(address))
            }));
            reader
        });
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(text!("search.placeholder")));
        let used = mail.downgrade();
        let typed = cx.intercept_keystrokes(move |_, _, cx| {
            used.update(cx, Mail::window_used).ok();
        });
        mail.update(cx, Mail::window_used);
        let subscriptions = vec![
            typed,
            cx.subscribe_in(&mail, window, Self::on_mail_event),
            cx.observe(&mail, |inbox, _, cx| inbox.follow_sync(cx)),
            cx.subscribe_in(&list, window, Self::on_list_event),
            cx.subscribe_in(&search, window, Self::on_search_event),
            cx.subscribe_in(&reader, window, Self::on_reader_event),
            cx.observe_in(&reader, window, |inbox, _, window, cx| {
                inbox.follow_reply(window, cx);
            }),
            cx.observe_in(&list, window, |inbox, _, window, cx| {
                inbox.follow_marks(window, cx);
                cx.notify();
            }),
            cx.on_focus_in(&list.focus_handle(cx), window, |inbox, _, _| {
                inbox.read_last = false;
            }),
            cx.on_focus_in(&reader.focus_handle(cx), window, |inbox, _, _| {
                inbox.read_last = true;
            }),
            cx.on_release(|inbox, cx| {
                inbox.note_front(cx);
                cx.set_global(std::mem::take(&mut inbox.open_drafts));
            }),
            theme::follow_system_appearance(window, cx),
            crate::settings::on_change(window, cx, |inbox: &mut Self, window, cx| {
                inbox.search.update(cx, |search, cx| {
                    search.set_placeholder(text!("search.placeholder"), window, cx);
                });
            }),
            cx.observe_window_visibility(window, Self::on_visibility),
            cx.observe_window_activation(window, |inbox, window, cx| {
                if window.is_window_active() {
                    // So a send that waits for approval is there when the user looks.
                    inbox.mail.read(cx).look_for_agents();
                    let now = SystemTime::now();
                    inbox
                        .mail
                        .update(cx, |mail, cx| mail.refresh_google_photos(now, cx));
                }
            }),
        ];
        mail.read(cx).look_for_agents();
        let mut inbox = Self {
            mail,
            mailboxes: Vec::new(),
            local_drafts: 0,
            current: None,
            category: Category::default(),
            tabs_focus: cx.focus_handle().tab_stop(true),
            carried: CarriedOver::default(),
            local: None,
            listing: Listing::Nothing,
            any_word: false,
            emptied: false,
            retrying: None,
            list,
            reader,
            search,
            server: None,
            setup: None,
            awaited_inbox: None,
            tab_editor: None,
            onboarding: None,
            settings: None,
            contacts: None,
            zone: TimeZone::system(),
            parsing: None,
            getting_key: None,
            opened: None,
            marking_read: None,
            moved_on: false,
            marked: false,
            compose: None,
            open_drafts: std::mem::take(cx.default_global()),
            folded_focus: cx.focus_handle(),
            first_folded: cx.focus_handle(),
            read_last: false,
            panel_rises: false,
            sinking: None,
            panel_place: None,
            panel_dragged: DraggedPanel::default(),
            agent_scroll: ScrollHandle::new(),
            agent_scroll_for: None,
            agent_card_covered: false,
            compose_events: Vec::new(),
            reply_under: None,
            leaving: None,
            coming: None,
            opening: None,
            printing: None,
            last_undo: None,
            send_window: None,
            agent_preview: None,
            collapse: None,
            reading: false,
            one_pane: false,
            dragging_list: None,
            account_button: cx.focus_handle(),
            dragged_in: None,
            hidden: None,
            _subscriptions: subscriptions,
        };
        inbox.reload(window, cx);
        inbox.drop_gone_drafts(window, cx);
        inbox.preview_agent_send(cx);
        if inbox.onboarding.is_none() {
            inbox.list.update(cx, |list, cx| list.focus(window, cx));
        }
        inbox.offer_sender_photos(window, cx);
        inbox
    }

    /// Gives back what the window draws with once it has been minimised for [`memory::MINIMISED`] and
    /// the mail is at rest. Shown again before that, it keeps everything.
    fn on_visibility(&mut self, visibility: WindowVisibility, window: &mut Window, cx: &mut Context<Self>) {
        if visibility.is_visible() {
            self.hidden = None;
            self.reader.update(cx, Reader::restore_tiles);
            return;
        }
        self.hidden = Some(cx.spawn_in(window, async move |this, cx| {
            let mut wait = memory::MINIMISED;
            loop {
                cx.background_executor().timer(wait).await;
                match this.update_in(cx, Self::give_drawing_back) {
                    Ok(Some(longer)) => wait = longer,
                    _ => break,
                }
            }
        }));
    }

    /// Gives back what the window draws with if it is minimised and the mail at rest, or else says when
    /// to ask again.
    fn give_drawing_back(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Duration> {
        if !memory::minimised(window) {
            return Some(memory::REST);
        }
        if !self.mail.read(cx).at_rest() {
            return Some(memory::QUIET);
        }
        self.list.update(cx, |list, _| list.delegate_mut().drop_pages());
        self.reader.update(cx, Reader::drop_tiles);
        memory::give_graphics_back();
        window.refresh();
        self.mail.update(cx, Mail::give_memory_back_soon);
        None
    }

    pub fn mail(&self) -> &Entity<Mail> {
        &self.mail
    }

    pub fn reader(&self) -> &Entity<Reader> {
        &self.reader
    }

    /// The page that adds or changes an account, while it is open.
    pub fn setup(&self) -> Option<&Entity<AccountPage>> {
        self.setup.as_ref().map(|(page, _)| page)
    }

    pub fn onboarding(&self) -> Option<&Entity<Onboarding>> {
        self.onboarding.as_ref()
    }

    pub fn compose(&self) -> Option<&Entity<Compose>> {
        self.compose.as_ref()
    }

    /// Row of the selected message, if any.
    pub fn selected_row(&self, cx: &App) -> Option<usize> {
        self.list.read(cx).delegate().cursor()
    }

    /// Whether a row that just left the list is still collapsing out of it.
    pub fn row_collapsing(&self, cx: &App) -> bool {
        self.list.read(cx).delegate().is_collapsing()
    }

    /// How far the list is scrolled, for tests of a list that is hidden and shown again.
    pub fn list_scroll_offset(&self, cx: &App) -> Pixels {
        self.list.read(cx).scroll_handle().base_handle().offset().y
    }

    /// The newest message of the thread at `row`, for the driver to drag.
    pub fn message_at_row(&self, row: usize, cx: &mut App) -> Option<MessageId> {
        self.list.update(cx, |list, cx| {
            list.delegate_mut().row(row, cx).map(|row| row.message)
        })
    }

    /// Rows in the list.
    pub fn row_count(&self, cx: &App) -> usize {
        self.list.read(cx).delegate().len()
    }

    /// Whether nothing is loading or about to change: no sync, download or server search under
    /// way, no account being checked, the shown message parsed and rendered, and not waiting to
    /// mark it read.
    pub fn settled(&self, cx: &App) -> bool {
        !self.mail.read(cx).busy()
            && !self
                .server
                .as_ref()
                .is_some_and(|server| server.fetching.is_some())
            && self.parsing.is_none()
            && self.marking_read.is_none()
            && self.opening.is_none()
            && self.printing.is_none()
            && !self.reader.read(cx).rendering()
            && self.agent_card_settled(cx)
            && self.getting_key.is_none()
            && self.setup().is_none_or(|page| page.read(cx).settled(cx))
            && self
                .onboarding
                .as_ref()
                .is_none_or(|onboarding| onboarding.read(cx).settled(cx))
            && !self
                .settings
                .as_ref()
                .is_some_and(|settings| settings.read(cx).checking(cx))
            && self.tab_editor().is_none_or(|editor| editor.read(cx).settled())
    }

    #[cfg(test)]
    pub(crate) fn contacts(&self) -> Option<&Entity<ContactsScreen>> {
        self.contacts.as_ref()
    }

    pub fn settings(&self) -> Option<&Entity<SettingsScreen>> {
        self.settings.as_ref()
    }

    /// The mailbox the list shows, unless it shows search results or several mailboxes.
    pub fn current_mailbox(&self) -> Option<MailboxId> {
        match self.current? {
            Place::Mailbox(mailbox) => Some(mailbox),
            Place::Unified(_) => None,
        }
    }

    /// The mailboxes `place` lists.
    pub(crate) fn listed_mailboxes(&self, place: Place) -> Vec<MailboxId> {
        self.mailboxes
            .iter()
            .filter(|mailbox| place.lists(mailbox))
            .map(|mailbox| mailbox.id)
            .collect()
    }

    pub(crate) fn is_inbox(&self, mailbox: MailboxId) -> bool {
        self.account_of(mailbox)
            .is_some_and(|mailbox| mailbox.role == Some(MailboxRole::Inbox))
    }

    fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.mail.read(cx).accounts().is_empty() {
            let left_without_account = self
                .onboarding
                .as_ref()
                .is_some_and(|onboarding| onboarding.read(cx).has_account());
            if self.onboarding.is_none() || left_without_account {
                self.open_onboarding(window, cx);
                self.focus_main(window, cx);
            }
            return;
        }
        if self
            .onboarding
            .as_ref()
            .is_some_and(|onboarding| onboarding.read(cx).idle(cx))
        {
            self.onboarding = None;
            self.list.update(cx, |list, cx| list.focus(window, cx));
            self.offer_sender_photos(window, cx);
        }
        self.mailboxes = self.mail.update(cx, |mail, _| mailboxes(mail));
        let mail = self.mail.read(cx);
        self.local_drafts = self
            .accounts_without_drafts_mailbox(mail)
            .map(|account| mail.store().count_drafts_kept_here(account).unwrap_or_default())
            .sum();
        self.end_retry(cx);
        let arrived = self.awaited_inbox.filter(|_| self.shows_mail());
        if let Some(inbox) = arrived.and_then(|account| self.inbox_of(account)) {
            let writing = self
                .compose
                .as_ref()
                .is_some_and(|open| open.focus_handle(cx).contains_focused(window, cx));
            if writing {
                self.current = Some(inbox);
                self.reading = false;
                self.category = Category::default();
                self.list_local(None, window, cx);
            } else {
                self.select(inbox, window, cx);
            }
        }
        let several = self.mail.read(cx).accounts().len() > 1;
        let current_exists = self.current.is_some_and(|current| {
            (several || matches!(current, Place::Mailbox(_)))
                && self.mailboxes.iter().any(|mailbox| current.lists(mailbox))
        });
        if !current_exists {
            self.current = self
                .mailboxes
                .iter()
                .find(|mailbox| mailbox.role == Some(MailboxRole::Inbox))
                .or(self.mailboxes.iter().find(|mailbox| mailbox.account != IMPORTED))
                .map(|mailbox| Place::Mailbox(mailbox.id));
        }
        self.refresh(window, cx);
    }

    /// Shows how far sync is at once, ahead of the reload that lists what it stored: whether a
    /// retry still runs, and what a list without rows says.
    fn follow_sync(&mut self, cx: &mut Context<Self>) {
        self.end_retry(cx);
        if self.row_count(cx) > 0 {
            return;
        }
        // Mail stored but not listed yet is no empty folder: the reload settles it.
        if let Listing::Place(place, _) = self.listing
            && self
                .mailboxes
                .iter()
                .any(|mailbox| place.lists(mailbox) && self.holds_mail(mailbox, cx))
        {
            return;
        }
        let empty = self.empty(&self.listing, cx);
        if self.list.read(cx).delegate().empty != empty {
            self.list.update(cx, |list, cx| {
                list.delegate_mut().empty = empty;
                cx.notify();
            });
        }
    }

    fn holds_mail(&self, mailbox: &MailboxEntry, cx: &App) -> bool {
        let count = self.mail.read(cx).store().message_count(mailbox.id);
        count.is_ok_and(|count| count > 0)
    }

    /// Forgets the retry the user asked for once its account got through or failed again.
    fn end_retry(&mut self, cx: &App) {
        self.retrying = self.retrying.take().filter(|(account, _)| {
            let mut accounts = self.mail.read(cx).accounts().iter();
            accounts.any(|state| {
                state.account.id == *account && state.status == Status::Syncing && state.progress.is_none()
            })
        });
    }

    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.search.read(cx).value().trim().to_owned();
        let query = Query::parse(&text);
        if self.server.as_ref().is_some_and(|server| server.text != text) {
            self.server = None;
        }
        let listing = match (self.local, self.current) {
            _ if !query.is_empty() => Listing::Search(text),
            (Some(LocalView::Snoozed), _) => Listing::Snoozed,
            (Some(LocalView::Scheduled), _) => Listing::Scheduled,
            (Some(LocalView::Drafts), _) => Listing::LocalDrafts,
            (None, Some(place)) => Listing::Place(place, self.shown_category(place, cx)),
            (None, None) => Listing::Nothing,
        };
        let viewing = match listing {
            Listing::Place(place, _) => self.listed_mailboxes(place),
            _ => Vec::new(),
        };
        let unchanged = self.listing == listing;
        let new_search = !unchanged && matches!(listing, Listing::Search(_));
        let store = self.mail.read(cx).store();
        let mut any_word = false;
        let mut days = Vec::new();
        let rows = match listing {
            Listing::Search(_) => {
                let mut found = store
                    .search(&query, Order::Relevance, SEARCH_RESULTS)
                    .unwrap_or_default();
                let any_word_ended = self.any_word && !found.any_word;
                any_word = found.any_word;
                if let Some(server) = &self.server
                    && let Err(error) = store.widen(&query, &mut found, server.hits.clone())
                {
                    log::warn!("the server's results weren't added: {error}");
                }
                let mut rows = found.messages.into_iter().map(thread_list::found).collect();
                if unchanged && !any_word_ended {
                    let list = self.list.read(cx);
                    if let Some(at) = list.delegate().cursor()
                        && let Some(selected) = list.delegate().found_rows().get(at)
                    {
                        keep_selected(store, &mut rows, selected, at);
                    }
                }
                Rows::Found(rows, found.server)
            }
            Listing::Place(place, category) => {
                let threads = match category {
                    None => store.dated_threads_in(&viewing),
                    Some(category) => {
                        let filed = self.mail.read(cx).settings().categories.listed_in(category);
                        store.threads_filed(&viewing, &filed)
                    }
                };
                let threads = threads.unwrap_or_default();
                if self.role_of(&listing) == Some(MailboxRole::Drafts) {
                    let rows = thread_list::draft_rows(threads, self.drafts_kept_here(place, store));
                    days = thread_list::days(rows.iter().map(|&(_, date)| date), &self.zone);
                    Rows::Drafts(rows.into_iter().map(|(row, _)| row).collect())
                } else {
                    days = thread_list::days(threads.iter().map(|&(_, date)| date), &self.zone);
                    Rows::Threads(threads.into_iter().map(|(thread, _)| thread).collect())
                }
            }
            Listing::LocalDrafts => {
                let kept = self
                    .accounts_without_drafts_mailbox(self.mail.read(cx))
                    .flat_map(|account| store.drafts_kept_here(account).unwrap_or_default())
                    .collect();
                let rows = thread_list::draft_rows(Vec::new(), kept);
                days = thread_list::days(rows.iter().map(|&(_, date)| date), &self.zone);
                Rows::Drafts(rows.into_iter().map(|(row, _)| row).collect())
            }
            Listing::Snoozed => Rows::Snoozed(store.snoozed().unwrap_or_default()),
            Listing::Scheduled => Rows::Scheduled(store.scheduled_drafts().unwrap_or_default()),
            Listing::Nothing => Rows::Nothing,
        };
        let empty = self.empty(&listing, cx);
        let outgoing = matches!(
            self.role_of(&listing),
            Some(MailboxRole::Sent | MailboxRole::Drafts)
        );
        let held_mail = self.row_count(cx) > 0;
        crate::desktop::set_viewing(viewing, cx);
        self.any_word = any_word;
        self.listing = listing;
        let animated = !window.last_input_was_keyboard() && !cx.reduce_motion();
        let collapsing = self.list.update(cx, |list, cx| {
            let before = list.delegate().cursor();
            let selected = before.and_then(|row| list.delegate_mut().shown(row, cx));
            if !unchanged {
                list.delegate_mut().clear_checked();
            }
            let gone = (unchanged && animated)
                .then(|| list.delegate().removed(&rows))
                .flatten()
                .filter(|&at| list.delegate().collapses(at, &days))
                .and_then(|at| Some((at, list.delegate_mut().row(at, cx)?.clone())));
            let scroll = list.scroll_handle().base_handle().clone();
            let offset = scroll.offset();
            let height = theme::message_row_height(crate::settings::density(cx)).to_pixels(window.rem_size());
            let heading = theme::day_heading_height().to_pixels(window.rem_size());
            let drawn = (unchanged && offset.y < Pixels::ZERO).then(|| {
                let view = -offset.y..scroll.bounds().size.height - offset.y;
                let range = list.delegate().rows_within(&view, height, heading);
                let first = range.start;
                let rows: Vec<_> = range
                    .map(|row| {
                        let headings = list.delegate().headings_above(row);
                        (list.delegate_mut().shown(row, cx), headings)
                    })
                    .collect();
                (first, rows)
            });
            let offset_makes_up_for = |at| drawn.as_ref().is_some_and(|&(first, _)| at < first);
            let gone = gone.filter(|&(at, _)| !offset_makes_up_for(at));
            let collapsing = gone.is_some();
            list.delegate_mut().set_rows(rows, days);
            list.delegate_mut().empty = empty;
            list.delegate_mut().outgoing = outgoing;
            list.delegate_mut().set_leaving(gone);
            let rows = list.delegate().len();
            let kept = selected
                .filter(|_| !new_search)
                .and_then(|row| list.delegate().place_of(&row));
            let in_its_place = before
                .filter(|_| unchanged)
                .map(|row| row.min(rows.saturating_sub(1)));
            let after = kept.or(in_its_place).or(Some(0)).filter(|_| rows > 0);
            let path = after.map(|row| list.delegate().path(row));
            list.set_selected_index(path, window, cx);
            if let Some((first, drawn)) = drawn {
                let now: Vec<_> = drawn
                    .iter()
                    .map(|(row, _)| list.delegate().place_of(row.as_ref()?))
                    .collect();
                if let Some((at, listed)) = steady_row(&now) {
                    let headings = list.delegate().headings_above(listed) as f32 - drawn[at].1 as f32;
                    let gained = height * rows_gained_above(first, &now) + heading * headings;
                    scroll.set_offset(point(offset.x, (offset.y - gained).min(Pixels::ZERO)));
                }
            }
            if !unchanged || (kept.is_none() && after != before) {
                thread_list::reveal_cursor(list, window, cx);
            }
            cx.notify();
            collapsing
        });
        let none_left = unchanged && self.row_count(cx) == 0;
        self.emptied = none_left && (held_mail || self.emptied);
        match self.shows_mail() {
            true if none_left => {
                self.close_reader(window, cx);
            }
            // The page over the mail keeps the focus.
            false if none_left && self.one_pane => self.reading = false,
            _ => {}
        }
        if collapsing {
            self.collapse = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(thread_list::COLLAPSE * 2).await;
                this.update(cx, |this, cx| {
                    this.list.update(cx, |list, cx| {
                        list.delegate_mut().set_leaving(None);
                        cx.notify();
                    });
                })
                .ok();
            }));
        }
        self.leave_covered_reader(window, cx);
        let before = self.reader.read(cx).shown();
        self.show_selected(cx);
        if std::mem::take(&mut self.moved_on) && self.reader.read(cx).shown() != before {
            self.mark_shown_read_soon(window, cx);
        }
        cx.notify();
    }

    /// The drafts only this computer has of the accounts whose Drafts `place` lists.
    fn drafts_kept_here(&self, place: Place, store: &Store) -> Vec<(LocalDraft, SystemTime)> {
        self.mailboxes
            .iter()
            .filter(|mailbox| mailbox.role == Some(MailboxRole::Drafts) && place.lists(mailbox))
            .flat_map(|mailbox| store.drafts_kept_here(mailbox.account).unwrap_or_default())
            .collect()
    }

    fn accounts_without_drafts_mailbox<'a>(&'a self, mail: &'a Mail) -> impl Iterator<Item = AccountId> + 'a {
        let accounts = mail.accounts().iter().map(|state| state.account.id);
        accounts.filter(|&account| {
            !self
                .mailboxes
                .iter()
                .any(|mailbox| mailbox.account == account && mailbox.role == Some(MailboxRole::Drafts))
        })
    }

    /// Whether `listing` shows `account`'s mail: a mailbox listed of the account's, or anything
    /// listed across accounts.
    fn lists_account(&self, listing: &Listing, account: AccountId) -> bool {
        match listing {
            Listing::Place(place, _) => self
                .mailboxes
                .iter()
                .any(|mailbox| mailbox.account == account && place.lists(mailbox)),
            _ => true,
        }
    }

    /// Whether `state`'s sync is fetching mail `listing` shows: a mailbox listed that it reports
    /// progress in, has never synced or has history left to fetch, or anything listed across
    /// accounts.
    fn fetches_listed(&self, listing: &Listing, state: &AccountState) -> bool {
        if state.status != Status::Syncing {
            return false;
        }
        let Listing::Place(place, _) = listing else {
            return true;
        };
        let fetching = state.progress.as_ref().map(|progress| progress.mailbox.as_str());
        self.mailboxes.iter().any(|mailbox| {
            mailbox.account == state.account.id
                && place.lists(mailbox)
                && (mailbox.uid_validity.is_none()
                    || mailbox.history.is_some()
                    || fetching == Some(mailbox.name.as_str()))
        })
    }

    /// The role of the one mailbox, or of every mailbox, `listing` shows.
    fn role_of(&self, listing: &Listing) -> Option<MailboxRole> {
        match listing {
            Listing::Place(Place::Unified(role), _) => Some(*role),
            Listing::Place(Place::Mailbox(id), _) => self.account_of(*id)?.purpose(),
            Listing::LocalDrafts => Some(MailboxRole::Drafts),
            _ => None,
        }
    }

    /// What `listing` shows while it has no rows: loading rows while sync fetches a mailbox it
    /// lists, else what holds no mail.
    fn empty(&self, listing: &Listing, cx: &App) -> Empty {
        let mail = self.mail.read(cx);
        let accounts = mail.accounts();
        let place = match listing {
            Listing::Snoozed => return Empty::Quiet(Quiet::Snoozed),
            Listing::Scheduled => return Empty::Quiet(Quiet::Scheduled),
            Listing::LocalDrafts => {
                let drafts = Some(MailboxRole::Drafts);
                return Empty::Quiet(Quiet::mailbox(&LocalView::Drafts.label(), drafts, false));
            }
            _ if accounts.iter().any(|state| self.fetches_listed(listing, state)) => return Empty::Loading,
            Listing::Place(place, _) => *place,
            Listing::Nothing | Listing::Search(_) => return Empty::Quiet(Quiet::NoFolders),
        };
        let listed = || self.mailboxes.iter().filter(move |mailbox| place.lists(mailbox));
        // A POP3 account's mailboxes are local, and one never fetched once sync has caught up can't
        // hold mail.
        let unfetched = |mailbox: &MailboxEntry| {
            let never = mailbox.uid_validity.is_none()
                && accounts.iter().any(|state| {
                    state.account.id == mailbox.account
                        && state.account.protocol == Protocol::Imap
                        && state.status != Status::UpToDate
                });
            never || mailbox.history.is_some()
        };
        if listed().any(unfetched) {
            return Empty::Quiet(Quiet::Unfetched);
        }
        let holds_mail = |mailbox: &MailboxEntry| self.holds_mail(mailbox, cx);
        if let Listing::Place(_, Some(category)) = listing
            && listed().any(holds_mail)
        {
            return Empty::Quiet(Quiet::Category(self.category_name(*category, cx).into()));
        }
        let kept = || {
            self.mailboxes
                .iter()
                .filter(|kept| kept.role == Some(MailboxRole::Archive))
                .filter(|kept| listed().any(|mailbox| mailbox.account == kept.account))
                .any(holds_mail)
        };
        let quiet = listed().next().map_or(Quiet::NoFolders, |mailbox| {
            let kept = mailbox.role == Some(MailboxRole::Inbox) && kept();
            Quiet::mailbox(&mailbox.label(), mailbox.role, kept)
        });
        Empty::Quiet(quiet)
    }

    /// The folder shown, when it holds no mail. A search that finds none is not a folder.
    fn quiet(&self, cx: &App) -> Option<Quiet> {
        let list = self.list.read(cx).delegate();
        match &list.empty {
            Empty::Quiet(quiet) if list.len() == 0 && !list.searching() => Some(quiet.clone()),
            _ => None,
        }
    }

    /// How far the first fetch of the mailbox shown is, in words and as a bar: only that one, as
    /// the few new letters of a later sync would make the list jump. While history is left its
    /// count stays, whatever else is fetched meanwhile.
    fn first_fetch(&self, cx: &App) -> Option<(String, FetchBar)> {
        let Listing::Place(place, _) = self.listing else {
            return None;
        };
        let loading = self.row_count(cx) == 0;
        let shown = |account| {
            let mailboxes = self.mailboxes.iter();
            mailboxes.filter(move |mailbox| mailbox.account == account && place.lists(mailbox))
        };
        let accounts = self.mail.read(cx).accounts();
        let state = accounts.iter().find(|state| {
            let pauses = !loading && state.status == Status::UpToDate;
            self.fetches_listed(&self.listing, state)
                || pauses && shown(state.account.id).any(|mailbox| mailbox.history.is_some())
        })?;
        let account = state.account.id;
        let counted = shown(account).find_map(MailboxEntry::history_count);
        let Some(progress) = &state.progress else {
            return match counted {
                Some(count) if !loading => Some((count.readable(), FetchBar::At(count.percent()))),
                _ => loading.then(|| (state.status_line().unwrap_or_default(), FetchBar::Waiting)),
            };
        };
        let first = shown(account).any(|mailbox| {
            mailbox.name == progress.mailbox && (mailbox.history.is_some() || mailbox.uid_validity.is_none())
        });
        let count = counted.unwrap_or(progress);
        let line = match (first, loading, counted) {
            (true, false, _) => count.readable(),
            (false, _, Some(count)) => count.waiting_for(&self.folder_name(account, &progress.mailbox)),
            (_, true, _) => count.line(),
            (false, false, None) => return None,
        };
        Some((line, FetchBar::At(count.percent())))
    }

    /// What the sidebar calls `account`'s mailbox `name`.
    fn folder_name(&self, account: AccountId, name: &str) -> String {
        let mut mailboxes = self.mailboxes.iter();
        mailboxes
            .find(|mailbox| mailbox.account == account && mailbox.name == name)
            .map_or_else(|| name.to_owned(), MailboxEntry::label)
    }

    /// The line under an account's name: what its sync does, and until its first sync has fetched
    /// every mailbox, that this goes on or what stopped it.
    fn sync_line(&self, state: &AccountState) -> Option<String> {
        let account = state.account.id;
        let mut mailboxes = self
            .mailboxes
            .iter()
            .filter(|mailbox| mailbox.account == account)
            .peekable();
        let unlisted = mailboxes.peek().is_none();
        let left = mailboxes.find_map(MailboxEntry::history_count);
        match state.status {
            Status::Syncing => state.sync_line().or_else(|| match left {
                Some(_) if self.tries_again(account) => state.status_line(),
                Some(left) => Some(left.line()),
                None => unlisted.then(|| text!("sidebar.looking_for_folders").into()),
            }),
            Status::UpToDate => left.map(SyncProgress::counts),
            _ if left.is_some() || unlisted => Trouble::of(state).map(|trouble| trouble.brief.to_string()),
            _ => None,
        }
    }

    /// Whether `account` connects again because the user asked.
    fn tries_again(&self, account: AccountId) -> bool {
        self.retrying
            .as_ref()
            .is_some_and(|(retried, _)| *retried == account)
    }

    /// Has `account`'s sync connect again now, which its strip then says.
    fn retry(&mut self, account: AccountId, cx: &mut Context<Self>) {
        let accounts = self.mail.read(cx).accounts();
        let state = accounts.iter().find(|state| state.account.id == account);
        self.retrying = state
            .filter(|state| {
                matches!(
                    state.status,
                    Status::Offline | Status::InUse | Status::Untrusted | Status::Stopped(_)
                )
            })
            .map(|state| (account, state.status.clone()));
        self.mail.update(cx, |mail, cx| mail.retry_sync(account, cx));
    }

    /// The first account listed whose mail isn't coming, or that connects again because the user
    /// asked.
    fn troubled_account<'a>(&self, cx: &'a App) -> Option<&'a AccountState> {
        self.mail.read(cx).accounts().iter().find(|state| {
            (!matches!(state.status, Status::Syncing | Status::UpToDate)
                || self.tries_again(state.account.id))
                && self.lists_account(&self.listing, state.account.id)
        })
    }

    fn selected(&self, cx: &mut Context<Self>) -> Option<ThreadRow> {
        self.list.update(cx, |list, cx| {
            let row = list.delegate().cursor()?;
            list.delegate_mut().row(row, cx).cloned()
        })
    }

    fn account_of(&self, mailbox: MailboxId) -> Option<&MailboxEntry> {
        self.mailboxes.iter().find(|entry| entry.id == mailbox)
    }

    fn thread_messages(&self, row: &ThreadRow, cx: &App) -> Vec<StoredMessage> {
        if self.list.read(cx).delegate().searching() {
            return Vec::new();
        }
        let store = self.mail.read(cx).store();
        store.thread_messages(row.mailbox, row.thread).unwrap_or_default()
    }

    fn show_selected(&mut self, cx: &mut Context<Self>) {
        let Some(row) = self.selected(cx) else {
            let list = self.list.read(cx);
            let hit = list
                .delegate()
                .cursor()
                .and_then(|row| list.delegate().server_hit(row));
            let placeholder = match hit {
                Some(hit) => Placeholder::Notice(text!("reader.only_on_server", mailbox = hit.mailbox)),
                None if list.delegate().len() == 0 => Placeholder::Blank,
                None => Placeholder::Hint,
            };
            self.reader.update(cx, |reader, cx| reader.clear(placeholder, cx));
            return;
        };
        let Some(account) = self.account_of(row.mailbox).map(|mailbox| mailbox.account) else {
            return;
        };
        let flagged = row.flagged;
        let messages = self.thread_messages(&row, cx);
        let opened = self
            .opened
            .and_then(|opened| messages.iter().find(|message| message.id == opened));
        let shown = opened.cloned().map_or(row, thread_list::found);
        self.opened = Some(shown.message);
        let Some(uid) = shown.uid else {
            self.reader.update(cx, |reader, cx| {
                reader.clear(Placeholder::Notice(text!("reader.still_moving")), cx);
            });
            return;
        };
        let key = MailKey {
            account,
            mailbox: shown.mailbox,
            uid,
        };
        let sender_email = shown.from.first().map(|from| from.email.clone());
        let imported = account == IMPORTED;
        let loads_remote_content = !imported
            && sender_email.as_deref().is_some_and(|email| {
                let store = self.mail.read(cx).store();
                store.loads_remote_content(email).unwrap_or(false)
            });
        let junk = self.looks_like_junk(key, cx);
        let mut message = OpenMessage {
            key,
            message: shown.message,
            subject: format::subject(shown.subject.as_deref()).into(),
            sender: format::sender(shown.from.first()).into(),
            date: shown
                .date
                .map_or_default(|date| format::sent(date, SystemTime::now(), &self.zone))
                .into(),
            folder: match self.listing {
                Listing::Place(..) => SharedString::default(),
                _ => self
                    .account_of(shown.mailbox)
                    .map_or_default(MailboxEntry::label)
                    .into(),
            },
            recipients: self.recipients_of(account, shown.message, cx).into(),
            body: Body::Preparing,
            sender_email: sender_email.map(Into::into),
            loads_remote_content,
            load_pictures: !imported && self.mail.read(cx).settings().load_pictures,
            junk,
            imported_junk: self.is_imported_junk(key.mailbox),
            draft: self.in_drafts(shown.mailbox),
            unsubscribe: None,
            invitation: None,
            attachments: Attachments::default(),
            thread: self.thread_entries(&messages),
            trust: None,
        };
        let id = (key, shown.message);
        let reader = self.reader.read(cx);
        let parsing = self.parsing.as_ref().is_some_and(|(parsing, _)| *parsing == id);
        let needs_body = reader.shown() != Some(id) || (reader.waits_for_body() && !parsing);
        if needs_body {
            message.body = match self.mail.update(cx, |mail, _| mail.body(account, shown.message)) {
                BodyState::Downloaded => {
                    self.parse_in_background(key, shown.message, cx);
                    Body::Preparing
                }
                BodyState::Fetching => Body::Fetching,
                BodyState::Offline => Body::Offline,
                BodyState::TooLarge => Body::TooLarge,
                BodyState::Failed(error) => Body::Failed(self.failure(error, account, cx).into()),
            };
        }
        self.reader.update(cx, |reader, cx| {
            reader.show(message, cx);
            reader.set_flagged(flagged, cx);
        });
        self.refresh_card(cx);
    }

    /// Has the reader say what is known now of the meeting the shown message invites to.
    fn refresh_card(&mut self, cx: &mut Context<Self>) {
        let Some((key, message, invitation, _)) = self.reader.read(cx).invitation() else {
            return;
        };
        let mail = self.mail.read(cx);
        let stored = mail.store().message(message).ok().flatten();
        let (Some(stored), Some(identities)) = (stored, mail.identities(key.account)) else {
            return;
        };
        let card = Card::new(
            &invitation,
            &stored.envelope,
            identities,
            &mail.meeting(message, &invitation),
            SystemTime::now(),
            &self.zone,
        );
        self.reader.update(cx, |reader, cx| reader.set_card(card, cx));
    }

    /// Sends `answer` to the invitation the shown message holds, in place of one that can still be taken back.
    fn answer_invitation(&mut self, answer: Attendance, window: &mut Window, cx: &mut Context<Self>) {
        let reader = self.reader.read(cx);
        let offered = reader
            .card()
            .is_some_and(|card| card.answers.is_some() && card.answer != Some(answer));
        let Some((key, message, invitation, encrypted)) = reader.invitation().filter(|_| offered) else {
            return;
        };
        let sent = self.mail.update(cx, |mail, cx| {
            if let Some(Undoable::Answer(account, draft, answered)) = self.last_undo
                && answered == message
            {
                mail.delete_scheduled(account, draft, cx)?;
            }
            mail.answer_invitation(key.account, (message, &invitation), encrypted, answer, cx)
        });
        match sent {
            Ok((draft, hold)) => {
                let undoable = Undoable::Answer(key.account, draft, message);
                self.offer_unsend(undoable, draft, hold, window, cx);
            }
            Err(error) => window.push_notification(text!("meeting.not_sent", error = error), cx),
        }
        self.refresh_card(cx);
    }

    fn holds_junk(&self, mailbox: MailboxId) -> bool {
        self.account_of(mailbox)
            .is_some_and(|mailbox| engine::holds_junk(&mailbox.name, mailbox.purpose()))
    }

    /// Whether `mailbox` is an imported folder. Mail there has no Inbox to go back to.
    fn is_imported(&self, mailbox: MailboxId) -> bool {
        self.account_of(mailbox)
            .is_some_and(|mailbox| mailbox.account == IMPORTED)
    }

    /// Whether `mailbox` is the Junk of imported mail, which only a move to a folder takes mail out of.
    fn is_imported_junk(&self, mailbox: MailboxId) -> bool {
        self.is_imported(mailbox) && self.holds_junk(mailbox)
    }

    /// Whether the message is in Junk, or was marked junk where it is.
    fn looks_like_junk(&self, key: MailKey, cx: &App) -> bool {
        if self.holds_junk(key.mailbox) {
            return true;
        }
        let stored = self.mail.read(cx).store().message_at(key.mailbox, key.uid);
        let keywords = stored
            .ok()
            .flatten()
            .map_or_default(|message| message.flags.keywords);
        let marked = |mark: &str| keywords.iter().any(|keyword| keyword.eq_ignore_ascii_case(mark));
        marked(engine::JUNK) && !marked(engine::NOT_JUNK)
    }

    /// Why a body didn't download, and when `account`'s sync last caught up if it has.
    pub(crate) fn failure(&self, error: String, account: AccountId, cx: &App) -> String {
        let accounts = self.mail.read(cx).accounts();
        let synced = accounts
            .iter()
            .find(|state| state.account.id == account)
            .and_then(|state| state.synced_at);
        match synced {
            Some(at) => {
                let when = format::when(at, SystemTime::now(), &self.zone);
                text!("reader.last_synced", error = error, when = when).into()
            }
            None => error,
        }
    }

    /// Who `message` went to, with `account`'s own address as "me".
    fn recipients_of(&self, account: AccountId, message: MessageId, cx: &App) -> String {
        let mail = self.mail.read(cx);
        let Some(envelope) = mail
            .store()
            .message(message)
            .ok()
            .flatten()
            .map(|stored| stored.envelope)
        else {
            return String::new();
        };
        let own = mail
            .accounts()
            .iter()
            .find(|state| state.account.id == account)
            .map_or_default(crate::mail::AccountState::email);
        format::addressees(&envelope.to, &envelope.cc, &own)
    }

    fn thread_entries(&self, messages: &[StoredMessage]) -> Vec<ThreadEntry> {
        if messages.len() < 2 {
            return Vec::new();
        }
        let now = SystemTime::now();
        messages
            .iter()
            .map(|message| {
                let envelope = &message.envelope;
                ThreadEntry {
                    message: message.id,
                    mailbox: message.mailbox,
                    sender: format::sender(envelope.from.first()).into(),
                    address: envelope
                        .from
                        .first()
                        .map_or_default(|from| from.email.clone())
                        .into(),
                    snippet: match message.snippet.is_empty() {
                        true => envelope.subject.clone().unwrap_or_default().into(),
                        false => message.snippet.clone().into(),
                    },
                    date: envelope
                        .date
                        .map_or_default(|date| format::short(date, now, &self.zone))
                        .into(),
                    unread: !message.flags.seen,
                }
            })
            .collect()
    }

    fn parse_in_background(&mut self, key: MailKey, message: MessageId, cx: &mut Context<Self>) {
        let bodies = self.mail.read(cx).bodies();
        let asks_homebase = self.mail.read(cx).asks_homebase(key.account);
        let parsing = cx.background_spawn(async move {
            match bodies.open(message) {
                Ok(Some(mut readable)) => {
                    readable.trust.missing_key = readable.trust.missing_key && asks_homebase();
                    let mut parsed = Parsed {
                        trust: Some(readable.trust),
                        ..Body::read(&readable.raw, readable.message)
                    };
                    // No account here gets that sender's mail.
                    if key.account == IMPORTED {
                        parsed.unsubscribe = None;
                    }
                    (parsed, readable.raw)
                }
                Ok(None) => (Body::Failed(text!("reader.copy_missing")).into(), Vec::new()),
                Err(error) => (Body::Failed(error.into()).into(), Vec::new()),
            }
        });
        let task = cx.spawn(async move |this, cx| {
            let (parsed, raw) = parsing.await;
            let wanted = parsed.attachments.to_preview();
            let previewed = wanted.len();
            let inline = parsed.attachments.to_fetch();
            let sender = parsed.trust.as_ref().and_then(|trust| trust.sender.as_ref());
            let unchecked = sender.is_some_and(|sender| sender.found.status == AuthStatus::Unchecked);
            let shown = this.update(cx, |this, cx| {
                if let Some(invitation) = &parsed.invitation {
                    this.mail
                        .update(cx, |mail, _| mail.note_meeting(message, invitation));
                }
                this.reader
                    .update(cx, |reader, cx| reader.set_body(key, message, parsed, cx));
                this.refresh_card(cx);
                if unchecked {
                    this.mail.read(cx).check_sender(key.account, message);
                }
            });
            if shown.is_ok() && !wanted.is_empty() {
                let previews = cx
                    .background_spawn(async move { attachments::previews(&raw, &wanted) })
                    .await;
                this.update(cx, |this, cx| {
                    this.reader
                        .update(cx, |reader, cx| reader.set_previews(key, message, previews, cx));
                })
                .ok();
            }
            let fetching = (shown.is_ok() && !inline.is_empty())
                .then(|| {
                    this.update(cx, |this, cx| {
                        this.mail
                            .update(cx, |mail, cx| mail.fetch_inline(key.account, message, inline, cx))
                    })
                    .ok()
                })
                .flatten();
            if let Some(fetching) = fetching {
                let fetched = fetching.await;
                let (images, previews) = cx
                    .background_spawn(async move { attachments::fetched_images(fetched, previewed) })
                    .await;
                this.update(cx, |this, cx| {
                    this.reader.update(cx, |reader, cx| {
                        reader.set_inline_images(key, message, images, cx);
                        reader.set_previews(key, message, previews, cx);
                    });
                })
                .ok();
            }
            this.update(cx, |this, _| this.parsing = None).ok();
        });
        self.parsing = Some(((key, message), task));
    }

    /// Shows the message at `key` in its mailbox's list and in the reader, which takes the focus,
    /// and marks it read, as a click on its notification asks.
    pub fn open_message(&mut self, key: MailKey, window: &mut Window, cx: &mut Context<Self>) {
        if !self.list_message(key, window, cx) {
            window.push_notification(text!("error.moved_or_deleted"), cx);
            return;
        }
        self.show_selected(cx);
        self.uncover_reader(window, cx, |this, window, cx| {
            this.open_reader(window, cx);
            if !this.reader_hidden(cx) {
                this.reader.focus_handle(cx).focus(window, cx);
            }
            this.mark_shown_read(window, cx);
        });
    }

    /// Selects the message at `key` in its mailbox's list, which takes the focus, as a click on
    /// the notification that counts it asks.
    pub(crate) fn select_message(&mut self, key: MailKey, window: &mut Window, cx: &mut Context<Self>) {
        if !self.list_message(key, window, cx) {
            window.push_notification(text!("error.moved_or_deleted"), cx);
            return;
        }
        self.show_selected(cx);
        self.mark_shown_read_soon(window, cx);
    }

    /// Lists the mailbox of the message at `key` with the cursor on it. Returns `false` when the
    /// message is no longer there.
    fn list_message(&mut self, key: MailKey, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.account_of(key.mailbox).is_none() {
            return false;
        }
        let store = self.mail.read(cx).store();
        let Some(message) = store.message_at(key.mailbox, key.uid).ok().flatten() else {
            return false;
        };
        let id = message.id;
        let row = thread_list::found(message);
        let category = store.thread_category(key.mailbox, row.thread).unwrap_or_default();
        self.select_category(Place::Mailbox(key.mailbox), category, window, cx);
        let Some(index) = self.list.read(cx).delegate().index_of(&row) else {
            return false;
        };
        self.opened = Some(id);
        self.list.update(cx, |list, cx| {
            list.delegate_mut().clear_checked();
            let path = list.delegate().path(index);
            list.set_selected_index(Some(path), window, cx);
            thread_list::reveal_cursor(list, window, cx);
        });
        true
    }

    pub(crate) fn select(&mut self, place: Place, window: &mut Window, cx: &mut Context<Self>) {
        self.select_category(place, Category::default(), window, cx);
    }

    fn select_category(
        &mut self,
        place: Place,
        category: Category,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.current = Some(place);
        self.reading = false;
        self.show_category(category, window, cx);
    }

    /// Shows `view`, or with `None` the current mailbox, in place of Settings if they are open.
    pub(crate) fn show_local(
        &mut self,
        view: Option<LocalView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.leave_large(window, cx);
        self.leave_settings(cx);
        self.list.update(cx, |list, cx| list.focus(window, cx));
        self.list_local(view, window, cx);
    }

    /// Lists `view`, or with `None` the current mailbox, leaving the focus where it is.
    fn list_local(&mut self, view: Option<LocalView>, window: &mut Window, cx: &mut Context<Self>) {
        self.awaited_inbox = None;
        self.local = view;
        if view.is_none() {
            self.sync_shown(cx);
        }
        self.search
            .update(cx, |search, cx| search.set_value("", window, cx));
        self.list.update(cx, |list, cx| {
            list.set_selected_index(None, window, cx);
        });
        self.refresh(window, cx);
    }

    /// Has the mailboxes of the folder shown synced now.
    fn sync_shown(&self, cx: &mut Context<Self>) {
        let Some(place) = self.current else {
            return;
        };
        self.mail.update(cx, |mail, cx| {
            for mailbox in self.mailboxes.iter().filter(|mailbox| place.lists(mailbox)) {
                mail.sync_opened(mailbox.account, &mailbox.name, cx);
            }
        });
    }

    /// Asks whose photos show, once per profile and only with mail in front of the user: never over
    /// the onboarding, a page or another dialog.
    fn offer_sender_photos(&self, window: &mut Window, cx: &mut Context<Self>) {
        cx.defer_in(window, |this, window, cx| {
            if this.onboarding.is_none()
                && this.no_page_open()
                && !window.has_active_dialog(cx)
                && !this.mail.read(cx).accounts().is_empty()
            {
                photo_question::offer(this.mail.clone(), window, cx);
            }
        });
    }

    fn open_onboarding(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mail = self.mail.clone();
        let onboarding = cx.new(|cx| Onboarding::new(mail, window, cx));
        self._subscriptions.push(cx.subscribe_in(
            &onboarding,
            window,
            |this, _, _: &OnboardingEvent, window, cx| {
                this.onboarding = None;
                this.focus_main(window, cx);
                this.offer_sender_photos(window, cx);
                cx.notify();
            },
        ));
        self.onboarding = Some(onboarding);
        cx.notify();
    }

    /// Shows the page for `purpose` on the sheet. Those that change an account belong to
    /// Settings › Accounts and lead back there.
    fn open_account_page(&mut self, purpose: Purpose, window: &mut Window, cx: &mut Context<Self>) {
        if purpose != Purpose::Add {
            self.show_settings_at(Area::Accounts, window, cx);
        }
        let from = match self.settings {
            Some(_) => text!("settings.area.accounts"),
            None => text!("account_page.back_to_mail"),
        };
        let Some(page) = AccountPage::new(self.mail.clone(), purpose, from, window, cx) else {
            return;
        };
        self.leave_tab_editor(cx);
        self.contacts = None;
        let events = cx.subscribe_in(&page, window, |this, _, event: &AccountPageEvent, window, cx| {
            this.setup = None;
            match *event {
                AccountPageEvent::Closed => this.focus_main(window, cx),
                AccountPageEvent::OpenInbox(account) => {
                    this.leave_settings(cx);
                    this.focus_main(window, cx);
                    this.show_inbox_of(account, window, cx);
                }
                AccountPageEvent::ImportKey => this.show_settings_at(Area::Encryption, window, cx),
            }
            cx.notify();
        });
        self.leave_large(window, cx);
        page.focus_handle(cx).focus(window, cx);
        // An etching that faded in stays put on the way back.
        self.emptied = false;
        self.setup = Some((page, events));
        cx.notify();
    }

    /// Does what ends `account`'s trouble: connects again, or asks for its password.
    pub(crate) fn fix_account(
        &mut self,
        account: AccountId,
        fix: Fix,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match fix {
            Fix::TryAgain => self.retry(account, cx),
            Fix::UpdatePassword | Fix::SignInAgain => {
                self.open_account_page(Purpose::Renew(account), window, cx);
            }
        }
    }

    /// Opens the dialog that gives `account` its photo, from the account button's menu.
    pub(crate) fn choose_photo(&mut self, account: AccountId, window: &mut Window, cx: &mut Context<Self>) {
        photo_dialog::open(self.mail.clone(), account, &self.account_button, window, cx);
    }

    pub(crate) fn decline_photo(&mut self, account: AccountId, cx: &mut Context<Self>) {
        if let Err(error) = self.mail.update(cx, |mail, cx| mail.decline_photo(account, cx)) {
            log::warn!("can't keep the no to a photo: {error}");
        }
    }

    /// The focus of what is drawn: the account page, Settings, the address book, the tab editor over the
    /// list or the list.
    /// An action sent to one that isn't drawn is lost.
    fn focus_in_view(&self, cx: &App) -> FocusHandle {
        let covering = self.tab_editor().filter(|_| self.list_covered(cx));
        match (self.setup(), &self.settings, covering) {
            (Some(page), ..) => page.focus_handle(cx),
            (None, Some(settings), _) => settings.focus_handle(cx),
            (None, None, _) if let Some(contacts) = &self.contacts => contacts.focus_handle(cx),
            (None, None, Some(editor)) => editor.focus_handle(cx),
            (None, None, None) => self.list.focus_handle(cx),
        }
    }

    /// Opens the dialog that imports the mail in `paths`, or asks where it is.
    fn import_mail(&mut self, paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        self.leave_large(window, cx);
        let opener = self.focus_in_view(cx);
        import_dialog::open(self.mail.clone(), paths, &opener, window, cx);
    }

    /// Focuses the account page, the settings or the address book when they are open, else the message list.
    pub(crate) fn focus_main(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(page) = self.setup() {
            return page.focus_handle(cx).focus(window, cx);
        }
        if let Some(editor) = self.tab_editor() {
            return editor.focus_handle(cx).focus(window, cx);
        }
        if let Some(contacts) = &self.contacts {
            return contacts.focus_handle(cx).focus(window, cx);
        }
        match (&self.settings, &self.onboarding) {
            (Some(settings), _) => settings.focus_handle(cx).focus(window, cx),
            (None, Some(onboarding)) => onboarding.focus_handle(cx).focus(window, cx),
            (None, None) => self.list.update(cx, |list, cx| list.focus(window, cx)),
        }
    }

    fn open_settings(&mut self, _: &OpenSettings, window: &mut Window, cx: &mut Context<Self>) {
        self.show_settings(window, cx);
    }

    /// Opens the address book in the place of the mail, or comes back to it.
    fn show_contacts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The first launch asks for an account first.
        if self.onboarding.is_some() {
            return;
        }
        self.leave_large(window, cx);
        let open = self.contacts.take();
        self.leave_settings(cx);
        let contacts = open.unwrap_or_else(|| {
            let mail = self.mail.clone();
            let contacts = cx.new(|cx| ContactsScreen::new(mail, window, cx));
            cx.subscribe_in(
                &contacts,
                window,
                |this, _, event: &ContactsEvent, window, cx| match event {
                    ContactsEvent::Close => this.close_settings(window, cx),
                    ContactsEvent::Write(to) => this.write_to(Some(to.clone()), window, cx),
                },
            )
            .detach();
            contacts
        });
        contacts.focus_handle(cx).focus(window, cx);
        self.contacts = Some(contacts);
        cx.notify();
    }

    fn show_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.leave_large(window, cx);
        self.setup = None;
        self.contacts = None;
        self.leave_tab_editor(cx);
        if self.settings.is_some() {
            return;
        }
        let mail = self.mail.clone();
        let settings = cx.new(|cx| SettingsScreen::new(mail, window, cx));
        self._subscriptions.push(cx.subscribe_in(
            &settings,
            window,
            |this, _, event: &SettingsEvent, window, cx| match *event {
                SettingsEvent::Close => this.close_settings(window, cx),
                SettingsEvent::AddAccount => this.add_account(&AddAccount, window, cx),
                SettingsEvent::ImportMail => this.import_mail(Vec::new(), window, cx),
                SettingsEvent::EditAccount(account) => {
                    this.open_account_page(Purpose::Edit(account), window, cx);
                }
                SettingsEvent::FixAccount(account, fix) => this.fix_account(account, fix, window, cx),
                SettingsEvent::AccountRemoved => this.forget_undo(window, cx),
                SettingsEvent::EditTab(tab) => {
                    this.edit_tabs(window, cx).update(cx, |editor, cx| match tab {
                        Some(tab) => editor.edit(tab, window, cx),
                        None => editor.add(window, cx),
                    });
                }
                SettingsEvent::ReadAgentSend => {
                    this.close_settings(window, cx);
                    if this.in_reader(cx).is_some() {
                        this.leave_compose(window, cx, |_, _, _| {});
                    }
                }
            },
        ));
        self.settings = Some(settings);
        cx.notify();
    }

    /// Opens Settings, if they are not open, at `area`.
    fn show_settings_at(&mut self, area: Area, window: &mut Window, cx: &mut Context<Self>) {
        self.show_settings(window, cx);
        if let Some(settings) = &self.settings {
            settings.update(cx, |settings, cx| settings.show(area, window, cx));
        }
    }

    /// The tab editor in the reader's place.
    pub(crate) fn tab_editor(&self) -> Option<&Entity<TabEditor>> {
        self.tab_editor.as_ref().map(|open| &open.editor)
    }

    /// Whether the tab editor hides the list, as the mail of the open tab stands there or the window has
    /// one pane.
    fn list_covered(&self, cx: &App) -> bool {
        self.tab_editor()
            .is_some_and(|editor| self.one_pane || editor.read(cx).opened().is_some())
    }

    /// Puts the tab editor in the reader's place, with all its rows closed unless it is there already.
    pub(crate) fn edit_tabs(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<TabEditor> {
        if let Some(editor) = self.tab_editor() {
            return editor.clone();
        }
        self.leave_settings(cx);
        let mail = self.mail.clone();
        let editor = cx.new(|cx| TabEditor::new(mail, window, cx));
        let events = cx.subscribe_in(&editor, window, Self::on_tab_editor_event);
        editor.focus_handle(cx).focus(window, cx);
        self.tab_editor = Some(EditingTabs {
            editor: editor.clone(),
            before: self.message_read(cx),
            reading: self.reading,
            _events: events,
        });
        cx.notify();
        editor
    }

    fn on_tab_editor_event(
        &mut self,
        _: &Entity<TabEditor>,
        event: &TabEditorEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            TabEditorEvent::Done => self.close_tab_editor(window, cx),
            &TabEditorEvent::Read(mailbox, uid) => {
                if let Some(account) = self.account_of(mailbox).map(|entry| entry.account) {
                    let key = MailKey {
                        account,
                        mailbox,
                        uid,
                    };
                    self.open_message(key, window, cx);
                }
            }
            TabEditorEvent::Delete(tab, name) => self.delete_tab(*tab, name.clone(), window, cx),
            TabEditorEvent::Edit(_) | TabEditorEvent::Saved => {}
        }
    }

    /// Deletes `tab`, called `name`, and offers to undo it, whether or not the editor is still open by then.
    fn delete_tab(&self, tab: Category, name: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        let deleting = self.mail.update(cx, |mail, cx| mail.delete_tab(tab, cx));
        cx.spawn_in(window, async move |this, cx| {
            let deleted = deleting.await;
            this.update_in(cx, |this, window, cx| match deleted {
                Ok(deleted) => {
                    let done = text!("tab_editor.deleted", tab = name);
                    this.offer_undo(Undoable::Tab(deleted), done, window, cx);
                }
                Err(error) => window.push_notification(text!("error.did_not_work", error = error), cx),
            })
            .ok();
        })
        .detach();
    }

    /// The message in the reader.
    fn message_read(&self, cx: &App) -> Option<MessageId> {
        self.reader.read(cx).shown().map(|(_, message)| message)
    }

    /// Drops the tab editor, saving what is typed in it.
    fn leave_tab_editor(&mut self, cx: &mut Context<Self>) -> Option<EditingTabs> {
        let open = self.tab_editor.take()?;
        open.editor.update(cx, |editor, cx| editor.finish(cx));
        cx.notify();
        Some(open)
    }

    /// Goes back from the tab editor to the message that was open, wherever its mail is filed by now, or
    /// to the one being written.
    fn close_tab_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = self.leave_tab_editor(cx) else {
            return;
        };
        if let Some(before) = open.before.filter(|_| self.message_read(cx) != open.before) {
            let store = self.mail.read(cx).store();
            let message = store.message(before).ok().flatten();
            let key = message.and_then(|message| {
                Some(MailKey {
                    account: self.account_of(message.mailbox)?.account,
                    mailbox: message.mailbox,
                    uid: message.uid?,
                })
            });
            if key.is_some_and(|key| self.list_message(key, window, cx)) {
                self.show_selected(cx);
            }
        }
        self.reading = open.reading;
        match self.in_reader(cx) {
            Some(answer) => answer.focus_handle(cx).focus(window, cx),
            None if self.one_pane && self.reading => self.reader.focus_handle(cx).focus(window, cx),
            None => self.focus_main(window, cx),
        }
    }

    /// Drops Settings, the account page, the address book and the tab editor, and has the draft under them
    /// look at the keys again.
    fn leave_settings(&mut self, cx: &mut Context<Self>) {
        self.setup = None;
        self.contacts = None;
        self.leave_tab_editor(cx);
        if self.settings.take().is_some()
            && let Some(compose) = &self.compose
        {
            compose.update(cx, Compose::refresh_keys);
        }
    }

    fn close_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.leave_settings(cx);
        self.focus_main(window, cx);
        cx.notify();
    }

    fn on_mail_event(
        &mut self,
        _: &Entity<Mail>,
        event: &MailEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            MailEvent::Changed => {
                self.reload(window, cx);
                self.drop_gone_drafts(window, cx);
                self.preview_agent_send(cx);
            }
            MailEvent::Body(_) => self.show_selected(cx),
            MailEvent::Checked(message) => {
                if let Ok(trust) = self.mail.read(cx).store().trust(*message) {
                    self.reader
                        .update(cx, |reader, cx| reader.set_sender_trust(*message, trust, cx));
                }
            }
            MailEvent::Contacts => self.reader.update(cx, |_, cx| cx.notify()),
            MailEvent::Problem(problem) => window.push_notification(problem.clone(), cx),
            MailEvent::RulesRan(run, stopped) => {
                if let Some(error) = stopped {
                    let problem = text!("rules.stopped", why = error);
                    window.push_notification(problem, cx);
                }
                if run.changed > 0 {
                    let done = plural!("rules.changed", run.changed);
                    self.offer_undo(Undoable::Rules(run.undo.clone()), done, window, cx);
                } else if stopped.is_none() {
                    push_status(window, text!("rules.changed_nothing"), cx);
                }
            }
            MailEvent::Queued(draft) => {
                self.end_send_window(*draft, window, cx);
                push_status(window, text!("done.queued"), cx);
            }
            MailEvent::Sent(draft) => {
                self.end_send_window(*draft, window, cx);
                push_status(window, text!("done.sent"), cx);
                self.refresh_scheduled(window, cx);
            }
            MailEvent::NotSent(draft, problem) => {
                self.end_send_window(*draft, window, cx);
                window.push_notification(problem.clone(), cx);
            }
            MailEvent::Inbox(_) | MailEvent::KeysLookedUp | MailEvent::FilesWaiting(_) => {}
        }
    }

    fn on_list_event(
        &mut self,
        _: &Entity<ListState<ThreadList>>,
        event: &ListEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            ListEvent::Select(_) => self.picked(window, cx),
            ListEvent::Confirm(_) => self.open_selected(window, cx),
            ListEvent::Cancel => self.show_selected(cx),
        }
    }

    /// Opens the selected row, as Enter or a click asks: a thread at its newest message, whatever
    /// message of it was shown. A click with a modifier only marks rows, and leaves that message.
    fn open_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.leave_tab_editor(cx);
        let modifiers = window.modifiers();
        let marks = modifiers.shift || modifiers.secondary(cx);
        if self.selected_draft(cx).is_some() {
            if !marks || self.listing == Listing::Scheduled {
                self.edit_selected_draft(window, cx);
            }
            return;
        }
        if !marks {
            self.opened = None;
        }
        self.show_selected(cx);
        let marking = self.list.read(cx).delegate().checked_count() > 0;
        if !marking && self.opens_as_draft(cx) {
            self.edit_draft(&EditDraft, window, cx);
            return;
        }
        let open = |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            this.open_reader(window, cx);
            this.mark_shown_read(window, cx);
        };
        match marking {
            true => open(self, window, cx),
            false => self.uncover_reader(window, cx, open),
        }
    }

    /// Opens the list row after the selected one, or with `next` false the one before it, leaving
    /// the focus in the reader. Stops at both ends.
    fn step(&mut self, next: bool, window: &mut Window, cx: &mut Context<Self>) {
        let list = self.list.read(cx);
        let Some(at) = list.delegate().cursor() else {
            return;
        };
        let row = if next {
            at.checked_add(1)
        } else {
            at.checked_sub(1)
        };
        let Some(row) = row.filter(|&row| row < list.delegate().len()) else {
            return;
        };
        self.list.update(cx, |list, cx| {
            let path = list.delegate().path(row);
            list.set_selected_index(Some(path), window, cx);
        });
        self.picked(window, cx);
    }

    fn picked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.leave_tab_editor(cx);
        self.list.update(cx, |list, cx| {
            list.delegate_mut().anchor = list.delegate().cursor();
            thread_list::reveal_cursor(list, window, cx);
        });
        self.leave_covered_reader(window, cx);
        self.show_selected(cx);
        self.mark_shown_read_soon(window, cx);
    }

    /// Whether the draft selected in the list shows in the reader's place, or in Scheduled the
    /// hint to select one.
    fn shows_draft(&self, cx: &App) -> bool {
        self.listing == Listing::Scheduled
            || self.selected_draft(cx).is_some() && !self.list.read(cx).delegate().any_checked()
    }

    /// Moves the focus from a reader a draft took the place of to the list, whose keys act on it.
    fn leave_covered_reader(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let reading = self.reader.focus_handle(cx).contains_focused(window, cx);
        if reading && self.shows_draft(cx) && !self.close_reader(window, cx) {
            self.list.update(cx, |list, cx| list.focus(window, cx));
        }
    }

    fn on_search_event(
        &mut self,
        _: &Entity<InputState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Change => {
                self.leave_settings(cx);
                self.refresh(window, cx);
            }
            InputEvent::PressEnter { .. } if !self.shows_mail() => {}
            InputEvent::PressEnter { secondary: true, .. } => self.search_on_server(window, cx),
            InputEvent::PressEnter { .. } => self.open_first_result(window, cx),
            InputEvent::Focus | InputEvent::Blur => {}
        }
    }

    /// Asks Homebase for the key of `account`'s mailbox that Merle lacks, and reads the shown message again
    /// with it. Asked while it still waits, for an approval in a browser window that was closed, it starts
    /// over.
    fn get_new_key(&mut self, account: AccountId, window: &mut Window, cx: &mut Context<Self>) {
        let asking = self
            .mail
            .update(cx, |mail, cx| mail.new_key_from_homebase(account, cx));
        self.reader
            .update(cx, |reader, cx| reader.set_asking_homebase(true, cx));
        self.getting_key = Some(cx.spawn_in(window, async move |this, cx| {
            let found = asking.await;
            this.update_in(cx, |this, window, cx| {
                this.getting_key = None;
                this.reader.update(cx, |reader, cx| {
                    reader.set_asking_homebase(false, cx);
                    if found == Ok(true) {
                        reader.read_again(cx);
                    }
                });
                match found {
                    Ok(true) => this.show_selected(cx),
                    Ok(false) => window.push_notification(text!("homebase.no_new_key"), cx),
                    Err(error) => window.push_notification(error, cx),
                }
            })
            .ok();
        }));
    }

    fn on_reader_event(
        &mut self,
        _: &Entity<Reader>,
        event: &ReaderEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            &ReaderEvent::Retry { account, message } => {
                self.mail.update(cx, |mail, _| mail.retry(account, message));
                self.show_selected(cx);
            }
            &ReaderEvent::DownloadAnyway { account, message } => {
                self.mail
                    .update(cx, |mail, _| mail.download_anyway(account, message));
                self.show_selected(cx);
            }
            &ReaderEvent::Open(message) => {
                self.opened = Some(message);
                self.show_selected(cx);
                self.mark_shown_read(window, cx);
            }
            &ReaderEvent::Step { next } => self.step(next, window, cx),
            ReaderEvent::Newest => self.open_selected(window, cx),
            ReaderEvent::LoadRemoteContentFrom { sender, load } => {
                let saved = self
                    .mail
                    .update(cx, |mail, _| mail.set_loads_remote_content(sender, *load));
                if let Err(error) = saved {
                    window.push_notification(text!("remote.not_saved", sender = sender, error = error), cx);
                }
            }
            ReaderEvent::Unsubscribe { key, sender, how } => {
                let this = cx.weak_entity();
                let asked = move |window: &mut Window, cx: &mut App| {
                    this.update(cx, |this, cx| this.forget_undo(window, cx)).ok();
                };
                unsubscribe::confirm(
                    self.mail.clone(),
                    *key,
                    sender.clone(),
                    how.clone(),
                    asked,
                    window,
                    cx,
                );
            }
            &ReaderEvent::Answer(answer) => self.answer_invitation(answer, window, cx),
            &ReaderEvent::NotJunk(key) => {
                let message = self.mail.read(cx).store().message_at(key.mailbox, key.uid);
                let row = message.ok().flatten().map(thread_list::found);
                if let (Some(row), Some((account, messages))) =
                    (row, self.messages(key.mailbox, vec![key.uid]))
                {
                    self.mark_junk(vec![(row, account, messages)], false, window, cx);
                    self.show_selected(cx);
                }
            }
            &ReaderEvent::GetKey(account) => self.get_new_key(account, window, cx),
            ReaderEvent::ReviewKey => self.show_settings_at(Area::Encryption, window, cx),
            ReaderEvent::AddContact { name, address } => self.add_contact(name, address, window, cx),
            ReaderEvent::PicturesSetting => {
                self.show_settings(window, cx);
                if let Some(settings) = &self.settings {
                    settings.update(cx, |settings, cx| settings.show_pictures(window, cx));
                }
            }
        }
    }

    fn add_contact(&mut self, name: &str, address: &str, window: &mut Window, cx: &mut Context<Self>) {
        let contact = BookContact {
            name: Some(name)
                .filter(|name| *name != address)
                .unwrap_or_default()
                .to_owned(),
            emails: vec![address.to_owned()],
            ..BookContact::default()
        };
        let added = self
            .mail
            .update(cx, |mail, cx| mail.save_contact(None, &contact, cx));
        if let Err(error) = added {
            window.push_notification(error, cx);
        }
    }

    fn open_first_result(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.list.update(cx, |list, cx| {
            list.focus(window, cx);
            if list.delegate().len() > 0 {
                list.set_selected_index(Some(IndexPath::default()), window, cx);
                thread_list::reveal_cursor(list, window, cx);
            }
        });
        if self.selected_row(cx).is_some() {
            self.show_selected(cx);
            self.mark_shown_read(window, cx);
        }
    }

    /// Fetches the next page of the search from every server that can be reached and has more,
    /// starting the search on each when it is new.
    fn search_on_server(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.search.read(cx).value().trim().to_owned();
        let query = Query::parse(&text);
        if query.is_empty() {
            self.search.update(cx, |search, cx| search.focus(window, cx));
            return;
        }
        let mail = self.mail.read(cx);
        let server = self.server.get_or_insert_with(|| ServerResults {
            searches: mail
                .accounts()
                .iter()
                .filter(|state| state.account.protocol == Protocol::Imap)
                .map(|state| {
                    let account = state.account.id;
                    let mailboxes: Vec<_> = (mail.store().mailboxes(account).unwrap_or_default())
                        .into_iter()
                        .map(|(_, mailbox)| mailbox)
                        .collect();
                    (account, ServerSearch::new(account, &query, &mailboxes))
                })
                .collect(),
            text,
            hits: Vec::new(),
            offline: false,
            fetching: None,
        });
        if server.fetching.is_some() {
            return;
        }
        server.searches.retain(|(_, search)| !search.is_done());
        let (reachable, unreachable): (Vec<_>, Vec<_>) = std::mem::take(&mut server.searches)
            .into_iter()
            .partition(|(account, _)| mail.online(*account));
        server.offline = reachable.is_empty() && !unreachable.is_empty();
        server.searches = unreachable;
        if reachable.is_empty() {
            cx.notify();
            return;
        }
        let pages: Vec<_> = reachable
            .into_iter()
            .map(|(account, search)| {
                let page = self
                    .mail
                    .update(cx, |mail, cx| mail.search_server(account, search, cx));
                (account, page)
            })
            .collect();
        let fetching = cx.spawn_in(window, async move |this, cx| {
            let mut answers = Vec::new();
            for (account, page) in pages {
                answers.push((account, page.await));
            }
            this.update_in(cx, |this, window, cx| this.add_server_pages(answers, window, cx))
                .ok();
        });
        if let Some(server) = &mut self.server {
            server.fetching = Some(fetching);
        }
        cx.notify();
    }

    fn add_server_pages(
        &mut self,
        answers: Vec<(AccountId, ServerPage)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(server) = &mut self.server else {
            return;
        };
        server.fetching = None;
        server.offline = false;
        for (account, answer) in answers {
            let Some((search, page)) = answer else {
                continue;
            };
            server.searches.push((account, search));
            match page {
                Ok(hits) => server.hits.extend(hits),
                Err(Error::Network(_)) => server.offline = true,
                Err(error) => window.push_notification(text!("search.failed", error = said(error)), cx),
            }
        }
        self.refresh(window, cx);
    }

    /// Puts the reader over the list when the window has room for one pane only.
    fn open_reader(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.one_pane && !self.reading {
            self.reading = true;
            self.reader.focus_handle(cx).focus(window, cx);
            cx.notify();
        }
    }

    /// Esc or Back in the reader of a one-pane window: back to the list, at the row and scroll it
    /// had.
    fn close_reader(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let closing = self.one_pane && self.reading;
        if closing {
            self.reading = false;
            self.list.update(cx, |list, cx| list.focus(window, cx));
            cx.notify();
        }
        closing
    }

    /// The list column's width in pixels, as dragged or else as saved.
    pub fn list_width(&self, cx: &App) -> u32 {
        self.dragging_list
            .unwrap_or_else(|| self.mail.read(cx).settings().list_width)
    }

    /// Saves the list column's width, held between 308 and 504 px.
    pub fn save_list_width(&mut self, width: u32, cx: &mut Context<Self>) {
        self.dragging_list = None;
        let saved = self.mail.update(cx, |mail, cx| {
            mail.change_settings(|settings| settings.list_width = width, cx)
        });
        if let Err(error) = saved {
            log::warn!("can't save the list width: {error}");
        }
        cx.notify();
    }

    /// Whether the sheet shows the list and the reader, which settings, the account page and the tab
    /// editor hide.
    pub(crate) fn shows_mail(&self) -> bool {
        self.no_page_open() && self.tab_editor.is_none()
    }

    /// Whether neither settings, the account page nor the address book stands in place of the mail.
    fn no_page_open(&self) -> bool {
        self.settings.is_none() && self.setup.is_none() && self.contacts.is_none()
    }

    /// Whether the list, which most actions take their mail from, is there.
    fn shows_list(&self, cx: &App) -> bool {
        self.no_page_open() && !self.list_covered(cx)
    }

    fn clear_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings.is_some() || self.contacts.is_some() {
            self.close_settings(window, cx);
            return;
        }
        self.search
            .update(cx, |search, cx| search.set_value("", window, cx));
        self.refresh(window, cx);
        self.list.update(cx, |list, cx| list.focus(window, cx));
    }

    /// The marked threads, or the selected one, with the messages of each in its mailbox. Says so
    /// when none of them can be acted on yet.
    fn targets(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<Target> {
        let rows = self.picked_rows(cx);
        self.movable_targets(rows, window, cx)
    }

    /// `targets_of` the rows someone picked, saying so when none of them can be acted on yet.
    fn movable_targets(
        &mut self,
        rows: Vec<ThreadRow>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Target> {
        let picked = !rows.is_empty();
        let targets = self.targets_of(rows, cx);
        if picked && targets.is_empty() {
            window.push_notification(text!("error.still_moving"), cx);
        }
        targets
    }

    /// The marked rows, or the selected one.
    fn picked_rows(&mut self, cx: &mut Context<Self>) -> Vec<ThreadRow> {
        let mut rows = self
            .list
            .update(cx, |list, cx| list.delegate_mut().checked_rows(cx));
        if rows.is_empty() {
            rows.extend(self.selected(cx));
        }
        rows
    }

    /// The first of the marked rows, or the selected one.
    fn first_picked_row(&mut self, cx: &mut Context<Self>) -> Option<ThreadRow> {
        let marked = self
            .list
            .update(cx, |list, cx| list.delegate_mut().first_checked_row(cx));
        marked.or_else(|| self.selected(cx))
    }

    /// The rows `dragged` carries.
    fn dragged_rows(&mut self, dragged: &Dragged, cx: &mut Context<Self>) -> Vec<ThreadRow> {
        match dragged.marked {
            true => self
                .list
                .update(cx, |list, cx| list.delegate_mut().checked_rows(cx)),
            false => vec![dragged.row.clone()],
        }
    }

    fn targets_of(&self, rows: Vec<ThreadRow>, cx: &App) -> Vec<Target> {
        let searching = self.list.read(cx).delegate().searching();
        rows.into_iter()
            .filter_map(|row| {
                let uids = if searching {
                    row.uid.into_iter().collect()
                } else {
                    let thread = self.thread_messages(&row, cx);
                    thread.iter().filter_map(|message| message.uid).collect()
                };
                let (account, messages) = self.messages(row.mailbox, uids)?;
                Some((row, account, messages))
            })
            .collect()
    }

    fn messages(&self, mailbox: MailboxId, uids: Vec<Uid>) -> Option<(AccountId, Messages)> {
        let mailbox = self.account_of(mailbox)?;
        if uids.is_empty() {
            return None;
        }
        let messages = Messages {
            mailbox: mailbox.name.clone(),
            uid_validity: mailbox.uid_validity?,
            uids,
        };
        Some((mailbox.account, messages))
    }

    /// Queues `action`. Moving messages from Drafts to Trash takes the drafts they are the saves of
    /// along, except the one in the compose pane.
    fn queue(
        &mut self,
        account: AccountId,
        action: &MailAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Undo> {
        let named = |name: &str| {
            let mut of_account = self.mailboxes.iter().filter(|mailbox| mailbox.account == account);
            of_account
                .find(|mailbox| mailbox.name == name)
                .map(|mailbox| mailbox.id)
        };
        let trashed = match action {
            MailAction::Move { messages, to } if named(to).is_some_and(|to| self.is_trash(to)) => {
                Some((messages, Some(to.as_str())))
            }
            MailAction::Trash { messages } => Some((messages, None)),
            _ => None,
        };
        let from_drafts = trashed
            .filter(|(messages, _)| named(&messages.mailbox).is_some_and(|mailbox| self.in_drafts(mailbox)));
        let open = self.compose.as_ref().map(|open| open.read(cx).draft_id());
        let queued = self.mail.update(cx, |mail, cx| match from_drafts {
            Some((messages, trash)) => mail.trash_drafts(account, messages, trash, open, cx),
            None => mail.queue(account, action, cx).map_err(said),
        });
        queued
            .inspect_err(|error| window.push_notification(text!("error.did_not_work", error = error), cx))
            .ok()
    }

    /// Queues `action`, which offers no undo, so [`UndoLast`] no longer reaches what came before it.
    /// Returns whether it was queued.
    fn queue_for_good(
        &mut self,
        account: AccountId,
        action: &MailAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let queued = self.queue(account, action, window, cx).is_some();
        if queued {
            self.forget_undo(window, cx);
        }
        queued
    }

    /// Queues `actions`, one gesture, and offers to undo them all with one toast saying `done`.
    fn queue_all(
        &mut self,
        actions: Vec<(AccountId, MailAction)>,
        done: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut undos = Vec::new();
        let mut undo_needs_a_folder_still_to_be_made = false;
        for (account, action) in actions {
            let Some(undo) = self.queue(account, &action, window, cx) else {
                continue;
            };
            undo_needs_a_folder_still_to_be_made |=
                matches!(action, MailAction::Archive { .. } | MailAction::Trash { .. });
            undos.push(undo);
        }
        if undo_needs_a_folder_still_to_be_made {
            self.forget_undo(window, cx);
            push_status(window, done.to_owned(), cx);
        } else if !undos.is_empty() {
            self.offer_undo(Undoable::Change(undos), done.to_owned(), window, cx);
        }
    }

    /// Queues the action `filing` files each batch of `targets` with, or says why it can't be
    /// made.
    fn move_targets(
        &mut self,
        targets: Vec<Target>,
        filing: impl Fn(&Self, AccountId, Messages) -> Result<MailAction, String>,
        verb: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let done = toast_text(verb, subject_of(&targets).as_deref());
        let batches = bulk::grouped(
            targets
                .into_iter()
                .map(|(_, account, messages)| (account, messages)),
        );
        let mut problems: Vec<String> = Vec::new();
        let mut moves = Vec::new();
        let mut already = None;
        for (account, messages) in batches {
            match filing(self, account, messages) {
                Ok(MailAction::Move { messages, to }) if to == messages.mailbox => already = Some(to),
                Ok(action) => moves.push((account, action)),
                Err(problem) if problems.contains(&problem) => {}
                Err(problem) => problems.push(problem),
            }
        }
        let moving = !moves.is_empty();
        self.moved_on = moving;
        self.queue_all(moves, &done, window, cx);
        if let (Some(mailbox), false) = (already, moving) {
            problems.push(text!("move.already_in", mailbox = mailbox).into());
        }
        for problem in problems {
            window.push_notification(problem, cx);
        }
        if moving {
            self.close_reader(window, cx);
        }
    }

    fn offer_undo(
        &mut self,
        undoable: Undoable,
        done: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.last_undo = Some(undoable);
        self.send_window = None;
        let toast = self.undo_toast(done, window, cx);
        window.push_notification(toast, cx);
    }

    fn undo_toast(
        &self,
        done: impl Into<SharedString>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Notification {
        let inbox = cx.weak_entity();
        let undo = move |window: &mut Window, cx: &mut App| {
            inbox
                .update(cx, |inbox, cx| inbox.undo_last(&UndoLast, window, cx))
                .ok();
        };
        undo_toast(window, done, undo, cx)
    }

    /// Leaves [`UndoLast`] nothing to take back.
    fn forget_undo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.last_undo = None;
        self.send_window = None;
        dismiss_undo_toast(window, cx);
    }

    fn undo_last(&mut self, _: &UndoLast, window: &mut Window, cx: &mut Context<Self>) {
        let Some(last) = self.last_undo.take() else {
            return;
        };
        self.forget_undo(window, cx);
        let undone = match last {
            Undoable::Change(undos) => self.mail.update(cx, |mail, cx| {
                let undone = undos.iter().map(|undo| mail.undo(undo, cx));
                undone.fold(Ok(()), Result::and)
            }),
            Undoable::Rules(undos) => {
                let undoing = self.mail.update(cx, |mail, cx| mail.undo_rules(undos, cx));
                cx.spawn_in(window, async move |this, cx| {
                    let undone = undoing.await;
                    this.update_in(cx, |_, window, cx| say_not_undone(undone, window, cx))
                        .ok();
                })
                .detach();
                Ok(())
            }
            Undoable::Tab(deleted) => {
                let restoring = self.mail.update(cx, |mail, cx| mail.restore_tab(deleted, cx));
                cx.spawn_in(window, async move |this, cx| {
                    let restored = restoring.await;
                    this.update_in(cx, |_, window, cx| say_not_undone(restored, window, cx))
                        .ok();
                })
                .detach();
                Ok(())
            }
            Undoable::Send(draft) | Undoable::Scheduled(draft) => {
                match self.mail.update(cx, |mail, cx| mail.unsend(draft, cx)) {
                    Ok(Some(draft)) => {
                        self.open_compose(draft, window, cx);
                        Ok(())
                    }
                    Ok(None) => Err(text!("send.already_on_its_way").into()),
                    Err(error) => Err(error),
                }
            }
            Undoable::Answer(account, draft, _) => {
                match self
                    .mail
                    .update(cx, |mail, cx| mail.delete_scheduled(account, draft, cx))
                {
                    Ok(true) => Ok(()),
                    Ok(false) => Err(text!("meeting.already_on_its_way").into()),
                    Err(error) => Err(error),
                }
            }
            Undoable::Filed(filed) => self.mail.update(cx, |mail, cx| {
                if let Some((sender, before)) = filed.always {
                    mail.always_file(&sender, before)?;
                }
                filed
                    .from
                    .iter()
                    .try_for_each(|(account, from)| mail.undo_category_move(*account, from, cx))
            }),
            Undoable::Snooze(threads) => threads.into_iter().try_for_each(|(account, mailbox, thread)| {
                self.mail
                    .update(cx, |mail, cx| mail.unsnooze(account, mailbox, thread, cx))
            }),
        };
        say_not_undone(undone, window, cx);
    }

    /// Offers to take back the draft just sent until its undo-send window ends.
    fn on_sent(&mut self, sent: Sent, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(at) = sent.scheduled {
            let when = format::when(at, SystemTime::now(), &self.zone);
            self.offer_undo(
                Undoable::Scheduled(sent.draft),
                text!("done.scheduled", when = when),
                window,
                cx,
            );
            return;
        }
        self.offer_unsend(Undoable::Send(sent.draft), sent.draft, sent.window, window, cx);
    }

    /// Offers to take back `draft`, just handed over to be sent, until the `hold` ends.
    fn offer_unsend(
        &mut self,
        undoable: Undoable,
        draft: u64,
        hold: Duration,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let seconds = hold.as_secs().max(1);
        self.last_undo = Some(undoable);
        let mut countdown = self.push_countdown(seconds, window, cx);
        self.send_window = Some(cx.spawn_in(window, async move |this, cx| {
            for left in (1..seconds).rev() {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                if countdown
                    .update(cx, |countdown, cx| countdown.say(sending_in(left), cx))
                    .is_ok()
                {
                    continue;
                }
                let pushed = this.update_in(cx, |this, window, cx| {
                    this.counts_down(draft)
                        .then(|| this.push_countdown(left, window, cx))
                });
                if let Ok(Some(pushed)) = pushed {
                    countdown = pushed;
                }
            }
            let last = hold.saturating_sub(Duration::from_secs(seconds - 1));
            cx.background_executor().timer(last).await;
            this.update_in(cx, |this, window, cx| {
                this.send_window = None;
                if this.counts_down(draft) {
                    this.last_undo = None;
                    let sending = this.mail.read(cx).is_sending(draft);
                    let status = match sending {
                        true => text!("done.sending"),
                        false => text!("done.queued"),
                    };
                    push_status(window, status, cx);
                    this.refresh_scheduled(window, cx);
                }
            })
            .ok();
        }));
    }

    /// Shows the toast of an undo-send window, up until that ends, and returns what it says.
    fn push_countdown(
        &self,
        seconds: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> WeakEntity<ToastMessage> {
        let message = cx.new(|_| ToastMessage::new(sending_in(seconds)));
        let shown = message.downgrade();
        let toast = with_message(self.undo_toast(sending_in(seconds), window, cx), message);
        window.push_notification(toast.autohide(false), cx);
        shown
    }

    fn counts_down(&self, draft: u64) -> bool {
        matches!(self.last_undo, Some(Undoable::Send(held) | Undoable::Answer(_, held, _)) if held == draft)
    }

    /// Ends the undo-send window of `draft` early, as its worker has said what became of it.
    fn end_send_window(&mut self, draft: u64, window: &mut Window, cx: &mut Context<Self>) {
        if self.counts_down(draft) {
            self.forget_undo(window, cx);
        }
    }

    pub(crate) fn set_undo_send(&mut self, seconds: u32, window: &mut Window, cx: &mut Context<Self>) {
        let set = self.mail.update(cx, |mail, _| mail.set_undo_send(seconds));
        let note = match set {
            Ok(()) => undo_send_label(seconds),
            Err(error) => text!("error.did_not_work", error = error),
        };
        window.push_notification(note, cx);
    }

    fn move_to(
        &mut self,
        targets: Vec<Target>,
        role: MailboxRole,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let filing = |this: &Self, account, messages| match (this.folder_for(account, role), role) {
            (Some(mailbox), _) => Ok(MailAction::Move {
                messages,
                to: mailbox.name.clone(),
            }),
            (None, MailboxRole::Archive) => Ok(MailAction::Archive { messages }),
            (None, MailboxRole::Trash) => Ok(MailAction::Trash { messages }),
            (None, _) => Err(text!("move.no_mailbox", mailbox = role_name(role)).into()),
        };
        let done = match role {
            MailboxRole::Archive => text!("done.archived"),
            MailboxRole::Inbox => text!("done.moved_to_inbox"),
            _ => text!("done.moved_to_trash"),
        };
        self.move_targets(targets, filing, &done, window, cx);
    }

    /// Moves the marked threads, or the selected one, to `to`.
    pub(crate) fn move_selection_to(&mut self, to: MailboxId, window: &mut Window, cx: &mut Context<Self>) {
        let targets = self.targets(window, cx);
        self.move_to_mailbox(targets, to, window, cx);
    }

    fn move_dragged(
        &mut self,
        rows: Vec<ThreadRow>,
        to: MailboxId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let targets = self.targets_of(rows, cx);
        self.move_to_mailbox(targets, to, window, cx);
    }

    fn move_to_mailbox(
        &mut self,
        targets: Vec<Target>,
        to: MailboxId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(to) = self.account_of(to).cloned() else {
            return;
        };
        let filing = |_: &Self, account, messages| match account == to.account {
            true => Ok(MailAction::Move {
                messages,
                to: to.name.clone(),
            }),
            false => Err(text!("move.other_account").to_string()),
        };
        self.move_targets(targets, filing, &text!("done.moved"), window, cx);
    }

    fn open_move_picker(&mut self, _: &MoveTo, window: &mut Window, cx: &mut Context<Self>) {
        if window.has_active_dialog(cx) {
            return;
        }
        let targets = self.targets(window, cx);
        let Some((first, account, _)) = targets.first() else {
            return;
        };
        let entries: Vec<_> = self
            .mailboxes
            .iter()
            .filter(|mailbox| mailbox.account == *account && mailbox.id != first.mailbox)
            .map(|mailbox| Entry {
                label: mailbox.label().into(),
                run: Run::Move(mailbox.id),
            })
            .chain(
                self.other_categories(first, cx)
                    .into_iter()
                    .map(|(category, name)| Entry {
                        label: text!("move.category", name = name),
                        run: Run::File(category),
                    }),
            )
            .collect();
        let list = self.list.read(cx).focus_handle(cx);
        palette::open(
            text!("move.placeholder"),
            entries,
            cx.entity().downgrade(),
            list,
            window,
            cx,
        );
    }

    /// The categories `row`, in an Inbox, can be moved to, with their names.
    fn other_categories(&self, row: &ThreadRow, cx: &App) -> Vec<(Category, String)> {
        let mail = self.mail.read(cx);
        let categories = &mail.settings().categories;
        let current = mail
            .store()
            .thread_category(row.mailbox, row.thread)
            .unwrap_or_default();
        let shown = self.categories(Place::Mailbox(row.mailbox), cx);
        shown
            .into_iter()
            .filter(|&category| !categories.listed_in(category).contains(&current))
            .map(|category| (category, category_name(categories, category).into()))
            .collect()
    }

    /// Moves the marked threads, or the selected one, to `category`.
    pub(crate) fn file_selection(&mut self, category: Category, window: &mut Window, cx: &mut Context<Self>) {
        let targets = self.targets(window, cx);
        self.file_under(&targets, category, window, cx);
    }

    /// Moves the rows dropped on the tab of `category` under it.
    pub(crate) fn drop_on_tab(
        &mut self,
        dragged: &Dragged,
        category: Category,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let rows = self.dragged_rows(dragged, cx);
        let targets = self.movable_targets(rows, window, cx);
        self.file_under(&targets, category, window, cx);
    }

    /// Moves those of `targets` that are in an Inbox to `category`, which trains the model, and
    /// offers to undo it and, when they are all from one sender, to always do it.
    fn file_under(
        &mut self,
        targets: &[Target],
        category: Category,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut messages: Vec<(AccountId, Vec<MessageId>)> = Vec::new();
        let mut senders: Vec<(String, String)> = Vec::new();
        for (row, account, _) in targets {
            if !self.is_inbox(row.mailbox) {
                continue;
            }
            let thread = self.thread_messages(row, cx);
            let thread = thread.iter().map(|message| message.id).chain([row.message]);
            match messages.iter_mut().find(|(other, _)| other == account) {
                Some((_, messages)) => messages.extend(thread),
                None => messages.push((*account, thread.collect())),
            }
            senders.extend(
                row.from
                    .iter()
                    .map(|sender| (sender.email.to_lowercase(), format::sender(Some(sender)))),
            );
        }
        if messages.is_empty() {
            return;
        }
        for (_, messages) in &mut messages {
            messages.sort_unstable_by_key(|message| message.0);
            messages.dedup();
        }
        senders.sort_unstable();
        senders.dedup_by(|a, b| a.0 == b.0);
        let moved: Result<Vec<_>, String> = self.mail.update(cx, |mail, cx| {
            let moves = messages.into_iter().map(|(account, messages)| {
                let from = mail.move_to_category(account, &messages, category, cx)?;
                Ok((account, from))
            });
            moves.collect()
        });
        let from = match moved {
            Ok(from) => from,
            Err(error) => {
                self.forget_undo(window, cx);
                window.push_notification(text!("error.did_not_work", error = error), cx);
                return;
            }
        };
        let name = self.category_name(category, cx);
        let done = toast_text(
            &text!("done.moved_to", name = name),
            subject_of(targets).as_deref(),
        );
        self.last_undo = Some(Undoable::Filed(FiledUnder {
            category,
            from,
            always: None,
        }));
        self.send_window = None;
        let inbox = cx.weak_entity();
        let toast = self.undo_toast(done.clone(), window, cx);
        let toast = match <[(String, String); 1]>::try_from(senders) {
            Ok([(sender, name)]) => {
                let offer = text!("category.always_from", name = name);
                let hint = text!("category.always_for_hint", sender = sender);
                with_offer(toast, done, (offer, hint), move |window, cx| {
                    let sender = sender.clone();
                    inbox
                        .update(cx, |inbox, cx| inbox.always_file(sender, window, cx))
                        .ok();
                })
            }
            Err(_) => toast,
        };
        window.push_notification(toast, cx);
        self.close_reader(window, cx);
    }

    fn category_name(&self, category: Category, cx: &App) -> String {
        let categories = &self.mail.read(cx).settings().categories;
        category_name(categories, category).into()
    }

    /// Files all later mail from `sender` as the mail just moved, which Undo takes back with it.
    fn always_file(&mut self, sender: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Undoable::Filed(filed)) = &mut self.last_undo else {
            return;
        };
        let category = filed.category;
        let set = self
            .mail
            .update(cx, |mail, _| mail.always_file(&sender, Some(category)));
        match set {
            Ok(before) => {
                let name = self.category_name(category, cx);
                let done = text!("category.always_in", name = name, sender = sender);
                if let Some(Undoable::Filed(filed)) = &mut self.last_undo {
                    filed.always = Some((sender, before));
                }
                let toast = self.undo_toast(done, window, cx);
                window.push_notification(toast, cx);
            }
            Err(error) => window.push_notification(text!("error.did_not_work", error = error), cx),
        }
    }

    fn toggle_check(&mut self, _: &ToggleCheck, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(row) = self.selected_row(cx) {
            self.toggle_checked(row, cx);
        }
    }

    fn toggle_checked(&self, row: usize, cx: &mut Context<Self>) {
        self.list.update(cx, |list, cx| {
            list.delegate_mut().toggle_checked(row);
            cx.notify();
        });
    }

    pub(crate) fn check_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.list.update(cx, |list, cx| {
            list.delegate_mut().check_all();
            cx.notify();
        });
    }

    fn clear_checked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.list.update(cx, |list, cx| {
            list.delegate_mut().clear_checked();
            list.focus(window, cx);
            cx.notify();
        });
    }

    /// The first mark puts the marked rows in the reader's place, and its focus on the list; the
    /// last one gone shows the message under the cursor again.
    fn follow_marks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let marked = self.list.read(cx).delegate().any_checked();
        if std::mem::replace(&mut self.marked, marked) == marked {
            return;
        }
        if !marked {
            self.mark_shown_read_soon(window, cx);
        } else if self.reader_hidden(cx) && self.reader.focus_handle(cx).contains_focused(window, cx) {
            self.list.update(cx, |list, cx| list.focus(window, cx));
        }
    }

    /// Whether the marked rows are listed in the reader's place.
    fn lists_marked(&self, cx: &App) -> bool {
        !self.one_pane && self.list.read(cx).delegate().any_checked()
    }

    /// The buttons `row` shows while the pointer is on it, for what can be done where it is.
    fn row_buttons(&self, row: &ThreadRow) -> Vec<RowButton> {
        if self.listing == Listing::Snoozed {
            return vec![RowButton::Archive, RowButton::Delete, RowButton::Unsnooze];
        }
        let imported = self.is_imported(row.mailbox);
        if self.holds_junk(row.mailbox) {
            return match imported {
                true => vec![RowButton::Delete],
                false => vec![RowButton::NotJunk, RowButton::Delete],
            };
        }
        match self.account_of(row.mailbox).and_then(MailboxEntry::purpose) {
            Some(MailboxRole::Trash) if imported => vec![RowButton::DeleteForever],
            Some(MailboxRole::Archive) if imported => vec![RowButton::Delete, RowButton::Snooze],
            Some(MailboxRole::Trash) => vec![RowButton::MoveToInbox, RowButton::DeleteForever],
            Some(MailboxRole::Drafts) => vec![RowButton::Delete],
            Some(MailboxRole::Archive) => {
                vec![RowButton::MoveToInbox, RowButton::Delete, RowButton::Snooze]
            }
            _ => vec![RowButton::Archive, RowButton::Delete, RowButton::Snooze],
        }
    }

    /// Runs `button` on the row it is on, and on that row alone.
    fn on_row_button(
        &mut self,
        button: RowButton,
        row: ThreadRow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let targets = self.targets_of(vec![row], cx);
        if targets.is_empty() {
            window.push_notification(text!("error.still_moving"), cx);
            return;
        }
        match button {
            RowButton::Archive => self.move_to(targets, MailboxRole::Archive, window, cx),
            RowButton::Delete | RowButton::DeleteForever => self.delete_targets(targets, window, cx),
            RowButton::MoveToInbox => self.move_to(targets, MailboxRole::Inbox, window, cx),
            RowButton::NotJunk => self.mark_junk(targets, false, window, cx),
            RowButton::Snooze => self.snooze_targets(targets, window, cx),
            RowButton::Unsnooze => self.unsnooze_targets(targets, window, cx),
        }
    }

    fn mark_all_read(&mut self, _: &MarkAllRead, window: &mut Window, cx: &mut Context<Self>) {
        let Listing::Place(place, category) = self.listing else {
            return;
        };
        let mut read = Vec::new();
        let mut actions = Vec::new();
        for mailbox in self.listed_mailboxes(place) {
            let mail = self.mail.read(cx);
            let uids = match category {
                None => mail.store().unread_uids(mailbox).unwrap_or_default(),
                Some(category) => {
                    let filed = mail.settings().categories.listed_in(category);
                    let uids = filed
                        .into_iter()
                        .filter_map(|category| mail.store().unread_uids_filed(mailbox, category).ok());
                    uids.flatten().collect()
                }
            };
            if let Some((account, messages)) = self.messages(mailbox, uids) {
                read.extend(marked_read(
                    account,
                    mailbox,
                    &messages.uids,
                    StoreMode::Add,
                    &seen(),
                ));
                let action = MailAction::Flag {
                    messages,
                    mode: StoreMode::Add,
                    flags: seen(),
                };
                actions.push((account, action));
            }
        }
        self.queue_all(actions, &text!("done.all_read"), window, cx);
        crate::desktop::read(&read, cx);
    }

    /// Adds or removes `flags` on the marked threads, or the selected one, as `mode` says, and
    /// says which it did with `done`'s first or second toast.
    fn set_flag(
        &mut self,
        flags: &Flags,
        mode: impl FnOnce(&[Target]) -> StoreMode,
        done: &[SharedString; 2],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let targets = self.targets(window, cx);
        let mode = mode(&targets);
        let subject = subject_of(&targets);
        let read: Vec<MailKey> = targets
            .iter()
            .flat_map(|(row, account, messages)| {
                marked_read(*account, row.mailbox, &messages.uids, mode, flags)
            })
            .collect();
        let batches = bulk::grouped(
            targets
                .into_iter()
                .map(|(_, account, messages)| (account, messages)),
        );
        let flags_of = |messages| MailAction::Flag {
            messages,
            mode,
            flags: flags.clone(),
        };
        let actions = batches
            .into_iter()
            .map(|(account, messages)| (account, flags_of(messages)))
            .collect();
        let done = match mode {
            StoreMode::Add => &done[0],
            _ => &done[1],
        };
        self.queue_all(actions, &toast_text(done, subject.as_deref()), window, cx);
        crate::desktop::read(&read, cx);
    }

    fn archive(&mut self, _: &Archive, window: &mut Window, cx: &mut Context<Self>) {
        let targets = self.targets(window, cx);
        self.move_to(targets, MailboxRole::Archive, window, cx);
    }

    fn delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<Self>) {
        if self.shows_draft(cx) {
            self.delete_selected_draft(window, cx);
            return;
        }
        let targets = self.targets(window, cx);
        self.delete_targets(targets, window, cx);
    }

    /// Moves `targets` to Trash, or deletes them for good, after asking, when they are all there.
    fn delete_targets(&mut self, targets: Vec<Target>, window: &mut Window, cx: &mut Context<Self>) {
        if targets.is_empty() || !targets.iter().all(|(row, ..)| self.is_trash(row.mailbox)) {
            self.move_to(targets, MailboxRole::Trash, window, cx);
            return;
        }
        let doomed = bulk::grouped(
            targets
                .into_iter()
                .map(|(_, account, messages)| (account, messages)),
        );
        let verb = (text!("delete.forever_ask"), text!("action.delete_forever"));
        self.delete_for_good(doomed, verb, window, cx);
    }

    fn empty_trash(&mut self, _: &EmptyTrash, window: &mut Window, cx: &mut Context<Self>) {
        let doomed = self
            .trash_listed()
            .into_iter()
            .filter_map(|mailbox| {
                let uids = self.mail.read(cx).store().uids(mailbox).unwrap_or_default();
                self.messages(mailbox, uids)
            })
            .collect();
        let verb = (text!("delete.empty_trash_ask"), text!("action.empty_trash"));
        self.delete_for_good(doomed, verb, window, cx);
    }

    /// Deletes `doomed` from the server and here, once the user answers `ask` with `verb`.
    fn delete_for_good(
        &mut self,
        doomed: Vec<(AccountId, Messages)>,
        (ask, verb): (SharedString, SharedString),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if window.has_active_dialog(cx) {
            return;
        }
        let count: usize = doomed.iter().map(|(_, messages)| messages.uids.len()).sum();
        if count == 0 {
            window.push_notification(text!("error.still_moving"), cx);
            return;
        }
        let description = match doomed.iter().all(|(account, _)| *account == IMPORTED) {
            true => plural!("delete.here", count),
            false => plural!("delete.server", count),
        };
        let this = cx.weak_entity();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (this, doomed) = (this.clone(), doomed.clone());
            alert
                .title(ask.clone())
                .description(description.clone())
                .ok_text(verb.clone())
                .ok_variant(ButtonVariant::Danger)
                .cancel_text(text!("delete.keep"))
                .show_cancel(true)
                .on_ok(move |_, window, cx| {
                    let (this, doomed) = (this.clone(), doomed.clone());
                    window.defer(cx, move |window, cx| {
                        this.update(cx, |this, cx| {
                            let mut queued = false;
                            for (account, messages) in doomed {
                                let delete = MailAction::Delete { messages };
                                queued |= this.queue_for_good(account, &delete, window, cx);
                            }
                            if queued {
                                push_status(window, plural!("done.deleted", count), cx);
                                this.close_reader(window, cx);
                            }
                        })
                        .ok();
                    });
                    true
                })
        });
    }

    fn in_drafts(&self, mailbox: MailboxId) -> bool {
        self.account_of(mailbox)
            .is_some_and(|mailbox| mailbox.purpose() == Some(MailboxRole::Drafts))
    }

    fn is_trash(&self, mailbox: MailboxId) -> bool {
        self.account_of(mailbox).is_some_and(|mailbox| {
            mailbox.purpose() == Some(MailboxRole::Trash)
                || self
                    .folder_for(mailbox.account, MailboxRole::Trash)
                    .is_some_and(|trash| trash.id == mailbox.id)
        })
    }

    /// The mailbox of `account` for `role`: the one with it, or with none, the one that takes it
    /// by its name once the folders are listed again, as a store from an older version has.
    fn folder_for(&self, account: AccountId, role: MailboxRole) -> Option<&MailboxEntry> {
        let of_account = || self.mailboxes.iter().filter(|m| m.account == account);
        of_account().find(|m| m.role == Some(role)).or_else(|| {
            role.usual_names().iter().find_map(|name| {
                of_account().find(|m| {
                    m.purpose().is_none() && m.uid_validity.is_some() && m.name.eq_ignore_ascii_case(name)
                })
            })
        })
    }

    /// The Trash mailboxes the list shows, or none when it shows anything else.
    fn trash_listed(&self) -> Vec<MailboxId> {
        let Listing::Place(place, _) = self.listing else {
            return Vec::new();
        };
        let mut listed: Vec<_> = self.listed_mailboxes(place).into_iter().collect();
        listed.retain(|&mailbox| self.is_trash(mailbox));
        listed
    }

    /// Marks `targets` as junk and moves them to Junk, or as not junk and moves those in Junk to
    /// the Inbox. The junk filter learns from it.
    fn mark_junk(&mut self, targets: Vec<Target>, junk: bool, window: &mut Window, cx: &mut Context<Self>) {
        let from_junk = targets
            .iter()
            .any(|(row, ..)| self.holds_junk(row.mailbox) && !self.is_imported(row.mailbox));
        let done = match (junk, from_junk) {
            (true, _) => text!("done.moved_to_junk"),
            (false, true) => text!("done.moved_to_inbox"),
            (false, false) => text!("done.not_junk"),
        };
        let done = toast_text(&done, subject_of(&targets).as_deref());
        let batches = bulk::grouped(
            targets
                .into_iter()
                .filter(|(row, ..)| !(junk && self.holds_junk(row.mailbox)))
                .map(|(_, account, messages)| (account, messages)),
        );
        let actions: Vec<_> = batches
            .into_iter()
            .map(|(account, messages)| (account, MailAction::Junk { messages, junk }))
            .collect();
        let moving = (junk || from_junk) && !actions.is_empty();
        self.queue_all(actions, &done, window, cx);
        if moving {
            self.close_reader(window, cx);
        }
    }

    /// The context menu of `rows` in the list.
    fn fill_row_menu(inbox: &Entity<Self>, rows: &[ThreadRow], menu: PopupMenu, cx: &App) -> PopupMenu {
        if rows.is_empty() {
            return menu;
        }
        type Act = fn(&mut Inbox, Vec<Target>, &mut Window, &mut Context<Inbox>);
        let item = |label: SharedString, icon, action: Box<dyn gpui_kit::Action>, act: Act| {
            let (inbox, rows) = (inbox.downgrade(), rows.to_vec());
            PopupMenuItem::new(label)
                .icon(Icon::new(icon))
                .action(action)
                .on_click(move |_, window, cx| {
                    inbox
                        .update(cx, |inbox, cx| {
                            let targets = inbox.targets_of(rows.clone(), cx);
                            act(inbox, targets, window, cx);
                        })
                        .ok();
                })
        };
        let in_junk = rows.iter().any(|row| inbox.read(cx).holds_junk(row.mailbox));
        let junk = match in_junk {
            true => item(
                text!("action.not_junk"),
                IconName::Inbox,
                Box::new(NotJunk),
                |inbox, targets, window, cx| inbox.mark_junk(targets, false, window, cx),
            ),
            false => item(
                text!("action.junk"),
                IconName::OctagonAlert,
                Box::new(Junk),
                |inbox, targets, window, cx| inbox.mark_junk(targets, true, window, cx),
            ),
        };
        let categories = inbox.read(cx).other_categories(&rows[0], cx);
        let categories = categories.into_iter().map(|(category, name)| {
            let (inbox, rows) = (inbox.downgrade(), rows.to_vec());
            PopupMenuItem::new(text!("category.move_to", name = name)).on_click(move |_, window, cx| {
                inbox
                    .update(cx, |inbox, cx| {
                        let targets = inbox.targets_of(rows.clone(), cx);
                        inbox.file_under(&targets, category, window, cx);
                    })
                    .ok();
            })
        });
        let menu = menu
            .item(item(
                text!("action.archive"),
                IconName::Archive,
                Box::new(Archive),
                |inbox, targets, window, cx| inbox.move_to(targets, MailboxRole::Archive, window, cx),
            ))
            .item(item(
                match rows.iter().all(|row| inbox.read(cx).is_trash(row.mailbox)) {
                    true => text!("action.delete_forever"),
                    false => text!("action.delete"),
                },
                IconName::Trash,
                Box::new(Delete),
                Inbox::delete_targets,
            ));
        let menu = categories.fold(menu, PopupMenu::item);
        match rows
            .iter()
            .all(|row| inbox.read(cx).is_imported_junk(row.mailbox))
        {
            true => menu,
            false => menu.item(junk),
        }
    }

    /// Asks when to bring the marked threads, or the selected one, back, then snoozes them.
    fn snooze(&mut self, _: &Snooze, window: &mut Window, cx: &mut Context<Self>) {
        let targets = self.targets(window, cx);
        self.snooze_targets(targets, window, cx);
    }

    fn snooze_targets(&mut self, targets: Vec<Target>, window: &mut Window, cx: &mut Context<Self>) {
        let subject = subject_of(&targets);
        let targets: Vec<_> = targets
            .into_iter()
            .map(|(row, account, _)| (account, row.mailbox, row.thread))
            .collect();
        if targets.is_empty() {
            return;
        }
        let snoozed_again = self.listing == Listing::Snoozed;
        let this = cx.weak_entity();
        crate::later::pick(
            text!("snooze.until"),
            text!("action.snooze"),
            move |until, window, cx| {
                this.update(cx, |this, cx| {
                    this.snooze_until(
                        targets.clone(),
                        subject.as_deref(),
                        until,
                        snoozed_again,
                        window,
                        cx,
                    );
                })
                .ok();
            },
            window,
            cx,
        );
    }

    fn snooze_until(
        &mut self,
        targets: Vec<(AccountId, MailboxId, ThreadId)>,
        subject: Option<&str>,
        until: SystemTime,
        snoozed_again: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let snoozed = targets.iter().try_for_each(|&(account, mailbox, thread)| {
            self.mail
                .update(cx, |mail, cx| mail.snooze(account, mailbox, thread, until, cx))
        });
        let done = toast_text(
            &text!(
                "done.snoozed",
                when = format::when(until, SystemTime::now(), &self.zone)
            ),
            subject,
        );
        match snoozed {
            Err(error) => {
                self.forget_undo(window, cx);
                window.push_notification(text!("error.did_not_work", error = error), cx);
            }
            // Undo would wake a thread snoozed again rather than give it its former time.
            Ok(()) if snoozed_again => {
                self.forget_undo(window, cx);
                push_status(window, done, cx);
            }
            Ok(()) => self.offer_undo(Undoable::Snooze(targets), done, window, cx),
        }
    }

    fn unsnooze(&mut self, _: &Unsnooze, window: &mut Window, cx: &mut Context<Self>) {
        if self.listing != Listing::Snoozed {
            return;
        }
        let targets = self.targets(window, cx);
        self.unsnooze_targets(targets, window, cx);
    }

    fn unsnooze_targets(&mut self, targets: Vec<Target>, window: &mut Window, cx: &mut Context<Self>) {
        if !targets.is_empty() {
            self.forget_undo(window, cx);
        }
        for (row, account, _) in targets {
            let unsnoozed = self
                .mail
                .update(cx, |mail, cx| mail.unsnooze(account, row.mailbox, row.thread, cx));
            if let Err(error) = unsnoozed {
                window.push_notification(text!("error.did_not_work", error = error), cx);
                return;
            }
        }
    }

    /// Lists Scheduled again, if it is shown.
    fn refresh_scheduled(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.listing == Listing::Scheduled {
            self.refresh(window, cx);
        }
    }

    /// The draft selected in the list: a message handed over to be sent, or one only this computer
    /// has.
    fn selected_draft<'a>(&self, cx: &'a App) -> Option<(&'a LocalDraft, DraftState)> {
        let list = self.list.read(cx).delegate();
        list.draft(list.cursor()?)
    }

    /// Opens the selected draft to edit, taking a scheduled one back from being sent.
    fn edit_selected_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.listing == Listing::Scheduled {
            self.edit_scheduled(window, cx);
            return;
        }
        let Some(id) = self.selected_draft(cx).map(|(draft, _)| draft.id) else {
            return;
        };
        if self.open_drafts.get(id).is_some() {
            self.show_draft(id, window, cx);
            return;
        }
        self.leave_compose(window, cx, move |this, window, cx| {
            let latest = this.mail.read(cx).store().draft_without_images(id).ok().flatten();
            match latest.filter(|draft| !draft.sending) {
                Some(draft) => this.open_compose(draft, window, cx),
                None => this.refresh(window, cx),
            }
        });
    }

    /// Takes the selected scheduled message back from being sent and opens it to edit.
    fn edit_scheduled(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((draft, _)) = self.selected_draft(cx) {
            self.edit_handed_over(draft.id, window, cx);
        }
    }

    /// Takes `draft` back from being sent and opens it to edit, unless it is on its way.
    fn edit_handed_over(&mut self, draft: u64, window: &mut Window, cx: &mut Context<Self>) {
        match self.mail.update(cx, |mail, cx| mail.unsend(draft, cx)) {
            Ok(Some(draft)) => {
                self.forget_undo(window, cx);
                self.refresh(window, cx);
                self.open_compose(draft, window, cx);
                window.push_notification(text!("scheduled.taken_back"), cx);
            }
            Ok(None) => self.already_on_its_way(window, cx),
            Err(error) => window.push_notification(text!("error.did_not_work", error = error), cx),
        }
    }

    fn already_on_its_way(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.push_notification(text!("scheduled.on_its_way"), cx);
        self.refresh_scheduled(window, cx);
    }

    /// Deletes the selected draft, after asking: a scheduled one is then never sent.
    fn delete_selected_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((draft, _)) = self.selected_draft(cx) else {
            return;
        };
        let (account, id) = (draft.account, draft.id);
        let title = text!(
            "delete.draft",
            subject = format::subject(Some(draft.subject.as_str()))
        );
        let scheduled = self.listing == Listing::Scheduled;
        let description = match scheduled {
            true => text!("delete.scheduled_note"),
            false => text!("delete.kept_here_note"),
        };
        if window.has_active_dialog(cx) {
            return;
        }
        let this = cx.weak_entity();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let this = this.clone();
            alert
                .title(title.clone())
                .description(description.clone())
                .ok_text(text!("action.delete"))
                .ok_variant(ButtonVariant::Danger)
                .cancel_text(text!("delete.keep_it"))
                .show_cancel(true)
                .on_ok(move |_, window, cx| {
                    this.update(cx, |this, cx| {
                        if !scheduled {
                            this.discard_kept_here(account, id, window, cx);
                            return;
                        }
                        let deleted = this
                            .mail
                            .update(cx, |mail, cx| mail.delete_scheduled(account, id, cx));
                        match deleted {
                            Ok(true) => {
                                this.forget_undo(window, cx);
                                this.refresh(window, cx);
                            }
                            Ok(false) => this.already_on_its_way(window, cx),
                            Err(error) => {
                                window.push_notification(text!("error.did_not_work", error = error), cx);
                            }
                        }
                    })
                    .ok();
                    true
                })
        });
    }

    /// Deletes a draft only this computer has, closing the pane it is written in, which would keep
    /// it again.
    fn discard_kept_here(
        &mut self,
        account: AccountId,
        draft: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let written = |compose: &Entity<Compose>| compose.read(cx).draft_id() == draft;
        if self.compose.as_ref().is_some_and(written) {
            self.close_compose(cx);
            self.list.update(cx, |list, cx| list.focus(window, cx));
        }
        self.mail
            .update(cx, |mail, cx| mail.discard_draft(account, draft, cx));
        self.forget_undo(window, cx);
    }

    fn toggle_flag(&mut self, _: &ToggleFlag, window: &mut Window, cx: &mut Context<Self>) {
        let flagged = Flags {
            flagged: true,
            ..Flags::default()
        };
        let mode = |targets: &[Target]| bulk::flag_mode(targets.iter().map(|(row, ..)| row.flagged));
        self.set_flag(
            &flagged,
            mode,
            &[text!("done.flagged"), text!("done.unflagged")],
            window,
            cx,
        );
    }

    fn toggle_read(&mut self, _: &ToggleRead, window: &mut Window, cx: &mut Context<Self>) {
        self.marking_read = None;
        let mode = |targets: &[Target]| bulk::read_mode(targets.iter().map(|(row, ..)| row.unread));
        self.set_flag(
            &seen(),
            mode,
            &[text!("done.read"), text!("done.unread")],
            window,
            cx,
        );
    }

    fn mark_shown_read_soon(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(shown) = self.reader.read(cx).shown() else {
            return;
        };
        let marking = cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(MARK_READ_AFTER).await;
            this.update_in(cx, |this, window, cx| {
                this.marking_read = None;
                if this.reader.read(cx).shown() == Some(shown) {
                    this.mark_shown_read(window, cx);
                }
            })
            .ok();
        });
        self.marking_read = Some(marking);
    }

    fn mark_shown_read(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.marking_read = None;
        let Some(key) = self.reader.read(cx).key().filter(|_| !self.reader_hidden(cx)) else {
            return;
        };
        crate::desktop::read(&[key], cx);
        let store = self.mail.read(cx).store();
        let shown = store.message_at(key.mailbox, key.uid).ok().flatten();
        let unread = shown.is_some_and(|message| !message.flags.seen);
        if !unread {
            return;
        }
        if let Some((account, messages)) = self.messages(key.mailbox, vec![key.uid]) {
            let action = MailAction::Flag {
                messages,
                mode: StoreMode::Add,
                flags: seen(),
            };
            self.queue(account, &action, window, cx);
        }
    }

    /// The account a new message comes from: the shown mailbox's, or the first.
    fn sending_account(&self, cx: &App) -> Option<AccountId> {
        let shown = self
            .current_mailbox()
            .and_then(|current| self.account_of(current))
            .map(|mailbox| mailbox.account);
        self.writes_from(shown, cx)
    }

    /// `account`, or the first one where it can't send: imported mail is in none that can.
    fn writes_from(&self, account: Option<AccountId>, cx: &App) -> Option<AccountId> {
        let accounts = self.mail.read(cx).accounts();
        let sends = accounts.iter().find(|state| Some(state.account.id) == account);
        sends.or(accounts.first()).map(|state| state.account.id)
    }

    /// Opens a new message beside those already open, but not over the first launch. Settings, the
    /// account page, the tab editor and an answer being written are left for it. That account's new
    /// message nobody has written in yet is gone to instead, and another account's makes way: there is
    /// never more than one.
    pub(crate) fn new_message(&mut self, _: &NewMessage, window: &mut Window, cx: &mut Context<Self>) {
        self.write_to(None, window, cx);
    }

    /// Opens a new message as [`Inbox::new_message`] does, or one of its own to `to`.
    fn write_to(&mut self, to: Option<Address>, window: &mut Window, cx: &mut Context<Self>) {
        if self.onboarding.is_some() {
            return;
        }
        let Some(account) = self.sending_account(cx) else {
            return;
        };
        self.leave_settings(cx);
        if to.is_none()
            && let Some(open) = &self.compose
            && open.read(cx).is_untouched_new(account)
        {
            open.update(cx, |open, cx| open.edit_recipients(window, cx));
            cx.notify();
            return;
        }
        self.leave_compose(window, cx, move |this, window, cx| match to {
            Some(to) => {
                let id = this.mail.update(cx, |mail, _| mail.new_draft_id());
                if let Some(draft) = this.blank_draft(id, account, vec![to], cx) {
                    this.open_compose(draft, window, cx);
                }
            }
            None => this.open_blank(account, window, cx),
        });
    }

    /// Opens the new message of `account` nobody has written in yet, or another.
    fn open_blank(&mut self, account: AccountId, window: &mut Window, cx: &mut Context<Self>) {
        let blank = self.open_drafts.all().iter().find(|draft| draft.is_new());
        let id = match blank.map(|draft| (draft.id, draft.account)) {
            Some((id, own)) if own == account => id,
            other => {
                if let Some((id, _)) = other {
                    self.open_drafts.remove(id);
                }
                self.mail.update(cx, |mail, _| mail.new_draft_id())
            }
        };
        if let Some(draft) = self.blank_draft(id, account, Vec::new(), cx) {
            self.open_compose(draft, window, cx);
        }
    }

    /// A new message of `account` to `to`, with nothing else in it.
    fn blank_draft(&self, id: u64, account: AccountId, to: Vec<Address>, cx: &App) -> Option<LocalDraft> {
        let mail = self.mail.read(cx);
        let state = mail.accounts().iter().find(|state| state.account.id == account)?;
        let draft = mail_mime::Draft {
            to,
            rich: !mail.settings().compose_plain,
            ..mail_mime::Draft::new(&state.account.identities.default_identity())
        };
        Some(compose::local_draft(id, account, None, draft))
    }

    /// Opens the draft answering the message in the reader that way, the one being written or a
    /// new one with its headers and quote, once the message is read off the UI thread.
    fn answer(&mut self, answer: Answer, window: &mut Window, cx: &mut Context<Self>) {
        let Some((key, message)) = self.reader.read(cx).shown() else {
            return;
        };
        let Some(account) = self.writes_from(Some(key.account), cx) else {
            return;
        };
        let wanted = Some((message, answer));
        if let Some(open) = &self.compose
            && open.read(cx).answering() == wanted
        {
            open.update(cx, |open, cx| open.focus_where_left(window, cx));
            return;
        }
        if let Some(open) = self
            .open_drafts
            .all()
            .iter()
            .find(|draft| draft.answers == wanted)
        {
            self.show_draft(open.id, window, cx);
            return;
        }
        self.leave_compose(window, cx, move |this, window, cx| {
            this.open_answer(account, message, answer, window, cx);
        });
    }

    /// [`Self::answer`] to `message`, from `account`.
    fn open_answer(
        &mut self,
        account: AccountId,
        message: MessageId,
        answer: Answer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mail = self.mail.read(cx);
        if let Some(draft) = mail.draft_for(account, Some((message, answer))) {
            self.open_compose(draft, window, cx);
            return;
        }
        let Some(state) = mail.accounts().iter().find(|state| state.account.id == account) else {
            return;
        };
        let identities = state.account.identities.clone();
        let rich = !mail.settings().compose_plain;
        let bodies = mail.bodies();
        let id = self.mail.update(cx, |mail, _| mail.new_draft_id());
        let preparing = cx.background_spawn(async move {
            let original = bodies.open(message)?.ok_or(text!("reader.answer_undownloaded"))?;
            let answers = (message, answer);
            Ok::<_, String>(compose::answer(
                id,
                account,
                answers,
                &original,
                &identities,
                rich,
            ))
        });
        self.opening = Some(cx.spawn_in(window, async move |this, cx| {
            let prepared = preparing.await;
            this.update_in(cx, |this, window, cx| {
                this.opening = None;
                match prepared {
                    Ok(draft) => this.open_compose(draft, window, cx),
                    Err(problem) => window.push_notification(problem, cx),
                }
            })
            .ok();
        }));
    }

    /// Opens the message shown in Drafts for editing: the draft kept here that it is the save of,
    /// taken back first if it waits to be sent, else a draft made from the message, whose next
    /// save replaces it on the server.
    fn edit_draft(&mut self, _: &EditDraft, window: &mut Window, cx: &mut Context<Self>) {
        if self.shows_draft(cx) {
            self.edit_selected_draft(window, cx);
            return;
        }
        let Some((key, message)) = self.reader.read(cx).shown() else {
            return;
        };
        let Some(copy) = self.mail.read(cx).in_drafts(key) else {
            window.push_notification(text!("drafts.only"), cx);
            return;
        };
        if let InDrafts::Kept(draft) = &copy
            && draft.sending
        {
            self.edit_handed_over(draft.id, window, cx);
            return;
        }
        self.leave_compose(window, cx, move |this, window, cx| {
            this.open_saved(key, message, copy, window, cx);
        });
    }

    /// [`Self::edit_draft`] on `message`, the save at `key` of `copy`.
    fn open_saved(
        &mut self,
        key: MailKey,
        message: MessageId,
        copy: InDrafts,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mail = self.mail.read(cx);
        // Closing the pane may have just kept newer typing in this very draft.
        let copy = match mail.in_drafts(key).unwrap_or(copy) {
            InDrafts::Kept(draft) => {
                self.open_compose(*draft, window, cx);
                return;
            }
            InDrafts::Elsewhere(copy) => copy,
        };
        let Some(state) = mail
            .accounts()
            .iter()
            .find(|state| state.account.id == key.account)
        else {
            return;
        };
        let identities = state.account.identities.clone();
        let bodies = mail.bodies();
        let preparing = cx.background_spawn(async move {
            let saved = bodies.open(message)?.ok_or(text!("reader.edit_undownloaded"))?;
            compose::editable(&saved, &identities).map_err(said)
        });
        self.opening = Some(cx.spawn_in(window, async move |this, cx| {
            let prepared = preparing.await;
            this.update_in(cx, |this, window, cx| {
                this.opening = None;
                match prepared {
                    Ok(draft) => {
                        let id = this.mail.update(cx, |mail, _| mail.new_draft_id());
                        let draft = compose::local_draft(id, key.account, None, draft);
                        let adopted = this.mail.update(cx, |mail, _| mail.adopt_draft(&draft, copy));
                        match adopted {
                            Ok(()) => this.open_compose(draft, window, cx),
                            Err(problem) => window.push_notification(problem, cx),
                        }
                    }
                    Err(problem) => {
                        this.open_reader(window, cx);
                        window.push_notification(problem, cx);
                    }
                }
            })
            .ok();
        }));
    }

    /// Whether the message shown is in Drafts and is here to be written on.
    fn opens_as_draft(&self, cx: &mut Context<Self>) -> bool {
        let Some((key, message)) = self.reader.read(cx).shown() else {
            return false;
        };
        self.in_drafts(key.mailbox)
            && self.mail.update(cx, |mail, _| {
                matches!(mail.in_drafts(key), Some(InDrafts::Kept(_)))
                    || matches!(mail.body(key.account, message), BodyState::Downloaded)
            })
    }

    /// The message being written in the sheet: an answer, or a new one that opened in the reader.
    fn in_reader(&self, cx: &App) -> Option<&Entity<Compose>> {
        self.compose.as_ref().filter(|open| !open.read(cx).floats())
    }

    /// The draft of the strip being written, wherever it stands.
    fn strip_open(&self, cx: &App) -> Option<&Entity<Compose>> {
        self.compose.as_ref().filter(|open| open.read(cx).in_strip())
    }

    /// The reply or forward being written under its message.
    fn reply_in_reader(&self, cx: &App) -> Option<&Entity<Compose>> {
        self.compose.as_ref().filter(|open| !open.read(cx).in_strip())
    }

    /// The new message being written, in the panel over the window.
    pub(crate) fn panel(&self, cx: &App) -> Option<&Entity<Compose>> {
        self.compose.as_ref().filter(|open| open.read(cx).floats())
    }

    /// Something other than a message the user opened takes the sheet.
    fn covered(&self, cx: &App) -> bool {
        self.tab_editor.is_some()
            || self.in_reader(cx).is_some()
            || self.mail.read(cx).pending_agent_send().is_some()
    }

    /// The panel stands large over the scrim, so nothing behind it may act.
    fn large(&self, cx: &App) -> bool {
        self.panel(cx).is_some_and(|panel| panel.read(cx).is_large())
    }

    /// Whether the user can act on the list's selection and the message shown: not while Settings,
    /// the account page, an open tab or a new message in Large hides them.
    fn acts_on_mail(&self, cx: &App) -> bool {
        self.shows_list(cx) && !self.large(cx)
    }

    /// Takes a new message in Large back to its panel, for what is behind it to be used.
    fn leave_large(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.large(cx)
            && let Some(panel) = self.compose.clone()
        {
            panel.update(cx, |panel, cx| panel.toggle_large(window, cx));
        }
    }

    /// Whether something else is on screen in the reader's place: a message being written, unless
    /// it answers the one shown, an agent's send to approve, the marked rows, or the list of a
    /// one-pane window.
    fn reader_hidden(&self, cx: &App) -> bool {
        if self.tab_editor.is_some() {
            return true;
        }
        if let Some(compose) = self.in_reader(cx) {
            let shown = self.reader.read(cx).shown().map(|(_, message)| message);
            return shown.is_none() || compose.read(cx).answers() != shown;
        }
        self.mail.read(cx).pending_agent_send().is_some()
            || self.lists_marked(cx)
            || self.one_pane && !self.reading
    }

    /// Takes what is written over the message shown out of its way, keeping its draft, then does `then`: a
    /// reply goes to the strip, and a panel stays.
    fn uncover_reader(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        self.leave_large(window, cx);
        if self.in_reader(cx).is_none() || !self.reader_hidden(cx) {
            then(self, window, cx);
            return;
        }
        self.minimise_reply(window, cx, |this, window, cx| {
            this.list.update(cx, |list, cx| list.focus(window, cx));
            cx.notify();
            then(this, window, cx);
        });
    }

    /// [`Self::leave_compose`], with a reply under its message kept in the strip.
    fn minimise_reply(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let reply = self.reply_in_reader(cx).cloned();
        self.leave_compose(window, cx, |this, window, cx| {
            if let Some(reply) = reply {
                this.open_drafts.bring(reply.read(cx).as_open(cx));
            }
            then(this, window, cx);
        });
    }

    /// Takes a reply to the strip once another message is shown where its own was.
    fn follow_reply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(reply) = self.reply_in_reader(cx).map(|open| open.read(cx)) else {
            return;
        };
        let (id, original) = (reply.draft_id(), reply.answers());
        let Some((_, shown)) = self.reader.read(cx).shown() else {
            return;
        };
        if original == Some(shown) {
            self.reply_under = Some(id);
        } else if self.reply_under == Some(id) && self.leaving.is_none() {
            // Changed from elsewhere under the writer: what is typed next must not act on mail.
            if self
                .compose
                .as_ref()
                .is_some_and(|open| open.focus_handle(cx).contains_focused(window, cx))
            {
                self.move_to_panel(window, cx);
            } else {
                self.minimise_reply(window, cx, |_, _, cx| cx.notify());
            }
        }
    }

    fn pop_out(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(reply) = self.reply_in_reader(cx).cloned() {
            reply.update(cx, |reply, cx| reply.focus_text(window, cx));
            self.move_to_panel(window, cx);
        }
    }

    /// Moves the reply under its message to the panel, editor and all.
    fn move_to_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(reply) = self.reply_in_reader(cx).cloned() else {
            return;
        };
        let corner = self.panel_corner(cx);
        self.reading |= self.one_pane && !self.reader_hidden(cx);
        reply.update(cx, |reply, cx| {
            reply.stand(Stands::Panel(corner));
            cx.notify();
        });
        self.open_drafts.bring(reply.read(cx).as_open(cx));
        self.sinking = None;
        self.panel_rises = !window.last_input_was_keyboard();
        cx.notify();
    }

    /// Drops the editor of the draft in front, then does `then`, which puts something else in its place:
    /// a draft of the strip stays open there, a reply under its message in Drafts alone. Typing not in the
    /// store yet is kept there first, off the UI thread, with the editor open meanwhile; what is asked for
    /// last is what happens then. A draft that can't be saved stays and asks instead.
    fn leave_compose(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        self.forget_asked();
        let Some(open) = self.compose.clone() else {
            then(self, window, cx);
            return;
        };
        if open.read(cx).is_unkept() {
            let keeping = open.update(cx, Compose::keep);
            self.leaving = Some(cx.spawn_in(window, async move |this, cx| {
                let kept = keeping.await;
                this.update_in(cx, |this, window, cx| match kept {
                    Ok(()) => this.leave_compose(window, cx, then),
                    Err(_) => open.update(cx, |open, cx| open.ask_unsaved(window, cx)),
                })
                .ok();
            }));
            return;
        }
        let writing = open.focus_handle(cx).contains_focused(window, cx);
        self.close_compose(cx);
        if writing {
            self.focus_beside(window, cx);
        }
        then(self, window, cx);
    }

    /// Drops what was to happen once the store answered: what is asked for now takes its place.
    fn forget_asked(&mut self) {
        self.leaving = None;
        self.coming = None;
    }

    /// Keeps the draft in front, typing of the last few seconds included, and drops its editor, so the
    /// draft read from the store next is the latest.
    fn close_compose(&mut self, cx: &mut Context<Self>) {
        self.note_front(cx);
        self.compose_events.clear();
        if let Some(open) = self.compose.take() {
            open.update(cx, Compose::put_away);
        }
    }

    /// Has the strip know the draft in front as it stands.
    fn note_front(&mut self, cx: &App) {
        if let Some(open) = &self.compose {
            self.open_drafts.note(&open.read(cx).as_open(cx));
        }
    }

    /// Opens `draft` in front of the others: a new message where Settings say, at the tab it has if it is
    /// open already.
    fn open_compose(&mut self, draft: LocalDraft, window: &mut Window, cx: &mut Context<Self>) {
        self.open_compose_at(draft, None, window, cx);
    }

    /// [`Self::open_compose`], where the draft it takes the place of `stood`. The images of a draft read
    /// without them are read first, off the UI thread: it never opens without them, since keeping it
    /// would then drop them.
    fn open_compose_at(
        &mut self,
        draft: LocalDraft,
        stood: Option<Stands>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mail = self.mail.read(cx);
        let unread = draft.inline.is_empty().then(|| mail.draft_images(draft.id, cx));
        let Some(images) = unread.flatten() else {
            self.leave_compose(window, cx, move |this, window, cx| {
                this.place_compose(draft, stood, window, cx);
            });
            return;
        };
        self.opening = Some(cx.spawn_in(window, async move |this, cx| {
            let images = images.await;
            this.update_in(cx, |this, window, cx| {
                this.opening = None;
                match images {
                    Ok(inline) => this.leave_compose(window, cx, move |this, window, cx| {
                        this.place_compose(LocalDraft { inline, ..draft }, stood, window, cx);
                    }),
                    Err(error) => {
                        window.push_notification(text!("compose.cant_open", error = error), cx);
                    }
                }
            })
            .ok();
        }));
    }

    fn place_compose(
        &mut self,
        draft: LocalDraft,
        stood: Option<Stands>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let in_panel = self.open_drafts.get(draft.id).is_some()
            || self.mail.read(cx).settings().reply_place == ReplyPlace::Panel;
        let stands = match draft.answers {
            None => stood.unwrap_or_else(|| self.opens_at(window, cx)),
            Some(_) if in_panel => stood
                .filter(|&stood| stood != Stands::Reader)
                .unwrap_or_else(|| Stands::Panel(self.panel_corner(cx))),
            Some(_) => Stands::Reader,
        };
        if stands == Stands::Reader {
            self.leave_tab_editor(cx);
        }
        self.sinking = None;
        let mail = self.mail.clone();
        let compose = cx.new(|cx| Compose::new(mail, draft, window, cx));
        self.compose_events = vec![
            cx.subscribe_in(&compose, window, |this, _, sent: &Sent, window, cx| {
                this.end_compose(false, window, cx);
                this.on_sent(*sent, window, cx);
            }),
            cx.subscribe_in(&compose, window, |this, _, _: &Discarded, window, cx| {
                this.forget_undo(window, cx);
            }),
            cx.subscribe_in(&compose, window, |this, _, _: &OpenKeySettings, window, cx| {
                this.show_settings_at(Area::Encryption, window, cx);
            }),
            cx.subscribe_in(&compose, window, |this, _, _: &Closed, window, cx| {
                this.end_compose(true, window, cx);
            }),
            cx.subscribe_in(&compose, window, Self::on_strip_event),
        ];
        compose.update(cx, |compose, _| compose.stand(stands));
        let open = compose.read(cx);
        if open.in_strip() {
            let open = open.as_open(cx);
            if let Some(was) = self.open_drafts.bring(open) {
                compose.update(cx, |compose, cx| compose.resume(&was, window, cx));
            }
            self.panel_rises = self.panel_place.is_none() && !window.last_input_was_keyboard();
        }
        self.compose = Some(compose);
        self.reply_under = None;
        self.follow_reply(window, cx);
        cx.notify();
    }

    /// The draft in front was sent, closed or discarded: its tab goes. With `to_neighbour` the draft
    /// beside it comes to the front, else the others fold away: the keys that sent one never act on
    /// another.
    fn end_compose(&mut self, to_neighbour: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.forget_asked();
        let Some(open) = self.compose.take() else {
            return;
        };
        self.compose_events.clear();
        let open = open.read(cx);
        let (id, stood) = (open.draft_id(), open.stands());
        if let Some(beside) = self.open_drafts.remove(id)
            && to_neighbour
        {
            self.focus_beside(window, cx);
            self.reopen_draft(beside, Some(stood), window, cx);
            return;
        }
        if self.one_pane && self.reading && self.shows_mail() {
            self.reader.focus_handle(cx).focus(window, cx);
        } else {
            self.focus_main(window, cx);
        }
        cx.notify();
    }

    fn on_strip_event(
        &mut self,
        _: &Entity<Compose>,
        event: &StripEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match *event {
            StripEvent::Fold => self.fold_drafts(window, cx),
            StripEvent::Show(id) => self.show_draft(id, window, cx),
            StripEvent::PopOut => self.pop_out(window, cx),
            StripEvent::Step { forward } => {
                let front = self.strip_open(cx).map(|open| open.read(cx).draft_id());
                if let Some(next) = front.and_then(|front| self.open_drafts.beside(front, forward)) {
                    self.show_draft(next, window, cx);
                }
            }
        }
    }

    /// Whether the strip of the drafts folded away is on screen: none of them is in front, and no page
    /// stands in place of the mail.
    pub(crate) fn folded(&self, cx: &App) -> bool {
        self.no_page_open()
            && self.coming.is_none()
            && !self.open_drafts.all().is_empty()
            && self.strip_open(cx).is_none()
    }

    /// Folds the new message away: its draft is kept, and stays open with the others in the strip.
    fn fold_drafts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = self.strip_open(cx).cloned() else {
            return;
        };
        let by_pointer = !window.last_input_was_keyboard();
        self.leave_compose(window, cx, move |this, _, cx| this.sink(open, by_pointer, cx));
    }

    /// Has the folded `panel` go down out of view, if it was folded `by_pointer`.
    fn sink(&mut self, panel: Entity<Compose>, by_pointer: bool, cx: &mut Context<Self>) {
        if let Some(place) = self.panel_place
            && by_pointer
            && !cx.reduce_motion()
        {
            let (_, lasts) = theme::compose_panel_rise();
            self.sinking = Some(Sinking {
                panel,
                place,
                _gone: cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(lasts).await;
                    this.update(cx, |this, cx| {
                        this.sinking = None;
                        cx.notify();
                    })
                    .ok();
                }),
            });
        }
        cx.notify();
    }

    /// Goes to draft `id` of the strip, which is read off the UI thread while the one in front stays.
    pub(crate) fn show_draft(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.forget_asked();
        if let Some(open) = self.strip_open(cx).filter(|open| open.read(cx).draft_id() == id) {
            open.clone()
                .update(cx, |open, cx| open.focus_where_left(window, cx));
            return;
        }
        let Some(open) = self.open_drafts.get(id) else {
            return;
        };
        let stood = self.strip_open(cx).map(|open| open.read(cx).stands());
        if open.blank.is_some() {
            self.leave_compose(window, cx, move |this, window, cx| {
                this.reopen_draft(id, stood, window, cx);
            });
            return;
        }
        let reading = self.mail.read(cx).on_own_store(cx, move |store| store.draft(id));
        self.leaving = Some(cx.spawn_in(window, async move |this, cx| {
            let draft = reading.await;
            this.update_in(cx, |this, window, cx| {
                this.leave_compose(window, cx, move |this, window, cx| {
                    this.bring_back(id, stood, draft, window, cx);
                });
            })
            .ok();
        }));
    }

    /// Opens draft `id` of the strip as the store has it, read off the UI thread, where the one it takes
    /// the place of `stood`.
    fn reopen_draft(&mut self, id: u64, stood: Option<Stands>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = self.open_drafts.get(id) else {
            return;
        };
        if let Some(to) = &open.blank {
            let draft = match &open.untouched {
                Some(answer) => Some(LocalDraft::clone(answer)),
                None => self.blank_draft(id, open.account, to.clone(), cx),
            };
            self.bring_back(id, stood, Ok(draft), window, cx);
            return;
        }
        let reading = self.mail.read(cx).on_own_store(cx, move |store| store.draft(id));
        self.coming = Some(cx.spawn_in(window, async move |this, cx| {
            let draft = reading.await;
            this.update_in(cx, |this, window, cx| {
                this.coming = None;
                this.bring_back(id, stood, draft, window, cx);
            })
            .ok();
        }));
        cx.notify();
    }

    /// Opens draft `id` of the strip as it was read. One that isn't there any more leaves the strip.
    fn bring_back(
        &mut self,
        id: u64,
        stood: Option<Stands>,
        draft: Result<Option<LocalDraft>, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let still_open = self.open_drafts.get(id).is_some();
        match draft.map(|draft| draft.filter(|draft| still_open && !draft.sending)) {
            Ok(Some(draft)) => return self.open_compose_at(draft, stood, window, cx),
            Ok(None) => {
                self.open_drafts.remove(id);
            }
            Err(error) => window.push_notification(text!("error.did_not_work", error = error), cx),
        }
        self.focus_beside(window, cx);
        cx.notify();
    }

    /// Takes the drafts sent, discarded or deleted elsewhere out of the strip. The one in front goes
    /// too, unless there is typing in it to keep.
    fn drop_gone_drafts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let front = self.strip_open(cx).map(|open| {
            let open = open.read(cx);
            (open.draft_id(), open.is_kept())
        });
        let mail = self.mail.read(cx);
        let gone = |id| matches!(mail.store().draft_state(id), Ok(None | Some((true, _))));
        let lost = |account| !mail.accounts().iter().any(|state| state.account.id == account);
        self.open_drafts.retain(|draft| {
            let stays = match draft.blank {
                Some(_) => !lost(draft.account),
                None => !gone(draft.id),
            };
            stays || front.is_some_and(|(id, _)| id == draft.id)
        });
        let Some(id) = front.and_then(|(id, kept)| (kept && gone(id)).then_some(id)) else {
            return;
        };
        // Sent or discarded here, it is about to say so itself.
        cx.defer_in(window, move |this, window, cx| {
            let Some(open) = this.strip_open(cx).filter(|open| open.read(cx).draft_id() == id) else {
                return;
            };
            let writing = open.focus_handle(cx).contains_focused(window, cx);
            let focused = window.focused(cx);
            this.end_compose(false, window, cx);
            if let Some(focused) = focused.filter(|_| !writing) {
                focused.focus(window, cx);
            }
        });
    }

    /// Puts the focus back where it was before the panel had it: in the reader, or else in the list.
    fn focus_beside(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let reads = self.shows_mail()
            && self.read_last
            && !self.reader_hidden(cx)
            && !self.shows_draft(cx)
            && self.reader.read(cx).shown().is_some();
        if reads || self.shows_mail() && self.one_pane && self.reading {
            self.reader.focus_handle(cx).focus(window, cx);
        } else {
            self.focus_main(window, cx);
        }
    }

    /// The pane an answer, or a new message in the reader, is written in. An answer keeps its original in
    /// view above it, so the pane leaves out the quote.
    fn render_compose(&self, compose: &Entity<Compose>, cx: &mut Context<Self>) -> gpui_kit::Div {
        let original = compose.read(cx).answers();
        let above =
            original.is_some() && original == self.reader.read(cx).shown().map(|(_, message)| message);
        compose.update(cx, |compose, _| compose.show_quote(!above));
        let border = cx.theme().border;
        v_flex()
            .flex_1()
            .min_w_0()
            .when(above, |pane| {
                pane.child(
                    div()
                        .id("compose-original")
                        .test_support()
                        .flex_1()
                        .min_h_0()
                        .child(self.reader.clone()),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .when(above, |pane| {
                        pane.min_h(theme::reply_min_height())
                            .border_t_1()
                            .border_color(border)
                    })
                    .child(compose.clone()),
            )
    }

    /// Puts the focus in the pane after the one that has it: the list, the reader, the message
    /// being written and the strip of the drafts folded away, as far as they are on screen.
    fn focus_next_pane(&mut self, _: &FocusNextPane, window: &mut Window, cx: &mut Context<Self>) {
        if self.large(cx) {
            return;
        }
        let reader = self.reader.focus_handle(cx);
        let writing = self
            .compose
            .as_ref()
            .filter(|open| self.shows_mail() || open.read(cx).floats());
        let shown = [
            !self.shows_mail() || !self.one_pane || !self.reading && !self.covered(cx),
            self.shows_mail()
                && !self.reader_hidden(cx)
                && !self.shows_draft(cx)
                && self.reader.read(cx).shown().is_some(),
            writing.is_some(),
            self.folded(cx),
        ];
        let panes = [
            Some(reader.clone()),
            writing.map(|open| open.focus_handle(cx)),
            Some(self.folded_focus.clone()),
        ];
        let at = panes
            .iter()
            .position(|pane| {
                pane.as_ref()
                    .is_some_and(|pane| pane.contains_focused(window, cx))
            })
            .map_or(0, |beside_list| beside_list + 1);
        let next = (1..shown.len())
            .map(|step| (at + step) % shown.len())
            .find(|&pane| shown[pane]);
        match (next, writing) {
            (Some(0), _) => self.focus_main(window, cx),
            (Some(1), _) => reader.focus(window, cx),
            (Some(2), Some(open)) => open.update(cx, |open, cx| open.focus_where_left(window, cx)),
            (Some(_), _) => self.first_folded.focus(window, cx),
            (None, _) => {}
        }
    }

    /// What prints the message in the reader, or with `conversation` all of its thread, whichever
    /// mailboxes it is in.
    pub(crate) fn print_job(&self, conversation: bool, cx: &App) -> Option<print::Job> {
        let Printable {
            message,
            images,
            thread,
        } = self.reader.read(cx).printable()?;
        let mail = self.mail.read(cx);
        let open = mail.store().message(message).ok().flatten()?;
        let messages = match conversation {
            true => {
                let mut messages = mail.store().thread(open.thread).ok()?;
                messages.retain(|stored| {
                    stored.id == message || thread.contains(&stored.id) || self.in_conversation(stored, cx)
                });
                messages
            }
            false => vec![open],
        };
        Some(print::Job {
            bodies: mail.bodies(),
            messages,
            shown: (message, images),
            zone: self.zone.clone(),
        })
    }

    /// Whether `message` is printed with its thread from any mailbox: drafts and what is only in Trash or
    /// Junk aren't.
    fn in_conversation(&self, message: &StoredMessage, cx: &App) -> bool {
        let store = self.mail.read(cx).store();
        let held = store.mailboxes_holding(message.id).unwrap_or_default();
        let purpose = |mailbox| self.account_of(mailbox).and_then(MailboxEntry::purpose);
        let draft = |&mailbox: &MailboxId| purpose(mailbox) == Some(MailboxRole::Drafts);
        let discarded =
            |&mailbox: &MailboxId| purpose(mailbox) == Some(MailboxRole::Trash) || self.holds_junk(mailbox);
        !message.flags.draft && !held.iter().any(draft) && !held.iter().all(discarded)
    }

    /// Makes the pages of the message in the reader, or of its thread, and hands them `to` the printer or
    /// a file.
    fn print(&mut self, conversation: bool, to: print::To, window: &mut Window, cx: &mut Context<Self>) {
        let hidden = self.reader_hidden(cx) || self.shows_draft(cx);
        if hidden || self.printing.is_some() || window.has_active_dialog(cx) {
            return;
        }
        let Some(job) = self.print_job(conversation, cx) else {
            return;
        };
        let sheet = crate::desktop::paper();
        let making = cx.background_spawn(async move { job.pages(sheet) });
        self.printing = Some(cx.spawn_in(window, async move |this, cx| {
            let made = making.await;
            this.update_in(cx, |this, window, cx| {
                this.printing = None;
                match made {
                    Ok(pages) => print::hand_over(pages, to, window, cx),
                    Err(error) => print::not_done(to, &error, window, cx),
                }
            })
            .ok();
        }));
    }

    fn focus_search(&mut self, _: &FocusSearch, window: &mut Window, cx: &mut Context<Self>) {
        self.leave_large(window, cx);
        self.search.update(cx, |search, cx| search.focus(window, cx));
    }

    fn add_account(&mut self, _: &AddAccount, window: &mut Window, cx: &mut Context<Self>) {
        // The first launch asks for the address itself.
        if self.mail.read(cx).accounts().is_empty() {
            return self.close_settings(window, cx);
        }
        let adding = |page: &Entity<AccountPage>| page.read(cx).adds();
        if !self.setup().is_some_and(adding) {
            self.open_account_page(Purpose::Add, window, cx);
        }
    }

    /// The shown mailbox when it is one the user made: a special one can't be renamed or deleted.
    fn current_folder(&self) -> Option<&MailboxEntry> {
        self.account_of(self.current_mailbox()?)
            .filter(|mailbox| mailbox.purpose().is_none() && mailbox.name != "INBOX")
    }

    /// Asks for a folder name in a dialog and, once it is acceptable, hands it to `done`.
    fn ask_folder_name(
        &mut self,
        prompt: FolderPrompt,
        done: impl Fn(&mut Self, String, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let FolderPrompt {
            title,
            ok,
            initial,
            account,
            parent,
            taken: taken_by_others,
        } = prompt;
        if window.has_active_dialog(cx) {
            return;
        }
        let delimiter = self
            .mailboxes
            .iter()
            .find(|mailbox| mailbox.account == account)
            .and_then(|mailbox| mailbox.delimiter);
        let input = cx.new(|cx| InputState::new(window, cx).default_value(initial));
        let (this, done) = (cx.weak_entity(), Rc::new(done));
        let field = input.clone();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (this, done, input) = (this.clone(), done.clone(), field.clone());
            let taken = taken_by_others.clone();
            let parent = parent.clone();
            alert
                .title(title.clone())
                .description(Input::new(&field).aria_label(text!("folder.name")))
                .ok_text(ok.clone())
                .cancel_text(text!("dialog.cancel"))
                .show_cancel(true)
                .on_ok(move |_, window, cx| {
                    let name = input.read(cx).value().trim().to_owned();
                    let taken = taken.iter().map(String::as_str);
                    if let Some(problem) = bulk::name_problem(&name, &parent, delimiter, taken) {
                        window.push_notification(problem, cx);
                        return false;
                    }
                    let (this, done) = (this.clone(), done.clone());
                    window.defer(cx, move |window, cx| {
                        this.update(cx, |this, cx| done(this, name, window, cx)).ok();
                    });
                    true
                })
        });
        input.update(cx, |input, cx| input.focus(window, cx));
    }

    fn folder_names(&self, account: AccountId) -> Vec<String> {
        self.mailboxes
            .iter()
            .filter(|mailbox| mailbox.account == account)
            .map(|mailbox| mailbox.name.clone())
            .collect()
    }

    fn new_folder(&mut self, _: &NewFolder, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(account) = self.sending_account(cx) {
            self.new_folder_in(account, window, cx);
        }
    }

    fn new_folder_in(&mut self, account: AccountId, window: &mut Window, cx: &mut Context<Self>) {
        let taken = self.folder_names(account);
        let create = move |this: &mut Self, name: String, window: &mut Window, cx: &mut Context<Self>| {
            this.queue_for_good(
                account,
                &MailAction::CreateMailbox { name: name.clone() },
                window,
                cx,
            );
            this.reload(window, cx);
            let created = this
                .mailboxes
                .iter()
                .find(|mailbox| mailbox.account == account && mailbox.name == name)
                .map(|mailbox| mailbox.id);
            if let Some(created) = created {
                this.select(Place::Mailbox(created), window, cx);
            }
        };
        let prompt = FolderPrompt {
            title: text!("folder.new"),
            ok: text!("folder.create"),
            initial: String::new(),
            account,
            parent: String::new(),
            taken,
        };
        self.ask_folder_name(prompt, create, window, cx);
    }

    fn rename_folder(&mut self, _: &RenameFolder, window: &mut Window, cx: &mut Context<Self>) {
        let Some(folder) = self.current_folder().cloned() else {
            return;
        };
        let (account, from) = (folder.account, folder.name.clone());
        let taken: Vec<_> = self
            .folder_names(account)
            .into_iter()
            .filter(|name| *name != from)
            .collect();
        let delimiter = folder.delimiter;
        let rename = move |this: &mut Self, name: String, window: &mut Window, cx: &mut Context<Self>| {
            let to = bulk::renamed(&from, delimiter, &name);
            if to != from {
                this.queue_for_good(
                    account,
                    &MailAction::RenameMailbox {
                        from: from.clone(),
                        to,
                    },
                    window,
                    cx,
                );
            }
        };
        let last = folder
            .delimiter
            .and_then(|delimiter| folder.name.rsplit(delimiter).next())
            .unwrap_or(&folder.name)
            .to_owned();
        let prompt = FolderPrompt {
            title: text!("folder.rename"),
            ok: text!("folder.rename_button"),
            initial: last,
            account,
            parent: bulk::renamed(&folder.name, folder.delimiter, ""),
            taken,
        };
        self.ask_folder_name(prompt, rename, window, cx);
    }

    fn delete_folder(&mut self, _: &DeleteFolder, window: &mut Window, cx: &mut Context<Self>) {
        let Some(folder) = self.current_folder().cloned() else {
            return;
        };
        if window.has_active_dialog(cx) {
            return;
        }
        let count = self
            .mail
            .read(cx)
            .store()
            .uids(folder.id)
            .map_or(0, |uids| uids.len());
        let description = delete_folder_warning(count, folder.account);
        let this = cx.weak_entity();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (this, name) = (this.clone(), folder.name.clone());
            let account = folder.account;
            alert
                .title(text!("folder.delete", folder = folder.label()))
                .description(description.clone())
                .ok_text(text!("action.delete"))
                .ok_variant(ButtonVariant::Danger)
                .cancel_text(text!("delete.keep_it"))
                .show_cancel(true)
                .on_ok(move |_, window, cx| {
                    let (this, name) = (this.clone(), name.clone());
                    window.defer(cx, move |window, cx| {
                        this.update(cx, |this, cx| {
                            this.queue_for_good(account, &MailAction::DeleteMailbox { name }, window, cx);
                        })
                        .ok();
                    });
                    true
                })
        });
    }

    pub(crate) fn show_keyboard(&mut self, _: &ShowKeyboard, window: &mut Window, cx: &mut Context<Self>) {
        keyboard_sheet::open(self.mail.clone(), window, cx);
    }

    fn open_palette(&mut self, _: &OpenPalette, window: &mut Window, cx: &mut Context<Self>) {
        if window.has_active_dialog(cx) {
            return;
        }
        let several_accounts = self.mail.read(cx).accounts().len() > 1;
        let mut entries: Vec<_> = commands::commands()
            .into_iter()
            .filter_map(|command| {
                let mut names = command.names.into_iter();
                let (_, label) = names.find(|&(when, _)| self.lists_command(when, cx))?;
                Some(Entry {
                    label,
                    run: Run::Action(command.action),
                })
            })
            .collect();
        let undo_send = self.mail.read(cx).store().undo_send_seconds().ok();
        entries.extend(UNDO_SEND_CHOICES.into_iter().map(|seconds| {
            let label = undo_send_label(seconds);
            Entry {
                label: if undo_send == Some(seconds) {
                    text!("palette.current", label = label)
                } else {
                    label
                },
                run: Run::UndoSend(seconds),
            }
        }));
        if self.acts_on_mail(cx)
            && let Some(row) = self.first_picked_row(cx)
        {
            let moves = self.other_categories(&row, cx).into_iter();
            entries.extend(moves.map(|(category, name)| Entry {
                label: text!("category.move_to", name = name),
                run: Run::File(category),
            }));
        }
        if let Listing::Place(place, _) = self.listing {
            let categories = &self.mail.read(cx).settings().categories;
            entries.extend(self.categories(place, cx).into_iter().map(|category| Entry {
                label: text!("palette.go_to", place = category_name(categories, category)),
                run: Run::Show(category),
            }));
        }
        if several_accounts {
            entries.extend(self.unified_roles().map(|role| Entry {
                label: text!("palette.go_to", place = unified_label(role)),
                run: Run::Go(Place::Unified(role)),
            }));
        }
        entries.extend(self.mailbox_entries(cx));
        let target = self.focus_in_view(cx);
        palette::open(
            text!("palette.placeholder"),
            entries,
            cx.entity().downgrade(),
            target,
            window,
            cx,
        );
    }

    /// The palette's entries that go to a mailbox. They name its account when there are several, and always
    /// say which folders are imported, since the account often has one of the same name.
    pub(crate) fn mailbox_entries(&self, cx: &App) -> Vec<Entry> {
        let accounts = self.mail.read(cx).accounts();
        let owner = |mailbox: &MailboxEntry| match mailbox.account {
            IMPORTED => Some(text!("sidebar.imported")),
            account if accounts.len() > 1 => {
                let state = accounts.iter().find(|state| state.account.id == account)?;
                Some(state.label().into())
            }
            _ => None,
        };
        let listed = self.mailboxes.iter().filter(|mailbox| mailbox.is_listed());
        listed
            .map(|mailbox| Entry {
                label: match owner(mailbox) {
                    Some(owner) => text!("palette.go_to_of", place = mailbox.label(), owner = owner),
                    None => text!("palette.go_to", place = mailbox.label()),
                },
                run: Run::Go(Place::Mailbox(mailbox.id)),
            })
            .collect()
    }

    /// Whether it is the time for the palette to list a command.
    fn lists_command(&self, when: When, cx: &App) -> bool {
        let card = || {
            let reads = self.shows_mail() && !self.large(cx);
            self.reader.read(cx).card().filter(|_| reads)
        };
        match when {
            When::Always => true,
            When::Mail => self.acts_on_mail(cx),
            When::OwnFolder => self.acts_on_mail(cx) && self.current_folder().is_some(),
            When::Trash => self.acts_on_mail(cx) && !self.trash_listed().is_empty(),
            When::Invitation => card().is_some_and(|card| card.answers.is_some()),
            When::Meeting => card().is_some_and(|card| card.current),
            When::Notifying(notifying) => crate::desktop::notifies(cx) == notifying,
            When::Paused(paused) => crate::desktop::paused(cx).is_some() == paused,
            When::SettingsClosed => self.settings.is_none(),
            When::ComposeMoves => self.other_corner(cx).is_some(),
        }
    }

    /// The roles listed together across accounts that some account has a mailbox for.
    fn unified_roles(&self) -> impl Iterator<Item = MailboxRole> + '_ {
        UNIFIED
            .into_iter()
            .filter(|&role| self.mailboxes.iter().any(|mailbox| mailbox.role == Some(role)))
    }

    fn unread_in(&self, place: Place) -> usize {
        self.mailboxes
            .iter()
            .filter(|mailbox| place.lists(mailbox))
            .map(|mailbox| mailbox.unread)
            .sum()
    }

    fn count_in(&self, place: Place) -> Count {
        let role = match place {
            Place::Unified(role) => Some(role),
            Place::Mailbox(id) => self.account_of(id).and_then(|mailbox| mailbox.role),
        };
        let listed = self.mailboxes.iter().filter(|mailbox| place.lists(mailbox));
        let (unread, total) = listed.fold((0, 0), |(unread, total), mailbox| {
            (unread + mailbox.unread, total + mailbox.total)
        });
        sidebar_count(role, unread, total)
    }

    fn local_row(&self, view: LocalView, elsewhere: bool, cx: &mut Context<Self>) -> SidebarMenuItem {
        let count = match view {
            LocalView::Drafts => Count::Total(self.local_drafts),
            LocalView::Snoozed | LocalView::Scheduled => Count::None,
        };
        MailboxRow::new(view.label(), view.icon())
            .id(SharedString::from(format!("local/{}", view.key())))
            .count(count)
            .active(!elsewhere && self.local == Some(view))
            .item(cx)
            .on_click(cx.listener(move |this, _, window, cx| this.show_local(Some(view), window, cx)))
    }

    /// The Compose button, the folders (Snoozed and Scheduled after the first Inbox) under their
    /// account's name and sync state, and Contacts and Settings after them (docs/DESIGN.md, "Shell"). Only
    /// the folders scroll, so Settings is always in view.
    fn render_sidebar(&self, compact: bool, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let elsewhere = self.list.read(cx).delegate().searching() || !self.no_page_open();
        let shown = |place| !elsewhere && self.local.is_none() && self.current == Some(place);
        let mut local = vec![
            self.local_row(LocalView::Snoozed, elsewhere, cx),
            self.local_row(LocalView::Scheduled, elsewhere, cx),
        ];
        if self.local_drafts > 0 || self.local == Some(LocalView::Drafts) {
            local.push(self.local_row(LocalView::Drafts, elsewhere, cx));
        }
        let mut with_local = |mut rows: Vec<SidebarMenuItem>, inbox: Option<usize>| {
            let after_inbox = inbox.map_or(0, |inbox| inbox + 1).min(rows.len());
            rows.splice(after_inbox..after_inbox, local.drain(..));
            rows
        };
        let accounts: Vec<_> = self
            .mail
            .read(cx)
            .accounts()
            .iter()
            .map(|state| {
                let trouble = trouble_glyph(&state.status).zip(state.status_line());
                (
                    state.account.id,
                    state.email(),
                    state.label(),
                    (trouble, self.sync_line(state)),
                )
            })
            .collect();
        let mut groups = Vec::new();
        if accounts.len() > 1 {
            let roles: Vec<_> = self.unified_roles().collect();
            let rows = roles
                .iter()
                .map(|&role| {
                    let place = Place::Unified(role);
                    MailboxRow::new(role_name(role), role_icon(Some(role)))
                        .id(SharedString::from(format!("all/{}", role_key(role))))
                        .count(self.count_in(place))
                        .active(shown(place))
                        .item(cx)
                        .on_click(cx.listener(move |this, _, window, cx| this.select(place, window, cx)))
                })
                .collect();
            let inbox = roles.iter().position(|&role| role == MailboxRole::Inbox);
            let menu = SidebarMenu::new().children(with_local(rows, inbox));
            groups.push(
                SidebarGroup::new(text!("sidebar.all_accounts")).child(SidebarBlock::Menu(Box::new(menu))),
            );
        }
        for (account, email, label, (trouble, sync)) in accounts {
            let folders: Vec<_> = self
                .mailboxes
                .iter()
                .filter(|mailbox| mailbox.account == account)
                .collect();
            let rows = folders
                .iter()
                .map(|mailbox| Self::sidebar_row(mailbox, &email, shown(Place::Mailbox(mailbox.id)), cx))
                .collect();
            let inbox = folders
                .iter()
                .position(|mailbox| mailbox.role == Some(MailboxRole::Inbox));
            let menu = SidebarMenu::new().children(with_local(rows, inbox));
            let this = cx.entity().downgrade();
            let new_folder = SharedString::from(format!("new-folder/{email}"));
            let status_id = SharedString::from(format!("account-status/{email}"));
            let line = sync.map(|line| SidebarBlock::Line {
                id: format!("sync-line/{email}").into(),
                text: line.into(),
                collapsed: false,
            });
            groups.push(
                SidebarGroup::new(label)
                    .suffix(move |_, cx| {
                        let this = this.clone();
                        let trouble = trouble.clone().map(|(glyph, status)| {
                            let status = SharedString::from(status);
                            div()
                                .id(status_id.clone())
                                .test_support()
                                .aria_label(status.clone())
                                .text_color(cx.theme().muted_foreground)
                                .child(Icon::new(glyph).small())
                                .tooltip(Hint::new(status).view())
                        });
                        let new_folder = Button::new(new_folder.clone())
                            .ghost()
                            .xsmall()
                            .icon(Icon::new(IconName::Plus))
                            .accessibility_label(text!("sidebar.new_folder"))
                            .hint(Hint::new(text!("sidebar.new_folder")), cx)
                            .on_click(move |_, window, cx| {
                                this.update(cx, |inbox, cx| inbox.new_folder_in(account, window, cx))
                                    .ok();
                            });
                        h_flex()
                            .gap(cx.theme().spacing_tokens().xs)
                            .children(trouble)
                            .child(new_folder)
                    })
                    .children(line)
                    .child(SidebarBlock::Menu(Box::new(menu))),
            );
        }
        let imported: Vec<_> = self
            .mailboxes
            .iter()
            .filter(|mailbox| mailbox.account == IMPORTED && mailbox.is_listed())
            .map(|mailbox| Self::sidebar_row(mailbox, "imported", shown(Place::Mailbox(mailbox.id)), cx))
            .collect();
        if !imported.is_empty() {
            let menu = SidebarMenu::new().children(imported);
            groups
                .push(SidebarGroup::new(text!("sidebar.imported")).child(SidebarBlock::Menu(Box::new(menu))));
        }
        if !local.is_empty() {
            let menu = SidebarMenu::new().children(local);
            groups.push(SidebarGroup::new(text!("sidebar.later")).child(SidebarBlock::Menu(Box::new(menu))));
        }
        let settings = MailboxRow::new(text!("settings.title"), IconName::Settings)
            .id("open-settings")
            .item(cx)
            .on_click(|_, window, cx| window.dispatch_action(Box::new(OpenSettings), cx));
        let contacts = MailboxRow::new(text!("address_book.title"), IconName::BookUser)
            .id("open-contacts")
            .active(self.contacts.is_some())
            .item(cx)
            .on_click(|_, window, cx| window.dispatch_action(Box::new(OpenContacts), cx));
        let settings = SidebarMenu::new()
            .child(contacts)
            .child(settings)
            .collapsed(compact)
            .gap(Pixels::ZERO)
            .render("settings-menu", window, cx)
            .into_any_element();
        // The list keeps its groups' heights while its width stays, so each rem has its own.
        let key = SharedString::from(format!("folders/{compact}/{}", window.rem_size()));
        let folders = window
            .use_keyed_state(key, cx, |window, _| {
                let overdraw = window.viewport_size().height;
                gpui_kit::ListState::new(groups.len(), ListAlignment::Top, overdraw).measure_all()
            })
            .read(cx)
            .clone();
        if folders.item_count() != groups.len() {
            folders.reset(groups.len());
        }
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let icon = Icon::new(IconName::SquarePen).text_color(theme.primary);
        let compose = Button::new("sidebar-compose")
            .outline()
            .rounded(theme::field_radius())
            .map(|button| match compact {
                true => button.icon(icon),
                false => button.w_full().child(
                    h_flex()
                        .w_full()
                        .gap(theme.spacing_tokens().sm)
                        .child(icon)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_role(TextRole::Label)
                                .child(text!("sidebar.compose")),
                        )
                        .when(settings::show_keys(cx), |row| {
                            row.child(
                                div()
                                    .text_role(TextRole::Meta)
                                    .text_color(theme.muted_foreground)
                                    .child("C")
                                    .test_text("C"),
                            )
                        }),
                ),
            })
            .h(theme::form_control_height())
            .px(theme.spacing_tokens().sm - theme::hairline())
            .accessibility_label(text!("sidebar.compose"))
            .hint(
                Hint::new(text!("sidebar.compose"))
                    .key(&NewMessage, WINDOW_KEY_CONTEXT)
                    .beside_label(!compact),
                cx,
            )
            .on_click(|_, window, cx| window.dispatch_action(Box::new(NewMessage), cx));
        let groups = list(folders.clone(), move |ix, window, cx| {
            let group = groups[ix].clone().collapsed(compact);
            div().child(group.render(ix, window, cx)).into_any_element()
        });
        v_flex()
            .flex_shrink_0()
            .h_full()
            .w(match compact {
                true => theme::rail_width(),
                false => theme::sidebar_width(),
            })
            .text_color(theme.sidebar_foreground)
            .child(div().flex_shrink_0().px(space.md).pt(space.sm).child(compose))
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .mt(match compact {
                        true => space.md + space.lg,
                        false => space.md,
                    })
                    .px(space.md)
                    .child(groups.with_sizing_behavior(ListSizingBehavior::Infer))
                    .vertical_scrollbar(&folders),
            )
            .child(div().flex_shrink_0().p(space.md).child(settings))
    }

    /// The row of `mailbox`, one of `owner`'s, that shows it and takes the mail dropped on it.
    fn sidebar_row(
        mailbox: &MailboxEntry,
        owner: &str,
        active: bool,
        cx: &mut Context<Self>,
    ) -> SidebarMenuItem {
        let id = mailbox.id;
        let drop = cx.listener(move |this, dragged: &Dragged, window, cx| {
            let rows = this.dragged_rows(dragged, cx);
            this.move_dragged(rows, id, window, cx);
        });
        MailboxRow::new(mailbox.label(), mailbox.icon())
            .id(SharedString::from(format!("{owner}/{}", mailbox.key())))
            .count(sidebar_count(mailbox.role, mailbox.unread, mailbox.total))
            .active(active)
            .on_drop(drop)
            .item(cx)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.select(Place::Mailbox(id), window, cx);
            }))
    }

    /// While Settings is open, the sidebar lists its areas under a way back to the mail
    /// (docs/DESIGN.md, "Settings").
    fn render_settings_sidebar(
        &self,
        settings: &Entity<SettingsScreen>,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let shown = settings.read(cx).area();
        let rows: Vec<_> = Area::ALL
            .iter()
            .map(|&area| {
                MailboxRow::new(area.label(), area.icon())
                    .id(SharedString::from(format!("settings/{}", area.key())))
                    .active(area == shown)
                    .item(cx)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.show_settings_at(area, window, cx);
                    }))
            })
            .collect();
        let back = Button::new("settings-back")
            .outline()
            .icon(Icon::new(IconName::ArrowLeft))
            .when(!compact, |button| button.label(text!("settings.back")).w_full())
            .h(theme::form_control_height())
            .accessibility_label(text!("settings.back"))
            .hint(
                Hint::new(text!("settings.back"))
                    .key(&CloseSettings, settings::KEY_CONTEXT)
                    .beside_label(!compact),
                cx,
            )
            .on_click(cx.listener(|this, _, window, cx| this.close_settings(window, cx)));
        Sidebar::new("settings-areas")
            .w(theme::sidebar_width())
            .border_r_0()
            .collapsed(compact)
            .header(back)
            .child(
                SidebarGroup::new(text!("settings.title"))
                    .child(SidebarBlock::Menu(Box::new(SidebarMenu::new().children(rows)))),
            )
    }

    /// The name of what the list shows.
    fn list_title(&self, cx: &App) -> String {
        match (self.local, self.current) {
            _ if self.list.read(cx).delegate().searching() => text!("search.title").into(),
            (Some(view), _) => view.label().into(),
            (None, Some(Place::Mailbox(current))) => {
                self.account_of(current).map_or_default(MailboxEntry::label)
            }
            (None, Some(Place::Unified(role))) => unified_label(role).into(),
            (None, None) => String::new(),
        }
    }

    /// The line under the list's title: how many are marked, or how much is listed and when a
    /// mailbox was last brought up to date.
    fn list_status(&self, cx: &App) -> String {
        let list = self.list.read(cx).delegate();
        let shown = format::list_count;
        match (list.checked_count(), self.current) {
            (0, _) if list.searching() => plural!(
                "list.found",
                list.len(),
                count = shown(list.len()),
                query = self.search.read(cx).value().trim()
            )
            .into(),
            (0, Some(place)) if matches!(self.listing, Listing::Place(..)) => {
                let count = match (self.count_in(place), self.unread_in(place)) {
                    (_, unread) if unread > 0 => Some(plural!("list.unread", unread, count = shown(unread))),
                    _ if list.len() == 0 => None,
                    (Count::Unread(_), _) => Some(text!("list.all_read")),
                    (Count::Total(drafts), _) => Some(plural!("drafts", drafts)),
                    (Count::None, _) => Some(plural!("messages", list.len())),
                };
                match (count, self.synced(cx)) {
                    (Some(count), Some(at)) => text!("list.count_updated", count = count, at = at).into(),
                    (Some(count), None) => count.into(),
                    (None, Some(at)) => text!("list.updated", at = at).into(),
                    (None, None) => String::new(),
                }
            }
            (0, _) if self.listing == Listing::LocalDrafts => plural!("drafts", list.len()).into(),
            (0, _) => plural!("messages", list.len()).into(),
            (marked, _) => plural!("list.selected", marked, count = shown(marked)).into(),
        }
    }

    /// When every account listed had been brought up to date.
    fn synced(&self, cx: &App) -> Option<String> {
        let accounts = self.mail.read(cx).accounts();
        let listed = accounts
            .iter()
            .filter(|state| self.lists_account(&self.listing, state.account.id));
        let at = listed.map(|state| state.synced_at).min().flatten()?;
        Some(format::short(at, SystemTime::now(), &self.zone))
    }

    /// The menu behind the list header's `⋯`: how rows are drawn, and what acts on all of them.
    fn render_list_options(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let inbox = cx.weak_entity();
        let tabs = matches!(self.listing, Listing::Place(place, _) if self.has_tabs(place));
        Button::new("list-options")
            .ghost()
            .size(theme::control_height())
            .icon(Icon::new(IconName::Ellipsis))
            .accessibility_label(text!("list.options"))
            .hint(Hint::new(text!("list.options")), cx)
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, cx| {
                let menu = [
                    (Density::Comfortable, text!("list.comfortable")),
                    (Density::Compact, text!("list.compact")),
                ]
                .into_iter()
                .fold(menu, |menu, (density, label)| {
                    let inbox = inbox.clone();
                    menu.item(
                        PopupMenuItem::new(label)
                            .checked(settings::density(cx) == density)
                            .on_click(move |_, window, cx| {
                                inbox
                                    .update(cx, |inbox, cx| inbox.save_density(density, window, cx))
                                    .ok();
                            }),
                    )
                });
                menu.separator()
                    .when(tabs, |menu| {
                        menu.item(PopupMenuItem::new(text!("tabs.open")).action(Box::new(EditTabs)))
                    })
                    .item(PopupMenuItem::new(text!("action.select_all")).action(Box::new(SelectAll)))
                    .item(PopupMenuItem::new(text!("action.mark_all_read")).action(Box::new(MarkAllRead)))
                    .item(PopupMenuItem::new(text!("action.check_mail")).action(Box::new(CheckForMail)))
            })
    }

    fn save_density(&mut self, density: Density, window: &mut Window, cx: &mut Context<Self>) {
        let saved = self.mail.update(cx, |mail, cx| {
            mail.change_settings(|settings| settings.density = density, cx)
        });
        if let Err(error) = saved {
            window.push_notification(text!("error.did_not_work", error = said(error)), cx);
        }
    }

    fn render_list_header(
        &self,
        one_pane: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (title, status) = (self.list_title(cx), self.list_status(cx));
        let list = self.list.read(cx);
        let (rows, marked) = (list.delegate().len(), list.delegate().any_checked());
        let scrolled = rows > 0 && list.scroll_handle().base_handle().offset().y < Pixels::ZERO;
        let in_mailbox = matches!(self.listing, Listing::Place(..));
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let actions: Vec<AnyElement> = if marked {
            let buttons = match one_pane {
                true => self.toolbar_buttons(Pixels::ZERO, window, cx),
                false => Vec::new(),
            };
            let clear = Button::new("clear-selection")
                .ghost()
                .size(theme::control_height())
                .icon(Icon::new(IconName::Close))
                .accessibility_label(text!("list.clear_selection"))
                .hint(
                    Hint::new(text!("list.clear_selection")).key(&FocusMessageList, WINDOW_KEY_CONTEXT),
                    cx,
                )
                .on_click(cx.listener(|this, _, window, cx| this.clear_checked(window, cx)));
            buttons.into_iter().chain([clear.into_any_element()]).collect()
        } else {
            let empty_trash = (!self.trash_listed().is_empty()).then(|| {
                ToolbarButton::new(
                    "empty-trash",
                    IconName::Trash,
                    text!("action.empty_trash"),
                    &EmptyTrash,
                    WINDOW_KEY_CONTEXT,
                )
                .disabled_because((rows == 0).then_some(text!("list.trash_empty")))
                .into_any_element()
            });
            let options = in_mailbox.then(|| self.render_list_options(cx).into_any_element());
            empty_trash.into_iter().chain(options).collect()
        };
        let theme = cx.theme();
        h_flex()
            .id("list-header")
            .test_support()
            .flex_shrink_0()
            .items_start()
            .h(theme::list_header_height())
            .pt(space.md)
            .pl(theme::list_text_inset())
            .pr(space.sm)
            .gap(space.xs)
            .border_b_1()
            .border_color(match scrolled {
                true => theme.border,
                false => theme.transparent,
            })
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_role(TextRole::PaneTitle).truncate().child(title))
                    .child(
                        div()
                            .id("list-status")
                            .test_support()
                            .aria_label(status.clone())
                            .text_role(TextRole::Chrome)
                            .tabular_figures()
                            .text_color(theme.muted_foreground)
                            .truncate()
                            .child(status),
                    ),
            )
            .child(h_flex().flex_shrink_0().mt(-space.xs).children(actions))
    }

    fn render_list_column(
        &self,
        one_pane: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let strip = self.render_sync_strip(cx);
        let fetch = self.first_fetch(cx).filter(|_| strip.is_none());
        let searching = self.list.read(cx).delegate().searching();
        let rows = self.list.read(cx).delegate().len();
        let width = theme::message_list_width(self.list_width(cx));
        let across = match one_pane {
            true => beside_rail(window),
            false => width.to_pixels(window.rem_size()),
        };
        let tabs = self.render_tabs(across, window, cx);
        let folded = self.render_folded(across, window, cx);
        let header = self.render_list_header(one_pane, window, cx).into_any_element();
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let edge = cx.entity().downgrade();
        let column = v_flex()
            .id("list-column")
            .test_support()
            .when(one_pane, |column| column.flex_1().min_w_0())
            .when(!one_pane, |column| {
                column.w(width).flex_shrink_0().relative().child(
                    resize_handle("list-edge", Axis::Horizontal)
                        .inside(HandleEdge::Trailing)
                        .with_appearance(Rc::new(|edge, _, _| {
                            (edge.state() == ResizeHandleState::Idle).then(|| div().into_any_element())
                        }))
                        .on_drag(ResizeList, |drag, _, _, cx| cx.new(|_| drag.clone()))
                        .on_double_click(move |_, _, cx| {
                            edge.update(cx, |inbox, cx| inbox.save_list_width(DEFAULT_LIST_WIDTH, cx))
                                .ok();
                        }),
                )
            });
        if let Some(preview) = self
            .tab_editor()
            .and_then(|editor| editor.read(cx).render_preview(cx))
        {
            return column
                .child(div().flex_1().min_h_0().child(preview))
                .children(folded);
        }
        column
            .child(header)
            .when(searching && rows > 0, |column| {
                column.child(
                    v_flex()
                        .pl(theme::list_text_inset())
                        .pr(space.md)
                        .pb(space.sm)
                        .gap(space.sm)
                        .when(self.any_word, |notices| {
                            notices.child(
                                div()
                                    .id("any-word-notice")
                                    .text_role(TextRole::Chrome)
                                    .text_color(theme.muted_foreground)
                                    .child(text!("search.any_word"))
                                    .test_support(),
                            )
                        })
                        .child(self.render_server_search(cx)),
                )
            })
            .children(tabs)
            .children(fetch.map(|(line, bar)| FetchLine::new(line, bar)))
            .children(strip)
            .child(
                div()
                    .key_context(LIST_KEY_CONTEXT)
                    .capture_action(cx.listener(|this, action: &Confirm, window, cx| {
                        if action.secondary {
                            cx.stop_propagation();
                            this.search_on_server(window, cx);
                        } else if this.selected_row(cx).is_some() && !this.lists_marked(cx) {
                            this.reader.focus_handle(cx).focus(window, cx);
                        }
                    }))
                    .flex_1()
                    .min_h_0()
                    .map(|body| match self.quiet(cx).filter(|_| one_pane) {
                        Some(quiet) => body
                            .track_focus(&self.list.focus_handle(cx))
                            .child(QuietPage::new(quiet, theme::quiet_inbox(true)).arrives(self.emptied)),
                        None if searching && rows == 0 => body
                            .track_focus(&self.list.focus_handle(cx))
                            .child(self.render_no_match(cx)),
                        None => body.child(
                            List::new(&self.list)
                                .scrollbar_visible(rows > 0)
                                .size_full()
                                .px(theme::list_gutter())
                                .pb(theme::list_gutter()),
                        ),
                    }),
            )
            .children(folded)
    }

    /// A folder that holds no mail, over the whole sheet. The list isn't drawn, so its focus is
    /// kept here for the keys to work.
    fn render_quiet_folder(&self, quiet: Quiet, one_pane: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let (corner, width) = theme::quiet_strip_bounds();
        div()
            .id("quiet-folder")
            .test_support()
            .key_context(LIST_KEY_CONTEXT)
            .track_focus(&self.list.focus_handle(cx))
            .relative()
            .flex_1()
            .min_w_0()
            .child(QuietPage::new(quiet, theme::quiet_sheet(one_pane)).arrives(self.emptied))
            .children(self.render_sync_strip(cx).map(|strip| {
                div()
                    .absolute()
                    .left(corner.x)
                    .top(corner.y)
                    .w(width)
                    .child(strip)
            }))
    }

    fn render_no_match(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let done = self
            .server
            .as_ref()
            .is_some_and(|server| server.fetching.is_none() && !server.offline);
        let line = match self.server_search_status() {
            Some(_) if done => text!("search.server_nothing"),
            Some(status) => status,
            None => text!("search.only_here"),
        };
        let on_clear = cx.listener(|this, _, window, cx| this.clear_search(window, cx));
        NoMatch::new(
            self.search.read(cx).value().trim(),
            line,
            self.server_asked(),
            on_clear,
        )
    }

    /// The strip while the mail of an account listed isn't coming: offline or stopped, with Retry,
    /// or short of a password, with a button to the page that gives it one (docs/DESIGN.md,
    /// "States"). It names the account or its server when the list holds others' mail too.
    fn render_sync_strip(&self, cx: &mut Context<Self>) -> Option<SyncStrip> {
        let state = self.troubled_account(cx)?;
        let account = state.account.id;
        let detail = match state.status {
            Status::Stopped(_) => Trouble::of(state).map(|trouble| trouble.text.to_string()),
            _ => state.status_line(),
        };
        let several = self
            .mail
            .read(cx)
            .accounts()
            .iter()
            .filter(|state| self.lists_account(&self.listing, state.account.id))
            .count()
            > 1;
        let open_page = |id: &'static str, label: SharedString, purpose: Purpose| {
            Button::new(id)
                .label(label)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_account_page(purpose, window, cx);
                }))
        };
        if state.status == Status::LoginRefused {
            let (sentence, label) = match (state.account.oauth, several) {
                (Some(provider), _) => (
                    text!("strip.sign_in_refused", provider = provider.name()),
                    text!("trouble.sign_in_again"),
                ),
                (None, true) => (
                    text!("strip.password_refused", host = state.account.host),
                    text!("trouble.update_password"),
                ),
                (None, false) => (
                    text!("trouble.password_refused_long"),
                    text!("trouble.update_password"),
                ),
            };
            let button = open_page("update-password", label, Purpose::Renew(account));
            return Some(SyncStrip::refused(sentence, button).detail(detail));
        }
        if state.status == Status::NoPassword {
            let sentence = match (state.account.oauth, several) {
                (Some(provider), true) => {
                    text!(
                        "strip.not_signed_in",
                        account = state.label(),
                        provider = provider.name()
                    )
                }
                (None, true) => text!("strip.no_password", account = state.label()),
                (_, false) => state.status_line()?.into(),
            };
            let button = open_page(
                "edit-account",
                text!("strip.edit_account"),
                Purpose::Edit(account),
            );
            return Some(SyncStrip::refused(sentence, button).detail(detail));
        }
        let trying = state.status == Status::Syncing;
        let status = self.retrying.as_ref().filter(|_| trying);
        let status = status.map_or(&state.status, |(_, status)| status);
        let button = Button::new("retry-sync")
            .label(if trying {
                text!("strip.trying")
            } else {
                text!("action.retry")
            })
            .disabled(trying)
            .on_click(cx.listener(move |this, _, _, cx| this.retry(account, cx)));
        let sentence = match (status, several) {
            (Status::Stopped(error), false) => text!("strip.stopped", error = said(error)),
            (Status::Stopped(error), true) => text!(
                "strip.stopped_account",
                account = state.label(),
                error = said(error)
            ),
            (Status::InUse, _) => text!("trouble.in_use_long", host = state.account.host),
            (Status::Untrusted, _) => text!("trouble.untrusted", host = state.account.host),
            (_, true) => text!("strip.offline_account", account = state.label()),
            (_, false) => text!("strip.offline"),
        };
        let strip = match status {
            Status::Stopped(_) => SyncStrip::stopped(sentence, button),
            _ => SyncStrip::offline(sentence, button),
        };
        Some(strip.detail(detail))
    }

    /// Where "Search on server" stands for the search typed, unless it hasn't been asked for.
    pub fn server_search_status(&self) -> Option<SharedString> {
        let server = self.server.as_ref()?;
        if server.fetching.is_some() {
            Some(text!("search.searching"))
        } else if server.offline {
            Some(text!("search.needs_connection"))
        } else if server.searches.iter().all(|(_, search)| search.is_done()) {
            Some(text!("search.no_more"))
        } else {
            None
        }
    }

    /// Why "Search on server" can't be pressed: it is under way or found all there is.
    fn server_asked(&self) -> Option<SharedString> {
        let offline = self.server.as_ref().is_some_and(|server| server.offline);
        (self.server_search_status().is_some() && !offline).then(|| text!("search.asked"))
    }

    fn render_server_search(&self, cx: &App) -> impl IntoElement {
        let status = self.server_search_status();
        let theme = cx.theme();
        h_flex()
            .flex_wrap()
            .gap(theme.spacing_tokens().sm)
            .child(
                ToolbarButton::new(
                    "search-on-server",
                    IconName::Search,
                    text!("search.on_server"),
                    &SearchOnServer,
                    WINDOW_KEY_CONTEXT,
                )
                .disabled_because(self.server_asked()),
            )
            .children(status.map(|status| {
                div()
                    .id("server-search-status")
                    .text_role(TextRole::Chrome)
                    .text_color(theme.muted_foreground)
                    .child(status)
                    .test_support()
            }))
    }

    /// The draft selected in Scheduled, or kept only here in Drafts: who it goes to, when or why
    /// it is only here, and its text, to edit or delete unless it is on its way.
    fn render_draft(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let Some((draft, state)) = self.selected_draft(cx) else {
            return EmptyState::quiet(reader::no_selection()).into_any_element();
        };
        let ((id, edit_id, delete_id), edit, note) = match state {
            DraftState::Goes(departure) => (
                ("scheduled", "edit-scheduled", "delete-scheduled"),
                text!("scheduled.edit"),
                match departure {
                    Departure::At(at) => text!(
                        "scheduled.sends",
                        when = format::when(at, SystemTime::now(), &self.zone)
                    ),
                    Departure::WhenOnline => text!("scheduled.when_online"),
                    Departure::OnItsWay => text!("scheduled.leaving"),
                },
            ),
            DraftState::KeptHere(_) => (
                ("kept-here-draft", "edit-kept-here", "delete-kept-here"),
                text!("action.edit_draft"),
                match draft.encrypt {
                    true => text!("drafts.here_encrypted"),
                    false => text!("drafts.here_only"),
                },
            ),
        };
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let to = format::recipients(&draft.recipients());
        v_flex()
            .id(id)
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(theme::reader_inset())
            .py(space.lg + space.xs)
            .gap(space.md)
            .child(
                div()
                    .text_role(TextRole::Subject)
                    .child(format::subject(Some(draft.subject.as_str()))),
            )
            .child(
                v_flex()
                    .gap(space.xs)
                    .text_role(TextRole::Chrome)
                    .text_color(theme.muted_foreground)
                    .child(text!("scheduled.to", to = to))
                    .child(
                        div()
                            .id("draft-note")
                            .test_support()
                            .aria_label(note.clone())
                            .child(note),
                    ),
            )
            .children((state != DraftState::Goes(Departure::OnItsWay)).then(|| {
                h_flex()
                    .gap(space.sm)
                    .child(
                        Button::new(edit_id)
                            .outline()
                            .small()
                            .icon(Icon::new(IconName::SquarePen))
                            .label(edit.clone())
                            .hint(
                                Hint::new(edit)
                                    .key(&EditDraft, WINDOW_KEY_CONTEXT)
                                    .beside_label(true),
                                cx,
                            )
                            .on_click(
                                cx.listener(|this, _, window, cx| this.edit_selected_draft(window, cx)),
                            ),
                    )
                    .child(
                        Button::new(delete_id)
                            .ghost()
                            .small()
                            .icon(Icon::new(IconName::Trash))
                            .label(text!("action.delete"))
                            .hint(
                                Hint::new(text!("action.delete"))
                                    .key(&Delete, WINDOW_KEY_CONTEXT)
                                    .beside_label(true),
                                cx,
                            )
                            .on_click(
                                cx.listener(|this, _, window, cx| this.delete_selected_draft(window, cx)),
                            ),
                    )
            }))
            .child(
                div()
                    .text_role(TextRole::Reader)
                    .child(mail_mime::document_to_text(&draft.text)),
            )
            .test_support()
            .into_any_element()
    }

    /// The email an agent asks to send, whole, with Approve and Reject: one at a time, in place
    /// of the reader, until the user decides.
    fn render_agent_send(
        &self,
        send: &AgentSend,
        draft: &LocalDraft,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mail = self.mail.read(cx);
        let files = mail.pending_agent_files();
        let body = mail
            .identities(draft.account)
            .map(|identities| agents::approval_body(draft, identities));
        let approvable = self.agent_body_seen(cx) && files.is_some() && body.is_some();
        let body = body.unwrap_or_default();
        let files = files.unwrap_or_default().to_vec();
        let preview = self
            .agent_preview
            .as_ref()
            .filter(|preview| preview.send == send.id);
        let cut_off = preview.and_then(|preview| preview.cut_off(cx));
        let mut fields = agents::approval_fields(draft);
        fields.extend(mail.pending_agent_protection().iter().map(Protection::line));
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let muted = theme.muted_foreground;
        let background = theme.background;
        v_flex()
            .id("agent-send")
            .track_scroll(&self.agent_scroll)
            .on_scroll(cx.listener(|_, _, _, cx| cx.notify()))
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(space.xl)
            .py(space.lg)
            .gap(space.md)
            .child(
                div()
                    .text_role(TextRole::Subject)
                    .child(text!("approve.asks", agent = agents::asker(send))),
            )
            .child(
                div()
                    .text_role(TextRole::Chrome)
                    .text_color(muted)
                    .child(agents::approval_note(&body)),
            )
            .child(
                v_flex()
                    .gap(space.xs)
                    .children(fields.into_iter().enumerate().map(|(index, (label, value))| {
                        h_flex()
                            .items_start()
                            .gap(space.sm)
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_role(TextRole::Chrome)
                                    .text_color(muted)
                                    .child(label),
                            )
                            .child(
                                div()
                                    .id(("agent-send-field", index))
                                    .flex_1()
                                    .min_w_0()
                                    .text_role(TextRole::Chrome)
                                    .child(value)
                                    .test_support(),
                            )
                    })),
            )
            .when(!files.is_empty(), |card| {
                let group = AttachmentGroup::new("agent-send-attachments").with_edge_fade(background);
                card.child(
                    group
                        .children(files.iter().enumerate().map(|(index, file)| {
                            let media = match &file.preview {
                                Some(preview) => AttachmentMedia::new().src(preview.clone()),
                                None => AttachmentMedia::new().child(Icon::new(IconName::File)),
                            };
                            Attachment::new()
                                .id(SharedString::from(format!("agent-send-attachment-{index}")))
                                .media(media)
                                .content(
                                    AttachmentContent::new()
                                        .title(AttachmentTitle::new(file.name.clone()))
                                        .description(
                                            AttachmentDescription::new(file.description()).tabular_figures(),
                                        ),
                                )
                        }))
                        .flex_wrap(),
                )
            })
            .when_some(preview, |card, preview| {
                card.child(
                    TabBar::new("agent-send-parts")
                        .segmented()
                        .selected_index(usize::from(preview.plain_text))
                        .child(Tab::new().label("HTML"))
                        .child(Tab::new().label(text!("compose.plain")))
                        .on_click(cx.listener(|this, index: &usize, _, cx| {
                            this.show_agent_plain_text(*index == 1, cx);
                        })),
                )
            })
            .when_some(cut_off, |card, note| {
                card.child(
                    div()
                        .id("agent-send-cut-off")
                        .text_role(TextRole::Chrome)
                        .text_color(muted)
                        .child(note)
                        .test_support(),
                )
            })
            .child(match preview {
                Some(preview) if !preview.plain_text => div()
                    .flex()
                    .flex_1()
                    .flex_shrink_0()
                    .min_h(theme::agent_preview_min_height())
                    .child(preview.reader.clone())
                    .into_any_element(),
                _ => div()
                    .id("agent-send-body")
                    .text_role(TextRole::Reader)
                    .child(body)
                    .into_any_element(),
            })
            .child(
                h_flex()
                    .gap(space.sm)
                    .child(
                        Button::new("approve-agent-send")
                            .primary()
                            .small()
                            .disabled(!approvable)
                            .icon(Icon::new(IconName::Check))
                            .label(text!("approve.button"))
                            .hint(
                                Hint::new(match approvable {
                                    true => text!("approve.button"),
                                    false => self.unread_because(cx).unwrap_or(text!("approve.still_read")),
                                })
                                .key(&ApproveAgentSend, WINDOW_KEY_CONTEXT)
                                .beside_label(approvable),
                                cx,
                            )
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.approve_agent_send(&ApproveAgentSend, window, cx);
                            })),
                    )
                    .child(
                        Button::new("reject-agent-send")
                            .outline()
                            .small()
                            .icon(Icon::new(IconName::Close))
                            .label(text!("approve.reject"))
                            .hint(
                                Hint::new(text!("approve.reject"))
                                    .key(&RejectAgentSend, WINDOW_KEY_CONTEXT)
                                    .beside_label(true),
                                cx,
                            )
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.reject_agent_send(&RejectAgentSend, window, cx);
                            })),
                    ),
            )
            .child(self.agent_seen_probe(cx))
            .test_support()
    }

    /// Draws the card again once laying it out has changed whether its whole text is on screen or
    /// the panel lies over it, which only the laid out frame tells.
    fn agent_seen_probe(&self, cx: &Context<Self>) -> impl IntoElement {
        let (inbox, seen) = (cx.entity().downgrade(), self.agent_body_seen(cx));
        canvas(
            move |_, _, cx| {
                cx.defer(move |cx| {
                    inbox
                        .update(cx, |inbox, cx| {
                            if inbox.agent_body_seen(cx) != seen || inbox.agent_cover_changed(cx) {
                                cx.notify();
                            }
                        })
                        .ok();
                });
            },
            |_, _, _, _| {},
        )
        .absolute()
    }

    /// Builds the HTML email of the send that waits for approval off the UI thread, and gives it
    /// a reader of its own for the approval card, with a reply's quoted history shown so the
    /// owner sees the whole body (ADR-0008). A plain-text one needs none.
    fn preview_agent_send(&mut self, cx: &mut Context<Self>) {
        let mail = self.mail.read(cx);
        let waiting = mail
            .pending_agent_send()
            .filter(|(_, draft)| !draft.plain)
            .and_then(|(send, draft)| Some((send.id, draft, mail.identities(draft.account)?)));
        let Some((send, draft, identities)) = waiting else {
            self.agent_preview = None;
            return;
        };
        if self
            .agent_preview
            .as_ref()
            .is_some_and(|preview| preview.send == send && preview.identities == *identities)
        {
            return;
        }
        let (draft, identities) = (draft.clone(), identities.clone());
        let reader = cx.new(Reader::preview);
        reader.update(cx, |reader, cx| {
            reader.clear(Placeholder::Notice(text!("reader.rendering")), cx);
        });
        let shown = reader.downgrade();
        let building = cx.background_spawn({
            let identities = identities.clone();
            async move { agents::approval_preview(send, &draft, &identities) }
        });
        let building = cx.spawn(async move |_, cx| {
            let message = building.await;
            shown
                .update(cx, |reader, cx| {
                    reader.show(message, cx);
                    if !reader.shows_quoted() {
                        reader.toggle_quoted(cx);
                    }
                })
                .ok();
        });
        self.agent_preview = Some(AgentPreview {
            send,
            identities,
            plain_text: false,
            _building: building,
            _drawing: cx.observe(&reader, |_, _, cx| cx.notify()),
            reader,
        });
        cx.notify();
    }

    /// Shows the plain-text part of the waiting send in place of its HTML, or with `plain_text`
    /// false the HTML again.
    fn show_agent_plain_text(&mut self, plain_text: bool, cx: &mut Context<Self>) {
        if let Some(preview) = &mut self.agent_preview {
            preview.plain_text = plain_text;
            self.agent_scroll = ScrollHandle::new();
            cx.notify();
        }
    }

    /// The send whose approval card is on screen: not while an answer is being written, which
    /// takes the card's place, nor behind a new message in Large, the account page, settings, the tab
    /// editor or onboarding screen.
    fn shown_agent_send(&self, cx: &App) -> Option<u64> {
        let hidden = self.in_reader(cx).is_some() || !self.shows_mail() || self.large(cx);
        if hidden || self.onboarding.is_some() {
            return None;
        }
        self.mail.read(cx).pending_agent_send().map(|(send, _)| send.id)
    }

    /// Gives each card its own scroll state, and asks for another frame until the card has been
    /// laid out: before that the scroll range is unknown, and a long body must not count as seen.
    /// A card the panel lay over goes back to its top, as what was scrolled past under it wasn't seen.
    fn sync_agent_scroll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let shown = self.shown_agent_send(cx);
        if shown != self.agent_scroll_for {
            self.agent_scroll = ScrollHandle::new();
            self.agent_scroll_for = shown;
        }
        if self.agent_cover_changed(cx) {
            self.agent_card_covered = !self.agent_card_covered;
            if !self.agent_card_covered {
                self.agent_scroll = ScrollHandle::new();
                if let Some(preview) = &self.agent_preview {
                    preview.reader.update(cx, Reader::scroll_to_top);
                }
            }
        }
        if shown.is_some() && !self.agent_card_laid_out() {
            let inbox = cx.entity();
            window.on_next_frame(move |_, cx| inbox.update(cx, |_, cx| cx.notify()));
        }
    }

    fn agent_card_laid_out(&self) -> bool {
        self.agent_scroll.bounds().size.height > Pixels::ZERO
    }

    /// The panel of a new message lies over part of the approval card.
    fn agent_card_under_panel(&self) -> bool {
        self.panel_place
            .is_some_and(|panel| panel.intersects(&self.agent_scroll.bounds()))
    }

    /// The panel has come to lie over the card shown, or has left it, since the card was last drawn.
    fn agent_cover_changed(&self, cx: &App) -> bool {
        self.shown_agent_send(cx).is_some()
            && self.agent_card_laid_out()
            && self.agent_card_covered != self.agent_card_under_panel()
    }

    fn agent_body_seen(&self, cx: &App) -> bool {
        self.agent_card_laid_out()
            && !self.agent_card_covered
            && !self.agent_card_under_panel()
            && agents::seen_whole_body(
                f32::from(self.agent_scroll.offset().y),
                f32::from(self.agent_scroll.max_offset().y),
            )
            && self.agent_html_seen(cx)
    }

    /// Whether the HTML of the waiting send, unless it goes as plain text, was shown to its end.
    /// HTML the card cuts off must have its plain text on screen as well.
    fn agent_html_seen(&self, cx: &App) -> bool {
        let Some((send, draft)) = self.mail.read(cx).pending_agent_send() else {
            return false;
        };
        draft.plain
            || self.agent_preview.as_ref().is_some_and(|preview| {
                let reader = preview.reader.read(cx);
                preview.send == send.id
                    && reader.shows_end(MessageId(send.id))
                    && preview.cut_off(cx).is_none()
            })
    }

    /// Whether the approval card, if one is shown, has read its files and laid out its HTML.
    fn agent_card_settled(&self, cx: &App) -> bool {
        self.shown_agent_send(cx).is_none()
            || self.mail.read(cx).pending_agent_files().is_some()
                && self.agent_preview.as_ref().is_none_or(|preview| {
                    let reader = preview.reader.read(cx);
                    reader.notice().is_none() && !reader.rendering()
                })
    }

    /// Why the waiting send can't be approved yet, while its text wasn't all on screen.
    fn unread_because(&self, cx: &App) -> Option<SharedString> {
        if self.agent_body_seen(cx) {
            return None;
        }
        if self.agent_card_under_panel() {
            return Some(text!("approve.under_message"));
        }
        Some(match self.agent_preview.as_ref() {
            Some(preview) if preview.reader.read(cx).notice().is_some() => {
                text!("approve.still_rendered")
            }
            preview => preview
                .and_then(|preview| preview.cut_off(cx))
                .unwrap_or(text!("approve.scroll")),
        })
    }

    fn approve_agent_send(&mut self, _: &ApproveAgentSend, window: &mut Window, cx: &mut Context<Self>) {
        let Some(send) = self.shown_agent_send(cx) else {
            return;
        };
        if let Some(why) = self.unread_because(cx) {
            window.push_notification(why, cx);
            return;
        }
        self.agent_scroll = ScrollHandle::new();
        match self.mail.update(cx, |mail, cx| mail.approve_agent_send(send, cx)) {
            Ok((draft, hold)) => self.on_sent(
                Sent {
                    draft,
                    window: hold,
                    scheduled: None,
                },
                window,
                cx,
            ),
            Err(error) => window.push_notification(text!("error.did_not_work_stop", error = error), cx),
        }
        self.preview_agent_send(cx);
        cx.notify();
    }

    fn reject_agent_send(&mut self, _: &RejectAgentSend, window: &mut Window, cx: &mut Context<Self>) {
        let Some(send) = self.shown_agent_send(cx) else {
            return;
        };
        self.agent_scroll = ScrollHandle::new();
        let note = match self.mail.update(cx, |mail, cx| mail.reject_agent_send(send, cx)) {
            Ok(()) => {
                self.forget_undo(window, cx);
                text!("approve.rejected").to_string()
            }
            Err(error) => text!("error.did_not_work_stop", error = error).into(),
        };
        self.preview_agent_send(cx);
        window.push_notification(note, cx);
        cx.notify();
    }

    /// The mark over the sidebar, the search field over the list it searches, and the account
    /// button with its menu. On macOS it is the title bar too: the traffic lights sit at its left
    /// and it moves the window.
    fn render_top_bar(&self, compact: bool, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let typing = self.search.focus_handle(cx).is_focused(window);
        let over_list = theme::message_list_width(self.list_width(cx)).to_pixels(window.rem_size())
            - theme::list_gutter() * 2.;
        let mark = mark(theme::top_bar_mark_size(), theme.radius, cx)
            .id("mark")
            .test_support();
        let wordmark = wordmark(theme::top_bar_wordmark_height(), cx);
        let search = div()
            .id("search")
            .test_support()
            .ml(theme::list_gutter())
            .map(|search| match self.one_pane {
                true => search.flex_1().max_w(theme::search_width()),
                false => search.w(over_list),
            })
            .on_action(cx.listener(|this, _: &Escape, window, cx| this.clear_search(window, cx)))
            .child(
                Input::new(&self.search)
                    .min_h(theme::control_height())
                    .rounded(theme::field_radius())
                    .when(!typing, |input| {
                        input.bg(theme.muted).border_color(theme.transparent)
                    })
                    .prefix(
                        Icon::new(IconName::Search)
                            .small()
                            .text_color(theme.muted_foreground),
                    )
                    .when(
                        settings::show_keys(cx) && !typing && self.search.read(cx).value().is_empty(),
                        |input| input.suffix(Kbd::label("/")),
                    )
                    .cleanable(true)
                    .aria_label(text!("search.placeholder")),
            );
        let brand = h_flex()
            .flex_shrink_0()
            .min_w(match compact {
                true => theme::rail_width(),
                false => theme::sidebar_width(),
            })
            .pl(match crate::MACOS {
                true => theme::traffic_lights_inset(),
                false => theme::top_bar_inset(),
            })
            .gap(space.sm)
            .child(mark)
            .when(!compact, |brand| brand.child(wordmark));
        let muted = |id: &'static str, label: SharedString, action: &dyn gpui_kit::Action| {
            ToolbarButton::new(id, IconName::BellOff, label, action, WINDOW_KEY_CONTEXT).icon_only(compact)
        };
        let muted = match crate::desktop::notifies(cx) {
            false => Some(muted(
                "do-not-disturb",
                text!("do_not_disturb.on"),
                &ToggleDoNotDisturb,
            )),
            true => crate::desktop::paused(cx).map(|until| muted("paused", until, &ResumeNotifications)),
        };
        let account = self.render_account_menu(cx);
        let bar = h_flex()
            .id("top-bar")
            .flex_shrink_0()
            .h(theme::header_height())
            .pr(space.md)
            .justify_between()
            .child(h_flex().flex_1().min_w_0().child(brand).child(search))
            .child(
                h_flex()
                    .flex_shrink_0()
                    .gap(space.xs)
                    .children(muted)
                    .child(account),
            );
        crate::desktop::drag_area(bar, window, cx).test_support()
    }

    /// The account button for the account whose mailbox shows.
    fn render_account_menu(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let shown = match self.current {
            Some(Place::Mailbox(id)) => self.account_of(id).map(|mailbox| mailbox.account),
            _ => None,
        };
        account_button(
            self.mail.read(cx).accounts(),
            shown,
            &self.account_button,
            cx.weak_entity(),
            cx,
        )
    }

    /// Shows `account`'s Inbox, now or once the server has listed it.
    pub(crate) fn show_inbox_of(&mut self, account: AccountId, window: &mut Window, cx: &mut Context<Self>) {
        match self.inbox_of(account) {
            Some(inbox) => self.select(inbox, window, cx),
            None => self.awaited_inbox = Some(account),
        }
    }

    fn inbox_of(&self, account: AccountId) -> Option<Place> {
        self.mailboxes
            .iter()
            .find(|mailbox| mailbox.account == account && mailbox.role == Some(MailboxRole::Inbox))
            .map(|mailbox| Place::Mailbox(mailbox.id))
    }

    /// The toolbar over the reader (docs/DESIGN.md, "Reader"): labelled buttons in groups split by
    /// rules, down to their icons where [`theme::toolbar_labels_from`] leaves their words no room.
    fn render_toolbar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let on_threads = !self.shows_draft(cx);
        let (labels_from, words) = theme::toolbar_labels_from(self.one_pane);
        let [labels_from, words] = [labels_from, words].map(|width| width.to_pixels(window.rem_size()));
        let wider = window.viewport_size().width - labels_from;
        let back = (self.one_pane && self.reading).then(|| {
            let list = self.list_title(cx);
            ToolbarButton::new(
                "back",
                IconName::ChevronLeft,
                list,
                &FocusMessageList,
                WINDOW_KEY_CONTEXT,
            )
        });
        let room = match wider < Pixels::ZERO {
            true => Pixels::ZERO,
            false if in_english() => Pixels::MAX,
            false => words + wider - back.as_ref().map_or(Pixels::ZERO, |back| back.words(window)),
        };
        let mut buttons = match on_threads {
            true => self.toolbar_buttons(room, window, cx),
            false => Vec::new(),
        };
        if on_threads && !self.lists_marked(cx) {
            buttons.push(self.render_message_options(cx).into_any_element());
        }
        let space = cx.theme().spacing_tokens();
        h_flex()
            .id("reader-toolbar")
            .test_support()
            .flex_shrink_0()
            .h(theme::header_height())
            .px(match back {
                Some(_) => space.md,
                None => theme::toolbar_inset(),
            })
            .gap(space.xs)
            .when_some(back, |toolbar, back| {
                toolbar
                    .child(back)
                    .when(on_threads, |toolbar| toolbar.child(toolbar_rule(space.xs)))
            })
            .children(buttons)
    }

    /// What can be done to the marked threads, or to the selected one: icons alone where the words
    /// need more than `room`.
    fn toolbar_buttons(&self, room: Pixels, window: &Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let marked = self
            .list
            .update(cx, |list, cx| list.delegate_mut().first_checked_rows(cx));
        let rows = match marked.is_empty() {
            true => self.selected(cx).into_iter().collect(),
            false => marked,
        };
        let in_junk = rows.iter().any(|row| self.holds_junk(row.mailbox));
        let in_trash = !rows.is_empty() && rows.iter().all(|row| self.is_trash(row.mailbox));
        let unread = rows.iter().any(|row| row.unread);
        let space = cx.theme().spacing_tokens();
        let button = |id: &'static str, icon, label: SharedString, action: &dyn gpui_kit::Action| {
            ToolbarButton::new(id, icon, label, action, WINDOW_KEY_CONTEXT)
                .disabled_because(rows.is_empty().then_some(text!("toolbar.select_first")))
        };
        let snooze = match self.listing {
            Listing::Snoozed => button(
                "unsnooze",
                IconName::AlarmClockOff,
                text!("action.unsnooze"),
                &Unsnooze,
            ),
            _ => button("snooze", IconName::AlarmClock, text!("action.snooze"), &Snooze),
        };
        let junk = match in_junk {
            true if rows.iter().all(|row| self.is_imported_junk(row.mailbox)) => {
                button("not-junk", IconName::Inbox, text!("action.not_junk"), &NotJunk)
                    .disabled_because(Some(text!("toolbar.imported_junk")))
            }
            true => button("not-junk", IconName::Inbox, text!("action.not_junk"), &NotJunk),
            false => button("junk", IconName::OctagonAlert, text!("action.junk"), &Junk),
        };
        let delete = match in_trash {
            true => text!("action.delete_forever"),
            false => text!("action.delete"),
        };
        let read = match unread {
            true => button(
                "read",
                IconName::MailOpen,
                text!("toolbar.mark_read"),
                &ToggleRead,
            ),
            false => button("read", IconName::Mail, text!("toolbar.mark_unread"), &ToggleRead),
        };
        let labelled = [
            button("archive", IconName::Archive, text!("action.archive"), &Archive),
            button("delete", IconName::Trash, delete, &Delete),
            snooze,
            button("move", IconName::FolderInput, text!("toolbar.move"), &MoveTo),
            read,
        ];
        let words = labelled
            .iter()
            .fold(Pixels::ZERO, |words, button| words + button.words(window));
        let [archive, delete, snooze, move_to, read] =
            labelled.map(|button| button.icon_only(words > room).into_any_element());
        vec![
            archive,
            delete,
            junk.icon_only(true).into_any_element(),
            toolbar_rule(space.xs),
            snooze,
            move_to,
            toolbar_rule(space.xs),
            read,
        ]
    }

    /// What else can be done with the message in the reader.
    fn render_message_options(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let printable = self.reader.read(cx).printable();
        let inbox = cx.weak_entity();
        let hint = match printable {
            Some(_) => text!("message.more"),
            None => text!("message.more_select_first"),
        };
        Button::new("message-options")
            .ghost()
            .size(theme::control_height())
            .icon(Icon::new(IconName::Ellipsis))
            .accessibility_label(text!("message.more"))
            .hint(Hint::new(hint), cx)
            .tooltip_placement(Placement::Bottom)
            .disabled(printable.is_none())
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, cx| {
                let job = inbox
                    .upgrade()
                    .and_then(|inbox| inbox.read(cx).print_job(true, cx));
                let thread = job.is_some_and(|job| job.messages.len() > 1);
                menu.item(PopupMenuItem::new(text!("menu.print")).action(Box::new(PrintMessage)))
                    .when(thread, |menu| {
                        menu.item(
                            PopupMenuItem::new(text!("message.print_conversation"))
                                .action(Box::new(PrintConversation)),
                        )
                    })
                    .item(PopupMenuItem::new(text!("menu.save_pdf")).action(Box::new(SavePdf)))
            })
    }

    /// The marked rows in the reader's place, each with a button that unmarks it.
    fn render_marked(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let marked = self.list.read(cx).delegate().checked_indices();
        let space = cx.theme().spacing_tokens();
        let title = plural!("list.selected_messages", marked.len());
        v_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .max_w(theme::reader_column_width())
            .px(theme::reader_inset())
            .pt(space.lg + space.xs)
            .gap(space.lg)
            .child(div().text_role(TextRole::Subject).child(title))
            .child(
                uniform_list(
                    "marked-rows",
                    marked.len(),
                    cx.processor(move |this, shown: std::ops::Range<usize>, _, cx| {
                        shown
                            .filter_map(|at| this.render_marked_row(*marked.get(at)?, cx))
                            .collect::<Vec<_>>()
                    }),
                )
                .flex_1(),
            )
    }

    fn render_marked_row(&self, at: usize, cx: &mut Context<Self>) -> Option<AnyElement> {
        let row = self
            .list
            .update(cx, |list, cx| list.delegate_mut().row(at, cx).cloned())?;
        let outgoing = self.list.read(cx).delegate().outgoing;
        let (name, person) = thread_list::listed_under(&row, outgoing);
        let address = person.map_or_default(|person| person.email.clone());
        let photo = self.mail.update(cx, |mail, cx| {
            mail.sender_photo((row.mailbox, row.message), &address, cx)
        });
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let unmark = Button::new("unmark")
            .ghost()
            .size(theme::control_height())
            .icon(Icon::new(IconName::Close))
            .accessibility_label(text!("list.remove"))
            .hint(Hint::new(text!("list.remove")), cx)
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_checked(at, cx)));
        Some(
            h_flex()
                .id(("marked", row.message.0))
                .test_support()
                .w_full()
                .h(theme::marked_row_height())
                .gap(space.md)
                .text_role(TextRole::List)
                .child(Avatar::new(&name, &address).photo(photo.map(|found| found.photo)))
                .child(
                    div()
                        .flex_shrink_0()
                        .w(theme::marked_sender_width())
                        .font_weight(FontWeight::MEDIUM)
                        .truncate()
                        .child(name),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(theme.muted_foreground)
                        .child(format::subject(row.subject.as_deref())),
                )
                .child(unmark)
                .into_any_element(),
        )
    }
}

impl Render for Inbox {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_agent_scroll(window, cx);
        // The drag left the window again, was let go or was cancelled.
        if !cx.has_active_drag() {
            self.dragging_list = None;
            self.dragged_in = None;
            self.panel_dragged.stop();
            self.carried = CarriedOver::default();
        }
        let toasts = theme::toast_bottom(self.folded(cx), window);
        if cx.theme().notification.margins.bottom != toasts {
            gpui_kit::component::Theme::global_mut(cx)
                .notification
                .margins
                .bottom = toasts;
        }
        if let Some(open) = self.strip_open(cx).cloned() {
            let tabs = self.open_drafts.all().to_vec();
            open.update(cx, |open, _| open.show_tabs(tabs));
        }
        let theme = cx.theme();
        let (background, foreground) = (theme.background, theme.foreground);
        let onboarding = self.onboarding.clone().filter(|_| self.shows_mail());
        if onboarding.is_some() {
            let strip = crate::MACOS.then(|| {
                let strip = div().id("title-strip").flex_shrink_0().h(theme::header_height());
                crate::desktop::drag_area(strip, window, cx)
            });
            // Its etchings run under the title bar, and its controls stay clear of it.
            return v_flex()
                .size_full()
                .bg(background)
                .text_color(foreground)
                .relative()
                .child(use_probe(self.mail.downgrade()))
                .children(onboarding)
                .children(strip.map(|strip| strip.absolute().top_0().left_0().w_full()))
                .into_any_element();
        }
        let compact =
            window.viewport_size().width < theme::compact_sidebar_below().to_pixels(window.rem_size());
        let one_pane = theme::one_pane(window);
        self.one_pane = one_pane;
        let panel = self.panel(cx).cloned().and_then(|panel| {
            let place = self.place_panel(panel.read(cx).stands(), window)?;
            Some((panel, place))
        });
        if panel.is_some() || self.coming.is_none() {
            self.panel_place = panel.as_ref().map(|&(_, place)| place);
        }
        let covered = self.covered(cx);
        let work_open = self.reading || covered;
        // The Inbox keeps its list, its tabs and its reader: mail is about to land in them.
        let tabs = matches!(self.listing, Listing::Place(_, Some(_)));
        let quiet_folder = self
            .quiet(cx)
            .filter(|quiet| !covered && !tabs && !matches!(quiet, Quiet::Inbox { .. }));
        let frame = theme.sidebar;
        let reading = self.reader.focus_handle(cx).contains_focused(window, cx);
        let keyboard = window.last_input_was_keyboard();
        let edge = match reading && (keyboard || !one_pane) {
            true => theme.ring,
            false => theme.border,
        };
        let sheet = sheet(edge, cx);
        let focus_edge = (reading && keyboard).then(|| {
            div()
                .absolute()
                .inset_0()
                .rounded(theme::sheet_radius())
                .border_1()
                .border_color(theme.ring)
        });
        let drop_edge = self.dragged_in.as_ref().map(|_| {
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(theme.drop_target)
                .border_1()
                .border_color(theme.primary)
                .text_role(TextRole::Label)
                .child(text!("list.drop_to_import"))
        });
        v_flex()
            .relative()
            // Files dropped on a message being written are attached to it, and a dialog takes its own.
            .map(
                |shell| match self.compose.is_none() && !window.has_active_dialog(cx) {
                    true => on_files(shell, cx),
                    false => shell,
                },
            )
            .key_context(WINDOW_KEY_CONTEXT)
            .child(use_probe(self.mail.downgrade()))
            .on_action(cx.listener(Self::focus_search))
            .on_action(cx.listener(Self::open_palette))
            .on_action(cx.listener(Self::show_keyboard))
            .on_action(cx.listener(Self::add_account))
            .on_action(cx.listener(|this, _: &ImportMail, window, cx| {
                this.import_mail(Vec::new(), window, cx);
            }))
            .on_action(cx.listener(Self::open_settings))
            .on_action(cx.listener(|this, _: &OpenContacts, window, cx| this.show_contacts(window, cx)))
            .on_action(cx.listener(|this, _: &CheckForMail, _, cx| {
                this.mail.update(cx, Mail::check_mail);
            }))
            .on_action(|_: &ToggleDoNotDisturb, _, cx| {
                crate::desktop::set_notifies(!crate::desktop::notifies(cx), cx);
            })
            .on_action(|_: &PauseUntilTomorrow, _, cx| crate::desktop::set_paused(true, cx))
            .on_action(|_: &ResumeNotifications, _, cx| crate::desktop::set_paused(false, cx))
            .on_action(cx.listener(|this, _: &FocusMessageList, window, cx| {
                if let Some(page) = this.setup().cloned() {
                    return page.update(cx, |page, cx| page.leave(window, cx));
                }
                if this.settings.is_some() {
                    this.close_settings(window, cx);
                    return;
                }
                if let Some(contacts) = &this.contacts {
                    return contacts.update(cx, |contacts, cx| contacts.back(window, cx));
                }
                if this.tab_editor.is_some() {
                    return this.close_tab_editor(window, cx);
                }
                if this.close_reader(window, cx) {
                    return;
                }
                this.clear_checked(window, cx);
            }))
            // The sidebar still leads to these beside the account page.
            .when(self.settings.is_none(), |shell| {
                shell
                    .on_action(cx.listener(|this, _: &ShowSnoozed, window, cx| {
                        this.show_local(Some(LocalView::Snoozed), window, cx);
                    }))
                    .on_action(cx.listener(|this, _: &ShowScheduled, window, cx| {
                        this.show_local(Some(LocalView::Scheduled), window, cx);
                    }))
                    .on_action(cx.listener(Self::new_message))
            })
            .on_action(cx.listener(Self::focus_next_pane))
            .on_action(cx.listener(Self::move_compose))
            .when(self.no_page_open() && !self.large(cx), |shell| {
                shell
                    .on_action(cx.listener(|this, _: &EditTabs, window, cx| {
                        this.edit_tabs(window, cx);
                    }))
                    .on_action(cx.listener(Self::undo_last))
            })
            // Settings, the account page, an open tab and a new message in Large hide the list and the
            // reader, so nothing may act on their selection.
            .when(self.acts_on_mail(cx), |shell| {
                shell
                    .on_action(cx.listener(|this, _: &ToggleRemoteContent, _, cx| {
                        this.reader
                            .update(cx, super::reader::Reader::toggle_remote_content);
                    }))
                    .on_action(cx.listener(|this, _: &RetryRemoteContent, _, cx| {
                        this.reader
                            .update(cx, super::reader::Reader::retry_remote_content);
                    }))
                    .on_action(cx.listener(|this, _: &LoadAllRemoteContent, _, cx| {
                        this.reader
                            .update(cx, super::reader::Reader::load_all_remote_content);
                    }))
                    .on_action(cx.listener(|this, _: &ToggleSimplified, _, cx| {
                        this.reader.update(cx, super::reader::Reader::toggle_simplified);
                    }))
                    .on_action(cx.listener(|this, _: &ToggleQuoted, _, cx| {
                        this.reader.update(cx, super::reader::Reader::toggle_quoted);
                    }))
                    .on_action(cx.listener(|this, _: &AlwaysLoadRemoteContent, _, cx| {
                        this.reader
                            .update(cx, |reader, cx| reader.load_remote_content_from_sender(true, cx));
                    }))
                    .on_action(cx.listener(|this, _: &Unsubscribe, _, cx| {
                        this.reader.update(cx, super::reader::Reader::unsubscribe);
                    }))
                    .on_action(cx.listener(|this, _: &AcceptInvitation, window, cx| {
                        this.answer_invitation(Attendance::Accepted, window, cx);
                    }))
                    .on_action(cx.listener(|this, _: &MaybeInvitation, window, cx| {
                        this.answer_invitation(Attendance::Tentative, window, cx);
                    }))
                    .on_action(cx.listener(|this, _: &DeclineInvitation, window, cx| {
                        this.answer_invitation(Attendance::Declined, window, cx);
                    }))
                    .on_action(cx.listener(|this, _: &OpenInCalendar, window, cx| {
                        this.reader
                            .update(cx, |reader, cx| reader.open_in_calendar(window, cx));
                    }))
                    .on_action(cx.listener(|this, _: &FindInMessage, window, cx| {
                        this.reader.update(cx, |reader, cx| reader.open_find(window, cx));
                    }))
                    .on_action(cx.listener(|this, _: &NextInThread, _, cx| {
                        this.reader
                            .update(cx, |reader, cx| reader.open_in_thread(true, cx));
                    }))
                    .on_action(cx.listener(|this, _: &PreviousInThread, _, cx| {
                        this.reader
                            .update(cx, |reader, cx| reader.open_in_thread(false, cx));
                    }))
                    .on_action(cx.listener(Self::archive))
                    .on_action(cx.listener(Self::delete))
                    .on_action(cx.listener(Self::empty_trash))
                    .on_action(cx.listener(|this, _: &Junk, window, cx| {
                        let targets = this.targets(window, cx);
                        this.mark_junk(targets, true, window, cx);
                    }))
                    .on_action(cx.listener(|this, _: &NotJunk, window, cx| {
                        let targets = this.targets(window, cx);
                        this.mark_junk(targets, false, window, cx);
                    }))
                    .on_action(cx.listener(Self::snooze))
                    .on_action(cx.listener(Self::unsnooze))
                    .on_action(cx.listener(Self::toggle_flag))
                    .on_action(cx.listener(Self::toggle_read))
                    .on_action(cx.listener(Self::toggle_check))
                    .on_action(cx.listener(Self::check_all))
                    .on_action(cx.listener(Self::open_move_picker))
                    .on_action(cx.listener(Self::mark_all_read))
                    .on_action(cx.listener(Self::new_folder))
                    .on_action(cx.listener(Self::rename_folder))
                    .on_action(cx.listener(Self::delete_folder))
                    .on_action(cx.listener(Self::approve_agent_send))
                    .on_action(cx.listener(Self::reject_agent_send))
                    .on_action(
                        cx.listener(|this, _: &SearchOnServer, window, cx| this.search_on_server(window, cx)),
                    )
                    .on_action(
                        cx.listener(|this, _: &Reply, window, cx| this.answer(Answer::Reply, window, cx)),
                    )
                    .on_action(cx.listener(|this, _: &ReplyAll, window, cx| {
                        this.answer(Answer::ReplyAll, window, cx);
                    }))
                    .on_action(
                        cx.listener(|this, _: &Forward, window, cx| this.answer(Answer::Forward, window, cx)),
                    )
                    .on_action(cx.listener(Self::edit_draft))
                    .on_action(cx.listener(|this, _: &PrintMessage, window, cx| {
                        this.print(false, print::To::Printer, window, cx);
                    }))
                    .on_action(cx.listener(|this, _: &PrintConversation, window, cx| {
                        this.print(true, print::To::Printer, window, cx);
                    }))
                    .on_action(cx.listener(|this, _: &SavePdf, window, cx| {
                        this.print(false, print::To::File, window, cx);
                    }))
            })
            .size_full()
            .bg(frame)
            .text_color(foreground)
            .child(self.render_top_bar(compact, window, cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .map(|shell| match &self.settings {
                        Some(settings) => shell.child(self.render_settings_sidebar(settings, compact, cx)),
                        None => shell.child(self.render_sidebar(compact, window, cx)),
                    })
                    .child(
                        h_flex()
                            .id("content")
                            .flex_1()
                            .min_w_0()
                            .items_stretch()
                            .on_drag_move(cx.listener(
                                |this, event: &DragMoveEvent<ResizeList>, window, cx| {
                                    let from_edge = event.event.position.x - event.bounds.left();
                                    this.dragging_list =
                                        Some(theme::list_width_at(from_edge, window.rem_size()));
                                    cx.notify();
                                },
                            ))
                            .on_drop(cx.listener(|this, _: &ResizeList, _, cx| {
                                if let Some(width) = this.dragging_list {
                                    this.save_list_width(width, cx);
                                }
                            }))
                            .on_mouse_up_out(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    if let Some(width) = this.dragging_list {
                                        this.save_list_width(width, cx);
                                    }
                                }),
                            )
                            .map(|content| match (self.setup(), &self.settings) {
                                (Some(page), _) => content.child(sheet.child(page.clone())),
                                (None, Some(settings)) => content.child(sheet.child(settings.clone())),
                                (None, None) if let Some(contacts) = &self.contacts => {
                                    content.child(contacts.clone())
                                }
                                (None, None) if let Some(quiet) = quiet_folder => {
                                    let sheet = sheet.child(self.render_quiet_folder(quiet, one_pane, cx));
                                    content.child(self.over_folded(sheet, window, cx))
                                }
                                (None, None) => content
                                    .when(!one_pane || !work_open, |content| {
                                        content.child(self.render_list_column(one_pane, window, cx))
                                    })
                                    .when(!one_pane || work_open, |content| {
                                        let sheet = sheet
                                            .when(!one_pane, |sheet| sheet.ml(theme::list_gutter()))
                                            .child(self.render_work(window, cx))
                                            .children(focus_edge);
                                        content.child(match one_pane {
                                            true => self.over_folded(sheet, window, cx),
                                            false => sheet.into_any_element(),
                                        })
                                    }),
                            }),
                    ),
            )
            .map(|shell| match (&panel, &self.sinking) {
                (Some((panel, place)), _) => {
                    let motion = match self.panel_rises {
                        true => Motion::Rises,
                        false => Motion::Still,
                    };
                    compose_panel::over(shell, panel, *place, motion, cx)
                }
                (None, Some(sinking)) => {
                    compose_panel::over(shell, &sinking.panel, sinking.place, Motion::Sinks, cx)
                }
                (None, None) => shell,
            })
            .children(drop_edge)
            .into_any_element()
    }
}

/// The sheet on the window's frame, with `edge` as its border.
pub(crate) fn sheet(edge: Hsla, cx: &App) -> impl IntoElement + ParentElement + Styled + use<> {
    let theme = cx.theme();
    let inset = theme.spacing_tokens().sm;
    h_flex()
        .id("sheet")
        .test_support()
        .relative()
        .flex_1()
        .min_w_0()
        .items_stretch()
        .mr(inset)
        .mb(inset)
        .bg(theme.background)
        .border_1()
        .border_color(edge)
        .rounded(theme::sheet_radius())
        .overflow_hidden()
}

impl TakesFiles for Inbox {
    fn dragged_in(&mut self) -> &mut DraggedIn {
        &mut self.dragged_in
    }

    fn dropped(&mut self, paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        self.import_mail(paths, window, cx);
    }
}

/// How wide the window is beside the icon rail.
fn beside_rail(window: &Window) -> Pixels {
    window.viewport_size().width - theme::rail_width()
}

impl Inbox {
    /// `sheet` where no list is beside it, which ends above the drafts folded away as the list does.
    fn over_folded(
        &self,
        sheet: impl IntoElement + gpui_kit::Styled,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match self.render_folded(beside_rail(window), window, cx) {
            Some(folded) => v_flex()
                .flex_1()
                .min_w_0()
                .child(sheet.min_h_0())
                .child(folded)
                .into_any_element(),
            None => sheet.into_any_element(),
        }
    }

    /// What the sheet shows beside the list: the tab editor, an answer being written, an agent's send
    /// to approve, a draft scheduled or kept only here, the marked rows or the reader.
    fn render_work(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(editor) = self.tab_editor() {
            return v_flex().flex_1().min_w_0().child(editor.clone());
        }
        match (
            self.in_reader(cx),
            self.mail.read(cx).pending_agent_send().cloned(),
        ) {
            (Some(compose), _) => self.render_compose(compose, cx),
            (None, Some((send, draft))) => v_flex()
                .flex_1()
                .min_w_0()
                .child(self.render_agent_send(&send, &draft, cx)),
            (None, None) if self.shows_draft(cx) => v_flex()
                .flex_1()
                .min_w_0()
                .child(self.render_toolbar(window, cx))
                .child(self.render_draft(cx)),
            (None, None) if let Some(quiet) = self.quiet(cx) => v_flex()
                .flex_1()
                .min_w_0()
                .child(QuietPage::new(quiet, theme::quiet_inbox(false)).arrives(self.emptied)),
            (None, None) if self.lists_marked(cx) => v_flex()
                .flex_1()
                .min_w_0()
                .child(self.render_toolbar(window, cx))
                .child(self.render_marked(cx)),
            (None, None) => v_flex()
                .flex_1()
                .min_w_0()
                .when(self.reading || self.row_count(cx) > 0, |work| {
                    work.child(self.render_toolbar(window, cx))
                })
                .child(self.reader.clone()),
        }
    }
}

/// Tells the mail that the window is in use, for each pointer move, click and scroll in it, wherever it
/// lands: a zero-size element that listens to the whole window. Keys are heard in [`Inbox::new`].
fn use_probe(mail: WeakEntity<Mail>) -> impl IntoElement {
    fn hear<E: MouseEvent>(mail: WeakEntity<Mail>, window: &mut Window) {
        window.on_mouse_event(move |_: &E, phase, _, cx| {
            if phase == DispatchPhase::Capture {
                mail.update(cx, Mail::window_used).ok();
            }
        });
    }
    canvas(
        |_, _, _| {},
        move |_, (), window, _| {
            hear::<MouseMoveEvent>(mail.clone(), window);
            hear::<MouseDownEvent>(mail.clone(), window);
            hear::<ScrollEvent>(mail, window);
        },
    )
    .absolute()
}

/// A rule between a toolbar's groups, with `beside` on both sides.
pub(crate) fn toolbar_rule(beside: Pixels) -> AnyElement {
    Separator::vertical()
        .h(TextRole::Meta.line_height())
        .mx(beside)
        .into_any_element()
}

fn seen() -> Flags {
    Flags {
        seen: true,
        ..Flags::default()
    }
}

/// The subject of the one thread `targets` holds, for a toast to name.
fn subject_of(targets: &[Target]) -> Option<String> {
    match targets {
        [(row, ..)] => Some(format::subject(row.subject.as_deref())),
        _ => None,
    }
}

fn push_status(window: &mut Window, message: impl Into<SharedString>, cx: &mut App) {
    let toast = status_toast(window, message, cx);
    window.push_notification(toast, cx);
}

fn say_not_undone(undone: Result<(), String>, window: &mut Window, cx: &mut App) {
    if let Err(error) = undone {
        window.push_notification(text!("error.not_undone", error = error), cx);
    }
}

fn sending_in(seconds: u64) -> String {
    text!("done.sending_in", seconds = seconds).into()
}

/// The mail in `mailbox` that setting `flags` on `uids` as `mode` says marks read.
fn marked_read(
    account: AccountId,
    mailbox: MailboxId,
    uids: &[Uid],
    mode: StoreMode,
    flags: &Flags,
) -> Vec<MailKey> {
    if mode == StoreMode::Remove || !flags.seen {
        return Vec::new();
    }
    uids.iter()
        .map(|&uid| MailKey {
            account,
            mailbox,
            uid,
        })
        .collect()
}

fn undo_send_label(seconds: u32) -> SharedString {
    let seconds = usize::try_from(seconds).unwrap_or(usize::MAX);
    plural!("undo_send.seconds", seconds)
}

pub(crate) fn role_name(role: MailboxRole) -> SharedString {
    match role {
        MailboxRole::Inbox => text!("mailbox.inbox"),
        MailboxRole::Sent => text!("mailbox.sent"),
        MailboxRole::Drafts => text!("mailbox.drafts"),
        MailboxRole::Trash => text!("mailbox.trash"),
        MailboxRole::Archive => text!("mailbox.archive"),
        MailboxRole::Junk => text!("mailbox.junk"),
    }
}

/// What the id of the row of a mailbox of `role` names it by, in every language.
fn role_key(role: MailboxRole) -> &'static str {
    match role {
        MailboxRole::Inbox => "Inbox",
        MailboxRole::Sent => "Sent",
        MailboxRole::Drafts => "Drafts",
        MailboxRole::Trash => "Trash",
        MailboxRole::Archive => "Archive",
        MailboxRole::Junk => "Junk",
    }
}

fn role_icon(role: Option<MailboxRole>) -> IconName {
    match role {
        Some(MailboxRole::Inbox) => IconName::Inbox,
        Some(MailboxRole::Drafts) => IconName::FilePen,
        Some(MailboxRole::Sent) => IconName::Send,
        Some(MailboxRole::Archive) => IconName::Archive,
        Some(MailboxRole::Junk) => IconName::OctagonAlert,
        Some(MailboxRole::Trash) => IconName::Trash,
        None => IconName::Folder,
    }
}

/// What the list is titled when it shows every account's mailbox of `role`.
fn unified_label(role: MailboxRole) -> SharedString {
    match role {
        MailboxRole::Inbox => text!("unified.inboxes"),
        MailboxRole::Drafts => text!("unified.drafts"),
        MailboxRole::Sent => text!("unified.sent"),
        MailboxRole::Archive => text!("unified.archives"),
        MailboxRole::Junk => text!("unified.junk"),
        MailboxRole::Trash => text!("unified.trash"),
    }
}

/// The glyph beside an account's name while its mail isn't syncing; its tooltip says why.
fn trouble_glyph(status: &Status) -> Option<IconName> {
    match status {
        Status::UpToDate | Status::Syncing => None,
        Status::Offline | Status::InUse => Some(IconName::CircleAlert),
        Status::NoPassword | Status::LoginRefused | Status::Untrusted => Some(IconName::TriangleAlert),
        Status::Stopped(_) => Some(IconName::CircleX),
    }
}

/// What the sidebar's groups hold: menus of rows, and the quiet line under a syncing account.
#[derive(Clone)]
enum SidebarBlock {
    Menu(Box<SidebarMenu>),
    Line {
        id: SharedString,
        text: SharedString,
        collapsed: bool,
    },
}

impl Collapsible for SidebarBlock {
    fn collapsed(self, collapsed: bool) -> Self {
        match self {
            SidebarBlock::Menu(menu) => SidebarBlock::Menu(Box::new((*menu).collapsed(collapsed))),
            SidebarBlock::Line { id, text, .. } => SidebarBlock::Line { id, text, collapsed },
        }
    }

    fn is_collapsed(&self) -> bool {
        match self {
            SidebarBlock::Menu(menu) => menu.is_collapsed(),
            SidebarBlock::Line { collapsed, .. } => *collapsed,
        }
    }
}

impl SidebarItem for SidebarBlock {
    fn render(self, id: impl Into<ElementId>, window: &mut Window, cx: &mut App) -> impl IntoElement {
        match self {
            SidebarBlock::Menu(menu) => (*menu)
                .gap(Pixels::ZERO)
                .render(id, window, cx)
                .into_any_element(),
            SidebarBlock::Line { collapsed: true, .. } => div().into_any_element(),
            SidebarBlock::Line { id, text, .. } => div()
                .id(id)
                .test_support()
                .aria_label(text.clone())
                .px(cx.theme().spacing_tokens().sm)
                .text_role(TextRole::Meta)
                .text_color(cx.theme().muted_foreground)
                .truncate()
                .child(text)
                .into_any_element(),
        }
    }
}

fn mailboxes(mail: &mut Mail) -> Vec<MailboxEntry> {
    let accounts = mail.accounts().iter().map(|state| state.account.id);
    let accounts: Vec<_> = accounts.chain([IMPORTED]).collect();
    let mut entries = Vec::new();
    for account in accounts {
        let listed = mail.store().mailboxes_with_unread(account).unwrap_or_default();
        let mut mailboxes: Vec<_> = listed
            .into_iter()
            .map(|(id, mailbox, unread)| {
                let history = mail.history(account, id, &mailbox, None);
                let store = mail.store();
                MailboxEntry {
                    account,
                    id,
                    role: mailbox.role,
                    spare_role: mailbox.spare_role,
                    delimiter: mailbox.delimiter,
                    uid_validity: mailbox.sync.map(|sync| sync.uid_validity),
                    history,
                    unread,
                    total: match mailbox.role {
                        Some(MailboxRole::Drafts) => {
                            store.message_count(id).unwrap_or_default()
                                + store.count_drafts_kept_here(account).unwrap_or_default()
                        }
                        _ if account == IMPORTED => store.message_count(id).unwrap_or_default(),
                        _ => 0,
                    },
                    name: mailbox.name,
                }
            })
            .collect();
        mailboxes.sort_by_key(MailboxEntry::order);
        entries.extend(mailboxes);
    }
    entries
}

/// Puts the `selected` row, which was at `index` and which the search no longer lists, back as it
/// is now, so acting on it (opening it in an `is:unread` search marks it read) doesn't swap the
/// message on screen for another. It goes to its date among `rows` listed by date, or back to
/// `index` among rows listed by rank. No row the search lists makes way for it.
fn keep_selected(store: &Store, rows: &mut Vec<ThreadRow>, selected: &ThreadRow, index: usize) {
    if rows.iter().any(|row| row.message == selected.message) {
        return;
    }
    let Some(message) = store.message(selected.message).ok().flatten() else {
        return;
    };
    let kept = thread_list::found(message);
    let age = |row: &ThreadRow| Reverse((row.date, row.message.0));
    let at = if rows.is_sorted_by_key(age) {
        rows.partition_point(|row| age(row) < age(&kept))
    } else {
        index.min(rows.len())
    };
    rows.insert(at, kept);
}

/// Which row drawn holds the list in place, and where it is listed now, from where each row drawn is
/// now: the first of the longest run still listed one right under another. Replies lift threads to
/// the top, sometimes a few together, so of runs as long it is the one listed furthest down.
fn steady_row(now: &[Option<usize>]) -> Option<(usize, usize)> {
    let run = |at: usize, first: usize| {
        let rows = now[at..].iter().flatten();
        rows.fold(first, |next, &row| if row == next { next + 1 } else { next }) - first
    };
    now.iter()
        .enumerate()
        .filter_map(|(at, row)| Some((at, (*row)?)))
        .max_by_key(|&(at, row)| (run(at, row), row))
}

/// How many rows a listing gained above the rows drawn, fewer than none when it lost some.
/// `first` was the row at the top, and `now` is where it and each row drawn under it are listed.
fn rows_gained_above(first: usize, now: &[Option<usize>]) -> f32 {
    let Some((at, listed)) = steady_row(now) else {
        return 0.;
    };
    let gone = now[..at].iter().filter(|listed| listed.is_none()).count();
    (listed + gone) as f32 - (first + at) as f32
}

fn delete_folder_warning(count: usize, account: AccountId) -> SharedString {
    match account {
        IMPORTED => plural!("folder.delete_here", count),
        _ => plural!("folder.delete_server", count),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use engine::trust::Authentication;
    use engine::{SyncEvent, SyncState, Wake};
    use gpui_kit::test::{TestEventExt as _, TestQueryExt as _, TestWindowExt as _};
    use gpui_kit::{AnyWindowHandle, FocusHandle, TestAppContext, WindowOptions};

    use super::*;
    use crate::keys::{self, SERVER_SEARCH as SERVER_SEARCH_KEY};
    use crate::onboarding::Step as OnboardingStep;

    const QUEUED: &str = "Queued, will send when online";

    #[test]
    fn rows_gained_above_follow_the_longest_run_of_rows_drawn() {
        let gained = |now: &[Option<usize>]| rows_gained_above(5, now);
        assert_eq!(
            (
                gained(&[Some(7), Some(8)]),
                gained(&[Some(3), Some(4)]),
                gained(&[Some(0), Some(6), Some(7)]),
                gained(&[None, Some(5), Some(6)]),
                gained(&[None, None]),
                gained(&[Some(0), Some(1), Some(7), Some(8), Some(9)]),
                rows_gained_above(20, &[Some(0), Some(1), Some(22), Some(23)]),
            ),
            (2., -2., 0., 0., 0., 0., 0.)
        );
    }

    #[test]
    fn a_reply_to_a_row_in_view_leaves_the_row_above_it_in_place() {
        let gained = |now: &[Option<usize>]| rows_gained_above(5, now);
        assert_eq!(
            (
                gained(&[Some(6), Some(0), Some(7), Some(8)]),
                gained(&[Some(5), None, Some(6)]),
            ),
            (1., 0.)
        );
    }

    fn kept_draft(id: u64, account: AccountId, subject: &str) -> engine::LocalDraft {
        engine::LocalDraft {
            id,
            subject: subject.into(),
            ..crate::mail::tests::local_draft(account, "demo1@example.org", Vec::new())
        }
    }

    /// The listed threads as the store has them, and whether the compose pane is open.
    fn mail_state(demo: &Demo, cx: &mut TestAppContext) -> (Vec<ThreadRow>, bool) {
        cx.update(|cx| {
            let inbox = demo.inbox.read(cx);
            let store = inbox.mail.read(cx).store();
            let mailbox = inbox.current_mailbox().expect("a mailbox is shown");
            let threads = store.threads(mailbox).unwrap();
            (
                store.thread_rows(mailbox, &threads).unwrap(),
                inbox.compose.is_some(),
            )
        })
    }

    /// The images in the draft a reply to a message with a `cid:` banner opens with.
    async fn images_in_a_reply(cx: &mut TestAppContext, compose_plain: bool) -> Vec<String> {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::init(cx);
        });
        let directory = tempfile::tempdir().unwrap();
        let profile = crate::Profile::scratch(directory.path());
        let mut store = mail_store::Store::open(&profile.database, &profile.key).unwrap();
        crate::demo::seed(&mut store, 0).unwrap();
        crate::demo::deliver(&mut store, crate::demo::PHOTOS).unwrap();
        drop(store);
        let mail = cx.update(|cx| Mail::open(profile, cx)).unwrap();
        mail.update(cx, |mail, cx| {
            mail.change_settings(|settings| settings.compose_plain = compose_plain, cx)
        })
        .unwrap();
        let opening = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| Inbox::new(mail, window, cx))
            })
        });
        let (window, view) = opening.await.expect("open the inbox window");
        cx.update_window(window, |_, window, cx| {
            view.update(cx, |inbox, cx| {
                inbox.list.update(cx, |list, cx| {
                    list.set_selected_index(Some(IndexPath::new(0)), window, cx);
                });
                inbox.show_selected(cx);
            });
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| {
            view.update(cx, |inbox, cx| inbox.answer(Answer::Reply, window, cx));
        })
        .unwrap();
        cx.run_until_parked();
        cx.update(|cx| {
            let compose = view.read(cx).compose().expect("the compose pane is open");
            let draft = compose.read(cx).draft(cx);
            assert!(draft.quoted_html.contains("cid:banner@lisbon"));
            draft.inline.into_iter().map(|image| image.content_id).collect()
        })
    }

    #[gpui_kit::test]
    async fn a_draft_opened_from_drafts_saves_back_to_the_same_draft_and_one_written_elsewhere_replaces_its_copy(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::init(cx);
        });
        let directory = tempfile::tempdir().unwrap();
        let profile = crate::Profile::scratch(directory.path());
        let mut store = mail_store::Store::open(&profile.database, &profile.key).unwrap();
        let account = crate::demo::seed(&mut store, 0).unwrap();
        let (drafts, mailbox) = store
            .mailboxes(account)
            .unwrap()
            .into_iter()
            .find(|(_, mailbox)| mailbox.role == Some(MailboxRole::Drafts))
            .unwrap();
        let uid_validity = mailbox.sync.unwrap().uid_validity;
        let summary = |uid: u32, subject: &str| {
            crate::mail::tests::summary(
                uid,
                engine::Envelope {
                    subject: Some(subject.into()),
                    date: Some(SystemTime::now()),
                    ..engine::Envelope::default()
                },
            )
        };
        let ids = store
            .add_messages(
                drafts,
                &[summary(1, "First"), summary(2, "Second"), summary(3, "Elsewhere")],
            )
            .unwrap();
        let saved = |uid| engine::SavedDraft {
            uid_validity,
            uid: Uid::new(uid).unwrap(),
        };
        for (draft, uid) in [(41, 1), (42, 2)] {
            let kept = kept_draft(draft, account, &format!("Draft {draft}"));
            store.put_draft(&kept).unwrap();
            store.draft_saved(account, 0, draft, &[saved(uid)]).unwrap();
            store.draft_queued_for_server(&kept).unwrap();
        }
        store
            .save_body(
                ids[2],
                b"From: demo1@example.org\r\nSubject: Elsewhere\r\n\r\nWritten in another client.\r\n",
            )
            .unwrap();
        drop(store);
        let mail = cx.update(|cx| Mail::open(profile, cx)).unwrap();
        let shared = mail.clone();
        let opening = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| Inbox::new(shared, window, cx))
            })
        });
        let (window, view) = opening.await.expect("open the inbox window");
        let edit = |cx: &mut TestAppContext, uid: u32| {
            cx.update_window(window, |_, window, cx| {
                view.update(cx, |inbox, cx| {
                    let key = MailKey {
                        account,
                        mailbox: drafts,
                        uid: Uid::new(uid).unwrap(),
                    };
                    inbox.open_message(key, window, cx);
                    inbox.edit_draft(&EditDraft, window, cx);
                });
                window.render_frame(cx);
            })
            .unwrap();
            cx.run_until_parked();
            cx.update(|cx| {
                view.read(cx)
                    .compose()
                    .map(|compose| compose.read(cx).draft(cx).id)
            })
        };
        let older = edit(cx, 1);
        cx.update_window(window, |_, window, cx| window.input("a@b.org", cx))
            .unwrap();
        let adopted = edit(cx, 3);
        cx.run_until_parked();
        let mut queued = Vec::new();
        mail.update(cx, |mail, _| {
            while let Some(next) = mail.store().next_action(account).unwrap() {
                mail.store_mut().dequeue(next.id).unwrap();
                if let engine::Action::AppendDraft { draft, replaces, .. } = next.action {
                    queued.push((draft, replaces));
                }
            }
        });
        let copy_of = mail.update(cx, |mail, _| {
            mail.store()
                .draft_saved_as(account, uid_validity, Uid::new(3).unwrap())
                .unwrap()
                .map(|draft| draft.id)
        });
        assert_eq!(
            (
                older,
                queued,
                adopted.is_some_and(|id| id > 42),
                copy_of == adopted
            ),
            (Some(41), vec![(41, vec![saved(1)])], true, true)
        );
    }

    /// Drafts shown and its one draft selected: the draft kept as `id`, answering the first message
    /// in the Inbox.
    async fn a_reply_in_drafts(cx: &mut TestAppContext, id: u64) -> (Demo, MailKey, MessageId) {
        let demo = Demo::open(cx, 1).await;
        let [inbox, drafts] = [MailboxRole::Inbox, MailboxRole::Drafts].map(|role| demo.mailbox(cx, role));
        let (original, answered) = demo.mail.update(cx, |mail, cx| {
            let account = mail.accounts()[0].account.id;
            let store = mail.store_mut();
            let uid = *store.uids(inbox).unwrap().first().unwrap();
            let answered = store.message_at(inbox, uid).unwrap().unwrap().id;
            store
                .save_body(
                    answered,
                    b"From: grace@example.org\r\nSubject: Notes\r\n\r\nHello.\r\n",
                )
                .unwrap();
            let kept = engine::LocalDraft {
                answers: Some((answered, Answer::Reply)),
                ..kept_draft(id, account, "Re: Notes")
            };
            store.put_draft(&kept).unwrap();
            let envelope = engine::Envelope {
                subject: Some("Re: Notes".into()),
                message_id: Some("reply@example.org".into()),
                date: Some(SystemTime::now()),
                ..engine::Envelope::default()
            };
            let copy = crate::mail::tests::summary(1, envelope);
            store.add_messages(drafts, &[copy]).unwrap();
            let mailboxes = store.mailboxes(account).unwrap();
            let (_, mailbox) = mailboxes.into_iter().find(|(id, _)| *id == drafts).unwrap();
            let saved = engine::SavedDraft {
                uid_validity: mailbox.sync.unwrap().uid_validity,
                uid: Uid::new(1).unwrap(),
            };
            store.draft_saved(account, 0, id, &[saved]).unwrap();
            store.draft_queued_for_server(&kept).unwrap();
            mail.reload(cx);
            let original = MailKey {
                account,
                mailbox: inbox,
                uid,
            };
            (original, answered)
        });
        cx.run_until_parked();
        demo.run(cx, &|inbox, window, cx| {
            inbox.select(Place::Mailbox(drafts), window, cx);
        });
        demo.run(cx, &select_first);
        (demo, original, answered)
    }

    /// The draft in the compose pane once the message at `key` is answered.
    fn answered_with(demo: &Demo, cx: &mut TestAppContext, key: MailKey) -> Option<u64> {
        demo.run(cx, &|inbox, window, cx| {
            inbox.open_message(key, window, cx);
            inbox.answer(Answer::Reply, window, cx);
        });
        cx.update(|cx| {
            let compose = demo.inbox.read(cx).compose()?;
            Some(compose.read(cx).draft_id())
        })
    }

    #[gpui_kit::test]
    async fn deleting_a_draft_from_drafts_starts_the_next_answer_afresh_until_undone(
        cx: &mut TestAppContext,
    ) {
        let mut answers = Vec::new();
        for undone in [false, true] {
            let (demo, original, _) = a_reply_in_drafts(cx, 41).await;
            demo.run(cx, &|inbox, window, cx| inbox.delete(&Delete, window, cx));
            if undone {
                demo.run(cx, &|inbox, window, cx| inbox.undo_last(&UndoLast, window, cx));
            }
            let held = demo.held(cx, [MailboxRole::Drafts, MailboxRole::Trash]);
            let answer = answered_with(&demo, cx, original);
            answers.push((held, answer.is_some(), answer == Some(41)));
        }
        assert_eq!(answers, [([0, 1], true, false), ([1, 0], true, true)]);
    }

    #[gpui_kit::test]
    async fn deleting_a_draft_takes_it_along_whatever_the_folders_are_marked(cx: &mut TestAppContext) {
        let folders = [
            ("no Trash", MailboxRole::Trash, None),
            ("an unmarked Trash", MailboxRole::Trash, Some(None)),
            (
                "a second Drafts",
                MailboxRole::Drafts,
                Some(Some(MailboxRole::Drafts)),
            ),
        ];
        for (case, role, spare_role) in folders {
            let (demo, original, _) = a_reply_in_drafts(cx, 41).await;
            let folder = demo.mailbox(cx, role);
            demo.mail.update(cx, |mail, cx| {
                let account = mail.accounts()[0].account.id;
                let store = mail.store_mut();
                match spare_role {
                    None => store.remove_mailbox(folder).unwrap(),
                    Some(spare_role) => {
                        let stored = store.mailboxes(account).unwrap();
                        let (_, stored) = stored.into_iter().find(|(id, _)| *id == folder).unwrap();
                        let marked = engine::Mailbox {
                            role: None,
                            spare_role,
                            ..stored
                        };
                        store.save_mailbox(account, &marked).unwrap();
                    }
                }
                cx.emit(MailEvent::Changed);
            });
            cx.run_until_parked();
            demo.run(cx, &select_first);
            demo.run(cx, &|inbox, window, cx| inbox.delete(&Delete, window, cx));
            let queued = cx.update(|cx| {
                let mail = demo.mail.read(cx);
                let account = mail.accounts()[0].account.id;
                mail.store().next_action(account).unwrap().is_some()
            });
            let answer = answered_with(&demo, cx, original);
            assert_eq!(
                (queued, answer.is_some(), answer == Some(41)),
                (true, true, false),
                "{case}"
            );
        }
    }

    #[gpui_kit::test]
    async fn deleting_the_copy_of_the_draft_open_in_compose_keeps_the_draft(cx: &mut TestAppContext) {
        let (demo, _, answered) = a_reply_in_drafts(cx, 41).await;
        demo.run(cx, &|inbox, window, cx| {
            let account = inbox.mail.read(cx).accounts()[0].account.id;
            let kept = inbox
                .mail
                .read(cx)
                .draft_for(account, Some((answered, Answer::Reply)));
            inbox.open_compose(kept.unwrap(), window, cx);
            let row = inbox.selected(cx).unwrap();
            inbox.on_row_button(RowButton::Delete, row, window, cx);
        });
        let held = demo.held(cx, [MailboxRole::Drafts, MailboxRole::Trash]);
        let kept = cx.update(|cx| {
            let store = demo.mail.read(cx).store();
            store.draft(41).unwrap().is_some()
        });
        assert_eq!((held, kept), ([0, 1], true));
    }

    #[gpui_kit::test]
    async fn an_agents_send_waits_behind_the_onboarding(cx: &mut TestAppContext) {
        let (_directory, window, view, send) = inbox_with_agent_send(cx, "").await;
        let shown = cx
            .update_window(window, |_, window, cx| {
                view.update(cx, |inbox, cx| {
                    let before = inbox.shown_agent_send(cx);
                    inbox.open_onboarding(window, cx);
                    let behind = inbox.shown_agent_send(cx);
                    inbox.onboarding = None;
                    [before, behind, inbox.shown_agent_send(cx)]
                })
            })
            .unwrap();
        assert_eq!(shown, [Some(send), None, Some(send)]);
    }

    #[test]
    fn undo_send_choices_stay_within_the_store_window_and_never_off() {
        assert!(
            UNDO_SEND_CHOICES
                .iter()
                .all(|s| (mail_store::UNDO_SEND_MIN..=mail_store::UNDO_SEND_MAX).contains(s))
        );
        assert!(UNDO_SEND_CHOICES.contains(&mail_store::UNDO_SEND_SECONDS));
    }

    #[test]
    fn only_marking_read_names_mail_whose_notifications_go() {
        let (account, mailbox, uid) = (AccountId(1), MailboxId(2), Uid::new(3).unwrap());
        let flagged = Flags {
            flagged: true,
            ..Flags::default()
        };
        let marked = |mode, flags: &Flags| marked_read(account, mailbox, &[uid], mode, flags);
        assert_eq!(
            [
                marked(StoreMode::Add, &seen()),
                marked(StoreMode::Remove, &seen()),
                marked(StoreMode::Add, &flagged),
            ],
            [
                vec![MailKey {
                    account,
                    mailbox,
                    uid
                }],
                Vec::new(),
                Vec::new()
            ]
        );
    }

    #[test]
    fn deleting_a_folder_counts_its_messages_in_the_singular_or_plural() {
        assert!(delete_folder_warning(1, AccountId(1)).contains("its 1 message are"));
        assert!(delete_folder_warning(2, AccountId(1)).contains("its 2 messages are"));
    }

    struct Probe {
        typing: FocusHandle,
        reading: FocusHandle,
        toggles: usize,
    }

    impl Render for Probe {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .key_context(WINDOW_KEY_CONTEXT)
                .on_action(cx.listener(|this, _: &ToggleSimplified, _, _| this.toggles += 1))
                .child(
                    div()
                        .id("field")
                        .key_context("Input")
                        .track_focus(&self.typing)
                        .size_full(),
                )
                .child(div().id("list").track_focus(&self.reading).size_full())
        }
    }

    #[gpui_kit::test]
    async fn single_letter_keys_do_not_fire_while_a_text_input_has_focus(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::commands::init(cx);
        });
        let opening = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| {
                cx.new(|cx| Probe {
                    typing: cx.focus_handle(),
                    reading: cx.focus_handle(),
                    toggles: 0,
                })
            })
        });
        let (window, probe) = opening.await.expect("open the probe window");
        let press_v = |cx: &mut TestAppContext, focus: fn(&Probe) -> FocusHandle| {
            cx.update_window(window, |_, window, cx| {
                window.focus(&focus(probe.read(cx)), cx);
                window.render_frame(cx);
                window.press("shift-v", cx);
            })
            .unwrap();
            cx.run_until_parked();
            cx.update(|cx| probe.read(cx).toggles)
        };
        let typing = press_v(cx, |probe| probe.typing.clone());
        let reading = press_v(cx, |probe| probe.reading.clone());
        assert_eq!((typing, reading), (0, 1));
    }

    #[gpui_kit::test]
    async fn retry_shows_a_body_that_failed_to_download_once_it_is_there(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::init(cx);
        });
        let directory = tempfile::tempdir().unwrap();
        let profile = crate::Profile::scratch(directory.path());
        let (database, key) = (profile.database.clone(), profile.key.clone());
        let mut store = mail_store::Store::open(&database, &key).unwrap();
        let account = crate::demo::seed(&mut store, 0).unwrap();
        let (inbox, _) = store
            .mailboxes(account)
            .unwrap()
            .into_iter()
            .find(|(_, mailbox)| mailbox.role == Some(MailboxRole::Inbox))
            .unwrap();
        let newest = engine::MessageSummary {
            uid: Uid::new(100).unwrap(),
            flags: Flags::default(),
            envelope: engine::Envelope {
                subject: Some("Not downloaded yet".into()),
                date: Some(SystemTime::now()),
                ..engine::Envelope::default()
            },
            modseq: None,
        };
        let message = store.add_messages(inbox, &[newest]).unwrap()[0];
        drop(store);
        let mail = cx.update(|cx| Mail::open(profile, cx)).unwrap();
        let shared = mail.clone();
        let opening = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| Inbox::new(shared, window, cx))
            })
        });
        let (window, view) = opening.await.expect("open the inbox window");
        let refused = || Err(engine::Error::Protocol("BAD try again".into()));
        mail.update(cx, |mail, cx| mail.report_body(account, message, refused(), cx));
        let reader = cx.update(|cx| view.read(cx).reader().clone());
        let failed = cx.update(|cx| reader.read(cx).notice());
        mail.update(cx, |mail, cx| {
            mail.report_sync(account, SyncEvent::Watching, cx);
            mail.report_body(account, message, refused(), cx);
        });
        cx.run_until_parked();
        let last_good = cx.update(|cx| reader.read(cx).notice()).unwrap_or_default();
        assert!(
            last_good
                .starts_with("The message didn't download: protocol error: BAD try again (mail last synced "),
            "says when it was last good once sync has caught up: {last_good}"
        );
        let mut store = mail_store::Store::open(&database, &key).unwrap();
        store
            .save_body(message, b"Content-Type: text/plain\r\n\r\nHere at last.\r\n")
            .unwrap();
        cx.update_window(window, |_, window, cx| {
            window.click("retry-download", cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(
            (failed.as_deref(), cx.update(|cx| reader.read(cx).notice())),
            (
                Some("The message didn't download: protocol error: BAD try again"),
                None
            )
        );
    }

    #[gpui_kit::test]
    async fn an_account_with_no_mailboxes_stored_yet_is_not_shown_as_a_search(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::init(cx);
        });
        let directory = tempfile::tempdir().unwrap();
        let profile = crate::Profile::scratch(directory.path());
        let mut store = mail_store::Store::open(&profile.database, &profile.key).unwrap();
        let account = crate::demo::seed(&mut store, 0).unwrap();
        for (mailbox, _) in store.mailboxes(account).unwrap() {
            store.remove_mailbox(mailbox).unwrap();
        }
        drop(store);
        let mail = cx.update(|cx| Mail::open(profile, cx)).unwrap();
        let opening = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| Inbox::new(mail, window, cx))
            })
        });
        let (_, view) = opening.await.expect("open the inbox window");
        cx.run_until_parked();
        let shown = cx.update(|cx| {
            let inbox = view.read(cx);
            let list = inbox.list.read(cx).delegate();
            (inbox.setup.is_some(), list.searching(), list.len())
        });
        assert_eq!(shown, (false, false, 0));
    }

    /// An inbox window on a demo account with the demo send waiting for approval, quoting
    /// `quoted_html` below as a reply does.
    async fn inbox_with_agent_send(
        cx: &mut TestAppContext,
        quoted_html: &str,
    ) -> (tempfile::TempDir, gpui_kit::AnyWindowHandle, Entity<Inbox>, u64) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::init(cx);
        });
        let directory = tempfile::tempdir().unwrap();
        let profile = crate::Profile::scratch(directory.path());
        let mut store = mail_store::Store::open(&profile.database, &profile.key).unwrap();
        crate::demo::seed(&mut store, 0).unwrap();
        let send = crate::agents::ask_for_demo_send_quoting(&mut store, quoted_html).unwrap();
        drop(store);
        let mail = cx.update(|cx| Mail::open(profile, cx)).unwrap();
        let opening = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| Inbox::new(mail, window, cx))
            })
        });
        let (window, view) = opening.await.expect("open the inbox window");
        cx.run_until_parked();
        (directory, window, view, send)
    }

    #[gpui_kit::test]
    async fn the_approval_card_shows_the_html_as_sent_the_quote_and_the_plain_text_until_it_is_decided(
        cx: &mut TestAppContext,
    ) {
        let quoted = "<p>On Tuesday, Grace wrote:</p><blockquote type=\"cite\"><p>Lunch?</p></blockquote>";
        let (_directory, window, view, send) = inbox_with_agent_send(cx, quoted).await;
        let shown = cx.update(|cx| {
            let preview = view.read(cx).agent_preview.as_ref()?;
            let reader = preview.reader.read(cx);
            let message = reader.shown().map(|(_, message)| message);
            Some((preview.send, message, reader.view(), reader.shows_quoted()))
        });
        assert_eq!(
            shown,
            Some((send, Some(MessageId(send)), reader::BodyView::Original, true)),
            "the message itself, unsimplified, with its quote unfolded"
        );
        let plain_text = |cx: &mut TestAppContext| {
            cx.update(|cx| {
                let preview = view.read(cx).agent_preview.as_ref();
                preview.map(|preview| preview.plain_text)
            })
        };
        let mut tabs = vec![plain_text(cx)];
        for plain in [true, false] {
            view.update(cx, |inbox, cx| inbox.show_agent_plain_text(plain, cx));
            tabs.push(plain_text(cx));
        }
        assert_eq!(tabs, [Some(false), Some(true), Some(false)], "the plain text tab");
        cx.update_window(window, |_, window, cx| {
            view.update(cx, |inbox, cx| {
                inbox.reject_agent_send(&RejectAgentSend, window, cx);
            });
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(plain_text(cx), None, "the preview goes once the send is decided");
    }

    /// Opens Settings at Agents over the window `view` is in.
    fn open_agents(cx: &mut TestAppContext, window: gpui_kit::AnyWindowHandle, view: &Entity<Inbox>) {
        cx.update_window(window, |_, window, cx| {
            view.update(cx, |inbox, cx| inbox.show_settings_at(Area::Agents, window, cx));
        })
        .unwrap();
        settle_html(cx, window);
    }

    fn click_in(cx: &mut TestAppContext, window: gpui_kit::AnyWindowHandle, id: &'static str) {
        cx.update_window(window, |_, window, cx| window.click(id, cx))
            .unwrap();
        settle_html(cx, window);
    }

    #[gpui_kit::test]
    async fn read_it_goes_to_the_approval_card_and_settings_cannot_approve(cx: &mut TestAppContext) {
        let (_directory, window, view, send) = inbox_with_agent_send(cx, "").await;
        cx.update_window(window, |_, window, cx| {
            view.update(cx, |inbox, cx| {
                let account = inbox.mail.read(cx).accounts()[0].account.clone();
                let address = account.identities.default_identity().address();
                inbox.open_compose(engine::LocalDraft::new(0, account.id, address), window, cx);
            });
        })
        .unwrap();
        open_agents(cx, window, &view);
        let on_the_page = cx
            .update_window(window, |_, window, cx| {
                let approve = window.try_find("approve-agent-send").is_some();
                view.update(cx, |inbox, cx| {
                    inbox.approve_agent_send(&ApproveAgentSend, window, cx);
                    (approve, agent_send_state(inbox, send, cx))
                })
            })
            .unwrap();
        assert_eq!(on_the_page, (false, Some(mail_store::AgentSendState::Pending)));

        click_in(cx, window, "agents-read-send");
        let read = cx.update(|cx| {
            let inbox = view.read(cx);
            (
                inbox.settings.is_some(),
                inbox.compose.is_some(),
                inbox.shown_agent_send(cx),
                agent_send_state(inbox, send, cx),
            )
        });
        assert_eq!(
            read,
            (false, true, Some(send), Some(mail_store::AgentSendState::Pending))
        );
    }

    #[gpui_kit::test]
    async fn read_it_closes_a_reply_to_the_message_shown_and_keeps_its_draft(cx: &mut TestAppContext) {
        let (_directory, window, view, send) = inbox_with_agent_send(cx, "").await;
        let (account, answered) = cx
            .update_window(window, |_, window, cx| {
                view.update(cx, |inbox, cx| {
                    select_first(inbox, window, cx);
                    inbox.show_selected(cx);
                    let (key, message) = inbox.reader.read(cx).shown().expect("a message is shown");
                    let mail = inbox.mail.read(cx);
                    let state = mail
                        .accounts()
                        .iter()
                        .find(|state| state.account.id == key.account);
                    let address = state.unwrap().account.identities.default_identity().address();
                    let draft = engine::LocalDraft {
                        answers: Some((message, Answer::Reply)),
                        to: vec![address.clone()],
                        ..engine::LocalDraft::new(0, key.account, address)
                    };
                    inbox.open_compose(draft, window, cx);
                    (key.account, message)
                })
            })
            .unwrap();
        settle_html(cx, window);
        cx.update_window(window, |_, window, cx| window.input("Kept", cx))
            .unwrap();
        settle_html(cx, window);
        open_agents(cx, window, &view);
        click_in(cx, window, "agents-read-send");

        let read = cx.update(|cx| {
            let inbox = view.read(cx);
            let draft = inbox
                .mail
                .read(cx)
                .draft_for(account, Some((answered, Answer::Reply)));
            (
                inbox.compose.is_some(),
                inbox.shown_agent_send(cx),
                draft.map(|draft| draft.text),
            )
        });
        assert_eq!(read, (false, Some(send), Some("Kept".into())));
    }

    #[gpui_kit::test]
    async fn several_waiting_messages_say_how_many_and_read_it_opens_the_first(cx: &mut TestAppContext) {
        let (_directory, window, view, first) = inbox_with_agent_send(cx, "").await;
        cx.update(|cx| {
            view.update(cx, |inbox, cx| {
                inbox.mail.update(cx, |mail, _| {
                    let account = mail.accounts()[0].account.clone();
                    let address = account.identities.default_identity().address();
                    let mut draft = engine::LocalDraft::new(0, account.id, address);
                    mail.store_mut()
                        .keep_waiting_send(&mut draft, "second-agent")
                        .unwrap();
                });
            });
        });
        open_agents(cx, window, &view);
        let said = cx
            .update_window(window, |_, window, _| {
                window.find("agents-waiting").label().map(str::to_owned)
            })
            .unwrap();
        assert_eq!(
            said.as_deref(),
            Some("my-agent asks to send a message to grace@example.org and 1 other \u{b7} 2 messages wait")
        );
        click_in(cx, window, "agents-read-send");
        assert_eq!(cx.update(|cx| view.read(cx).shown_agent_send(cx)), Some(first));
    }

    /// Draws the window until its HTML is built, laid out and painted.
    fn settle_html(cx: &mut TestAppContext, window: gpui_kit::AnyWindowHandle) {
        for _ in 0..4 {
            cx.run_until_parked();
            cx.update_window(window, |_, window, cx| window.render_frame(cx))
                .unwrap();
        }
    }

    fn agent_send_state(inbox: &Inbox, send: u64, cx: &App) -> Option<mail_store::AgentSendState> {
        let store = inbox.mail.read(cx).store();
        store.agent_send(send).unwrap().map(|send| send.state)
    }

    #[gpui_kit::test]
    async fn an_agents_html_cannot_be_approved_before_it_is_shown(cx: &mut TestAppContext) {
        let (_directory, window, view, send) = inbox_with_agent_send(cx, "").await;
        settle_html(cx, window);
        let rendering = cx
            .update_window(window, |_, window, cx| {
                view.update(cx, |inbox, cx| {
                    inbox.agent_preview = None;
                    inbox.preview_agent_send(cx);
                });
                window.render_frame(cx);
                view.update(cx, |inbox, cx| {
                    inbox.approve_agent_send(&ApproveAgentSend, window, cx);
                    let preview = inbox.agent_preview.as_ref();
                    let notice = preview.and_then(|preview| preview.reader.read(cx).notice());
                    (
                        inbox.agent_card_laid_out(),
                        notice,
                        window.find("approve-agent-send").disabled(),
                        agent_send_state(inbox, send, cx),
                    )
                })
            })
            .unwrap();
        settle_html(cx, window);
        let shown = cx
            .update_window(window, |_, window, cx| {
                let disabled = window.find("approve-agent-send").disabled();
                view.update(cx, |inbox, cx| {
                    inbox.approve_agent_send(&ApproveAgentSend, window, cx);
                    (disabled, agent_send_state(inbox, send, cx))
                })
            })
            .unwrap();
        assert_eq!(
            (rendering, shown),
            (
                (
                    true,
                    Some("Rendering the message\u{2026}".into()),
                    Some(true),
                    Some(mail_store::AgentSendState::Pending)
                ),
                (None, Some(mail_store::AgentSendState::Approved))
            )
        );
    }

    #[gpui_kit::test]
    async fn a_signature_changed_under_the_approval_card_is_shown_before_it_can_be_approved(
        cx: &mut TestAppContext,
    ) {
        let (_directory, window, view, send) = inbox_with_agent_send(cx, "").await;
        settle_html(cx, window);
        let signed = |inbox: &Inbox, cx: &App| {
            let preview = inbox.agent_preview.as_ref().unwrap();
            let html = preview.reader.read(cx).body_html();
            (
                preview.identities.default_identity().signature,
                html.map(|html| html.contains("Sent from the new office")),
            )
        };
        let before = cx.update(|cx| {
            let inbox = view.read(cx);
            (inbox.agent_body_seen(cx), signed(inbox, cx))
        });
        cx.update(|cx| {
            let mail = view.read(cx).mail.clone();
            mail.update(cx, |mail, cx| {
                let account = mail.accounts()[0].account.clone();
                let mut identity = account.identities.default_identity();
                let email = identity.email.clone();
                identity.signature = "Sent from the new office".into();
                mail.save_identity(account.id, Some(&email), identity, cx)
            })
        })
        .unwrap();
        let rendering = cx
            .update_window(window, |_, window, cx| {
                view.update(cx, |inbox, cx| {
                    inbox.approve_agent_send(&ApproveAgentSend, window, cx);
                    agent_send_state(inbox, send, cx)
                })
            })
            .unwrap();
        settle_html(cx, window);
        let after = cx.update(|cx| {
            let inbox = view.read(cx);
            (inbox.agent_card_settled(cx), signed(inbox, cx))
        });
        assert_eq!(
            (before, rendering, after),
            (
                (true, (String::new(), Some(false))),
                Some(mail_store::AgentSendState::Pending),
                (true, ("Sent from the new office".to_owned(), Some(true)))
            )
        );
    }

    /// Presses Compose: the draft then in the pane.
    fn compose_new(demo: &Demo, cx: &mut TestAppContext) -> engine::LocalDraft {
        demo.run(cx, &|inbox, window, cx| {
            inbox.new_message(&NewMessage, window, cx);
        });
        composed(demo, cx)
    }

    /// The draft in the compose pane, typing included.
    fn composed(demo: &Demo, cx: &mut TestAppContext) -> engine::LocalDraft {
        cx.update(|cx| {
            let compose = demo.inbox.read(cx).compose().expect("the compose pane is open");
            compose.read(cx).draft(cx)
        })
    }

    fn type_in(demo: &Demo, cx: &mut TestAppContext, text: &str) {
        cx.update_window(demo.window, |_, window, cx| window.input(text, cx))
            .unwrap();
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    async fn compose_keeps_an_untouched_message_and_leaves_a_started_one_in_drafts(cx: &mut TestAppContext) {
        let demo = Demo::open(cx, 3).await;
        let first = compose_new(&demo, cx);
        click(&demo, cx, "compose-body");
        let again = compose_new(&demo, cx);
        type_in(&demo, cx, "a@b.org");
        let typed = composed(&demo, cx);
        let to: Vec<_> = typed.to.into_iter().map(|address| address.email).collect();
        assert_eq!(
            (again.id, typed.text.as_str(), to),
            (first.id, "", vec!["a@b.org".to_owned()]),
            "pressed again, Compose goes back to the recipients of the same message"
        );
        let blank = compose_new(&demo, cx);
        open_drafts(&demo, cx);
        assert_eq!(
            (blank.id != first.id, blank.to, listed_kept_here(&demo, cx).0),
            (true, vec![], vec![Some(first.id)])
        );
        demo.press(cx, "enter");
        let reopened = composed(&demo, cx).id;
        let blank = compose_new(&demo, cx);
        assert_eq!(
            (reopened, blank.id != first.id, blank.to),
            (first.id, true, vec![]),
            "Compose leaves a draft reopened from Drafts too"
        );
    }

    #[gpui_kit::test]
    async fn the_palette_opens_from_the_body_of_a_message(cx: &mut TestAppContext) {
        let demo = Demo::open(cx, 1).await;
        compose_new(&demo, cx);
        click(&demo, cx, "compose-body");
        type_in(&demo, cx, "Hello");
        demo.press(cx, keys::PALETTE);
        // What is typed now goes to the palette's field.
        type_in(&demo, cx, "settings");
        let open = cx
            .update_window(demo.window, |_, window, cx| window.has_active_dialog(cx))
            .unwrap();
        assert_eq!((open, composed(&demo, cx).text), (true, "Hello".into()));
    }

    #[gpui_kit::test]
    async fn nothing_takes_the_place_of_a_draft_that_cannot_be_saved_without_asking(cx: &mut TestAppContext) {
        let demo = Demo::open(cx, 3).await;
        let others: [fn(&mut Inbox, &mut Window, &mut Context<Inbox>); 4] = [
            |inbox, window, cx| inbox.new_message(&NewMessage, window, cx),
            |inbox, window, cx| {
                inbox.open_compose(kept_draft(42, AccountId(1), "Dinner"), window, cx);
            },
            |inbox, window, cx| {
                inbox.show_settings(window, cx);
                if let Some(settings) = &inbox.settings {
                    settings.update(cx, |_, cx| cx.emit(SettingsEvent::ReadAgentSend));
                }
            },
            |inbox, window, cx| inbox.uncover_reader(window, cx, |_, _, _| {}),
        ];
        // The last two leave a new message in its panel, and close an answer, which has the sheet.
        for (answers, asks) in [
            (None, [true, true, false, false]),
            (Some((MessageId(999), Answer::Forward)), [true; 4]),
        ] {
            demo.run(cx, &|inbox, window, cx| {
                inbox.compose_events.clear();
                inbox.compose = None;
                inbox.open_drafts = Default::default();
                let draft = engine::LocalDraft {
                    answers,
                    ..kept_draft(41, AccountId(999), "Lunch")
                };
                inbox.open_compose(draft, window, cx);
            });
            type_in(&demo, cx, "a@b.org");
            for (other, asks) in others.into_iter().zip(asks) {
                demo.run(cx, &other);
                let asked = cx
                    .update_window(demo.window, |_, window, cx| {
                        let asked = window.has_active_dialog(cx);
                        window.close_dialog(cx);
                        asked
                    })
                    .unwrap();
                cx.run_until_parked();
                assert_eq!((asked, composed(&demo, cx).id), (asks, 41), "{answers:?}");
            }
        }
    }

    #[gpui_kit::test]
    async fn compose_in_another_accounts_inbox_replaces_the_blank_message(cx: &mut TestAppContext) {
        let demo = two_accounts(cx).await;
        let compose_in = |cx: &mut TestAppContext, account| {
            demo.run(cx, &|inbox, window, cx| {
                let shown = inbox
                    .mailboxes
                    .iter()
                    .find(|mailbox| mailbox.account == account && mailbox.role == Some(MailboxRole::Inbox));
                let shown = shown.expect("each account has an Inbox").id;
                inbox.select(Place::Mailbox(shown), window, cx);
            });
            compose_new(&demo, cx)
        };
        let written = compose_in(cx, AccountId(2));
        type_in(&demo, cx, "a@b.org");
        compose_in(cx, AccountId(1));
        let blank = compose_in(cx, AccountId(2));
        assert_eq!((blank.account, blank.id != written.id), (AccountId(2), true));
    }

    #[gpui_kit::test]
    async fn open_settings_beside_a_lapsed_key_leads_to_encryption_and_a_new_key_clears_the_note(
        cx: &mut TestAppContext,
    ) {
        let demo = Demo::open(cx, 0).await;
        let owner = demo.mail.update(cx, |mail, _| {
            let owner = mail.accounts()[0].account.identities.default_identity().address();
            mail_pgp::testing::TestKey::new(&[&owner.email])
                .certify(1, Some(10))
                .save(&mut crate::openpgp::Keys(mail.store_mut()));
            owner
        });
        demo.press(cx, "c");
        let state = |cx: &mut TestAppContext| {
            let noted = cx
                .update_window(demo.window, |_, window, cx| {
                    window.render_frame(cx);
                    window.try_find("compose-key-note").is_some()
                })
                .unwrap();
            cx.update(|cx| {
                let inbox = demo.inbox.read(cx);
                let area = inbox.settings().map(|settings| settings.read(cx).area());
                (inbox.compose().map(Entity::entity_id), area, noted)
            })
        };
        let (draft, _, lapsed) = state(cx);
        click(&demo, cx, "compose-key-settings");
        let (_, area, _) = state(cx);
        demo.mail.update(cx, |mail, _| mail.generate_key(&owner).unwrap());
        demo.press(cx, "escape");
        assert_eq!((lapsed, area), (true, Some(Area::Encryption)));
        assert_eq!((draft.is_some(), state(cx)), (true, (draft, None, false)));
    }

    #[gpui_kit::test]
    async fn search_on_server_adds_25_messages_from_each_account_at_a_time_after_the_local_ones(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::init(cx);
        });
        let directory = tempfile::tempdir().unwrap();
        let profile = crate::Profile::scratch(directory.path());
        let mut store = mail_store::Store::open(&profile.database, &profile.key).unwrap();
        let first = crate::demo::seed(&mut store, 0).unwrap();
        let second = crate::demo::seed(&mut store, 0).unwrap();
        let (inbox, _) = store
            .mailboxes(first)
            .unwrap()
            .into_iter()
            .find(|(_, mailbox)| mailbox.role == Some(MailboxRole::Inbox))
            .unwrap();
        let local = engine::MessageSummary {
            uid: Uid::new(100).unwrap(),
            flags: Flags::default(),
            envelope: engine::Envelope {
                subject: Some("Zebra crossing".into()),
                date: Some(SystemTime::now()),
                ..engine::Envelope::default()
            },
            modseq: None,
        };
        store.add_messages(inbox, &[local]).unwrap();
        drop(store);
        let server = engine::testing::FakeServer::new("ada", "secret");
        server.add_mailbox("Archive", Some(MailboxRole::Archive));
        for n in 1..=30 {
            let raw = format!("From: ada@example.org\r\nSubject: Zebra {n}\r\n\r\nStripes.\r\n");
            server.deliver("Archive", raw.as_bytes()).unwrap();
        }
        let mail = cx.update(|cx| Mail::open(profile, cx)).unwrap();
        mail.update(cx, |mail, _| {
            mail.fake_imap = Some(server);
            mail.set_status(first, crate::mail::Status::UpToDate);
            mail.set_status(second, crate::mail::Status::UpToDate);
        });
        let shared = mail.clone();
        let opening = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| Inbox::new(shared, window, cx))
            })
        });
        let (window, view) = opening.await.expect("open the inbox window");
        let listed = |cx: &mut TestAppContext| {
            cx.update(|cx| {
                let list = view.read(cx).list.read(cx).delegate();
                let first = list.found_rows().first().and_then(|row| row.subject.clone());
                (list.len(), first)
            })
        };
        let press = |cx: &mut TestAppContext, key: &str| {
            cx.update_window(window, |_, window, cx| {
                window.press(key, cx);
            })
            .unwrap();
            cx.run_until_parked();
        };
        press(cx, "/");
        cx.update_window(window, |_, window, cx| window.input("zebra", cx))
            .unwrap();
        cx.run_until_parked();
        let before = listed(cx);
        press(cx, SERVER_SEARCH_KEY);
        let first_page = listed(cx);
        press(cx, SERVER_SEARCH_KEY);
        let zebra = Some("Zebra crossing".to_owned());
        assert_eq!(
            (before, first_page, listed(cx)),
            ((1, zebra.clone()), (51, zebra.clone()), (61, zebra))
        );
    }

    /// An Inbox window over a profile without accounts, gone on from the welcome to the address,
    /// whose IMAP server takes ada's "secret".
    async fn open_at_the_address(
        cx: &mut TestAppContext,
    ) -> (tempfile::TempDir, AnyWindowHandle, Entity<Inbox>) {
        cx.executor().allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::init(cx);
        });
        let directory = tempfile::tempdir().unwrap();
        let profile = crate::Profile::scratch(directory.path());
        let mail = cx.update(|cx| Mail::open(profile, cx)).unwrap();
        mail.update(cx, |mail, _| {
            mail.fake_imap = Some(engine::testing::FakeServer::new("ada", "secret"));
        });
        let opening = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| Inbox::new(mail, window, cx))
            })
        });
        let (window, view) = opening.await.expect("open the inbox window");
        cx.update_window(window, |_, window, cx| {
            window.press("enter", cx);
        })
        .unwrap();
        cx.run_until_parked();
        (directory, window, view)
    }

    fn onboarding_step(cx: &mut TestAppContext, view: &Entity<Inbox>) -> Option<OnboardingStep> {
        cx.update(|cx| Some(view.read(cx).onboarding()?.read(cx).step(cx)))
    }

    fn paste(window: &mut Window, cx: &mut App, text: &str) {
        cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(text.to_owned()));
        window.press("ctrl-v", cx);
    }

    /// Goes on from the address as ada@example.org until the account is added. Its sync connects to
    /// the server returned, which never answers, so it stays at its start.
    fn sign_in_on_the_address(
        cx: &mut TestAppContext,
        window: AnyWindowHandle,
        view: &Entity<Inbox>,
    ) -> std::net::TcpListener {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = server.local_addr().unwrap().port().to_string();
        let settle = |cx: &mut TestAppContext| {
            for _ in 0..1000 {
                cx.run_until_parked();
                if cx.update(|cx| view.read(cx).onboarding().is_none_or(|o| o.read(cx).settled(cx))) {
                    return;
                }
                cx.executor().advance_clock(std::time::Duration::from_millis(50));
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            panic!("the onboarding never settled");
        };
        cx.update_window(window, |_, window, cx| {
            paste(window, cx, "ada@example.org");
            window.press("enter", cx);
        })
        .unwrap();
        settle(cx);
        cx.update_window(window, |_, window, cx| {
            for (id, text) in [
                ("setup-host", "127.0.0.1"),
                ("setup-port", &port),
                ("setup-username", "ada"),
                ("setup-password", "secret"),
            ] {
                window.click(id, cx);
                window.press("ctrl-a", cx);
                paste(window, cx, text);
            }
            window.press("enter", cx);
        })
        .unwrap();
        settle(cx);
        server
    }

    #[gpui_kit::test]
    async fn the_onboarding_outlives_its_account_being_added_until_open_inbox_and_starts_over_without_it(
        cx: &mut TestAppContext,
    ) {
        let (_directory, window, view) = open_at_the_address(cx).await;
        let address = onboarding_step(cx, &view);
        let _first = sign_in_on_the_address(cx, window, &view);
        let added = onboarding_step(cx, &view);
        let removing = cx.update(|cx| {
            let mail = view.read(cx).mail.clone();
            let account = mail.read(cx).accounts()[0].account.id;
            mail.update(cx, |mail, cx| mail.remove_account(account, cx))
        });
        cx.run_until_parked();
        let removed = onboarding_step(cx, &view);
        removing.await;
        assert_eq!(
            [address, added, removed].map(Option::unwrap),
            [
                OnboardingStep::Address,
                OnboardingStep::Seal,
                OnboardingStep::Welcome
            ]
        );
        cx.update_window(window, |_, window, cx| window.press("enter", cx))
            .unwrap();
        cx.run_until_parked();
        let _second = sign_in_on_the_address(cx, window, &view);
        let onboarding = cx.update(|cx| view.read(cx).onboarding().cloned().unwrap());
        onboarding.update(cx, |_, cx| cx.emit(OnboardingEvent::Done));
        cx.run_until_parked();
        let done = onboarding_step(cx, &view);
        let asked = cx
            .update_window(window, |_, window, cx| window.has_active_dialog(cx))
            .unwrap();
        cx.update_window(window, |_, window, cx| window.press("escape", cx))
            .unwrap();
        cx.run_until_parked();
        let list_focused = cx
            .update_window(window, |_, window, cx| {
                view.read(cx).list.read(cx).focus_handle(cx).is_focused(window)
            })
            .unwrap();
        assert_eq!((done, asked, list_focused), (None, true, true));
    }

    #[gpui_kit::test]
    async fn an_account_added_in_the_settings_ends_an_onboarding_with_none_added(cx: &mut TestAppContext) {
        let (_directory, _window, view) = open_at_the_address(cx).await;
        let address = onboarding_step(cx, &view);
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = server.local_addr().unwrap().port();
        let mail = cx.update(|cx| view.read(cx).mail.clone());
        let adding = mail.update(cx, |mail, cx| {
            mail.add_account(
                crate::mail::NewAccount {
                    email: "ada@example.org".into(),
                    password: "secret".into(),
                    protocol: Protocol::Imap,
                    host: "127.0.0.1".into(),
                    port,
                    tls: engine::TlsMode::Implicit,
                    username: "ada".into(),
                    smtp: None,
                    oauth: None,
                },
                cx,
            )
        });
        let added = adding.await.map_err(|error| error.message);
        cx.run_until_parked();
        assert_eq!(
            (address, added, onboarding_step(cx, &view)),
            (Some(OnboardingStep::Address), Ok(()), None)
        );
    }

    #[gpui_kit::test]
    async fn search_on_server_key_works_with_the_list_focused_and_opens_nothing(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::init(cx);
        });
        let directory = tempfile::tempdir().unwrap();
        let profile = crate::Profile::scratch(directory.path());
        let mut store = mail_store::Store::open(&profile.database, &profile.key).unwrap();
        crate::demo::seed(&mut store, 3).unwrap();
        drop(store);
        let mail = cx.update(|cx| Mail::open(profile, cx)).unwrap();
        let opening = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| Inbox::new(mail, window, cx))
            })
        });
        let (window, view) = opening.await.expect("open the inbox window");
        let press = |cx: &mut TestAppContext, key: &str| {
            cx.update_window(window, |_, window, cx| {
                window.press(key, cx);
            })
            .unwrap();
            cx.run_until_parked();
        };
        press(cx, "/");
        cx.update_window(window, |_, window, cx| window.input("Build", cx))
            .unwrap();
        cx.run_until_parked();
        assert!(cx.update(|cx| view.read(cx).row_count(cx)) > 0);
        cx.update_window(window, |_, window, cx| {
            view.update(cx, |inbox, cx| {
                inbox.list.update(cx, |list, cx| {
                    list.set_selected_index(Some(IndexPath::new(0)), window, cx);
                    list.focus(window, cx);
                });
            });
        })
        .unwrap();
        assert!(cx.update(|cx| view.read(cx).selected_row(cx).is_some()));
        let reader_focused = |cx: &mut TestAppContext| {
            cx.update_window(window, |_, window, cx| {
                view.read(cx).reader.focus_handle(cx).is_focused(window)
            })
            .unwrap()
        };
        press(cx, SERVER_SEARCH_KEY);
        let status = cx.update(|cx| view.read(cx).server_search_status());
        assert_eq!((status.is_some(), reader_focused(cx)), (true, false));
    }

    #[gpui_kit::test]
    async fn undo_takes_back_an_archive_and_a_send_in_its_window(cx: &mut TestAppContext) {
        let demo = Demo::open(cx, 3).await;
        let listed = demo.run(cx, &select_first);
        let archived = demo.run(cx, &|inbox, window, cx| inbox.archive(&Archive, window, cx));
        let undone = demo.run(cx, &|inbox, window, cx| inbox.undo_last(&UndoLast, window, cx));
        assert_eq!((archived, undone), (listed - 1, listed));

        let draft = demo.mail.update(cx, |mail, _| {
            let account = mail.accounts()[0].account.clone();
            let mut draft = mail_mime::Draft::new(&account.identities.default_identity());
            draft.subject = "Lunch on Friday".into();
            compose::local_draft(mail.new_draft_id(), account.id, None, draft)
        });
        let window_left = demo
            .mail
            .update(cx, |mail, cx| mail.send(draft.clone(), cx))
            .unwrap();
        demo.run(cx, &|inbox, window, cx| {
            let sent = Sent {
                draft: draft.id,
                window: window_left,
                scheduled: None,
            };
            inbox.on_sent(sent, window, cx);
        });
        cx.executor().advance_clock(Duration::from_secs(6));
        cx.run_until_parked();
        assert_eq!((window_left, toasts(&demo, cx)), (Duration::from_secs(10), 1));
        undo(&demo, cx);
        let reopened = composed(&demo, cx);
        assert_eq!(
            (reopened.id, reopened.subject.as_str(), reopened.sending),
            (draft.id, "Lunch on Friday", false)
        );
    }

    /// Sends a draft as the compose pane does.
    fn send(demo: &Demo, cx: &mut TestAppContext) -> engine::LocalDraft {
        let (draft, window_left) = demo.mail.update(cx, |mail, cx| {
            let account = mail.accounts()[0].account.id;
            let draft = kept_draft(mail.new_draft_id(), account, "Lunch on Friday");
            let window_left = mail.send(draft.clone(), cx).unwrap();
            (draft, window_left)
        });
        demo.run(cx, &|inbox, window, cx| {
            let sent = Sent {
                draft: draft.id,
                window: window_left,
                scheduled: None,
            };
            inbox.on_sent(sent, window, cx);
        });
        draft
    }

    fn pass_seconds(cx: &mut TestAppContext, seconds: usize) {
        for _ in 0..seconds {
            cx.executor().advance_clock(Duration::from_secs(1));
            cx.run_until_parked();
        }
    }

    #[gpui_kit::test]
    async fn the_countdown_of_a_send_changes_in_the_toast_already_up(cx: &mut TestAppContext) {
        let demo = Demo::open(cx, 3).await;
        send(&demo, cx);
        let slide_in = |cx: &mut TestAppContext| {
            cx.executor().advance_clock(Duration::from_millis(450));
            cx.run_until_parked();
        };
        slide_in(cx);
        let shown = |cx: &mut TestAppContext| {
            let toasts = cx
                .update_window(demo.window, |_, window, cx| window.notifications(cx))
                .unwrap();
            let ids: Vec<_> = toasts.iter().map(Entity::entity_id).collect();
            (label_of(&demo, cx, "toast-message"), ids)
        };
        let (first, toast) = shown(cx);
        let next = [1, 2].map(|seconds| {
            pass_seconds(cx, seconds);
            shown(cx)
        });
        let says = |seconds: u64| Some(sending_in(seconds));
        assert_eq!((first, toast.len()), (says(10), 1));
        assert_eq!(next, [(says(9), toast.clone()), (says(7), toast)]);
        demo.run(cx, &|_, window, cx| push_status(window, "Sent", cx));
        pass_seconds(cx, 1);
        slide_in(cx);
        let undo = cx
            .update_window(demo.window, |_, window, _| window.try_find("undo").is_some())
            .unwrap();
        assert_eq!(
            (shown(cx).0, undo),
            (says(6), true),
            "back after the toast of an earlier send"
        );
    }

    #[gpui_kit::test]
    async fn a_send_reported_before_its_undo_window_ends_keeps_what_was_said(cx: &mut TestAppContext) {
        use mail_service::Sending;
        let demo = Demo::open(cx, 3).await;
        let outcomes = [
            (Sending::Sent, Some("Sent")),
            (Sending::Waiting, Some(QUEUED)),
            (crate::reasons::tests::refused_by_the_server(), None),
        ];
        for (outcome, said) in outcomes {
            let draft = send(&demo, cx);
            pass_seconds(cx, 9);
            let case = format!("{outcome:?}");
            demo.mail.update(cx, |mail, cx| {
                mail.sent_or_not(draft.account, draft.id, outcome, cx);
            });
            pass_seconds(cx, 2);
            let shown = (label_of(&demo, cx, "toast-message"), toasts(&demo, cx));
            assert_eq!(shown, (said.map(str::to_owned), 1), "{case}");
            pass_seconds(cx, 6);
        }
    }

    type Step<'a> = &'a dyn Fn(&mut Inbox, &mut Window, &mut Context<Inbox>);

    /// An inbox window over a demo account.
    pub(crate) struct Demo {
        _directory: tempfile::TempDir,
        pub(crate) mail: Entity<Mail>,
        pub(crate) window: gpui_kit::AnyWindowHandle,
        pub(crate) inbox: Entity<Inbox>,
    }

    impl Demo {
        pub(crate) async fn open(cx: &mut TestAppContext, count: usize) -> Demo {
            Self::open_on(cx, |store| {
                crate::demo::seed(store, count).unwrap();
            })
            .await
        }

        /// The window on the store `seed` fills.
        pub(crate) async fn open_on(
            cx: &mut TestAppContext,
            seed: impl FnOnce(&mut mail_store::Store),
        ) -> Demo {
            cx.update(|cx| {
                gpui_kit::init(cx);
                crate::init(cx);
            });
            let directory = tempfile::tempdir().unwrap();
            let profile = crate::Profile::scratch(directory.path());
            let mut store = mail_store::Store::open(&profile.database, &profile.key).unwrap();
            seed(&mut store);
            drop(store);
            let mail = cx.update(|cx| Mail::open(profile, cx)).unwrap();
            mail.update(cx, |mail, _| {
                let account = mail.accounts()[0].account.id;
                mail.set_status(account, Status::UpToDate);
            });
            let opening = cx.update(|cx| {
                let mail = mail.clone();
                gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                    cx.new(|cx| Inbox::new(mail, window, cx))
                })
            });
            let (window, inbox) = opening.await.expect("open the inbox window");
            cx.run_until_parked();
            Demo {
                _directory: directory,
                mail,
                window,
                inbox,
            }
        }

        /// Has the account up to date with a server that never answers.
        fn sync_with_a_silent_server(&self, cx: &mut TestAppContext) -> (AccountId, std::net::TcpListener) {
            cx.executor().allow_parking();
            let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let account = self.mail.update(cx, |mail, _| mail.sync_with(&server));
            set_status(self, cx, Status::UpToDate);
            (account, server)
        }

        /// Runs `step` in the window and answers with the rows listed afterwards.
        pub(crate) fn run(&self, cx: &mut TestAppContext, step: Step) -> usize {
            cx.update_window(self.window, |_, window, cx| {
                self.inbox.update(cx, |inbox, cx| step(inbox, window, cx));
            })
            .unwrap();
            cx.run_until_parked();
            cx.update(|cx| self.inbox.read(cx).row_count(cx))
        }

        pub(crate) fn press(&self, cx: &mut TestAppContext, key: &str) {
            cx.update_window(self.window, |_, window, cx| window.press(key, cx))
                .unwrap();
            cx.run_until_parked();
        }

        pub(crate) fn mailbox(&self, cx: &mut TestAppContext, role: MailboxRole) -> MailboxId {
            let mailboxes = cx.update(|cx| {
                let mail = self.mail.read(cx);
                mail.store().mailboxes(mail.accounts()[0].account.id).unwrap()
            });
            let found = mailboxes
                .into_iter()
                .find(|(_, mailbox)| mailbox.role == Some(role));
            found.unwrap().0
        }

        /// How many threads the mailboxes with these roles hold.
        fn held<const N: usize>(&self, cx: &mut TestAppContext, roles: [MailboxRole; N]) -> [usize; N] {
            let mailboxes = roles.map(|role| self.mailbox(cx, role));
            cx.update(|cx| {
                let store = self.mail.read(cx).store();
                mailboxes.map(|mailbox| store.threads(mailbox).unwrap().len())
            })
        }

        /// Whether the reader shows a message, and that message as junk.
        fn reads_junk(&self, cx: &mut TestAppContext) -> Option<bool> {
            cx.update(|cx| {
                let inbox = self.inbox.read(cx);
                let (key, _) = inbox.reader().read(cx).shown()?;
                Some(inbox.looks_like_junk(key, cx))
            })
        }
    }

    const INBOX_AND_JUNK: [MailboxRole; 2] = [MailboxRole::Inbox, MailboxRole::Junk];

    /// The rows `category` lists.
    fn listed_in(demo: &Demo, cx: &mut TestAppContext, category: Category) -> usize {
        demo.run(cx, &move |inbox, window, cx| {
            inbox.show_category(category, window, cx);
        })
    }

    pub(crate) fn click(demo: &Demo, cx: &mut TestAppContext, id: impl Into<ElementId>) {
        cx.update_window(demo.window, |_, window, cx| window.click(id, cx))
            .unwrap();
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    async fn a_category_tab_lists_and_marks_read_only_its_own_mail_and_goes_once_all_are_off(
        cx: &mut TestAppContext,
    ) {
        let demo = Demo::open(cx, 3).await;
        let inbox = demo.mailbox(cx, MailboxRole::Inbox);
        demo.mail.update(cx, |mail, cx| {
            crate::demo::categorise(mail.store_mut()).unwrap();
            mail.reload(cx);
        });
        cx.run_until_parked();
        let by_category: Vec<_> = Category::BUILT_IN
            .into_iter()
            .map(|category| listed_in(&demo, cx, category))
            .collect();
        let [all] = demo.held(cx, [MailboxRole::Inbox]);
        click(&demo, cx, "more-tabs");
        click(&demo, cx, "more-promotions");
        let shown = listed(&demo, cx);
        demo.run(cx, &|inbox, window, cx| {
            inbox.mark_all_read(&MarkAllRead, window, cx);
        });
        let unread = cx.update(|cx| {
            let store = demo.mail.read(cx).store();
            [Category::Promotions, Category::Social]
                .map(|category| store.unread_uids_filed(inbox, category).unwrap().len())
        });
        assert_eq!(
            (by_category.iter().sum::<usize>(), by_category[2], shown, unread),
            (all, 1, 1, [0, 1])
        );
        demo.mail.update(cx, |mail, cx| {
            let turn_off = |settings: &mut engine::Settings| {
                for category in Category::BUILT_IN {
                    settings.categories.turn_on(category, false);
                }
            };
            mail.change_settings(turn_off, cx).unwrap();
            mail.reload(cx);
        });
        cx.run_until_parked();
        let tabs = cx
            .update_window(demo.window, |_, window, _| {
                window.try_find("category-primary").is_some()
            })
            .unwrap();
        assert_eq!((tabs, listed(&demo, cx)), (false, all), "every category off");
    }

    /// A window on the demo mail of `accounts` accounts, filed under categories.
    pub(crate) async fn sorted_demo(cx: &mut TestAppContext, accounts: usize) -> Demo {
        Demo::open_on(cx, |store| {
            for _ in 0..accounts {
                crate::demo::seed(store, 3).unwrap();
            }
            crate::demo::categorise(store).unwrap();
        })
        .await
    }

    /// The tabs in the strip, the one shown in brackets.
    pub(crate) fn tabs(demo: &Demo, cx: &mut TestAppContext) -> Vec<String> {
        cx.update_window(demo.window, |_, window, cx| {
            window.render_frame(cx);
            let tabs = window.find_all_by_role(gpui_kit::Role::Tab);
            tabs.iter()
                .filter_map(|tab| match (tab.label()?, tab.selected()) {
                    (name, Some(true)) => Some(format!("[{name}]")),
                    (name, _) => Some(name.to_owned()),
                })
                .collect()
        })
        .unwrap()
    }

    /// What the open menu offers.
    pub(crate) fn menu_items(demo: &Demo, cx: &mut TestAppContext) -> Vec<String> {
        cx.update_window(demo.window, |_, window, cx| {
            window.render_frame(cx);
            let items = window.find_all_by_role(gpui_kit::Role::MenuItem);
            items
                .iter()
                .filter_map(|item| item.label().map(str::to_owned))
                .collect()
        })
        .unwrap()
    }

    /// The menu "n more" opens over `place`, for the tabs `without_room`.
    fn more_menu(demo: &Demo, cx: &App, place: Place, without_room: &[Category]) -> Vec<String> {
        let store = demo.mail.read(cx).store();
        let listed = demo.inbox.read(cx).listed_mailboxes(place);
        let tabs = without_room.iter().map(|&category| {
            let unread = listed.iter().map(|&mailbox| {
                let unread = store.unread_uids_filed(mailbox, category).unwrap();
                unread.len()
            });
            match unread.sum() {
                0_usize => category.label().to_owned(),
                unread => format!("{}, {unread} unread", category.label()),
            }
        });
        tabs.chain(["Edit tabs\u{2026}".to_owned()]).collect()
    }

    /// Whether the tab editor stands beside the list, with no row open.
    fn edits_tabs(demo: &Demo, cx: &mut TestAppContext) -> bool {
        cx.update(|cx| {
            let editor = demo.inbox.read(cx).tab_editor();
            editor.is_some_and(|editor| editor.read(cx).opened().is_none())
        })
    }

    pub(crate) fn settings_area(demo: &Demo, cx: &mut TestAppContext) -> Option<Area> {
        cx.update(|cx| {
            let settings = demo.inbox.read(cx).settings()?;
            Some(settings.read(cx).area())
        })
    }

    pub(crate) fn right_click(demo: &Demo, cx: &mut TestAppContext, id: &'static str) {
        cx.update_window(demo.window, |_, window, cx| window.right_click(id, cx))
            .unwrap();
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    async fn the_more_menu_counts_the_tabs_without_room_and_takes_arrows_and_return(cx: &mut TestAppContext) {
        let demo = sorted_demo(cx, 1).await;
        let inbox = Place::Mailbox(demo.mailbox(cx, MailboxRole::Inbox));
        let strip = tabs(&demo, cx);
        click(&demo, cx, "more-tabs");
        let offered = menu_items(&demo, cx);
        let without_room = [Category::Promotions, Category::Social, Category::Forums];
        let expected = cx.update(|cx| more_menu(&demo, cx, inbox, &without_room));
        assert!(expected.contains(&"Social, 1 unread".to_owned()), "{expected:?}");
        assert_eq!(
            (strip, offered),
            (["[Primary]", "Updates"].map(str::to_owned).to_vec(), expected)
        );
        demo.press(cx, "down");
        demo.press(cx, "down");
        demo.press(cx, "enter");
        assert_eq!(
            (tabs(&demo, cx), listed(&demo, cx)),
            (["Primary", "Updates", "[Social]"].map(str::to_owned).to_vec(), 1),
            "Social, in the strip"
        );
        click(&demo, cx, "more-tabs");
        menu_items(&demo, cx);
        demo.press(cx, "up");
        demo.press(cx, "enter");
        assert!(edits_tabs(&demo, cx), "Edit tabs");
    }

    #[gpui_kit::test]
    async fn a_right_click_and_the_menu_key_open_a_tabs_menu_and_primary_cannot_be_hidden(
        cx: &mut TestAppContext,
    ) {
        let demo = sorted_demo(cx, 1).await;
        let mut offered = Vec::new();
        for tab in ["category-primary", "category-updates"] {
            right_click(&demo, cx, tab);
            offered.push(menu_items(&demo, cx));
            demo.press(cx, "escape");
        }
        for category in [Category::Primary, Category::Updates] {
            for key in ["menu", "shift-f10"] {
                demo.run(cx, &move |inbox, window, cx| {
                    inbox.show_category(category, window, cx);
                    inbox.tabs_focus.focus(window, cx);
                });
                demo.press(cx, key);
                offered.push(menu_items(&demo, cx));
                demo.press(cx, "escape");
            }
        }
        let primary = ["Rename and rules\u{2026}", "All tabs\u{2026}"]
            .map(str::to_owned)
            .to_vec();
        let updates = ["Rename and rules\u{2026}", "Hide", "All tabs\u{2026}"]
            .map(str::to_owned)
            .to_vec();
        assert_eq!(
            offered,
            [&primary, &updates, &primary, &primary, &updates, &updates].map(Clone::clone)
        );
    }

    #[gpui_kit::test]
    async fn hiding_the_tab_shown_goes_to_primary_with_its_mail(cx: &mut TestAppContext) {
        let demo = sorted_demo(cx, 1).await;
        let primary = listed_in(&demo, cx, Category::Primary);
        let social = listed_in(&demo, cx, Category::Social);
        right_click(&demo, cx, "category-social");
        menu_items(&demo, cx);
        demo.press(cx, "down");
        demo.press(cx, "down");
        demo.press(cx, "enter");
        assert_eq!(
            (social, tabs(&demo, cx), listed(&demo, cx)),
            (
                1,
                ["[Primary]", "Updates", "Promotions", "Forums"]
                    .map(str::to_owned)
                    .to_vec(),
                primary + social
            )
        );
        demo.press(cx, "x");
        let marked = cx.update(|cx| demo.inbox.read(cx).list.read(cx).delegate().checked_count());
        assert_eq!(marked, 1, "the list has the keys");
    }

    #[gpui_kit::test]
    async fn with_only_primary_left_the_list_options_still_open_the_inbox_tabs(cx: &mut TestAppContext) {
        let demo = sorted_demo(cx, 1).await;
        demo.mail.update(cx, |mail, cx| {
            let hide = |settings: &mut engine::Settings| {
                for category in Category::BUILT_IN {
                    settings.categories.turn_on(category, false);
                }
            };
            mail.change_settings(hide, cx).unwrap();
        });
        cx.run_until_parked();
        let add = cx
            .update_window(demo.window, |_, window, cx| {
                window.render_frame(cx);
                window.try_find("new-tab").is_some()
            })
            .unwrap();
        assert_eq!((tabs(&demo, cx), add), (Vec::new(), false));
        click(&demo, cx, "list-options");
        let offered = menu_items(&demo, cx);
        let at = offered.iter().position(|item| item == "Inbox tabs\u{2026}");
        for _ in 0..=at.unwrap() {
            demo.press(cx, "down");
        }
        demo.press(cx, "enter");
        assert!(edits_tabs(&demo, cx));
        demo.run(cx, &|inbox, window, cx| {
            inbox.select(role_place(inbox, MailboxRole::Junk), window, cx);
        });
        click(&demo, cx, "list-options");
        let offered = menu_items(&demo, cx);
        assert!(offered.contains(&"Select all".to_owned()), "{offered:?}");
        assert!(!offered.contains(&"Inbox tabs\u{2026}".to_owned()), "{offered:?}");
    }

    #[gpui_kit::test]
    async fn arrows_move_between_tabs_at_once_and_the_palette_names_each(cx: &mut TestAppContext) {
        let demo = Demo::open_on(cx, |store| {
            crate::demo::seed(store, 3).unwrap();
            store.add_tab("Choir").unwrap();
            crate::demo::categorise(store).unwrap();
        })
        .await;
        let order = cx.update(|cx| demo.mail.read(cx).settings().categories.shown());
        let rows: Vec<_> = order
            .iter()
            .map(|&category| listed_in(&demo, cx, category))
            .collect();
        demo.run(cx, &|inbox, window, cx| {
            inbox.show_category(Category::Primary, window, cx);
            inbox.tabs_focus.focus(window, cx);
        });
        let mut press = |key: &str| {
            cx.update_window(demo.window, |_, window, cx| {
                window.press(key, cx);
                let inbox = demo.inbox.read(cx);
                (inbox.category, inbox.row_count(cx))
            })
            .unwrap()
        };
        let forward: Vec<_> = order.iter().map(|_| press("right")).collect();
        let back: Vec<_> = order.iter().map(|_| press("left")).collect();
        let tab = |at: usize| (order[at], rows[at]);
        assert!(matches!(order[1], Category::Own(_)), "{order:?}");
        assert_eq!(forward, [1, 2, 3, 4, 5, 0].map(tab));
        assert_eq!(back, [5, 4, 3, 2, 1, 0].map(tab));

        for category in order {
            let name = cx.update(|cx| demo.inbox.read(cx).category_name(category, cx));
            demo.press(cx, crate::keys::PALETTE);
            cx.update_window(demo.window, |_, window, cx| {
                window.input(&format!("Go to {name}"), cx);
            })
            .unwrap();
            cx.run_until_parked();
            demo.press(cx, "enter");
            let shown = cx.update(|cx| demo.inbox.read(cx).category);
            assert_eq!(shown, category, "{name}");
        }
    }

    #[gpui_kit::test]
    async fn the_palette_reads_one_page_of_rows_however_many_are_checked(cx: &mut TestAppContext) {
        let demo = Demo::open(cx, 200).await;
        let read = cx.update_window(demo.window, |_, window, cx| {
            demo.inbox.update(cx, |inbox, cx| {
                inbox.list.update(cx, |list, _| {
                    list.delegate_mut().check_all();
                    list.delegate_mut().drop_pages();
                });
                inbox.open_palette(&OpenPalette, window, cx);
                inbox.list.read(cx).delegate().pages_held()
            })
        });
        assert_eq!(read.unwrap(), [0]);
    }

    #[gpui_kit::test]
    async fn the_strip_is_the_same_over_one_inbox_and_over_all_of_them(cx: &mut TestAppContext) {
        let demo = sorted_demo(cx, 2).await;
        let one = Place::Mailbox(demo.mailbox(cx, MailboxRole::Inbox));
        let without_room = [Category::Promotions, Category::Social, Category::Forums];
        let menus = [one, Place::Unified(MailboxRole::Inbox)].map(|place| {
            demo.run(cx, &move |inbox, window, cx| inbox.select(place, window, cx));
            let strip = tabs(&demo, cx);
            click(&demo, cx, "more-tabs");
            let offered = menu_items(&demo, cx);
            demo.press(cx, "escape");
            let expected = cx.update(|cx| more_menu(&demo, cx, place, &without_room));
            assert_eq!(
                (strip, &offered),
                (["[Primary]", "Updates"].map(str::to_owned).to_vec(), &expected),
                "{place:?}"
            );
            offered
        });
        assert_ne!(
            menus[0], menus[1],
            "all of them count every account's unread mail"
        );
    }

    #[gpui_kit::test]
    async fn moving_a_thread_to_a_category_offers_to_always_do_it_for_the_sender(cx: &mut TestAppContext) {
        let demo = Demo::open(cx, 3).await;
        let social = listed_in(&demo, cx, Category::Social);
        let primary = listed_in(&demo, cx, Category::Primary);
        demo.run(cx, &select_first);
        let sender = cx.update(|cx| {
            let inbox = demo.inbox.clone();
            let row = inbox.update(cx, |inbox, cx| inbox.selected(cx));
            row.unwrap().from[0].email.clone()
        });
        demo.run(cx, &|inbox, window, cx| {
            inbox.file_selection(Category::Social, window, cx);
        });
        let toast_slid_in = Duration::from_millis(500);
        cx.executor().advance_clock(toast_slid_in);
        cx.run_until_parked();
        click(&demo, cx, "toast-offer");
        let listed_now = |cx: &mut TestAppContext| {
            [Category::Primary, Category::Social].map(|category| listed_in(&demo, cx, category))
        };
        let moved = listed_now(cx);
        let rule = |cx: &mut TestAppContext| {
            demo.mail.update(cx, |mail, _| {
                let set = mail.always_file(&sender, None).unwrap();
                mail.always_file(&sender, set).unwrap();
                set
            })
        };
        let set = rule(cx);
        undo(&demo, cx);
        assert_eq!(
            (moved, set, listed_now(cx), rule(cx)),
            (
                [primary - 1, social + 1],
                Some(Category::Social),
                [primary, social],
                None
            )
        );
    }

    /// The element of the row at `at`.
    fn row_element(demo: &Demo, cx: &mut TestAppContext, at: usize) -> ElementId {
        ("message", row_at(demo, cx, at).message.0).into()
    }

    fn row_at(demo: &Demo, cx: &mut TestAppContext, at: usize) -> ThreadRow {
        cx.update(|cx| {
            let list = demo.inbox.read(cx).list.clone();
            list.update(cx, |list, cx| list.delegate_mut().row(at, cx).cloned())
                .unwrap()
        })
    }

    fn check(demo: &Demo, cx: &mut TestAppContext, rows: [usize; 2]) {
        demo.run(cx, &move |inbox, _, cx| {
            for row in rows {
                inbox.toggle_checked(row, cx);
            }
        });
    }

    fn drop_row(demo: &Demo, cx: &mut TestAppContext, at: usize, on: &'static str) {
        let row = row_element(demo, cx, at);
        cx.update_window(demo.window, |_, window, cx| window.drag_to(row, on, cx))
            .unwrap();
        cx.run_until_parked();
    }

    /// Presses on the row at `at` and carries it over `to`, the button still down.
    fn carry(demo: &Demo, cx: &mut TestAppContext, at: usize, to: &'static str) {
        let row = row_element(demo, cx, at);
        cx.update_window(demo.window, |_, window, cx| {
            window.render_frame(cx);
            let from = window.find(row).bounds().center();
            window.pointer_down(from, MouseButton::Left, cx);
        })
        .unwrap();
        move_over(demo, cx, to);
    }

    fn move_over(demo: &Demo, cx: &mut TestAppContext, id: &'static str) {
        cx.update_window(demo.window, |_, window, cx| {
            window.render_frame(cx);
            let at = window.find(id).bounds().center();
            // The first move starts the drag, the next is one of it.
            window.pointer_move(at, Some(MouseButton::Left), cx);
            window.pointer_move(at, Some(MouseButton::Left), cx);
        })
        .unwrap();
        cx.run_until_parked();
    }

    fn let_go(demo: &Demo, cx: &mut TestAppContext, over: &'static str) {
        cx.update_window(demo.window, |_, window, cx| {
            window.render_frame(cx);
            let at = window.find(over).bounds().center();
            window.pointer_up(at, MouseButton::Left, cx);
        })
        .unwrap();
        cx.run_until_parked();
    }

    fn shows(demo: &Demo, cx: &mut TestAppContext, id: &'static str) -> bool {
        cx.update_window(demo.window, |_, window, cx| {
            window.render_frame(cx);
            window.try_find(id).is_some()
        })
        .unwrap()
    }

    /// How many rows Updates and Primary list, which leaves Primary shown.
    fn updates_and_primary(demo: &Demo, cx: &mut TestAppContext) -> [usize; 2] {
        [Category::Updates, Category::Primary].map(|category| listed_in(demo, cx, category))
    }

    #[gpui_kit::test]
    async fn a_row_dropped_on_a_tab_moves_its_thread_and_a_checked_one_moves_all_checked(
        cx: &mut TestAppContext,
    ) {
        let demo = Demo::open(cx, 3).await;
        let [updates, primary] = updates_and_primary(&demo, cx);
        drop_row(&demo, cx, 0, "category-updates");
        let one = updates_and_primary(&demo, cx);
        check(&demo, cx, [0, 1]);
        drop_row(&demo, cx, 0, "category-updates");
        assert_eq!(
            (one, updates_and_primary(&demo, cx)),
            ([updates + 1, primary - 1], [updates + 3, primary - 3])
        );
    }

    #[gpui_kit::test]
    async fn the_toast_of_a_move_offers_always_from_one_sender_by_name_and_only_undo_for_several(
        cx: &mut TestAppContext,
    ) {
        let demo = Demo::open(cx, 3).await;
        listed_in(&demo, cx, Category::Primary);
        let sender = row_at(&demo, cx, 0).from[0].clone();
        let name = sender.name.unwrap();
        assert!(name.contains(' '), "{name}");
        drop_row(&demo, cx, 0, "category-updates");
        let one = (label_of(&demo, cx, "toast-offer"), shows(&demo, cx, "undo"));
        assert_eq!(one, (Some(format!("Always from {name}")), true));

        let first = row_at(&demo, cx, 0).from[0].email.clone();
        let other = (1..)
            .find(|&at| row_at(&demo, cx, at).from[0].email != first)
            .unwrap();
        check(&demo, cx, [0, other]);
        drop_row(&demo, cx, 0, "category-updates");
        assert_eq!(
            (shows(&demo, cx, "toast-offer"), shows(&demo, cx, "undo")),
            (false, true)
        );
    }

    #[gpui_kit::test]
    async fn the_tab_under_a_carried_row_is_marked_and_the_shown_one_takes_nothing(cx: &mut TestAppContext) {
        let demo = Demo::open(cx, 3).await;
        let before = updates_and_primary(&demo, cx);
        carry(&demo, cx, 0, "category-updates");
        let over_another = shows(&demo, cx, "takes-updates");
        move_over(&demo, cx, "category-primary");
        let over_shown = ["takes-updates", "takes-primary"].map(|id| shows(&demo, cx, id));
        let_go(&demo, cx, "category-primary");
        let undo = shows(&demo, cx, "undo");
        assert_eq!(
            (over_another, over_shown, undo, updates_and_primary(&demo, cx)),
            (true, [false, false], false, before)
        );
    }

    #[gpui_kit::test]
    async fn a_row_held_over_n_more_opens_its_tabs_which_take_the_drop(cx: &mut TestAppContext) {
        let demo = Demo::open(cx, 3).await;
        let social = listed_in(&demo, cx, Category::Social);
        let primary = listed_in(&demo, cx, Category::Primary);
        carry(&demo, cx, 0, "more-tabs");
        let held = |cx: &mut TestAppContext, millis| {
            cx.executor().advance_clock(Duration::from_millis(millis));
            cx.run_until_parked();
            shows(&demo, cx, "more-social")
        };
        let open = [held(cx, 400), held(cx, 100)];
        move_over(&demo, cx, "more-social");
        let_go(&demo, cx, "more-social");
        let gone = !shows(&demo, cx, "more-social");
        assert_eq!(
            (
                open,
                gone,
                listed_in(&demo, cx, Category::Social),
                listed_in(&demo, cx, Category::Primary)
            ),
            ([false, true], true, social + 1, primary - 1)
        );
    }

    #[gpui_kit::test]
    async fn escape_cancels_a_drag_and_a_folder_in_the_sidebar_still_takes_a_drop(cx: &mut TestAppContext) {
        let demo = Demo::open(cx, 3).await;
        let before = updates_and_primary(&demo, cx);
        demo.run(cx, &select_first);
        let cursor =
            |cx: &mut TestAppContext| cx.update(|cx| demo.inbox.read(cx).list.read(cx).delegate().cursor());
        carry(&demo, cx, 0, "category-updates");
        demo.press(cx, "escape");
        let carried = cx.update(|cx| cx.has_active_drag());
        let kept = cursor(cx);
        let_go(&demo, cx, "category-updates");
        assert_eq!(
            (carried, kept, updates_and_primary(&demo, cx)),
            (false, Some(0), before)
        );

        let [trash] = demo.held(cx, [MailboxRole::Trash]);
        let row = row_element(&demo, cx, 0);
        cx.update_window(demo.window, |_, window, cx| {
            window.render_frame(cx);
            let folder = crate::driver::element(window, "demo1@example.org/Trash").unwrap();
            window.drag_to(row, folder, cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(demo.held(cx, [MailboxRole::Trash]), [trash + 1]);
    }

    #[gpui_kit::test]
    async fn escape_while_the_list_is_resized_restores_its_width_and_a_release_saves_it(
        cx: &mut TestAppContext,
    ) {
        let demo = Demo::open(cx, 3).await;
        let widths = |cx: &mut TestAppContext| {
            cx.update_window(demo.window, |_, window, cx| {
                window.render_frame(cx);
                let saved = demo.mail.read(cx).settings().list_width;
                (demo.inbox.read(cx).list_width(cx), saved)
            })
            .unwrap()
        };
        let drag_edge = |cx: &mut TestAppContext| {
            cx.update_window(demo.window, |_, window, cx| {
                window.render_frame(cx);
                let from = window.find("list-edge").bounds().center();
                let to = gpui_kit::point(from.x - theme::list_gutter() * 2., from.y);
                window.pointer_down(from, MouseButton::Left, cx);
                // The first move starts the drag, the next is one of it.
                window.pointer_move(to, Some(MouseButton::Left), cx);
                window.pointer_move(to, Some(MouseButton::Left), cx);
                to
            })
            .unwrap()
        };
        let let_go_at = |cx: &mut TestAppContext, at| {
            cx.update_window(demo.window, |_, window, cx| {
                window.pointer_up(at, MouseButton::Left, cx);
            })
            .unwrap();
            cx.run_until_parked();
        };
        let (before, _) = widths(cx);
        let to = drag_edge(cx);
        let (dragged, unsaved) = widths(cx);
        demo.press(cx, "escape");
        let cancelled = widths(cx);
        let in_the_sidebar = gpui_kit::point(theme::list_gutter(), to.y);
        let_go_at(cx, in_the_sidebar);
        assert!(dragged < before, "{dragged} < {before}");
        assert_eq!(
            [(before, unsaved), cancelled, widths(cx)],
            [(before, before); 3],
            "Esc"
        );

        let to = drag_edge(cx);
        let_go_at(cx, to);
        assert_eq!(widths(cx), (dragged, dragged), "let go over the mail");
        drag_edge(cx);
        let (dragged, _) = widths(cx);
        let_go_at(cx, in_the_sidebar);
        assert_eq!(widths(cx), (dragged, dragged), "let go over the sidebar");
    }

    #[gpui_kit::test]
    async fn the_rows_menu_and_the_palette_offer_the_same_moves_to_tabs(cx: &mut TestAppContext) {
        let demo = Demo::open(cx, 3).await;
        listed_in(&demo, cx, Category::Primary);
        demo.run(cx, &select_first);
        let row = row_element(&demo, cx, 0);
        cx.update_window(demo.window, |_, window, cx| window.right_click(row, cx))
            .unwrap();
        cx.run_until_parked();
        let menu: Vec<_> = menu_items(&demo, cx)
            .into_iter()
            .filter(|item| item.starts_with("Move to "))
            .collect();
        demo.press(cx, "escape");
        let others = [
            Category::Updates,
            Category::Promotions,
            Category::Social,
            Category::Forums,
        ];
        assert_eq!(
            menu,
            others.map(|category| format!("Move to {}", category.label()))
        );

        for (command, category) in menu.iter().zip(others) {
            let before = listed_in(&demo, cx, category);
            listed_in(&demo, cx, Category::Primary);
            demo.run(cx, &select_first);
            demo.press(cx, keys::PALETTE);
            cx.update_window(demo.window, |_, window, cx| window.input(command, cx))
                .unwrap();
            cx.run_until_parked();
            demo.press(cx, "enter");
            assert_eq!(listed_in(&demo, cx, category), before + 1, "{command}");
            undo(&demo, cx);
        }
    }

    #[gpui_kit::test]
    async fn a_thread_goes_to_junk_by_key_and_comes_back_by_undo_its_key_and_the_banner(
        cx: &mut TestAppContext,
    ) {
        let demo = Demo::open(cx, 3).await;
        demo.run(cx, &select_first);
        let [inbox, junk] = demo.held(cx, INBOX_AND_JUNK);
        assert_eq!(demo.reads_junk(cx), Some(false));
        demo.press(cx, "!");
        assert_eq!(
            demo.held(cx, INBOX_AND_JUNK),
            [inbox - 1, junk + 1],
            "marked junk"
        );
        undo(&demo, cx);
        assert_eq!(demo.held(cx, INBOX_AND_JUNK), [inbox, junk], "undone");
        demo.run(cx, &|inbox, window, cx| {
            inbox.select(role_place(inbox, MailboxRole::Junk), window, cx);
        });
        assert_eq!(demo.reads_junk(cx), Some(true));
        demo.press(cx, "shift-j");
        assert_eq!(
            demo.held(cx, INBOX_AND_JUNK),
            [inbox + 1, junk - 1],
            "not junk, by key"
        );
        undo(&demo, cx);
        demo.run(cx, &|inbox, window, cx| {
            select_first(inbox, window, cx);
            inbox.show_selected(cx);
        });
        assert_eq!(demo.reads_junk(cx), Some(true), "back in Junk");
        click(&demo, cx, "not-junk-banner");
        assert_eq!(
            demo.held(cx, INBOX_AND_JUNK),
            [inbox + 1, junk - 1],
            "not junk, by the banner"
        );
    }

    #[gpui_kit::test]
    async fn archive_and_delete_without_their_folders_queue_actions_that_make_them(cx: &mut TestAppContext) {
        let demo = Demo::open(cx, 3).await;
        let roles = [MailboxRole::Archive, MailboxRole::Trash];
        let folders = roles.map(|role| demo.mailbox(cx, role));
        demo.mail.update(cx, |mail, cx| {
            for folder in folders {
                mail.store_mut().remove_mailbox(folder).unwrap();
            }
            cx.emit(MailEvent::Changed);
        });
        cx.run_until_parked();
        let take_queued = |cx: &mut TestAppContext| {
            demo.mail.update(cx, |mail, _| {
                let account = mail.accounts()[0].account.id;
                let queued = mail.store().next_action(account).unwrap()?;
                mail.store_mut().dequeue(queued.id).unwrap();
                Some(queued.action)
            })
        };
        let listed = demo.run(cx, &select_first);
        demo.press(cx, "e");
        let archived = take_queued(cx);
        demo.run(cx, &select_first);
        demo.press(cx, "#");
        let deleted = take_queued(cx);
        let undo = cx.update(|cx| demo.inbox.read(cx).last_undo.is_some());
        assert!(
            matches!(archived, Some(MailAction::Archive { .. })),
            "{archived:?}"
        );
        assert!(matches!(deleted, Some(MailAction::Trash { .. })), "{deleted:?}");
        assert_eq!((demo.run(cx, &|_, _, _| {}), undo), (listed - 2, false));
    }

    #[gpui_kit::test]
    async fn a_second_folder_marked_sent_drafts_or_trash_acts_as_the_first(cx: &mut TestAppContext) {
        let demo = Demo::open(cx, 1).await;
        let roles = [MailboxRole::Sent, MailboxRole::Drafts, MailboxRole::Trash];
        let seconds = demo.mail.update(cx, |mail, cx| {
            let account = mail.accounts()[0].account.id;
            let store = mail.store_mut();
            let seconds = roles.map(|role| {
                let second = engine::Mailbox {
                    name: format!("Second {}", role_name(role)),
                    delimiter: Some('/'),
                    role: None,
                    spare_role: Some(role),
                    sync: Some(engine::SyncState {
                        uid_validity: UidValidity::new(9).unwrap(),
                        uid_next: Uid::new(2).unwrap(),
                        message_count: 0,
                        highest_modseq: None,
                    }),
                };
                store.save_mailbox(account, &second).unwrap()
            });
            cx.emit(MailEvent::Changed);
            seconds.map(|mailbox| engine::MailKey {
                account,
                mailbox,
                uid: Uid::new(1).unwrap(),
            })
        });
        cx.run_until_parked();
        for (role, key) in roles.into_iter().zip(seconds) {
            demo.run(cx, &|inbox, window, cx| {
                inbox.select(Place::Mailbox(key.mailbox), window, cx);
            });
            cx.update(|cx| {
                let inbox = demo.inbox.read(cx);
                let drafts = role == MailboxRole::Drafts;
                assert_eq!(inbox.role_of(&inbox.listing), Some(role));
                assert!(inbox.current_folder().is_none(), "{role:?} can be renamed");
                assert_eq!(inbox.in_drafts(key.mailbox), drafts);
                assert_eq!(demo.mail.read(cx).in_drafts(key).is_some(), drafts);
                assert_eq!(inbox.is_trash(key.mailbox), role == MailboxRole::Trash);
            });
        }
    }

    #[gpui_kit::test]
    async fn delete_in_a_trash_stored_without_its_role_asks_before_deleting(cx: &mut TestAppContext) {
        let demo = Demo::open(cx, 3).await;
        let trash = demo.mailbox(cx, MailboxRole::Trash);
        demo.mail.update(cx, |mail, cx| {
            let account = mail.accounts()[0].account.id;
            let store = mail.store_mut();
            let stored = store.mailboxes(account).unwrap();
            let (_, stored) = stored.into_iter().find(|(id, _)| *id == trash).unwrap();
            let unlabelled = engine::Mailbox { role: None, ..stored };
            store.save_mailbox(account, &unlabelled).unwrap();
            let binned = engine::MessageSummary {
                uid: Uid::new(1).unwrap(),
                flags: engine::Flags::default(),
                envelope: engine::Envelope::default(),
                modseq: None,
            };
            store.add_messages(trash, &[binned]).unwrap();
            cx.emit(MailEvent::Changed);
        });
        cx.run_until_parked();
        demo.run(cx, &|inbox, window, cx| {
            let trash = inbox.mailboxes.iter().find(|mailbox| mailbox.name == "Trash");
            inbox.select(Place::Mailbox(trash.unwrap().id), window, cx);
        });
        let listed = demo.run(cx, &select_first);
        demo.press(cx, "#");
        let asked = cx
            .update_window(demo.window, |_, window, cx| window.has_active_dialog(cx))
            .unwrap();
        let queued = cx.update(|cx| {
            let mail = demo.mail.read(cx);
            mail.store().next_action(mail.accounts()[0].account.id).unwrap()
        });
        assert_eq!((listed, asked, queued.is_none()), (1, true, true));
    }

    #[gpui_kit::test]
    async fn junk_in_a_rows_context_menu_moves_that_row(cx: &mut TestAppContext) {
        let demo = Demo::open(cx, 3).await;
        let [all, junk] = demo.held(cx, INBOX_AND_JUNK);
        let inbox = demo.mailbox(cx, MailboxRole::Inbox);
        let clicked = cx.update(|cx| {
            let store = demo.mail.read(cx).store();
            let threads = store.threads(inbox).unwrap();
            store.thread_rows(inbox, &threads).unwrap()[1].message
        });
        cx.update_window(demo.window, |_, window, cx| {
            window.right_click(("message", clicked.0), cx);
        })
        .unwrap();
        cx.run_until_parked();
        let items: Vec<String> = cx
            .update_window(demo.window, |_, window, cx| {
                window.render_frame(cx);
                let items = window.find_all_by_role(gpui_kit::Role::MenuItem);
                items
                    .iter()
                    .filter_map(|item| item.label().map(str::to_owned))
                    .collect()
            })
            .unwrap();
        // Up from an open menu picks its last item.
        demo.press(cx, "up");
        demo.press(cx, "enter");
        let moved = demo.mailbox(cx, MailboxRole::Junk);
        let newest_junk = cx.update(|cx| {
            let store = demo.mail.read(cx).store();
            let threads = store.threads(moved).unwrap();
            store.thread_rows(moved, &threads).unwrap()[0].message
        });
        assert_eq!(
            (items, newest_junk, demo.held(cx, INBOX_AND_JUNK)),
            (
                [
                    "Archive",
                    "Delete",
                    "Move to Updates",
                    "Move to Promotions",
                    "Move to Social",
                    "Move to Forums",
                    "Junk"
                ]
                .map(str::to_owned)
                .to_vec(),
                clicked,
                [all - 1, junk + 1]
            )
        );
    }

    /// Stores a new message about `subject` in the Inbox, as sync does.
    fn store_new(demo: &Demo, cx: &mut TestAppContext, subject: &str) {
        let raw = format!(
            "From: Grace <grace@example.org>\r\nMessage-ID: <{subject}@example.org>\r\n\
             Subject: {subject}\r\n\r\nNoon?\r\n"
        );
        let delivered = demo.mail.update(cx, |mail, _| {
            crate::demo::deliver(mail.store_mut(), raw.as_bytes())
        });
        assert!(delivered.unwrap().is_some());
    }

    /// Reports that a sync stored messages, as its worker does after each batch.
    fn report_batch(demo: &Demo, cx: &mut TestAppContext) {
        let progress = SyncEvent::Progress {
            mailbox: "INBOX".into(),
            done: 1,
            total: 40,
        };
        demo.mail.update(cx, |mail, cx| {
            let account = mail.accounts()[0].account.id;
            mail.report_sync(account, progress, cx);
        });
        cx.run_until_parked();
    }

    fn listed(demo: &Demo, cx: &mut TestAppContext) -> usize {
        cx.update(|cx| demo.inbox.read(cx).row_count(cx))
    }

    #[gpui_kit::test]
    async fn what_sync_and_filing_report_lists_mail_at_most_four_times_a_second_and_all_of_it_in_the_end(
        cx: &mut TestAppContext,
    ) {
        let demo = Demo::open(cx, 1).await;
        let before = listed(&demo, cx);
        report_batch(&demo, cx);
        store_new(&demo, cx, "lunch");
        report_batch(&demo, cx);
        assert_eq!(listed(&demo, cx), before, "a batch right after another waits");
        cx.executor().advance_clock(Duration::from_millis(500));
        cx.run_until_parked();
        assert_eq!(listed(&demo, cx), before + 1, "within half a second");
        let reloads = Rc::new(std::cell::Cell::new(0));
        cx.update(|cx| {
            let reloads = reloads.clone();
            cx.subscribe(&demo.mail, move |_, event: &MailEvent, _| {
                reloads.update(|reloads| reloads + usize::from(*event == MailEvent::Changed));
            })
            .detach();
        });
        for second in 0..2 {
            for batch in 0..10 {
                store_new(&demo, cx, &format!("letter-{second}-{batch}"));
                report_batch(&demo, cx);
                demo.mail.update(cx, |mail, cx| {
                    mail.receive(vec![mail_service::Report::Filtered], cx);
                });
                cx.executor().advance_clock(Duration::from_millis(100));
                cx.run_until_parked();
            }
            let reloads = reloads.take();
            assert!((1..=4).contains(&reloads), "{reloads} reloads in second {second}");
        }
        cx.executor().advance_clock(crate::mail::REPORTS_APART);
        cx.run_until_parked();
        assert_eq!(listed(&demo, cx), before + 21);
        reloads.take();
        cx.executor().advance_clock(Duration::from_secs(2));
        cx.run_until_parked();
        assert_eq!(reloads.take(), 0, "nothing more was reported");
    }

    #[gpui_kit::test]
    async fn a_folder_is_not_said_to_be_empty_while_its_first_mail_waits_to_be_listed(
        cx: &mut TestAppContext,
    ) {
        let demo = Demo::open(cx, 0).await;
        let archive = demo.mailbox(cx, MailboxRole::Archive);
        demo.run(cx, &|inbox, window, cx| {
            inbox.select(Place::Mailbox(archive), window, cx);
        });
        let account = cx.update(|cx| demo.mail.read(cx).accounts()[0].account.id);
        let fetching = SyncEvent::Progress {
            mailbox: "Archive".into(),
            done: 0,
            total: 1,
        };
        demo.mail
            .update(cx, |mail, cx| mail.report_sync(account, fetching, cx));
        cx.run_until_parked();
        demo.mail.update(cx, |mail, cx| {
            let fetched = engine::MessageSummary {
                uid: Uid::new(1).unwrap(),
                flags: Flags::default(),
                envelope: engine::Envelope {
                    date: Some(SystemTime::now()),
                    ..engine::Envelope::default()
                },
                modseq: None,
            };
            mail.store_mut().add_messages(archive, &[fetched]).unwrap();
            mail.report_sync(account, SyncEvent::Watching, cx);
        });
        cx.run_until_parked();
        let shown = |cx: &mut TestAppContext| {
            let quiet = cx.update(|cx| demo.inbox.read(cx).quiet(cx));
            (listed(&demo, cx), quiet)
        };
        let waiting = shown(cx);
        cx.executor().advance_clock(crate::mail::REPORTS_APART);
        cx.run_until_parked();
        assert_eq!([waiting, shown(cx)], [(0, None), (1, None)]);
    }

    #[gpui_kit::test]
    async fn what_the_user_does_shows_in_the_next_frame_while_a_sync_goes_on(cx: &mut TestAppContext) {
        let demo = Demo::open(cx, 3).await;
        let archive = demo.mailbox(cx, MailboxRole::Archive);
        let trash = demo.mailbox(cx, MailboxRole::Trash);
        report_batch(&demo, cx);
        store_new(&demo, cx, "zebra");
        report_batch(&demo, cx);
        let unread = |cx: &mut TestAppContext| {
            cx.update(|cx| {
                let mailboxes = &demo.inbox.read(cx).mailboxes;
                let inbox = mailboxes
                    .iter()
                    .find(|mailbox| mailbox.role == Some(MailboxRole::Inbox));
                inbox.unwrap().unread
            })
        };
        let waiting = listed(&demo, cx);
        demo.run(cx, &select_first);
        demo.run(cx, &|inbox, window, cx| {
            inbox.toggle_read(&ToggleRead, window, cx);
        });
        let all = listed(&demo, cx);
        assert_eq!(
            all,
            waiting + 1,
            "a reload for the user lists what sync stored too"
        );
        let before = unread(cx);
        demo.run(cx, &|inbox, window, cx| {
            inbox.toggle_read(&ToggleRead, window, cx);
        });
        assert_eq!(unread(cx).abs_diff(before), 1);
        let archived = demo.run(cx, &|inbox, window, cx| inbox.archive(&Archive, window, cx));
        let undone = demo.run(cx, &|inbox, window, cx| inbox.undo_last(&UndoLast, window, cx));
        let moved = demo.run(cx, &|inbox, window, cx| {
            inbox.move_selection_to(trash, window, cx);
        });
        assert_eq!([archived, undone, moved], [all - 1, all, all - 1]);
        demo.run(cx, &|inbox, window, cx| {
            inbox.search.update(cx, |search, cx| search.focus(window, cx));
        });
        cx.update_window(demo.window, |_, window, cx| window.input("zebra", cx))
            .unwrap();
        cx.run_until_parked();
        let found = listed(&demo, cx);
        let switched = demo.run(cx, &|inbox, window, cx| {
            inbox.select(Place::Mailbox(archive), window, cx);
        });
        assert_eq!((found, switched), (1, 0));
    }

    #[gpui_kit::test]
    async fn the_sync_line_shows_a_fetch_and_a_check_for_mail_by_key_or_palette_until_they_are_done(
        cx: &mut TestAppContext,
    ) {
        let demo = Demo::open(cx, 1).await;
        let (account, server) = demo.sync_with_a_silent_server(cx);
        let report = |cx: &mut TestAppContext, event| {
            demo.mail
                .update(cx, |mail, cx| mail.report_sync(account, event, cx));
            cx.run_until_parked();
        };
        let line = |cx: &mut TestAppContext| label_of(&demo, cx, "sync-line/demo1@example.org");
        let in_trouble = |cx: &mut TestAppContext| {
            cx.update_window(demo.window, |_, window, _| {
                window.try_find("account-status/demo1@example.org").is_some()
            })
            .unwrap()
        };
        assert_eq!(line(cx), None, "up to date");
        report(cx, fetched("INBOX", 3120, 5040));
        assert_eq!(
            (line(cx).as_deref(), in_trouble(cx)),
            (Some("Fetching Inbox · 3,120 of 5,040"), false)
        );
        report(cx, SyncEvent::Watching);
        assert_eq!((line(cx), in_trouble(cx)), (None, false), "fetched");
        demo.press(cx, keys::CHECK_MAIL);
        assert_eq!(line(cx).as_deref(), Some("Checking for new mail…"));
        let by_key = demo.mail.update(cx, |mail, _| mail.asked(account));
        report(cx, SyncEvent::Watching);
        assert_eq!(line(cx), None, "checked");
        demo.press(cx, keys::PALETTE);
        cx.update_window(demo.window, |_, window, cx| window.input("check for new", cx))
            .unwrap();
        cx.run_until_parked();
        demo.press(cx, "enter");
        let by_palette = demo.mail.update(cx, |mail, _| mail.asked(account));
        drop(server);
        assert_eq!([by_key, by_palette], [[Wake::Everything], [Wake::Everything]]);
    }

    #[gpui_kit::test]
    async fn do_not_disturb_turns_on_by_key_and_off_by_the_palette_and_the_top_bar_shows_it(
        cx: &mut TestAppContext,
    ) {
        let demo = Demo::open(cx, 1).await;
        cx.update(crate::desktop::start_detached);
        let on = |cx: &mut TestAppContext| {
            cx.update_window(demo.window, |_, window, cx| {
                window.render_frame(cx);
                let shown = window.try_find("do-not-disturb").is_some();
                (shown, crate::desktop::notifies(cx))
            })
            .unwrap()
        };
        let before = on(cx);
        demo.press(cx, "shift-d");
        let by_key = on(cx);
        demo.press(cx, keys::PALETTE);
        cx.update_window(demo.window, |_, window, cx| window.input("not disturb", cx))
            .unwrap();
        cx.run_until_parked();
        demo.press(cx, "enter");
        assert_eq!(
            [before, by_key, on(cx)],
            [(false, true), (true, false), (false, true)]
        );
    }

    #[gpui_kit::test]
    async fn a_pause_starts_and_ends_in_the_palette_and_the_top_bar_says_until_when(cx: &mut TestAppContext) {
        let demo = Demo::open(cx, 1).await;
        cx.update(crate::desktop::start_detached);
        let choose = |cx: &mut TestAppContext, command: &str| {
            demo.press(cx, keys::PALETTE);
            cx.update_window(demo.window, |_, window, cx| window.input(command, cx))
                .unwrap();
            cx.run_until_parked();
            demo.press(cx, "enter");
        };
        let said = |cx: &mut TestAppContext| {
            cx.update_window(demo.window, |_, window, cx| window.render_frame(cx))
                .unwrap();
            label_of(&demo, cx, "paused")
        };
        let before = said(cx);
        choose(cx, "Pause until tomorrow");
        let paused = said(cx);
        choose(cx, "Resume");
        let resumed = said(cx);
        choose(cx, "Pause until tomorrow");
        let again = said(cx);
        click(&demo, cx, "paused");
        let until = Some("Notifications paused until Tomorrow, 08:00".to_owned());
        assert_eq!(
            [before, paused, resumed, again, said(cx)],
            [None, until.clone(), None, until, None]
        );
    }

    /// The message of the demo Inbox with the lowest UID.
    fn oldest(demo: &Demo, cx: &mut TestAppContext) -> MailKey {
        let mailbox = demo.mailbox(cx, MailboxRole::Inbox);
        cx.update(|cx| {
            let mail = demo.mail.read(cx);
            MailKey {
                account: mail.accounts()[0].account.id,
                mailbox,
                uid: mail.store().uids(mailbox).unwrap()[0],
            }
        })
    }

    /// The message shown, and whether the reader has the focus.
    fn reading(demo: &Demo, cx: &mut TestAppContext) -> (Option<MailKey>, bool) {
        cx.update_window(demo.window, |_, window, cx| {
            let reader = demo.inbox.read(cx).reader();
            (reader.read(cx).key(), reader.focus_handle(cx).is_focused(window))
        })
        .unwrap()
    }

    #[gpui_kit::test]
    async fn a_click_on_a_notification_opens_its_message_or_says_it_is_gone(cx: &mut TestAppContext) {
        let demo = Demo::open(cx, 3).await;
        let key = oldest(&demo, cx);
        let gone = MailKey {
            uid: Uid::new(9999).unwrap(),
            ..key
        };
        let before = reading(&demo, cx);
        let clicks: [Step; 2] = [
            &|inbox, window, cx| inbox.open_message(gone, window, cx),
            &|inbox, window, cx| inbox.select_message(gone, window, cx),
        ];
        let shown = clicks.map(|click| {
            demo.run(cx, click);
            toasts(&demo, cx)
        });
        assert_eq!((shown, reading(&demo, cx)), ([1, 2], before), "a message gone");
        demo.run(cx, &|inbox, window, cx| {
            inbox.reader.focus_handle(cx).focus(window, cx);
            inbox.select_message(key, window, cx);
        });
        assert_eq!(
            reading(&demo, cx),
            (Some(key), false),
            "a summary leaves the focus in the list"
        );
        demo.press(cx, "/");
        cx.update_window(demo.window, |_, window, cx| window.input("Weekly", cx))
            .unwrap();
        cx.run_until_parked();
        demo.run(cx, &|inbox, window, cx| inbox.open_message(key, window, cx));
        assert_eq!(
            reading(&demo, cx),
            (Some(key), true),
            "a message, from a search without it"
        );
    }

    /// Has the check of who the message under `key` is from come to `status`.
    fn check_comes_to(demo: &Demo, key: MailKey, status: AuthStatus, cx: &mut TestAppContext) {
        demo.mail.update(cx, |mail, cx| {
            let store = mail.store_mut();
            let message = store.message_at(key.mailbox, key.uid).unwrap().unwrap().id;
            let found = Authentication {
                status,
                ..Authentication::default()
            };
            store
                .save_authentication(message, &found, SystemTime::now())
                .unwrap();
            cx.emit(MailEvent::Checked(message));
        });
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    async fn who_the_open_message_is_from_shows_once_it_was_checked(cx: &mut TestAppContext) {
        let demo = Demo::open(cx, 3).await;
        let key = oldest(&demo, cx);
        demo.run(cx, &|inbox, window, cx| inbox.open_message(key, window, cx));
        assert_eq!(label_of(&demo, cx, "sender-line"), None);
        check_comes_to(&demo, key, AuthStatus::Unverified, cx);
        let said = label_of(&demo, cx, "sender-line").unwrap_or_default();
        assert!(said.starts_with("Domain not confirmed · "), "{said}");
    }

    #[gpui_kit::test]
    async fn an_open_message_that_claims_to_be_the_users_own_says_once_it_is_found_forged(
        cx: &mut TestAppContext,
    ) {
        let demo = Demo::open_on(cx, |store| {
            let id = seed_pop3(store);
            let listed = engine::Listed {
                number: 1,
                uidl: "first".into(),
                size: 60,
            };
            let raw = b"From: demo1@example.org\r\nSubject: Pay me\r\n\r\nNow.\r\n";
            store.save_download(id, &listed, raw).unwrap();
        })
        .await;
        let key = oldest(&demo, cx);
        demo.run(cx, &|inbox, window, cx| inbox.open_message(key, window, cx));
        assert_eq!(label_of(&demo, cx, "sender-line"), None);
        check_comes_to(&demo, key, AuthStatus::Forged, cx);
        let said = label_of(&demo, cx, "sender-line").unwrap_or_default();
        assert!(said.starts_with("Probably forged · demo1@example.org"), "{said}");
    }

    /// Saves the demo account over POP3, with an empty store, and answers with its id.
    fn seed_pop3(store: &mut mail_store::Store) -> AccountId {
        let id = crate::demo::seed(store, 0).unwrap();
        let mut account = store.accounts().unwrap().remove(0);
        store.remove_account(id).unwrap();
        account.protocol = Protocol::Pop3 {
            delete_after_days: None,
        };
        store.save_account(&account).unwrap();
        id
    }

    #[gpui_kit::test]
    async fn a_pop3_inbox_shows_downloaded_mail_and_check_for_mail_and_retry_ask_for_a_poll(
        cx: &mut TestAppContext,
    ) {
        let demo = Demo::open_on(cx, |store| {
            let id = seed_pop3(store);
            let listed = engine::Listed {
                number: 1,
                uidl: "first".into(),
                size: 60,
            };
            let raw = b"From: bob@example.net\r\nSubject: Over POP3\r\n\r\nHello.\r\n";
            store.save_download(id, &listed, raw).unwrap();
        })
        .await;
        let rows = demo.run(cx, &|inbox, window, cx| {
            inbox.select(role_place(inbox, MailboxRole::Inbox), window, cx);
        });
        let mailbox = demo.mailbox(cx, MailboxRole::Inbox);
        let subjects = cx.update(|cx| {
            let store = demo.mail.read(cx).store();
            let messages = store.uids(mailbox).unwrap().into_iter();
            messages
                .map(|uid| store.message_at(mailbox, uid).unwrap().unwrap().envelope.subject)
                .collect::<Vec<_>>()
        });
        assert_eq!((rows, subjects), (1, vec![Some("Over POP3".to_owned())]));
        let (account, server) = demo.sync_with_a_silent_server(cx);
        demo.press(cx, keys::CHECK_MAIL);
        let by_key = demo.mail.update(cx, |mail, _| mail.asked(account));
        let retried = demo.mail.update(cx, |mail, cx| {
            mail.retry_sync(account, cx);
            mail.asked(account)
        });
        drop(server);
        assert_eq!([by_key, retried], [[Wake::Everything], [Wake::Everything]]);
    }

    #[gpui_kit::test]
    async fn opening_a_folder_syncs_it_and_opening_the_inbox_does_not(cx: &mut TestAppContext) {
        let demo = Demo::open(cx, 1).await;
        let (account, server) = demo.sync_with_a_silent_server(cx);
        let mut open = |role| {
            demo.run(cx, &move |inbox, window, cx| {
                inbox.select(role_place(inbox, role), window, cx);
            });
            demo.mail.update(cx, |mail, _| mail.asked(account))
        };
        let asked = [MailboxRole::Sent, MailboxRole::Inbox, MailboxRole::Junk].map(&mut open);
        drop(server);
        assert_eq!(
            asked,
            [
                vec![Wake::Mailbox("Sent".into())],
                Vec::new(),
                vec![Wake::Mailbox("Junk".into())]
            ]
        );
    }

    fn role_place(inbox: &Inbox, role: MailboxRole) -> Place {
        let mailbox = inbox.mailboxes.iter().find(|mailbox| mailbox.role == Some(role));
        Place::Mailbox(mailbox.expect("the demo has every role").id)
    }

    #[gpui_kit::test]
    async fn an_empty_folder_gives_way_to_loading_rows_only_while_sync_fetches_it(cx: &mut TestAppContext) {
        let demo = Demo::open(cx, 0).await;
        demo.run(cx, &|inbox, window, cx| {
            let drafts = role_place(inbox, MailboxRole::Drafts);
            inbox.select(drafts, window, cx);
        });
        let shown = |cx: &mut TestAppContext, event| {
            let loading = loading_after(&demo, cx, event);
            cx.update_window(demo.window, |_, window, _| {
                (
                    loading,
                    window.try_find_by_label("Nothing half-written.").is_some(),
                )
            })
            .unwrap()
        };
        let another = shown(cx, fetched("INBOX", 1, 5));
        let drafts = shown(cx, fetched("Drafts", 1, 5));
        let done = shown(cx, SyncEvent::Watching);
        assert_eq!(
            [another, drafts, done],
            [(false, true), (true, false), (false, true)]
        );
    }

    /// Whether the list shows loading rows once the demo account's sync reports `event`.
    fn loading_after(demo: &Demo, cx: &mut TestAppContext, event: SyncEvent) -> bool {
        demo.mail.update(cx, |mail, cx| {
            let account = mail.accounts()[0].account.id;
            mail.report_sync(account, event, cx);
        });
        cx.run_until_parked();
        cx.update_window(demo.window, |_, window, _| {
            window.try_find(("loading-row", 0usize)).is_some()
        })
        .unwrap()
    }

    fn listed_state(message_count: u32) -> SyncState {
        SyncState {
            uid_validity: UidValidity::new(1).unwrap(),
            uid_next: Uid::new(message_count + 1).unwrap(),
            message_count,
            highest_modseq: None,
        }
    }

    #[gpui_kit::test]
    async fn a_mailbox_with_mail_still_to_fetch_shows_loading_rows_whatever_sync_fetches_first(
        cx: &mut TestAppContext,
    ) {
        let full = listed_state(10_000);
        let cases = [
            ("Never fetched", None, None, true),
            ("With history left", Some(full), Some(full.uid_next), true),
            ("Empty", Some(listed_state(0)), None, false),
        ];
        let demo = Demo::open(cx, 0).await;
        for (name, sync, history_below, loads) in cases {
            let mailbox = demo.mail.update(cx, |mail, cx| {
                let account = mail.accounts()[0].account.id;
                let mailbox = engine::Mailbox {
                    name: name.into(),
                    delimiter: Some('/'),
                    role: None,
                    spare_role: None,
                    sync,
                };
                let store = mail.store_mut();
                let id = store.save_mailbox(account, &mailbox).unwrap();
                engine::LocalStore::set_history_below(store, id, history_below).unwrap();
                mail.reload(cx);
                id
            });
            cx.run_until_parked();
            demo.run(cx, &|inbox, window, cx| {
                inbox.select(Place::Mailbox(mailbox), window, cx);
            });
            let during = loading_after(&demo, cx, fetched("INBOX", 1, 5));
            let after = loading_after(&demo, cx, SyncEvent::Watching);
            assert_eq!((during, after), (loads, false), "{name}");
        }
    }

    /// Has the server hold `count` messages of the demo account's `mailbox`, the older ones still to
    /// fetch, or none left.
    fn leave_history(demo: &Demo, cx: &mut TestAppContext, mailbox: &str, count: Option<u32>) {
        demo.mail.update(cx, |mail, cx| {
            let account = mail.accounts()[0].account.id;
            let store = mail.store_mut();
            let mut mailboxes = store.mailboxes(account).unwrap().into_iter();
            let (id, mut stored) = mailboxes.find(|(_, stored)| stored.name == mailbox).unwrap();
            if let (Some(sync), Some(count)) = (&mut stored.sync, count) {
                sync.message_count = count;
            }
            store.save_mailbox(account, &stored).unwrap();
            let below = Uid::new(1).filter(|_| count.is_some());
            engine::LocalStore::set_history_below(store, id, below).unwrap();
            mail.reload(cx);
        });
        cx.run_until_parked();
    }

    fn fetched(mailbox: &str, done: usize, total: usize) -> SyncEvent {
        SyncEvent::Progress {
            mailbox: mailbox.into(),
            done,
            total,
        }
    }

    /// Reports `event` for the demo account, then answers with the label of the element `id`.
    fn label_after(
        demo: &Demo,
        cx: &mut TestAppContext,
        event: SyncEvent,
        id: &'static str,
    ) -> Option<String> {
        demo.mail.update(cx, |mail, cx| {
            let account = mail.accounts()[0].account.id;
            mail.report_sync(account, event, cx);
        });
        cx.run_until_parked();
        label_of(demo, cx, id)
    }

    fn label_of(demo: &Demo, cx: &mut TestAppContext, id: &'static str) -> Option<String> {
        cx.update_window(demo.window, |_, window, _| {
            window.try_find(id)?.label().map(str::to_owned)
        })
        .unwrap()
    }

    fn connection_lost() -> SyncEvent {
        SyncEvent::Retrying {
            after: Duration::from_secs(60),
            error: engine::Error::Network("down".into()),
        }
    }

    #[gpui_kit::test]
    async fn the_folder_shown_keeps_its_count_while_another_is_fetched(cx: &mut TestAppContext) {
        let demo = Demo::open(cx, 20).await;
        leave_history(&demo, cx, "INBOX", Some(5040));
        leave_history(&demo, cx, "Archive", Some(900));
        let skipped = SyncEvent::Failed {
            mailbox: "Archive".into(),
            error: engine::Error::Protocol("nonsense".into()),
        };
        let events = [
            fetched("INBOX", 2000, 5040),
            fetched("Archive", 200, 900),
            skipped,
            fetched("INBOX", 1, 1),
            fetched("Archive", 400, 900),
            SyncEvent::Watching,
        ];
        let shown = events.map(|event| {
            let line = label_after(&demo, cx, event, "fetch-line");
            let fetch = cx.update(|cx| demo.inbox.read(cx).first_fetch(cx));
            (line, fetch.map(|(_, bar)| bar))
        });
        let read = "2,000 of 5,040, you can start reading";
        let waits = "2,000 of 5,040, getting Archive first";
        assert_eq!(
            shown,
            [read, waits, waits, read, waits, read]
                .map(|line| (Some(line.to_owned()), Some(FetchBar::At(39.6))))
        );
    }

    #[gpui_kit::test]
    async fn the_sidebar_says_a_first_sync_goes_on_in_every_folder_until_its_history_is_here(
        cx: &mut TestAppContext,
    ) {
        const LINE: &str = "sync-line/demo1@example.org";
        let demo = Demo::open(cx, 20).await;
        leave_history(&demo, cx, "INBOX", Some(5040));
        leave_history(&demo, cx, "Archive", Some(900));
        set_status(&demo, cx, Status::Syncing);
        let connecting = label_of(&demo, cx, LINE);
        let first = label_after(&demo, cx, fetched("Archive", 200, 900), LINE);
        let folders = [MailboxRole::Sent, MailboxRole::Archive, MailboxRole::Inbox].map(|role| {
            demo.run(cx, &move |inbox, window, cx| {
                inbox.select(role_place(inbox, role), window, cx);
            });
            label_of(&demo, cx, LINE)
        });
        let new_mail = label_after(&demo, cx, fetched("INBOX", 1, 1), LINE);
        let paused = label_after(&demo, cx, SyncEvent::Watching, LINE);
        for mailbox in ["INBOX", "Archive"] {
            leave_history(&demo, cx, mailbox, None);
        }
        let here = label_after(&demo, cx, SyncEvent::Watching, LINE);
        let said = |line: &str| Some(line.to_owned());
        let inbox = said("Fetching Inbox · 25 of 5,040");
        let archive = said("Fetching Archive · 200 of 900");
        assert_eq!(
            [connecting, first, new_mail, paused, here],
            [
                inbox.clone(),
                archive.clone(),
                inbox,
                said("Inbox · 25 of 5,040"),
                None
            ]
        );
        assert_eq!(folders, [archive.clone(), archive.clone(), archive]);
    }

    #[gpui_kit::test]
    async fn the_sidebar_says_the_folders_of_a_new_account_are_looked_for(cx: &mut TestAppContext) {
        let demo = Demo::open_on(cx, |store| {
            crate::demo::seed(store, 1).unwrap();
            let added = crate::demo::seed(store, 0).unwrap();
            for (id, _) in store.mailboxes(added).unwrap() {
                store.remove_mailbox(id).unwrap();
            }
        })
        .await;
        demo.mail.update(cx, |mail, cx| {
            let added = mail.accounts()[1].account.id;
            mail.set_status(added, Status::Syncing);
            mail.reload(cx);
        });
        cx.run_until_parked();
        assert_eq!(
            label_of(&demo, cx, "sync-line/demo2@example.org"),
            Some("Looking for your folders…".to_owned())
        );
    }

    #[gpui_kit::test]
    async fn a_first_sync_that_stops_says_so_instead_of_its_count(cx: &mut TestAppContext) {
        let demo = Demo::open(cx, 20).await;
        let shown = |cx: &mut TestAppContext| {
            ["sync-line/demo1@example.org", "sync-strip", "fetch-line"].map(|id| label_of(&demo, cx, id))
        };
        leave_history(&demo, cx, "INBOX", Some(5040));
        label_after(&demo, cx, fetched("INBOX", 2000, 5040), "fetch-line").expect("a count");
        label_after(&demo, cx, connection_lost(), "fetch-line");
        let offline = shown(cx);
        set_status(&demo, cx, Status::LoginRefused);
        let refused = shown(cx);
        set_status(
            &demo,
            cx,
            Status::Stopped(engine::Error::Store("disk full".into()).into()),
        );
        let stopped = shown(cx);
        leave_history(&demo, cx, "INBOX", None);
        let all_here = shown(cx);
        let said = |line: &str, strip: &str| [Some(line.to_owned()), Some(strip.to_owned()), None];
        assert_eq!(
            [offline, refused, stopped, all_here],
            [
                said("Can't reach the server", "Offline. Your changes are kept."),
                said("Password refused", "The server refused the password"),
                said("Sync stopped", "Sync stopped: store: disk full"),
                [None, Some("Sync stopped: store: disk full".to_owned()), None],
            ]
        );
    }

    #[gpui_kit::test]
    async fn an_offline_account_has_a_strip_under_the_list_header_whose_retry_says_so(
        cx: &mut TestAppContext,
    ) {
        cx.executor().allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::init(cx);
        });
        let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let directory = tempfile::tempdir().unwrap();
        let profile = crate::Profile::scratch(directory.path());
        let mut store = mail_store::Store::open(&profile.database, &profile.key).unwrap();
        let id = crate::demo::seed(&mut store, 3).unwrap();
        let mut account = store
            .accounts()
            .unwrap()
            .into_iter()
            .find(|a| a.id == id)
            .unwrap();
        account.host = "127.0.0.1".into();
        account.port = silent.local_addr().unwrap().port();
        store.save_account(&account).unwrap();
        drop(store);
        profile
            .passwords
            .set(&account.host, &account.username, "secret")
            .unwrap();
        let mail = cx.update(|cx| Mail::open(profile, cx)).unwrap();
        let shared = mail.clone();
        let opening = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| Inbox::new(shared, window, cx))
            })
        });
        let (window, _) = opening.await.expect("open the inbox window");
        let offline = SyncEvent::Retrying {
            after: Duration::from_secs(60),
            error: Error::Network("connection refused".into()),
        };
        mail.update(cx, |mail, cx| mail.report_sync(id, offline, cx));
        cx.run_until_parked();
        let (strip, header) = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                (window.try_find("sync-strip"), window.find("list-header").bounds())
            })
            .unwrap();
        let strip = strip.expect("a strip under the list header");
        cx.update_window(window, |_, window, cx| window.click("retry-sync", cx))
            .unwrap();
        cx.run_until_parked();
        let (status, after) = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                let status = mail.read(cx).accounts()[0].status.clone();
                (status, window.find("retry-sync").label().map(str::to_owned))
            })
            .unwrap();
        drop(silent);
        assert_eq!(strip.label(), Some("Offline. Your changes are kept."));
        assert!(
            strip.bounds().top() >= header.bottom(),
            "{strip:?} under {header:?}"
        );
        assert_eq!(
            (status, after.as_deref()),
            (Status::Syncing, Some("Trying…")),
            "Retry wakes the sync and says so"
        );
    }

    #[gpui_kit::test]
    async fn a_retry_a_busy_server_puts_off_brings_the_strip_and_its_button_back(cx: &mut TestAppContext) {
        use engine::testing::FakeSession;
        let demo = Demo::open(cx, 3).await;
        let (account, silent) = demo.sync_with_a_silent_server(cx);
        let (wake, wakes) = async_channel::unbounded();
        let mail = demo.mail.clone();
        let _watcher = cx.spawn(async move |mut cx| {
            let directory = tempfile::tempdir().unwrap();
            let profile = crate::Profile::scratch(directory.path());
            let mut store = Store::open(&profile.database, &profile.key).unwrap();
            let busy = Error::Busy {
                reason: "NO [UNAVAILABLE] try later".into(),
                wait: None,
            };
            engine::watch_inbox(
                || std::future::ready(Err::<FakeSession, _>(busy.clone())),
                |_| std::future::pending::<()>(),
                || async { wakes.recv().await.unwrap() },
                &mut engine::Pacing::default(),
                &mut store,
                account,
                |event| mail.update(&mut cx, |mail, cx| mail.report_sync(account, event, cx)),
            )
            .await
        });
        cx.run_until_parked();
        click(&demo, cx, "retry-sync");
        let trying = strip_and_button(demo.window, cx, "retry-sync");
        for asked in demo.mail.update(cx, |mail, _| mail.asked(account)) {
            wake.try_send(asked).unwrap();
        }
        cx.run_until_parked();
        let put_off = strip_and_button(demo.window, cx, "retry-sync");
        drop(silent);
        let strip = |button| Some(labels("Offline. Your changes are kept.", button));
        assert_eq!([trying, put_off], [strip("Trying…"), strip("Retry")]);
    }

    #[gpui_kit::test]
    async fn a_folder_whose_first_fetch_was_cut_off_is_not_called_empty(cx: &mut TestAppContext) {
        let demo = Demo::open_on(cx, |store| {
            let account = crate::demo::seed(store, 0).unwrap();
            let (id, inbox) = inbox_of(store, account);
            store.remove_mailbox(id).unwrap();
            store
                .save_mailbox(account, &engine::Mailbox { sync: None, ..inbox })
                .unwrap();
        })
        .await;
        let full = listed_state(10_000);
        for (sync, below, headline) in [
            (None, None, "Not fetched yet."),
            (Some(full), Some(full.uid_next), "Not fetched yet."),
            (Some(full), None, "No mail waiting."),
        ] {
            demo.mail.update(cx, |mail, cx| {
                let account = mail.accounts()[0].account.id;
                let store = mail.store_mut();
                let (_, inbox) = inbox_of(store, account);
                let id = store
                    .save_mailbox(account, &engine::Mailbox { sync, ..inbox })
                    .unwrap();
                engine::LocalStore::set_history_below(store, id, below).unwrap();
                mail.reload(cx);
            });
            let offline = label_after(&demo, cx, connection_lost(), "quiet");
            set_status(&demo, cx, Status::LoginRefused);
            let refused = label_of(&demo, cx, "quiet");
            let said = Some(headline.to_owned());
            assert_eq!((offline, refused), (said.clone(), said), "{sync:?}, {below:?}");
            let tabs = cx
                .update_window(demo.window, |_, window, _| {
                    window.try_find("category-primary").is_some()
                })
                .unwrap();
            assert!(tabs, "{sync:?}, {below:?}: the Inbox keeps its tabs");
        }
    }

    fn inbox_of(store: &mail_store::Store, account: AccountId) -> (MailboxId, engine::Mailbox) {
        let mut mailboxes = store.mailboxes(account).unwrap().into_iter();
        mailboxes
            .find(|(_, mailbox)| mailbox.role == Some(MailboxRole::Inbox))
            .unwrap()
    }

    fn set_status(demo: &Demo, cx: &mut TestAppContext, status: Status) {
        demo.mail.update(cx, |mail, cx| {
            let account = mail.accounts()[0].account.id;
            mail.set_status(account, status);
            mail.reload(cx);
        });
        cx.run_until_parked();
    }

    /// The labels of the strip and of its button `button`, if the strip shows.
    fn strip_and_button(
        window: gpui_kit::AnyWindowHandle,
        cx: &mut TestAppContext,
        button: &'static str,
    ) -> Option<(String, String)> {
        cx.update_window(window, |_, window, _| {
            let strip = window.try_find("sync-strip")?;
            let label = |found: gpui_kit::test::ElementSnapshot| found.label().map(str::to_owned);
            Some((label(strip)?, label(window.try_find(button)?)?))
        })
        .unwrap()
    }

    fn labels(strip: &str, button: &str) -> (String, String) {
        (strip.to_owned(), button.to_owned())
    }

    #[gpui_kit::test]
    async fn the_strip_of_an_account_in_trouble_names_it_and_its_button_leads_out(cx: &mut TestAppContext) {
        let demo = Demo::open(cx, 3).await;
        let no_password = labels("No password saved, so nothing syncs.", "Edit account");
        let cases = [
            (
                Status::LoginRefused,
                "update-password",
                "The server refused the password",
                "Update the password",
            ),
            (
                Status::NoPassword,
                "edit-account",
                no_password.0.as_str(),
                "Edit account",
            ),
        ];
        for (status, button, strip, page) in cases {
            set_status(&demo, cx, status);
            let shown = label_of(&demo, cx, "sync-strip");
            click(&demo, cx, button);
            assert_eq!(
                [shown.as_deref(), label_of(&demo, cx, "page-title").as_deref()],
                [Some(strip), Some(page)]
            );
            demo.run(cx, &|inbox, window, cx| inbox.close_settings(window, cx));
        }
        set_status(
            &demo,
            cx,
            Status::Stopped(engine::Error::Store("disk full".into()).into()),
        );
        let stopped = strip_and_button(demo.window, cx, "retry-sync");
        click(&demo, cx, "retry-sync");
        // There is no password to start again with, which Retry finds out.
        let retried = strip_and_button(demo.window, cx, "edit-account");
        assert_eq!(
            (stopped, retried),
            (
                Some(labels("Sync stopped: store: disk full", "Retry")),
                Some(no_password)
            )
        );
    }

    #[gpui_kit::test]
    async fn the_strip_of_a_stopped_or_passwordless_account_leaves_once_it_syncs(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::init(cx);
        });
        let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let directory = tempfile::tempdir().unwrap();
        let profile = crate::Profile::scratch(directory.path());
        let mut store = mail_store::Store::open(&profile.database, &profile.key).unwrap();
        let id = crate::demo::seed(&mut store, 3).unwrap();
        let mut account = store
            .accounts()
            .unwrap()
            .into_iter()
            .find(|a| a.id == id)
            .unwrap();
        account.host = "127.0.0.1".into();
        account.port = silent.local_addr().unwrap().port();
        store.save_account(&account).unwrap();
        drop(store);
        profile
            .passwords
            .set(&account.host, &account.username, "secret")
            .unwrap();
        let mail = cx.update(|cx| Mail::open(profile, cx)).unwrap();
        let shared = mail.clone();
        let opening = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| Inbox::new(shared, window, cx))
            })
        });
        let (window, _) = opening.await.expect("open the inbox window");
        let report = |cx: &mut TestAppContext, status| {
            mail.update(cx, |mail, cx| {
                mail.set_status(id, status);
                mail.reload(cx);
            });
            cx.run_until_parked();
        };
        let synced = |cx: &mut TestAppContext| {
            mail.update(cx, |mail, cx| mail.report_sync(id, SyncEvent::Watching, cx));
            cx.run_until_parked();
            cx.update_window(window, |_, window, cx| {
                window.render_frame(cx);
                window.try_find("sync-strip").is_none()
            })
            .unwrap()
        };
        report(cx, Status::NoPassword);
        let passwordless = strip_and_button(window, cx, "edit-account").is_some();
        let after_password = synced(cx);
        report(
            cx,
            Status::Stopped(engine::Error::Store("disk full".into()).into()),
        );
        cx.update_window(window, |_, window, cx| window.click("retry-sync", cx))
            .unwrap();
        cx.run_until_parked();
        let trying = strip_and_button(window, cx, "retry-sync");
        let after_retry = synced(cx);
        drop(silent);
        assert_eq!(
            (passwordless, after_password, trying, after_retry),
            (
                true,
                true,
                Some(labels("Sync stopped: store: disk full", "Trying\u{2026}")),
                true
            )
        );
    }

    fn select_first(inbox: &mut Inbox, window: &mut Window, cx: &mut Context<Inbox>) {
        inbox.list.update(cx, |list, cx| {
            list.set_selected_index(Some(IndexPath::new(0)), window, cx);
        });
    }

    #[gpui_kit::test]
    async fn a_minimised_window_lets_go_of_its_rows_and_page_and_has_the_page_back_unscrolled(
        cx: &mut TestAppContext,
    ) {
        let demo = Demo::open(cx, 200).await;
        demo.run(cx, &|inbox, window, cx| {
            select_first(inbox, window, cx);
            inbox.show_selected(cx);
        });
        // By the end the message is marked read, the mail at rest and only the tiles in view are left.
        for _ in 0..4 {
            settle_html(cx, demo.window);
            cx.executor().advance_clock(memory::QUIET);
        }
        settle_html(cx, demo.window);
        demo.run(cx, &|inbox, _, cx| {
            for row in [60, 120] {
                assert!(inbox.message_at_row(row, cx).is_some());
            }
        });
        let held = |cx: &mut TestAppContext| {
            cx.update(|cx| {
                let inbox = demo.inbox.read(cx);
                let (visible, tiles) = inbox.reader.read(cx).tiles_held().expect("a page");
                (inbox.list.read(cx).delegate().pages_held(), visible, tiles)
            })
        };
        let second = Duration::from_secs(1);
        cx.simulate_window_visibility_change(demo.window, WindowVisibility::Hidden);
        cx.executor().advance_clock(memory::MINIMISED - second);
        cx.run_until_parked();
        let (pages, visible, tiles) = held(cx);
        let in_view: Vec<u32> = visible.clone().collect();
        assert!(!in_view.is_empty());
        assert_eq!((pages, tiles), (vec![0, 1, 2], in_view), "before its time");

        cx.executor().advance_clock(second);
        cx.run_until_parked();
        // Tests draw a hidden window too, which reads the rows in view again.
        assert_eq!(held(cx), (vec![0], visible.clone(), Vec::new()), "minimised");

        cx.simulate_window_visibility_change(demo.window, WindowVisibility::Visible);
        settle_html(cx, demo.window);
        let (_, shown, tiles) = held(cx);
        assert_eq!(shown, visible);
        assert!(visible.into_iter().all(|tile| tiles.contains(&tile)), "{tiles:?}");
    }

    #[gpui_kit::test]
    async fn mail_actions_and_the_search_change_nothing_while_settings_is_open(cx: &mut TestAppContext) {
        let demo = Demo::open(cx, 3).await;
        demo.run(cx, &select_first);
        demo.run(cx, &|inbox, window, cx| inbox.show_settings(window, cx));
        let before = mail_state(&demo, cx);
        for key in ["e", "#", "c", "s", "u", "x", "r", "f"] {
            demo.press(cx, key);
        }
        let actions: [Box<dyn gpui_kit::Action>; 6] = [
            Box::new(Archive),
            Box::new(Delete),
            Box::new(NewMessage),
            Box::new(ToggleFlag),
            Box::new(ToggleRead),
            Box::new(Reply),
        ];
        for action in actions {
            cx.update_window(demo.window, |_, window, cx| window.dispatch_action(action, cx))
                .unwrap();
            cx.run_until_parked();
        }
        let open = |cx: &mut TestAppContext| cx.update(|cx| demo.inbox.read(cx).settings.is_some());
        assert_eq!((mail_state(&demo, cx), open(cx)), (before.clone(), true));
        demo.run(cx, &|inbox, window, cx| {
            inbox.search.update(cx, |search, cx| search.focus(window, cx));
        });
        demo.press(cx, "enter");
        let list_focused = cx
            .update_window(demo.window, |_, window, cx| {
                let list = demo.inbox.read(cx).list.read(cx);
                list.focus_handle(cx).is_focused(window)
            })
            .unwrap();
        assert_eq!(
            (list_focused, mail_state(&demo, cx), open(cx)),
            (false, before, true),
            "Return in the search"
        );
        demo.press(cx, "escape");
        assert!(!open(cx), "Escape closes Settings");
    }

    #[gpui_kit::test]
    async fn a_snoozed_thread_leaves_the_inbox_for_snoozed_and_undo_brings_it_back(cx: &mut TestAppContext) {
        let demo = Demo::open(cx, 3).await;
        let listed = demo.run(cx, &select_first);
        let in_inbox = demo.run(cx, &|inbox, window, cx| {
            let targets = inbox
                .targets(window, cx)
                .into_iter()
                .map(|(row, account, _)| (account, row.mailbox, row.thread))
                .collect();
            let until = SystemTime::now() + Duration::from_secs(60 * 60);
            inbox.snooze_until(targets, None, until, false, window, cx);
        });
        let snoozed = demo.run(cx, &|inbox, window, cx| {
            inbox.show_local(Some(LocalView::Snoozed), window, cx);
        });
        let after_undo = demo.run(cx, &|inbox, window, cx| inbox.undo_last(&UndoLast, window, cx));
        assert_eq!((in_inbox, snoozed, after_undo), (listed - 1, 1, 0));
    }

    #[gpui_kit::test]
    async fn a_scheduled_message_is_listed_until_opened_to_edit_and_discarded_when_deleted(
        cx: &mut TestAppContext,
    ) {
        let demo = Demo::open(cx, 3).await;
        let edited = schedule_a_message(&demo, cx);
        let scheduled = demo.run(cx, &|inbox, window, cx| {
            inbox.show_local(Some(LocalView::Scheduled), window, cx);
            select_first(inbox, window, cx);
        });
        let after_edit = demo.run(cx, &|inbox, window, cx| inbox.edit_scheduled(window, cx));
        assert_eq!(
            (scheduled, after_edit, composed(&demo, cx).id),
            (1, 0, edited),
            "opened to edit"
        );
        let deleted = schedule_a_message(&demo, cx);
        let account = AccountId(1);
        let answer = demo
            .mail
            .update(cx, |mail, cx| mail.delete_scheduled(account, deleted, cx));
        let left = cx.update(|cx| {
            let store = demo.mail.read(cx).store();
            (
                store.scheduled_drafts().unwrap().len(),
                store.next_send_at(account).unwrap(),
                store.draft(deleted).unwrap().is_some(),
            )
        });
        assert_eq!((answer, left), (Ok(true), (0, None, false)), "deleted");
    }

    /// Leaves draft `id` waiting for the server, as a send round that couldn't reach it does.
    fn waiting_for_the_server(demo: &Demo, cx: &mut TestAppContext, id: u64) {
        demo.mail.update(cx, |mail, cx| {
            let account = mail.accounts()[0].account.id;
            let store = mail.store_mut();
            store
                .put_draft(&kept_draft(id, account, "Lunch on Friday"))
                .unwrap();
            store.hand_over(id, None).unwrap();
            store.take_drafts_due(account, SystemTime::now()).unwrap();
            store.leave_waiting(account).unwrap();
            cx.emit(MailEvent::Changed);
        });
        cx.run_until_parked();
    }

    /// The labels of what `ids` name, where they show.
    fn labels_of<const N: usize>(
        demo: &Demo,
        cx: &mut TestAppContext,
        ids: [ElementId; N],
    ) -> [Option<String>; N] {
        cx.update_window(demo.window, |_, window, _| {
            ids.map(|id| Some(window.try_find(id)?.label()?.to_owned()))
        })
        .unwrap()
    }

    #[gpui_kit::test]
    async fn mail_waiting_for_the_server_is_listed_in_scheduled_until_it_is_sent_edited_or_deleted(
        cx: &mut TestAppContext,
    ) {
        let demo = Demo::open(cx, 3).await;
        waiting_for_the_server(&demo, cx, 41);
        let sidebar_row = ElementId::NamedChild(std::sync::Arc::new("local/Scheduled".into()), "0-0".into());
        click(&demo, cx, sidebar_row);
        demo.run(cx, &select_first);
        let [row, departure] = labels_of(&demo, cx, [("scheduled", 41_u64).into(), "draft-note".into()]);
        demo.mail.update(cx, |mail, cx| {
            mail.store_mut().remove_draft(41).unwrap();
            cx.emit(MailEvent::Sent(41));
        });
        cx.run_until_parked();
        assert!(
            row.as_deref().is_some_and(|row| row.ends_with("When online")),
            "{row:?}"
        );
        assert_eq!(
            (departure.as_deref(), listed(&demo, cx)),
            (Some("Goes out once the server is reachable"), 0)
        );
        for id in [42, 43] {
            waiting_for_the_server(&demo, cx, id);
        }
        open_local(&demo, cx, LocalView::Scheduled);
        click(&demo, cx, "delete-scheduled");
        demo.press(cx, "enter");
        let kept = cx.update(|cx| {
            let store = demo.mail.read(cx).store();
            [42, 43].map(|id| store.draft(id).unwrap().is_some())
        });
        assert_eq!(kept, [false, true], "the first deleted");
        click(&demo, cx, "edit-scheduled");
        assert_eq!(
            (composed(&demo, cx).id, listed(&demo, cx)),
            (43, 0),
            "the other edited"
        );
    }

    #[gpui_kit::test]
    async fn mail_on_its_way_says_so_in_scheduled_and_stays(cx: &mut TestAppContext) {
        const ON_ITS_WAY: &str = "On its way, so it can no longer be edited or deleted";
        let demo = Demo::open(cx, 3).await;
        waiting_for_the_server(&demo, cx, 41);
        open_local(&demo, cx, LocalView::Scheduled);
        let take = |mail: &mut Mail| {
            let account = mail.accounts()[0].account.id;
            mail.store_mut()
                .take_drafts_due(account, SystemTime::now())
                .unwrap();
        };
        demo.mail.update(cx, |mail, _| take(mail));
        click(&demo, cx, "edit-scheduled");
        let notices = toasts(&demo, cx);
        let [departure, edit] = labels_of(&demo, cx, ["draft-note".into(), "edit-scheduled".into()]);
        let composing = cx.update(|cx| demo.inbox.read(cx).compose().is_some());
        assert_eq!(
            (notices, departure.as_deref(), edit, composing, listed(&demo, cx)),
            (1, Some(ON_ITS_WAY), None, false, 1),
            "edited just after the sender took it"
        );
        waiting_for_the_server(&demo, cx, 42);
        open_local(&demo, cx, LocalView::Scheduled);
        demo.mail.update(cx, |mail, cx| {
            take(mail);
            mail.receive(vec![mail_service::Report::Delivering], cx);
        });
        cx.run_until_parked();
        let [note, delete] = labels_of(&demo, cx, ["draft-note".into(), "delete-scheduled".into()]);
        assert_eq!(
            (note.as_deref(), delete),
            (Some(ON_ITS_WAY), None),
            "as soon as the sender takes it"
        );
    }

    #[gpui_kit::test]
    async fn the_scheduled_message_selected_stays_selected_when_one_above_it_goes(cx: &mut TestAppContext) {
        let demo = Demo::open(cx, 3).await;
        for id in 41..=43 {
            waiting_for_the_server(&demo, cx, id);
        }
        demo.run(cx, &|inbox, window, cx| {
            inbox.show_local(Some(LocalView::Scheduled), window, cx);
            inbox.list.update(cx, |list, cx| {
                list.set_selected_index(Some(IndexPath::new(1)), window, cx);
            });
        });
        demo.mail.update(cx, |mail, cx| {
            mail.store_mut().remove_draft(41).unwrap();
            cx.emit(MailEvent::Sent(41));
        });
        cx.run_until_parked();
        let selected = cx.update(|cx| demo.inbox.read(cx).selected_draft(cx).map(|(draft, _)| draft.id));
        assert_eq!(selected, Some(42));
    }

    /// Keeps a draft to Grace whose save on the server is the one message in Drafts.
    fn saved_draft(demo: &Demo, cx: &mut TestAppContext) -> engine::LocalDraft {
        let drafts = demo.mailbox(cx, MailboxRole::Drafts);
        demo.mail.update(cx, |mail, _| {
            let account = mail.accounts()[0].account.id;
            let store = mail.store_mut();
            let mailboxes = store.mailboxes(account).unwrap();
            let (_, mailbox) = mailboxes.into_iter().find(|(id, _)| *id == drafts).unwrap();
            let copy = engine::SavedDraft {
                uid_validity: mailbox.sync.unwrap().uid_validity,
                uid: Uid::new(1).unwrap(),
            };
            let draft = kept_draft(41, account, "Lunch on Friday");
            store.put_draft(&draft).unwrap();
            store.draft_saved(account, 0, draft.id, &[copy]).unwrap();
            let envelope = engine::Envelope {
                subject: Some(draft.subject.clone()),
                date: Some(SystemTime::now()),
                ..engine::Envelope::default()
            };
            let saved = crate::mail::tests::summary(1, envelope);
            let ids = store.add_messages(drafts, &[saved]).unwrap();
            let raw = b"From: demo1@example.org\r\nSubject: Lunch on Friday\r\n\r\nHere they are.\r\n";
            store.save_body(ids[0], raw).unwrap();
            draft
        })
    }

    /// Opens the first message in Drafts with Return: the draft then in the compose pane.
    fn open_from_drafts(demo: &Demo, cx: &mut TestAppContext) -> Option<u64> {
        let drafts = demo.mailbox(cx, MailboxRole::Drafts);
        demo.run(cx, &|inbox, window, cx| {
            inbox.select(Place::Mailbox(drafts), window, cx);
            select_first(inbox, window, cx);
            inbox.list.update(cx, |list, cx| list.focus(window, cx));
        });
        demo.press(cx, "enter");
        cx.update(|cx| {
            let compose = demo.inbox.read(cx).compose()?;
            Some(compose.read(cx).draft(cx).id)
        })
    }

    #[gpui_kit::test]
    async fn opening_the_draft_being_written_again_keeps_the_latest_typing(cx: &mut TestAppContext) {
        let demo = Demo::open(cx, 3).await;
        let draft = saved_draft(&demo, cx);
        open_from_drafts(&demo, cx);
        cx.update_window(demo.window, |_, window, cx| window.input("a@b.org", cx))
            .unwrap();
        demo.run(cx, &|inbox, window, cx| inbox.edit_draft(&EditDraft, window, cx));
        let (id, to) = cx.update(|cx| {
            let compose = demo.inbox.read(cx).compose().unwrap();
            let shown = compose.read(cx).draft(cx);
            (
                shown.id,
                shown.to.into_iter().map(|to| to.email).collect::<Vec<_>>(),
            )
        });
        let typed = vec!["grace@example.org".to_owned(), "a@b.org".to_owned()];
        assert_eq!((id, to), (draft.id, typed));
    }

    /// Keeps a draft to be encrypted, which no server has.
    fn encrypted_draft(demo: &Demo, cx: &mut TestAppContext, id: u64, subject: &str) -> engine::LocalDraft {
        let draft = demo.mail.update(cx, |mail, cx| {
            let account = mail.accounts()[0].account.id;
            let draft = engine::LocalDraft {
                encrypt: true,
                ..kept_draft(id, account, subject)
            };
            mail.keep_draft(&draft).unwrap();
            mail.save_draft_to_server(draft.clone(), cx);
            draft
        });
        cx.run_until_parked();
        draft
    }

    /// Shows Drafts with its first row selected and the list focused: how many rows it has.
    fn open_drafts(demo: &Demo, cx: &mut TestAppContext) -> usize {
        let drafts = demo.mailbox(cx, MailboxRole::Drafts);
        demo.run(cx, &|inbox, window, cx| {
            inbox.select(Place::Mailbox(drafts), window, cx);
            select_first(inbox, window, cx);
            inbox.list.update(cx, |list, cx| list.focus(window, cx));
        })
    }

    /// The drafts kept only here that Drafts lists, by row, and what its sidebar row counts.
    fn listed_kept_here(demo: &Demo, cx: &mut TestAppContext) -> (Vec<Option<u64>>, Count) {
        let drafts = demo.mailbox(cx, MailboxRole::Drafts);
        cx.update(|cx| {
            let inbox = demo.inbox.read(cx);
            let list = inbox.list.read(cx).delegate();
            let rows = (0..list.len()).map(|row| list.draft(row).map(|(draft, _)| draft.id));
            (rows.collect(), inbox.count_in(Place::Mailbox(drafts)))
        })
    }

    #[gpui_kit::test]
    async fn drafts_lists_the_drafts_kept_only_here_by_date_and_says_so(cx: &mut TestAppContext) {
        let demo = Demo::open(cx, 3).await;
        let drafts = demo.mailbox(cx, MailboxRole::Drafts);
        demo.mail.update(cx, |mail, _| {
            let dated = |uid, date| {
                crate::mail::tests::summary(
                    uid,
                    engine::Envelope {
                        subject: Some(format!("Saved {uid}")),
                        date: Some(date),
                        ..engine::Envelope::default()
                    },
                )
            };
            let day = Duration::from_secs(24 * 60 * 60);
            let saved = [
                dated(1, SystemTime::now() - 2 * day),
                dated(2, SystemTime::now() + 2 * day),
            ];
            mail.store_mut().add_messages(drafts, &saved).unwrap();
        });
        encrypted_draft(&demo, cx, 41, "Lunch on Friday");
        open_drafts(&demo, cx);
        let listed = listed_kept_here(&demo, cx);
        let label = cx
            .update_window(demo.window, |_, window, cx| {
                window.render_frame(cx);
                window.find(("kept-here", 41_u64)).label().map(str::to_owned)
            })
            .unwrap()
            .unwrap();
        assert_eq!(listed, (vec![None, Some(41), None], Count::Total(3)));
        assert!(
            label.starts_with("On this computer, ") && label.contains("Lunch on Friday"),
            "{label}"
        );
    }

    #[gpui_kit::test]
    async fn an_encrypted_draft_is_in_drafts_once_compose_is_closed_and_again_when_its_send_fails(
        cx: &mut TestAppContext,
    ) {
        let demo = Demo::open(cx, 3).await;
        open_drafts(&demo, cx);
        demo.run(cx, &|inbox, window, cx| {
            let account = inbox.mail.read(cx).accounts()[0].account.id;
            let draft = engine::LocalDraft {
                encrypt: true,
                ..kept_draft(41, account, "Lunch on Friday")
            };
            inbox.open_compose(draft, window, cx);
        });
        type_in(&demo, cx, "a@b.org");
        click(&demo, cx, "compose-close");
        let closed = cx.update(|cx| demo.inbox.read(cx).compose().is_none());
        let here = (vec![Some(41)], Count::Total(1));
        assert_eq!((closed, listed_kept_here(&demo, cx)), (true, here.clone()));
        let draft = cx.update(|cx| demo.mail.read(cx).store().draft(41).unwrap().unwrap());
        demo.mail
            .update(cx, |mail, cx| mail.send(draft.clone(), cx))
            .unwrap();
        cx.run_until_parked();
        let sending = listed_kept_here(&demo, cx);
        demo.mail.update(cx, |mail, cx| {
            mail.store_mut().put_draft(&draft).unwrap();
            let failed = crate::reasons::tests::refused_by_the_server();
            mail.sent_or_not(draft.account, draft.id, failed, cx);
        });
        cx.run_until_parked();
        assert_eq!(
            (sending, listed_kept_here(&demo, cx)),
            ((vec![], Count::Total(0)), here),
            "while it is sent, and once that failed"
        );
    }

    #[gpui_kit::test]
    async fn an_encrypted_draft_resumes_from_drafts_and_deleted_in_compose_is_not_kept_again(
        cx: &mut TestAppContext,
    ) {
        let demo = Demo::open(cx, 3).await;
        let draft = encrypted_draft(&demo, cx, 41, "Lunch on Friday");
        let kept = (draft.id, draft.subject, draft.to, true);
        for key in ["shift-e", "enter"] {
            open_drafts(&demo, cx);
            demo.press(cx, key);
            let resumed = composed(&demo, cx);
            assert_eq!(
                (resumed.id, resumed.subject, resumed.to, resumed.encrypt),
                kept,
                "{key}"
            );
            if key == "shift-e" {
                click(&demo, cx, "compose-close");
            }
        }
        type_in(&demo, cx, "a@b.org");
        demo.run(cx, &|inbox, window, cx| inbox.delete(&Delete, window, cx));
        demo.press(cx, "enter");
        let left = cx.update(|cx| {
            let kept = demo.mail.read(cx).store().draft(41).unwrap();
            (kept, demo.inbox.read(cx).compose().is_some())
        });
        assert_eq!(left, (None, false), "deleted while it is written");
    }

    #[gpui_kit::test]
    async fn deleting_a_draft_kept_only_here_asks_first_and_leaves_nothing_to_undo(cx: &mut TestAppContext) {
        let demo = Demo::open(cx, 3).await;
        encrypted_draft(&demo, cx, 41, "Lunch on Friday");
        plain_draft(&demo, cx, 42, "Dinner on Saturday");
        demo.run(cx, &select_first);
        demo.run(cx, &|inbox, window, cx| inbox.archive(&Archive, window, cx));
        let mut after = Vec::new();
        for answer in ["escape", "enter", "enter"] {
            open_drafts(&demo, cx);
            demo.press(cx, "#");
            let asks = cx
                .update_window(demo.window, |_, window, cx| window.has_active_dialog(cx))
                .unwrap();
            demo.press(cx, answer);
            cx.executor().advance_clock(Duration::from_millis(500));
            cx.run_until_parked();
            let kept = cx.update(|cx| {
                let store = demo.mail.read(cx).store();
                let kept = [41, 42].map(|id| store.draft(id).unwrap());
                kept.into_iter().flatten().count()
            });
            let (rows, count) = listed_kept_here(&demo, cx);
            after.push((asks, rows.len(), count, kept));
        }
        assert_eq!(
            after,
            [
                (true, 2, Count::Total(2), 2),
                (true, 1, Count::Total(1), 1),
                (true, 0, Count::Total(0), 0)
            ]
        );
        undo(&demo, cx);
        assert_eq!(
            demo.held(cx, [MailboxRole::Archive]),
            [1],
            "undo leaves the archive before it alone"
        );
    }

    #[gpui_kit::test]
    async fn select_all_in_drafts_leaves_out_the_drafts_kept_only_here(cx: &mut TestAppContext) {
        let demo = Demo::open(cx, 3).await;
        saved_draft(&demo, cx);
        encrypted_draft(&demo, cx, 42, "Lunch on Friday");
        open_drafts(&demo, cx);
        demo.run(cx, &|inbox, window, cx| {
            inbox.check_all(&SelectAll, window, cx);
            inbox.delete(&Delete, window, cx);
        });
        assert_eq!(listed_kept_here(&demo, cx).0, [Some(42)]);
    }

    /// Keeps a draft not to be encrypted and queues its save, which no server takes here.
    fn plain_draft(demo: &Demo, cx: &mut TestAppContext, id: u64, subject: &str) -> engine::LocalDraft {
        let draft = demo.mail.update(cx, |mail, cx| {
            let account = mail.accounts()[0].account.id;
            let draft = kept_draft(id, account, subject);
            mail.keep_draft(&draft).unwrap();
            mail.save_draft_to_server(draft.clone(), cx);
            draft
        });
        cx.run_until_parked();
        draft
    }

    fn kept_note(demo: &Demo, cx: &mut TestAppContext) -> String {
        let [note] = labels_of(demo, cx, ["draft-note".into()]);
        note.unwrap_or_default()
    }

    #[gpui_kit::test]
    async fn a_plain_draft_is_listed_once_before_and_after_the_server_has_it(cx: &mut TestAppContext) {
        let demo = Demo::open(cx, 3).await;
        let draft = plain_draft(&demo, cx, 41, "Lunch on Friday");
        open_drafts(&demo, cx);
        let queued = listed_kept_here(&demo, cx);
        let note = kept_note(&demo, cx);
        let drafts = demo.mailbox(cx, MailboxRole::Drafts);
        demo.mail.update(cx, |mail, cx| {
            let account = draft.account;
            let store = mail.store_mut();
            let mailboxes = store.mailboxes(account).unwrap();
            let (_, mailbox) = mailboxes.into_iter().find(|(id, _)| *id == drafts).unwrap();
            let copy = engine::SavedDraft {
                uid_validity: mailbox.sync.unwrap().uid_validity,
                uid: Uid::new(1).unwrap(),
            };
            let save = store.next_action(account).unwrap().unwrap().id;
            store.draft_saved(account, save, draft.id, &[copy]).unwrap();
            let envelope = engine::Envelope {
                subject: Some(draft.subject.clone()),
                date: Some(SystemTime::now()),
                ..engine::Envelope::default()
            };
            let saved = crate::mail::tests::summary(1, envelope);
            store.add_messages(drafts, &[saved]).unwrap();
            cx.emit(MailEvent::Changed);
        });
        cx.run_until_parked();
        assert_eq!(
            (queued, note.as_str(), listed_kept_here(&demo, cx)),
            (
                (vec![Some(41)], Count::Total(1)),
                "Only on this computer: the server doesn't have this draft",
                (vec![None], Count::Total(1))
            )
        );
    }

    #[gpui_kit::test]
    async fn a_plain_draft_kept_here_opens_with_its_latest_text(cx: &mut TestAppContext) {
        let demo = Demo::open(cx, 3).await;
        let draft = plain_draft(&demo, cx, 41, "Lunch on Friday");
        demo.mail.update(cx, |mail, _| {
            let latest = engine::LocalDraft {
                text: "Make it one o'clock.".into(),
                ..draft.clone()
            };
            mail.keep_draft(&latest).unwrap();
        });
        open_drafts(&demo, cx);
        demo.press(cx, "enter");
        let opened = cx.update(|cx| {
            let compose = demo.inbox.read(cx).compose()?;
            let resumed = compose.read(cx).draft(cx);
            Some((resumed.id, resumed.text))
        });
        assert_eq!(opened, Some((41, "Make it one o'clock.".into())));
    }

    #[gpui_kit::test]
    async fn a_draft_opened_from_drafts_or_by_undo_send_keeps_its_image_as_it_is_written_on(
        cx: &mut TestAppContext,
    ) {
        let demo = Demo::open(cx, 3).await;
        let draft = demo.mail.update(cx, |mail, cx| {
            let draft = crate::mail::tests::with_an_image(kept_draft(
                41,
                mail.accounts()[0].account.id,
                "Lunch on Friday",
            ));
            mail.keep_draft(&draft).unwrap();
            mail.save_draft_to_server(draft.clone(), cx);
            draft
        });
        cx.run_until_parked();
        let written_on = |cx: &mut TestAppContext, typed: &str| {
            click(&demo, cx, "compose-body");
            type_in(&demo, cx, typed);
            cx.executor().advance_clock(Duration::from_secs(3));
            cx.run_until_parked();
            let kept = cx.update(|cx| demo.mail.read(cx).store().draft(41).unwrap().unwrap());
            (kept.text.as_str().contains(typed), kept.inline)
        };
        open_drafts(&demo, cx);
        demo.press(cx, "enter");
        assert_eq!(written_on(cx, "from Drafts"), (true, draft.inline.clone()));
        demo.press(cx, keys::SEND);
        assert!(cx.update(|cx| demo.inbox.read(cx).compose().is_none()), "sent");
        undo(&demo, cx);
        assert_eq!(written_on(cx, "by Undo"), (true, draft.inline));
    }

    #[gpui_kit::test]
    async fn a_draft_on_an_account_without_a_drafts_mailbox_is_found_and_opened(cx: &mut TestAppContext) {
        let demo = Demo::open(cx, 3).await;
        let drafts = demo.mailbox(cx, MailboxRole::Drafts);
        demo.mail.update(cx, |mail, cx| {
            mail.store_mut().remove_mailbox(drafts).unwrap();
            cx.emit(MailEvent::Changed);
        });
        cx.run_until_parked();
        plain_draft(&demo, cx, 41, "Lunch on Friday");
        let sidebar_row =
            ElementId::NamedChild(std::sync::Arc::new("local/Local drafts".into()), "0-0".into());
        click(&demo, cx, sidebar_row);
        demo.run(cx, &|inbox, window, cx| {
            select_first(inbox, window, cx);
            inbox.list.update(cx, |list, cx| list.focus(window, cx));
        });
        let listed = cx.update(|cx| {
            let inbox = demo.inbox.read(cx);
            (inbox.row_count(cx), inbox.local_drafts, inbox.list_status(cx))
        });
        demo.press(cx, "enter");
        let opened = cx.update(|cx| {
            let compose = demo.inbox.read(cx).compose()?;
            Some(compose.read(cx).draft(cx).id)
        });
        assert_eq!((listed, opened), ((1, 1, "1 draft".to_owned()), Some(41)));
    }

    fn in_an_hour() -> SystemTime {
        SystemTime::now() + Duration::from_secs(60 * 60)
    }

    #[gpui_kit::test]
    async fn opening_a_scheduled_messages_copy_in_drafts_takes_it_off_the_schedule(cx: &mut TestAppContext) {
        let demo = Demo::open(cx, 3).await;
        let draft = saved_draft(&demo, cx);
        demo.mail
            .update(cx, |mail, cx| mail.schedule(draft.clone(), in_an_hour(), cx))
            .unwrap();
        let editing = open_from_drafts(&demo, cx);
        let scheduled = cx.update(|cx| demo.mail.read(cx).store().scheduled_drafts().unwrap().len());
        assert_eq!((editing, scheduled), (Some(draft.id), 0));
    }

    #[gpui_kit::test]
    async fn a_scheduled_message_edited_from_drafts_and_sent_goes_out_once(cx: &mut TestAppContext) {
        let demo = Demo::open(cx, 3).await;
        let draft = saved_draft(&demo, cx);
        demo.mail
            .update(cx, |mail, cx| mail.schedule(draft.clone(), in_an_hour(), cx))
            .unwrap();
        open_from_drafts(&demo, cx);
        cx.update_window(demo.window, |_, window, cx| window.input("a@b.org", cx))
            .unwrap();
        cx.update_window(demo.window, |_, window, cx| {
            window.dispatch_action(Box::new(compose::Send), cx);
        })
        .unwrap();
        cx.run_until_parked();
        let queued: Vec<(u64, Vec<String>)> = cx.update(|cx| {
            let store = demo.mail.read(cx).store();
            let queued = store.drafts_to_send(draft.account).unwrap();
            queued
                .into_iter()
                .map(|draft| (draft.id, draft.to.into_iter().map(|to| to.email).collect()))
                .collect()
        });
        let edited = vec!["grace@example.org".to_owned(), "a@b.org".to_owned()];
        assert_eq!(queued, [(draft.id, edited)]);
    }

    #[gpui_kit::test]
    async fn a_message_on_its_way_opened_from_drafts_says_so_and_opens_no_draft(cx: &mut TestAppContext) {
        let demo = Demo::open(cx, 3).await;
        let draft = saved_draft(&demo, cx);
        demo.mail.update(cx, |mail, _| {
            let store = mail.store_mut();
            store.hand_over(draft.id, None).unwrap();
            store.take_drafts_due(draft.account, SystemTime::now()).unwrap();
        });
        let editing = open_from_drafts(&demo, cx);
        let notices = cx
            .update_window(demo.window, |_, window, cx| window.notifications(cx).len())
            .unwrap();
        let (going, written) = cx.update(|cx| {
            let store = demo.mail.read(cx).store();
            (
                store.drafts_to_send(draft.account).unwrap().len(),
                store.draft_for(draft.account, None).unwrap(),
            )
        });
        assert_eq!((editing, notices, going, written), (None, 1, 1, None));
    }

    #[gpui_kit::test]
    async fn opening_a_message_from_drafts_in_its_undo_window_ends_the_countdown(cx: &mut TestAppContext) {
        let demo = Demo::open(cx, 3).await;
        let draft = saved_draft(&demo, cx);
        let window_left = demo
            .mail
            .update(cx, |mail, cx| mail.send(draft.clone(), cx))
            .unwrap();
        demo.run(cx, &|inbox, window, cx| {
            let sent = Sent {
                draft: draft.id,
                window: window_left,
                scheduled: None,
            };
            inbox.on_sent(sent, window, cx);
        });
        let editing = open_from_drafts(&demo, cx);
        let (undo, counting) = cx.update(|cx| {
            let inbox = demo.inbox.read(cx);
            (inbox.last_undo.is_some(), inbox.send_window.is_some())
        });
        assert_eq!((editing, undo, counting), (Some(draft.id), false, false));
    }

    #[gpui_kit::test]
    async fn always_loading_from_a_sender_loads_their_next_message_too(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::init(cx);
        });
        let directory = tempfile::tempdir().unwrap();
        let profile = crate::Profile::scratch(directory.path());
        let mut store = mail_store::Store::open(&profile.database, &profile.key).unwrap();
        let account = crate::demo::seed(&mut store, 0).unwrap();
        let (inbox, _) = store
            .mailboxes(account)
            .unwrap()
            .into_iter()
            .find(|(_, mailbox)| mailbox.role == Some(MailboxRole::Inbox))
            .unwrap();
        let from_news = |uid: u32, subject: &str, minutes_ahead: u64| engine::MessageSummary {
            uid: Uid::new(uid).unwrap(),
            flags: Flags::default(),
            envelope: engine::Envelope {
                from: vec![engine::Address {
                    name: Some("News Desk".into()),
                    email: "News@Lists.Example".into(),
                }],
                subject: Some(subject.into()),
                date: Some(SystemTime::now() + Duration::from_secs(minutes_ahead * 60)),
                ..engine::Envelope::default()
            },
            modseq: None,
        };
        let ids = store
            .add_messages(
                inbox,
                &[
                    from_news(100, "Monday edition", 2),
                    from_news(101, "Sunday edition", 1),
                ],
            )
            .unwrap();
        for id in ids {
            store
                .set_body(id, b"Content-Type: text/plain\r\n\r\nNews.\r\n", "News.")
                .unwrap();
        }
        drop(store);
        let mail = cx.update(|cx| Mail::open(profile, cx)).unwrap();
        let shared = mail.clone();
        let opening = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| Inbox::new(shared, window, cx))
            })
        });
        let (window, view) = opening.await.expect("open the inbox window");
        let reader = cx.update(|cx| view.read(cx).reader().clone());
        let open = |cx: &mut TestAppContext, row: usize| {
            cx.update_window(window, |_, window, cx| {
                view.update(cx, |inbox, cx| {
                    inbox.list.update(cx, |list, cx| {
                        list.set_selected_index(Some(IndexPath::new(row)), window, cx);
                    });
                    inbox.show_selected(cx);
                });
            })
            .unwrap();
            cx.run_until_parked();
            cx.update(|cx| {
                let reader = reader.read(cx);
                (reader.shown().map(|(key, _)| key.uid.get()), reader.remote())
            })
        };
        let first = open(cx, 0);
        reader.update(cx, |reader, cx| reader.load_remote_content_from_sender(true, cx));
        cx.run_until_parked();
        let next = open(cx, 1);
        let saved = cx.update(|cx| {
            mail.read(cx)
                .store()
                .loads_remote_content("news@lists.example")
                .unwrap()
        });
        assert_eq!(
            (first, next, saved),
            (
                (Some(100), mail_render::Remote::Blocked),
                (Some(101), mail_render::Remote::Allowed),
                true
            )
        );
    }

    /// A window whose Inbox has a message with a picture from each of `senders`, and their keys.
    async fn pictures_from<const N: usize>(
        cx: &mut TestAppContext,
        senders: [&str; N],
    ) -> (Demo, [MailKey; N]) {
        let demo = Demo::open_on(cx, |store| {
            crate::demo::seed(store, 0).unwrap();
            for sender in senders {
                let raw = format!(
                    "From: {sender}\r\nTo: demo@example.org\r\nSubject: From {sender}\r\n\
                     Content-Type: text/html\r\n\r\n\
                     <p>Hello</p><img src=\"http://127.0.0.1:9/a.png\" width=\"40\" height=\"40\">\r\n"
                );
                crate::demo::deliver(store, raw.as_bytes()).unwrap();
            }
        })
        .await;
        let mailbox = demo.mailbox(cx, MailboxRole::Inbox);
        let keys = cx.update(|cx| {
            let mail = demo.mail.read(cx);
            let account = mail.accounts()[0].account.id;
            let uids = mail.store().uids(mailbox).unwrap();
            let delivered: [Uid; N] = *uids.last_chunk().unwrap();
            delivered.map(|uid| MailKey {
                account,
                mailbox,
                uid,
            })
        });
        (demo, keys)
    }

    /// Whether the message at `key` loads its pictures by itself when it is opened.
    fn loads_when_opened(demo: &Demo, cx: &mut TestAppContext, key: MailKey) -> bool {
        demo.run(cx, &move |inbox, window, cx| inbox.open_message(key, window, cx));
        loads_pictures(demo, cx, key)
    }

    fn loads_pictures(demo: &Demo, cx: &mut TestAppContext, key: MailKey) -> bool {
        cx.run_until_parked();
        cx.update(|cx| {
            let reader = demo.inbox.read(cx).reader().read(cx);
            assert_eq!(reader.key(), Some(key));
            reader.remote() == mail_render::Remote::Allowed
        })
    }

    fn always_load_pictures(demo: &Demo, cx: &mut TestAppContext, load: bool) {
        demo.mail
            .update(cx, |mail, cx| {
                mail.change_settings(|settings| settings.load_pictures = load, cx)
            })
            .unwrap();
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    async fn pictures_load_as_the_setting_says_in_the_open_message_too_and_from_senders_allowed_before(
        cx: &mut TestAppContext,
    ) {
        let (demo, keys) = pictures_from(cx, ["news@lists.example", "ada@example.org"]).await;
        demo.mail
            .update(cx, |mail, _| {
                mail.set_loads_remote_content("news@lists.example", true)
            })
            .unwrap();
        let opened = |cx: &mut TestAppContext| keys.map(|key| loads_when_opened(&demo, cx, key));
        let [_, open] = keys;
        assert_eq!(opened(cx), [true, false], "asking");
        for (always, loads) in [(true, [true, true]), (false, [true, false])] {
            always_load_pictures(&demo, cx, always);
            assert_eq!(
                loads_pictures(&demo, cx, open),
                always,
                "the message open when always is {always}"
            );
            assert_eq!(opened(cx), loads, "always is {always}");
        }
        click(&demo, cx, "pictures-setting");
        click(&demo, cx, "pictures-always");
        let area = cx.update(|cx| {
            let settings = demo.inbox.read(cx).settings();
            settings.map(|settings| settings.read(cx).area())
        });
        assert_eq!(
            (area, loads_pictures(&demo, cx, open)),
            (Some(Area::Inbox), true),
            "the bar over the message leads to the setting"
        );
    }

    #[gpui_kit::test]
    async fn the_bar_over_a_message_leads_past_the_photos_of_senders_to_pictures_in_mail(
        cx: &mut TestAppContext,
    ) {
        let (demo, [open]) = pictures_from(cx, ["ada@example.org"]).await;
        cx.simulate_window_resize(demo.window, theme::window_size());
        assert!(!loads_when_opened(&demo, cx, open));
        let in_view = |cx: &mut TestAppContext| {
            for _ in 0..2 {
                cx.update_window(demo.window, |_, window, cx| window.render_frame(cx))
                    .unwrap();
                cx.run_until_parked();
            }
            cx.update_window(demo.window, |_, window, _| {
                let view = window.find("settings-view/Inbox").bounds();
                let setting = window.find("pictures-always").bounds();
                setting.top() >= view.top() && setting.bottom() <= view.bottom()
            })
            .unwrap()
        };
        click(&demo, cx, "pictures-setting");
        assert!(in_view(cx), "from the message");
        demo.run(cx, &|inbox, window, cx| {
            inbox.show_settings_at(Area::Inbox, window, cx);
        });
        assert!(!in_view(cx), "the photos come first");
    }

    #[gpui_kit::test]
    async fn mail_to_a_key_replaced_in_homebase_opens_once_its_key_is_asked_for(cx: &mut TestAppContext) {
        use crate::fake_homebase::{FORGOT, FakeHomebase};

        let homebase = std::sync::Arc::new(FakeHomebase::new("demo1@example.org", "secret"));
        let raw = homebase.mail_to(2).unwrap();
        let demo = Demo::open_on(cx, |store| {
            crate::demo::seed(store, 0).unwrap();
            crate::demo::deliver(store, &raw).unwrap();
        })
        .await;
        cx.executor().allow_parking();
        let mailbox = demo.mailbox(cx, MailboxRole::Inbox);
        let open = |cx: &mut TestAppContext| {
            demo.run(cx, &|inbox, window, cx| {
                let mail = inbox.mail.read(cx);
                let key = MailKey {
                    account: mail.accounts()[0].account.id,
                    mailbox,
                    uid: *mail.store().uids(mailbox).unwrap().last().unwrap(),
                };
                inbox.open_message(key, window, cx);
            });
            cx.run_until_parked();
            cx.update_window(demo.window, |_, window, cx| {
                window.render_frame(cx);
                window.try_find("get-key").is_some()
            })
            .unwrap()
        };
        let elsewhere = open(cx);
        demo.mail.update(cx, |mail, cx| {
            mail.came_from_homebase(homebase, FORGOT).unwrap();
            mail.reload(cx);
        });
        demo.run(cx, &|inbox, _, cx| {
            inbox.reader.update(cx, |reader, cx| {
                reader.clear(Placeholder::Blank, cx);
            });
        });
        let offered = open(cx);
        cx.update_window(demo.window, |_, window, cx| window.click("get-key", cx))
            .unwrap();
        let mut opened = false;
        for _ in 0..1000 {
            cx.run_until_parked();
            opened = cx.update(|cx| {
                let (trust, _) = demo.inbox.read(cx).reader().read(cx).trust_and_remote_content();
                trust.is_some_and(|trust| trust.encrypted && trust.undecryptable.is_none())
            });
            if opened {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let still = cx
            .update_window(demo.window, |_, window, cx| {
                window.render_frame(cx);
                window.try_find("get-key").is_some()
            })
            .unwrap();
        assert_eq!((elsewhere, offered, opened, still), (false, true, true, false));
    }

    #[gpui_kit::test]
    async fn real_encrypted_mail_loads_nothing_remote_from_a_sender_that_always_loads(
        cx: &mut TestAppContext,
    ) {
        let (url, requests) = crate::reader::tests::missing_image_server();
        let demo = Demo::open_on(cx, |store| {
            crate::demo::seed(store, 0).unwrap();
            let control = format!(
                "From: ann@example.org\r\nSubject: Plans\r\nContent-Type: text/html\r\n\r\n\
                 <img src=\"{url}\" width=\"40\" height=\"40\">\r\n"
            );
            let [openpgp, smime] = crate::openpgp::tests::encrypted_with_picture(store, &url);
            for raw in [control.into_bytes(), openpgp, smime] {
                crate::demo::deliver(store, &raw).unwrap();
            }
        })
        .await;
        demo.mail
            .update(cx, |mail, _| {
                mail.set_loads_remote_content("ann@example.org", true)
            })
            .unwrap();
        always_load_pictures(&demo, cx, true);
        let mailbox = demo.mailbox(cx, MailboxRole::Inbox);
        let [control, openpgp, smime] = cx.update(|cx| {
            let mail = demo.mail.read(cx);
            let account = mail.accounts()[0].account.id;
            let uids = mail.store().uids(mailbox).unwrap();
            let delivered: [Uid; 3] = *uids.last_chunk().unwrap();
            delivered.map(|uid| MailKey {
                account,
                mailbox,
                uid,
            })
        });
        let seen = [openpgp, smime, control].map(|key| {
            demo.run(cx, &move |inbox, window, cx| inbox.open_message(key, window, cx));
            settle_html(cx, demo.window);
            cx.run_until_parked();
            cx.update(|cx| {
                let reader = demo.inbox.read(cx).reader().read(cx);
                assert_eq!(reader.key(), Some(key));
                let (trust, remote_content) = reader.trust_and_remote_content();
                let trust = trust.expect("the body was read");
                (
                    trust.encrypted,
                    trust.undecryptable.is_none(),
                    remote_content,
                    requests.load(std::sync::atomic::Ordering::SeqCst),
                )
            })
        });
        assert_eq!(
            seen,
            [
                (true, true, true, 0),
                (true, true, true, 0),
                (false, true, true, 1)
            ]
        );
    }

    /// A window over two demo accounts, with a message to an alias of the second newer than any
    /// other, which it returns, and the unified Inbox shown.
    async fn unified_inbox(
        cx: &mut TestAppContext,
    ) -> (
        tempfile::TempDir,
        gpui_kit::AnyWindowHandle,
        Entity<Inbox>,
        MessageId,
    ) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::init(cx);
        });
        let directory = tempfile::tempdir().unwrap();
        let profile = crate::Profile::scratch(directory.path());
        let mut store = mail_store::Store::open(&profile.database, &profile.key).unwrap();
        crate::demo::seed(&mut store, 3).unwrap();
        crate::demo::seed(&mut store, 0).unwrap();
        let mut second = store.accounts().unwrap().remove(1);
        second.identities.add(engine::Identity {
            name: None,
            email: "lunch@example.org".into(),
            reply_to: None,
            signature: String::new(),
        });
        store.save_account(&second).unwrap();
        let raw =
            "From: Grace <grace@example.org>\r\nTo: lunch@example.org\r\nSubject: Lunch?\r\n\r\nNoon?\r\n";
        let delivered = crate::demo::deliver(&mut store, raw.as_bytes()).unwrap().unwrap();
        drop(store);
        let mail = cx.update(|cx| Mail::open(profile, cx)).unwrap();
        let opening = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| Inbox::new(mail, window, cx))
            })
        });
        let (window, view) = opening.await.expect("open the inbox window");
        cx.update_window(window, |_, window, cx| {
            view.update(cx, |inbox, cx| {
                inbox.select(Place::Unified(MailboxRole::Inbox), window, cx);
            });
        })
        .unwrap();
        cx.run_until_parked();
        (directory, window, view, delivered)
    }

    #[gpui_kit::test]
    async fn the_unified_inbox_lists_every_inbox_newest_first_and_a_reply_comes_from_where_the_message_arrived(
        cx: &mut TestAppContext,
    ) {
        let (_directory, window, view, delivered) = unified_inbox(cx).await;
        let listed = cx.update(|cx| {
            let inbox = view.read(cx);
            let store = inbox.mail.read(cx).store();
            let inboxes: Vec<_> = inbox
                .mailboxes
                .iter()
                .filter(|mailbox| mailbox.role == Some(MailboxRole::Inbox))
                .map(|mailbox| store.threads(mailbox.id).unwrap().len())
                .collect();
            (inboxes, inbox.row_count(cx))
        });
        let newest = cx.update(|cx| view.update(cx, |inbox, cx| inbox.message_at_row(0, cx)));
        let (inboxes, rows) = listed;
        assert_eq!(
            (inboxes.len(), rows, newest),
            (2, inboxes.iter().sum(), Some(delivered))
        );
        cx.update_window(window, |_, window, cx| {
            view.update(cx, |inbox, cx| inbox.answer(Answer::Reply, window, cx));
        })
        .unwrap();
        cx.run_until_parked();
        let draft = cx.update(|cx| {
            let compose = view.read(cx).compose().expect("the compose pane is open");
            compose.read(cx).draft(cx)
        });
        assert_eq!(
            (draft.account, draft.from.email.as_str()),
            (AccountId(2), "lunch@example.org")
        );
    }

    #[gpui_kit::test]
    async fn a_reply_carries_the_images_its_quote_shows(cx: &mut TestAppContext) {
        assert_eq!(images_in_a_reply(cx, false).await, ["banner@lisbon"]);
    }

    #[gpui_kit::test]
    async fn a_plain_reply_carries_none_of_the_quoted_images(cx: &mut TestAppContext) {
        assert!(images_in_a_reply(cx, true).await.is_empty());
    }

    #[gpui_kit::test]
    async fn with_the_plain_text_setting_new_messages_replies_and_forwards_start_plain(
        cx: &mut TestAppContext,
    ) {
        let (_directory, window, view, _) = unified_inbox(cx).await;
        let mail = cx.update(|cx| view.read(cx).mail.clone());
        mail.update(cx, |mail, cx| {
            mail.change_settings(|settings| settings.compose_plain = true, cx)
        })
        .unwrap();
        let mut plain = Vec::new();
        for answer in [None, Some(Answer::Reply), Some(Answer::Forward)] {
            cx.update_window(window, |_, window, cx| {
                view.update(cx, |inbox, cx| match answer {
                    None => inbox.new_message(&NewMessage, window, cx),
                    Some(answer) => inbox.answer(answer, window, cx),
                });
            })
            .unwrap();
            cx.run_until_parked();
            plain.push(cx.update(|cx| {
                let compose = view.read(cx).compose().expect("the compose pane is open");
                compose.read(cx).draft(cx).plain
            }));
        }
        assert_eq!(plain, [true; 3]);
    }

    #[gpui_kit::test]
    async fn a_renamed_account_sends_under_its_new_name_and_is_listed_by_its_address(
        cx: &mut TestAppContext,
    ) {
        let (_directory, _window, view, _) = unified_inbox(cx).await;
        let mail = cx.update(|cx| view.read(cx).mail.clone());
        let mut rename = |name: &str| {
            mail.update(cx, |mail, cx| {
                mail.rename_account(AccountId(2), name, cx).unwrap();
                let state = &mail.accounts()[1];
                let kept = mail.store().identities(AccountId(2)).unwrap();
                (state.title(), state.label(), kept.default_identity().name)
            })
        };
        let address = || "demo2@example.org".to_owned();
        assert_eq!(
            rename("  Work  "),
            ("Work".to_owned(), address(), Some("Work".to_owned()))
        );
        assert_eq!(rename(" "), (address(), address(), None));
    }

    #[gpui_kit::test]
    async fn the_unified_inbox_goes_back_to_an_inbox_once_one_account_is_left(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let (_directory, _window, view, _) = unified_inbox(cx).await;
        let mail = cx.update(|cx| view.read(cx).mail.clone());
        let unified = cx.update(|cx| view.read(cx).current);
        mail.update(cx, |mail, cx| mail.remove_account(AccountId(2), cx))
            .await;
        cx.run_until_parked();
        let left = cx.update(|cx| {
            let inbox = view.read(cx);
            inbox
                .current_mailbox()
                .and_then(|current| inbox.account_of(current))
                .map(|mailbox| (mailbox.account, mailbox.role))
        });
        assert_eq!(
            (unified, left),
            (
                Some(Place::Unified(MailboxRole::Inbox)),
                Some((AccountId(1), Some(MailboxRole::Inbox)))
            )
        );
    }

    /// The unified Inbox over two demo accounts.
    async fn two_accounts(cx: &mut TestAppContext) -> Demo {
        let (directory, window, inbox, _) = unified_inbox(cx).await;
        let mail = cx.update(|cx| inbox.read(cx).mail.clone());
        Demo {
            _directory: directory,
            mail,
            window,
            inbox,
        }
    }

    /// The UIDs of each account's Inbox, all of them and the unread ones.
    fn inbox_uids(demo: &Demo, cx: &mut TestAppContext) -> Vec<[Vec<Uid>; 2]> {
        cx.update(|cx| {
            let store = demo.mail.read(cx).store();
            let mailboxes = &demo.inbox.read(cx).mailboxes;
            mailboxes
                .iter()
                .filter(|mailbox| mailbox.role == Some(MailboxRole::Inbox))
                .map(|inbox| {
                    [
                        store.uids(inbox.id).unwrap(),
                        store.unread_uids(inbox.id).unwrap(),
                    ]
                })
                .collect()
        })
    }

    fn toasts(demo: &Demo, cx: &mut TestAppContext) -> usize {
        cx.update_window(demo.window, |_, window, cx| window.notifications(cx).len())
            .unwrap()
    }

    pub(crate) fn undo(demo: &Demo, cx: &mut TestAppContext) {
        demo.run(cx, &|inbox, window, cx| inbox.undo_last(&UndoLast, window, cx));
    }

    #[gpui_kit::test]
    async fn a_gesture_on_mail_of_two_accounts_is_one_toast_and_one_undo_that_says_when_some_is_left(
        cx: &mut TestAppContext,
    ) {
        let demo = two_accounts(cx).await;
        let before = inbox_uids(&demo, cx);
        let toast_gone = |cx: &mut TestAppContext| {
            cx.executor().advance_clock(Duration::from_millis(500));
            cx.run_until_parked();
        };
        demo.run(cx, &|inbox, window, cx| {
            inbox.mark_all_read(&MarkAllRead, window, cx);
        });
        let uids = inbox_uids(&demo, cx);
        let unread: Vec<usize> = uids.iter().map(|[_, unread]| unread.len()).collect();
        assert_eq!((unread, toasts(&demo, cx)), (vec![0, 0], 1), "all marked read");
        undo(&demo, cx);
        assert_eq!(inbox_uids(&demo, cx), before, "marking read undone");
        toast_gone(cx);

        archive_everything(&demo, cx);
        let uids = inbox_uids(&demo, cx);
        let left: Vec<usize> = uids.iter().map(|[all, _]| all.len()).collect();
        assert_eq!((left, toasts(&demo, cx)), (vec![0, 0], 1), "all archived");
        undo(&demo, cx);
        assert_eq!(inbox_uids(&demo, cx), before, "the archive undone");
        toast_gone(cx);

        archive_everything(&demo, cx);
        let stuck = demo.inbox.update(cx, |inbox, _| {
            let Some(Undoable::Change(undos)) = &mut inbox.last_undo else {
                panic!("the archive can be undone");
            };
            undos[0].queued = 0;
            undos[0].reverse = engine::Reverse::Impossible;
            undos[0].account
        });
        undo(&demo, cx);
        toast_gone(cx);
        let restored: Vec<bool> = inbox_uids(&demo, cx)
            .iter()
            .zip(&before)
            .map(|(now, before)| now == before)
            .collect();
        assert_eq!(
            (restored, toasts(&demo, cx)),
            (vec![stuck != AccountId(1), stuck != AccountId(2)], 1),
            "what can't be undone is said"
        );
    }

    fn archive_everything(demo: &Demo, cx: &mut TestAppContext) {
        demo.run(cx, &|inbox, window, cx| {
            inbox.check_all(&SelectAll, window, cx);
            inbox.archive(&Archive, window, cx);
        });
    }

    fn open_folder(demo: &Demo, cx: &mut TestAppContext, name: &str) {
        demo.run(cx, &|inbox, window, cx| {
            let folder = inbox.mailboxes.iter().find(|mailbox| mailbox.name == name);
            let folder = folder.expect("the folder is listed").id;
            inbox.select(Place::Mailbox(folder), window, cx);
            select_first(inbox, window, cx);
        });
    }

    /// Snoozes the selected thread for an hour.
    fn snooze_selected(demo: &Demo, cx: &mut TestAppContext, again: bool) {
        demo.run(cx, &|inbox, window, cx| {
            let targets = inbox.targets(window, cx).into_iter();
            let targets = targets.map(|(row, account, _)| (account, row.mailbox, row.thread));
            let until = SystemTime::now() + Duration::from_secs(60 * 60);
            inbox.snooze_until(targets.collect(), None, until, again, window, cx);
        });
    }

    fn open_local(demo: &Demo, cx: &mut TestAppContext, view: LocalView) {
        demo.run(cx, &|inbox, window, cx| {
            inbox.show_local(Some(view), window, cx);
            select_first(inbox, window, cx);
        });
    }

    fn schedule_a_message(demo: &Demo, cx: &mut TestAppContext) -> u64 {
        demo.mail.update(cx, |mail, cx| {
            let account = mail.accounts()[0].account.clone();
            let draft = mail_mime::Draft::new(&account.identities.default_identity());
            let draft = compose::local_draft(mail.new_draft_id(), account.id, None, draft);
            let id = draft.id;
            mail.schedule(draft, in_an_hour(), cx).unwrap();
            id
        })
    }

    /// Unsubscribes from the reader as `how` says, and confirms it.
    fn unsubscribe_by(demo: &Demo, cx: &mut TestAppContext, how: &mail_mime::Unsubscribe) {
        let key = MailKey {
            account: AccountId(1),
            mailbox: demo.mailbox(cx, MailboxRole::Inbox),
            uid: Uid::new(1).unwrap(),
        };
        demo.run(cx, &|inbox, _, cx| {
            inbox.reader.update(cx, |_, cx| {
                cx.emit(ReaderEvent::Unsubscribe {
                    key,
                    sender: "Example News".into(),
                    how: how.clone(),
                });
            });
        });
        demo.press(cx, "enter");
    }

    #[gpui_kit::test]
    async fn a_gesture_that_cant_be_undone_leaves_nothing_to_undo(cx: &mut TestAppContext) {
        type Gesture = fn(&Demo, &mut TestAppContext);
        let gestures: [(&str, Gesture); 11] = [
            ("delete forever", |demo, cx| {
                let trash = demo.mailbox(cx, MailboxRole::Trash);
                demo.run(cx, &|inbox, window, cx| {
                    inbox.select(Place::Mailbox(trash), window, cx);
                    inbox.empty_trash(&EmptyTrash, window, cx);
                });
                demo.press(cx, "enter");
                assert_eq!(demo.held(cx, [MailboxRole::Trash]), [0]);
            }),
            ("snooze again", |demo, cx| {
                open_local(demo, cx, LocalView::Snoozed);
                snooze_selected(demo, cx, true);
            }),
            ("unsnooze", |demo, cx| {
                open_local(demo, cx, LocalView::Snoozed);
                let left = demo.run(cx, &|inbox, window, cx| inbox.unsnooze(&Unsnooze, window, cx));
                assert_eq!(left, 0);
            }),
            ("create a folder", |demo, cx| {
                demo.run(cx, &|inbox, window, cx| inbox.new_folder(&NewFolder, window, cx));
                cx.update_window(demo.window, |_, window, cx| window.input("Tax", cx))
                    .unwrap();
                demo.press(cx, "enter");
                open_folder(demo, cx, "Tax");
            }),
            ("rename a folder", |demo, cx| {
                open_folder(demo, cx, "Tax");
                demo.run(cx, &|inbox, window, cx| {
                    inbox.rename_folder(&RenameFolder, window, cx);
                });
                demo.press(cx, "end");
                cx.update_window(demo.window, |_, window, cx| window.input("es", cx))
                    .unwrap();
                demo.press(cx, "enter");
                open_folder(demo, cx, "Taxes");
            }),
            ("delete a folder", |demo, cx| {
                open_folder(demo, cx, "Taxes");
                demo.run(cx, &|inbox, window, cx| {
                    inbox.delete_folder(&DeleteFolder, window, cx);
                });
                demo.press(cx, "enter");
                let names = cx.update(|cx| demo.inbox.read(cx).folder_names(AccountId(1)));
                assert!(!names.contains(&"Taxes".to_owned()));
            }),
            ("delete a scheduled message", |demo, cx| {
                schedule_a_message(demo, cx);
                open_local(demo, cx, LocalView::Scheduled);
                demo.run(cx, &|inbox, window, cx| inbox.delete(&Delete, window, cx));
                demo.press(cx, "enter");
                assert_eq!(cx.update(|cx| demo.inbox.read(cx).row_count(cx)), 0);
            }),
            ("edit a scheduled message", |demo, cx| {
                schedule_a_message(demo, cx);
                open_local(demo, cx, LocalView::Scheduled);
                let left = demo.run(cx, &|inbox, window, cx| inbox.edit_scheduled(window, cx));
                assert_eq!(left, 0);
            }),
            ("discard a draft", |demo, cx| {
                let in_front = |cx: &mut TestAppContext| {
                    cx.update(|cx| {
                        let inbox = demo.inbox.read(cx);
                        inbox.compose().map(|open| open.read(cx).draft_id())
                    })
                };
                let taken_back = in_front(cx);
                demo.run(cx, &|inbox, window, cx| {
                    inbox.new_message(&NewMessage, window, cx);
                });
                assert_ne!(in_front(cx), taken_back);
                click(demo, cx, "compose-discard");
                demo.press(cx, "enter");
                assert!(taken_back.is_some());
                assert_eq!(in_front(cx), taken_back, "its neighbour in the strip");
            }),
            ("unsubscribe by email", |demo, cx| {
                let how = mail_mime::Unsubscribe::Mail {
                    to: "leave@lists.example".into(),
                    subject: "unsubscribe".into(),
                    body: "unsubscribe".into(),
                };
                unsubscribe_by(demo, cx, &how);
                let handed_over = |cx: &mut App| demo.mail.read(cx).store().drafts_to_send(AccountId(1));
                assert_eq!(cx.update(handed_over).unwrap().len(), 1);
            }),
            ("unsubscribe with one click", |demo, cx| {
                let never_reached = "https://192.0.2.1/unsubscribe".to_owned();
                unsubscribe_by(demo, cx, &mail_mime::Unsubscribe::OneClick(never_reached));
            }),
        ];
        let demo = Demo::open(cx, 3).await;
        demo.run(cx, &select_first);
        snooze_selected(&demo, cx, false);
        let trash = demo.mailbox(cx, MailboxRole::Trash);
        demo.mail.update(cx, |mail, cx| {
            let on_the_server = engine::MessageSummary {
                uid: Uid::new(1).unwrap(),
                flags: Flags::default(),
                envelope: engine::Envelope::default(),
                modseq: None,
            };
            mail.store_mut().add_messages(trash, &[on_the_server]).unwrap();
            mail.reload(cx);
        });
        let change = Undo {
            account: AccountId(1),
            queued: 0,
            reverse: engine::Reverse::Impossible,
        };
        let mut left = Vec::new();
        for (name, gesture) in gestures {
            open_folder(&demo, cx, "INBOX");
            demo.inbox.update(cx, |inbox, _| {
                inbox.last_undo = Some(Undoable::Change(vec![change.clone()]));
            });
            gesture(&demo, cx);
            let dialog_gone = Duration::from_millis(500);
            cx.executor().advance_clock(dialog_gone);
            cx.run_until_parked();
            if cx.update(|cx| demo.inbox.read(cx).last_undo.is_some()) {
                left.push(name);
            }
        }
        assert!(
            left.is_empty(),
            "undo after these takes back the change before: {left:?}"
        );
    }

    #[gpui_kit::test]
    async fn removing_an_account_leaves_nothing_to_undo(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let demo = two_accounts(cx).await;
        archive_everything(&demo, cx);
        demo.run(cx, &|inbox, window, cx| inbox.show_settings(window, cx));
        click(&demo, cx, "account-2");
        click(&demo, cx, "remove-account-2");
        demo.press(cx, "enter");
        let accounts = cx.update(|cx| demo.mail.read(cx).accounts().len());
        undo(&demo, cx);
        assert_eq!((accounts, demo.held(cx, [MailboxRole::Inbox])), (1, [0]));
    }

    fn entry(name: &str, role: Option<MailboxRole>) -> MailboxEntry {
        MailboxEntry {
            account: AccountId(1),
            id: MailboxId(1),
            name: name.into(),
            role,
            spare_role: None,
            delimiter: Some('/'),
            uid_validity: None,
            history: None,
            unread: 0,
            total: 0,
        }
    }

    #[test]
    fn special_mailboxes_come_first_in_a_fixed_order() {
        let mut mailboxes = [
            entry("Projects", None),
            entry("Deleted Items", Some(MailboxRole::Trash)),
            entry("Drafts", Some(MailboxRole::Drafts)),
            entry("Sent Items", Some(MailboxRole::Sent)),
            entry("Archive", Some(MailboxRole::Archive)),
            entry("INBOX", Some(MailboxRole::Inbox)),
            entry("Lists", None),
        ];
        mailboxes.sort_by_key(MailboxEntry::order);
        let labels: Vec<_> = mailboxes.iter().map(MailboxEntry::label).collect();
        assert_eq!(
            labels,
            ["Inbox", "Sent", "Drafts", "Archive", "Trash", "Lists", "Projects"]
        );
    }

    /// The window with `raw` delivered to the first demo account, then opened.
    async fn invited(cx: &mut TestAppContext, raw: &'static [u8]) -> Demo {
        let demo = Demo::open(cx, 2).await;
        receive(&demo, cx, raw);
        demo
    }

    /// Puts `raw` atop the Inbox and opens it.
    fn receive(demo: &Demo, cx: &mut TestAppContext, raw: &[u8]) {
        demo.mail.update(cx, |mail, cx| {
            crate::demo::deliver(mail.store_mut(), raw).unwrap();
            mail.reload(cx);
        });
        cx.run_until_parked();
        read_row(demo, cx, 0);
    }

    /// Selects `row` and has the reader show it.
    fn read_row(demo: &Demo, cx: &mut TestAppContext, row: usize) {
        demo.run(cx, &move |inbox, window, cx| {
            inbox.list.update(cx, |list, cx| {
                let path = list.delegate().path(row);
                list.set_selected_index(Some(path), window, cx);
            });
            inbox.show_selected(cx);
        });
    }

    /// The answer shown as given on the card, and what is said beside the answers.
    fn answered(demo: &Demo, cx: &mut TestAppContext) -> (Option<Attendance>, Option<String>) {
        cx.update(|cx| {
            let card = demo.inbox.read(cx).reader().read(cx).card().unwrap();
            (card.answer, card.answers.as_ref().map(ToString::to_string))
        })
    }

    /// The drafts on their way: who from and to, the subject and the answer in their calendar.
    fn answers_on_their_way(demo: &Demo, cx: &mut TestAppContext) -> Vec<[String; 4]> {
        cx.update(|cx| {
            let mail = demo.mail.read(cx);
            let store = mail.store();
            let account = mail.accounts()[0].account.id;
            let queued = store.drafts_to_send(account).unwrap();
            queued
                .into_iter()
                .map(|draft| {
                    let kept = draft.attachments[0].kept.unwrap();
                    let (content_type, calendar) = store.kept_file(kept).unwrap().unwrap();
                    let calendar = String::from_utf8(calendar).unwrap();
                    assert_eq!(content_type, "text/calendar; method=REPLY");
                    let status = calendar.split("PARTSTAT=").nth(1).unwrap();
                    [
                        draft.from.email,
                        draft.to[0].email.clone(),
                        draft.subject,
                        status.split(';').next().unwrap().to_owned(),
                    ]
                })
                .collect()
        })
    }

    fn on_its_way(word: &str, status: &str) -> [String; 4] {
        [
            "demo1@example.org".to_owned(),
            "marek@choir.example".to_owned(),
            format!("{word}: Rehearsal for the spring concert"),
            status.to_owned(),
        ]
    }

    #[gpui_kit::test]
    async fn an_invitation_shows_a_card_over_the_body(cx: &mut TestAppContext) {
        let demo = invited(cx, crate::demo::INVITATION).await;
        let bounds = |cx: &mut TestAppContext, id: &'static str| {
            cx.update_window(demo.window, |_, window, cx| {
                window.render_frame(cx);
                window.try_find(id).map(|found| found.bounds())
            })
            .unwrap()
        };
        let card = bounds(cx, "invitation").unwrap();
        for id in [
            "answer-goes-to",
            "answer-accept",
            "answer-maybe",
            "answer-decline",
            "open-in-calendar",
        ] {
            let inside = bounds(cx, id).unwrap();
            assert!(card.contains(&inside.origin), "{id}");
        }
        let shown = cx.update(|cx| demo.inbox.read(cx).reader().read(cx).card().cloned().unwrap());
        assert_eq!(
            (shown.title.as_ref(), shown.people.as_deref()),
            (
                "Rehearsal for the spring concert",
                Some("Organised by Marek Dvořák, 3 guests")
            )
        );
        read_row(&demo, cx, 1);
        assert_eq!(bounds(cx, "invitation"), None);
    }

    #[gpui_kit::test]
    async fn opening_an_invitation_sends_nothing(cx: &mut TestAppContext) {
        let demo = invited(cx, crate::demo::INVITATION).await;
        demo.run(cx, &|inbox, window, cx| inbox.open_selected(window, cx));
        cx.executor().advance_clock(Duration::from_secs(60));
        cx.run_until_parked();
        assert!(answered(&demo, cx).1.is_some(), "it could be answered");
        assert_eq!(answers_on_their_way(&demo, cx), Vec::<[String; 4]>::new());
        let drafts = cx.update(|cx| {
            let mail = demo.mail.read(cx);
            let account = mail.accounts()[0].account.id;
            mail.store().drafts_kept_here(account).unwrap().len()
        });
        assert_eq!(drafts, 0);
    }

    #[gpui_kit::test]
    async fn accepting_sends_a_reply_from_the_invited_address_until_undone(cx: &mut TestAppContext) {
        let demo = invited(cx, crate::demo::INVITATION).await;
        let asks = Some("Your answer goes to marek@choir.example".to_owned());
        assert_eq!(answered(&demo, cx), (None, asks.clone()));
        click(&demo, cx, "answer-accept");
        assert_eq!(
            (answers_on_their_way(&demo, cx), answered(&demo, cx).0),
            (
                vec![on_its_way("Accepted", "ACCEPTED")],
                Some(Attendance::Accepted)
            )
        );
        demo.run(cx, &|inbox, window, cx| inbox.undo_last(&UndoLast, window, cx));
        assert_eq!(
            (answers_on_their_way(&demo, cx), answered(&demo, cx)),
            (Vec::new(), (None, asks))
        );
        let written = cx.update(|cx| {
            let mail = demo.mail.read(cx);
            let kept = mail
                .store()
                .drafts_kept_here(mail.accounts()[0].account.id)
                .unwrap();
            (kept.len(), demo.inbox.read(cx).compose.is_some())
        });
        assert_eq!(
            written,
            (0, false),
            "an answer taken back leaves nothing to write on"
        );
    }

    #[gpui_kit::test]
    async fn an_answer_shows_when_opened_again_and_can_be_changed(cx: &mut TestAppContext) {
        let demo = invited(cx, crate::demo::INVITATION).await;
        click(&demo, cx, "answer-accept");
        click(&demo, cx, "answer-maybe");
        assert_eq!(
            answers_on_their_way(&demo, cx),
            [on_its_way("Tentative", "TENTATIVE")],
            "within the undo window the later answer takes the place of the first"
        );
        demo.mail.update(cx, |mail, _| {
            let account = mail.accounts()[0].account.id;
            let sent = mail.store().drafts_to_send(account).unwrap().remove(0).id;
            mail.store_mut().remove_draft(sent).unwrap();
        });
        demo.run(cx, &|inbox, window, cx| inbox.forget_undo(window, cx));
        read_row(&demo, cx, 1);
        read_row(&demo, cx, 0);
        let given = Some("You answered maybe. A new answer goes to marek@choir.example".to_owned());
        assert_eq!(answered(&demo, cx), (Some(Attendance::Tentative), given));
        click(&demo, cx, "answer-maybe");
        assert_eq!(
            answers_on_their_way(&demo, cx).len(),
            0,
            "the same answer isn't sent twice"
        );
        click(&demo, cx, "answer-decline");
        assert_eq!(
            answers_on_their_way(&demo, cx),
            [on_its_way("Declined", "DECLINED")]
        );
    }

    /// [`crate::demo::INVITATION`] as Marek encrypts it to the first demo account, with its subject hidden, and
    /// Marek's key.
    fn encrypted_invitation(demo: &Demo, cx: &mut TestAppContext) -> (Vec<u8>, mail_pgp::PublicKey) {
        let directory = tempfile::tempdir().unwrap();
        let key = mail_store::Key::generate().unwrap();
        let mut store = mail_store::Store::open(&directory.path().join("mail.db"), &key).unwrap();
        let mut secret_keys = crate::openpgp::Keys(&mut store);
        let marek = mail_pgp::testing::TestKey::new(&["marek@choir.example"]).save(&mut secret_keys);
        let guest = engine::Address {
            name: None,
            email: "demo1@example.org".into(),
        };
        let own = demo.mail.update(cx, |mail, _| mail.generate_key(&guest).unwrap());
        let part = mail_mime::parse(crate::demo::INVITATION).invitation.unwrap().part;
        let draft = mail_mime::Draft {
            to: vec![guest.clone()],
            subject: "...".into(),
            text: "See you there".into(),
            attachments: vec![mail_mime::NewAttachment {
                name: "invite.ics".into(),
                content_type: "text/calendar; method=REQUEST".into(),
                data: mail_mime::part_content(crate::demo::INVITATION, &part).unwrap(),
            }],
            ..mail_mime::Draft::new(&engine::Identity {
                name: None,
                email: "marek@choir.example".into(),
                reply_to: None,
                signature: String::new(),
            })
        };
        let encrypts_to = [(guest.email, own)];
        let raw = mail_pgp::protect(&draft, mail_pgp::Protection::Encrypt, &encrypts_to, &secret_keys);
        (raw.unwrap(), marek)
    }

    #[gpui_kit::test]
    async fn an_encrypted_invitation_is_answered_encrypted_without_its_title_or_not_at_all(
        cx: &mut TestAppContext,
    ) {
        let demo = Demo::open(cx, 2).await;
        let (raw, marek) = encrypted_invitation(&demo, cx);
        receive(&demo, cx, &raw);
        let asks = Some("Your answer goes to marek@choir.example".to_owned());
        assert_eq!(answered(&demo, cx), (None, asks.clone()));
        click(&demo, cx, "answer-accept");
        assert_eq!(
            (answers_on_their_way(&demo, cx), answered(&demo, cx)),
            (Vec::new(), (None, asks)),
            "nothing goes out in the clear when there's no key for the organiser"
        );
        demo.mail.update(cx, |mail, _| {
            mail.store_mut()
                .import_public_key("marek@choir.example", &marek.to_bytes().unwrap())
                .unwrap();
        });
        click(&demo, cx, "answer-accept");
        let mut sent = on_its_way("Accepted", "ACCEPTED");
        sent[2] = "Accepted: ...".to_owned();
        assert_eq!(answers_on_their_way(&demo, cx), [sent]);
        let protected = cx.update(|cx| {
            let mail = demo.mail.read(cx);
            let account = mail.accounts()[0].account.id;
            let queued = mail.store().drafts_to_send(account).unwrap();
            (queued[0].encrypt, queued[0].sign)
        });
        assert_eq!(protected, (true, true));
    }

    #[gpui_kit::test]
    async fn the_first_invitation_shows_what_became_of_the_meeting(cx: &mut TestAppContext) {
        let demo = invited(cx, crate::demo::INVITATION).await;
        let first = cx.update(|cx| demo.inbox.read(cx).reader().read(cx).invitation().unwrap().1);
        let card = |cx: &mut TestAppContext| {
            demo.run(cx, &move |inbox, window, cx| {
                inbox.opened = Some(first);
                let key = inbox.mail.read(cx).store().message(first).unwrap().unwrap();
                let key = MailKey {
                    account: inbox.mail.read(cx).accounts()[0].account.id,
                    mailbox: key.mailbox,
                    uid: key.uid.unwrap(),
                };
                inbox.open_message(key, window, cx);
            });
            cx.update(|cx| demo.inbox.read(cx).reader().read(cx).card().cloned().unwrap())
        };
        let before = card(cx);
        receive(&demo, cx, crate::demo::INVITATION_UPDATE);
        let updated = card(cx);
        receive(&demo, cx, crate::demo::INVITATION_CANCELLED);
        let cancelled = card(cx);
        assert!(before.answers.is_some() && updated.answers.is_none() && cancelled.answers.is_none());
        assert!(before.when != updated.when && !updated.cancelled && cancelled.cancelled);
    }

    #[test]
    fn the_sidebar_counts_unread_in_inboxes_and_folders_the_total_in_drafts_and_nothing_else() {
        let roles = [
            None,
            Some(MailboxRole::Inbox),
            Some(MailboxRole::Drafts),
            Some(MailboxRole::Sent),
            Some(MailboxRole::Archive),
            Some(MailboxRole::Trash),
            Some(MailboxRole::Junk),
        ];
        assert_eq!(
            roles.map(|role| sidebar_count(role, 3, 7)),
            [
                Count::Unread(3),
                Count::Unread(3),
                Count::Total(7),
                Count::None,
                Count::None,
                Count::None,
                Count::None,
            ]
        );
    }
}
