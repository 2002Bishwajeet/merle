//! The message list: the threads of one mailbox or of several listed together, or search results.
//! A mailbox's rows load from the store a page at a time as the list draws them, so only a few
//! pages are ever in memory.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime};

use engine::{Address, Category, Density, LocalDraft, MailboxId, MessageId, ServerHit, ThreadId};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_kit::component::list::{ListDelegate, ListItem, ListState};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu};
use gpui_kit::component::{ActiveTheme as _, IndexPath, Theme, h_flex};
use gpui_kit::{
    AnyElement, App, AppContext as _, ClickEvent, Context, DismissEvent, Div, Entity, FocusHandle,
    FontWeight, Hsla, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Pixels, Rems,
    Render, ScrollStrategy, SharedString, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _,
    Window, div, prelude::FluentBuilder as _, relative,
};
use jiff::civil::Date;
use jiff::tz::TimeZone;
use mail_store::{DatedThread, Departure, StoredMessage, TakenBy, ThreadRow};

use crate::components::{Hint, Hinted as _, LoadingRows, MessageRow, ROW_GROUP, check_disc};
use crate::mail::Mail;
use crate::photo::Photo;
use crate::quiet::Quiet;
use crate::theme::{self, StyledText as _, TextRole};
use crate::{format, tab_editor};

const PAGE: usize = 50;
/// A screen holds less than a page of rows, so this covers scrolling back and forth.
const PAGES_KEPT: usize = 4;
/// The reader lists the marked rows, each of which may be in a page of its own.
const PAGES_KEPT_MARKING: usize = 16;

/// How long a row takes to collapse once its thread leaves the list (docs/DESIGN.md, "Motion").
pub(crate) const COLLAPSE: Duration = Duration::from_millis(140);

/// While the list shows what a tab would hold, whose rows are only to be read: the tab and what takes
/// each thread.
pub(crate) struct Previewed {
    pub(crate) tab: Category,
    pub(crate) caught: HashMap<(MailboxId, ThreadId), TakenBy>,
}

/// A row whose thread just left the list, drawn collapsing above the row that took its place.
struct Leaving {
    at: usize,
    row: ThreadRow,
    since: Instant,
}

/// How much of a leaving row's height is left, from 1 to 0, easing out; none at all with reduced
/// motion.
fn collapse_left(elapsed: Duration, reduce_motion: bool) -> f32 {
    if reduce_motion {
        return 0.;
    }
    let done = (elapsed.as_secs_f32() / COLLAPSE.as_secs_f32()).min(1.);
    (1. - done).powi(3)
}

/// Where the one row that is in `old` and not in `new` was, if `new` is `old` without it.
fn removed_index<T: PartialEq>(old: &[T], new: &[T]) -> Option<usize> {
    if old.len() != new.len() + 1 {
        return None;
    }
    let at = old
        .iter()
        .zip(new)
        .position(|(was, now)| was != now)
        .unwrap_or(new.len());
    old[at + 1..].iter().eq(&new[at..]).then_some(at)
}

/// The threads listed under one day heading: those from `first` to the next day's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Day {
    first: usize,
    /// `None` for undated messages.
    date: Option<Date>,
}

/// The days of a list whose threads, newest first, are dated `dates`. A day's start is looked up
/// once, so a long list costs a comparison per thread.
pub(crate) fn days(dates: impl IntoIterator<Item = Option<SystemTime>>, zone: &TimeZone) -> Vec<Day> {
    let mut days: Vec<Day> = Vec::new();
    let mut start: Option<SystemTime> = None;
    for (at, date) in dates.into_iter().enumerate() {
        let same_day = match (date, start) {
            (Some(date), Some(start)) => date >= start,
            (None, None) => !days.is_empty(),
            _ => false,
        };
        if same_day {
            continue;
        }
        let local = date.and_then(|date| format::local(date, zone));
        start = local
            .as_ref()
            .and_then(|local| local.start_of_day().ok())
            .and_then(|start| start.timestamp().try_into().ok());
        days.push(Day {
            first: at,
            date: local.map(|local| local.date()),
        });
    }
    days
}

/// Messages carried from the list to a mailbox in the sidebar.
pub(crate) struct Dragged {
    /// The row dragged; with `marked`, the marked rows go along with it.
    pub(crate) row: ThreadRow,
    pub(crate) marked: bool,
}

struct DragPreview(SharedString);

impl Render for DragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        div()
            .px(space.md)
            .py(space.sm)
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .text_color(theme.popover_foreground)
            .child(self.0.clone())
    }
}

/// Fills the context menu of the rows it acts on: the one clicked, or every marked one when that
/// is marked.
type RowMenu = Rc<dyn Fn(Vec<ThreadRow>, PopupMenu, &mut App) -> PopupMenu>;
/// The buttons a row shows while the pointer is on it.
type RowButtons = Rc<dyn Fn(&ThreadRow, &App) -> Vec<RowButton>>;
/// Runs a button on its own row, whatever is selected or marked.
type OnRowButton = Rc<dyn Fn(RowButton, ThreadRow, &mut Window, &mut App)>;

/// A button that takes the place of a hovered row's time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RowButton {
    Archive,
    Delete,
    DeleteForever,
    MoveToInbox,
    NotJunk,
    Snooze,
    Unsnooze,
}

impl RowButton {
    fn parts(self) -> (&'static str, IconName, SharedString) {
        match self {
            Self::Archive => ("row-archive", IconName::Archive, text!("action.archive")),
            Self::Delete => ("row-delete", IconName::Trash, text!("action.delete")),
            Self::DeleteForever => ("row-delete", IconName::Trash, text!("action.delete_forever")),
            Self::MoveToInbox => ("row-inbox", IconName::Inbox, text!("action.move_to_inbox")),
            Self::NotJunk => ("row-inbox", IconName::Inbox, text!("action.not_junk")),
            Self::Snooze => ("row-snooze", IconName::AlarmClock, text!("action.snooze")),
            Self::Unsnooze => ("row-snooze", IconName::AlarmClockOff, text!("action.unsnooze")),
        }
    }
}

/// A row of a list of Drafts mailboxes.
#[derive(Debug, PartialEq)]
pub(crate) enum DraftRow {
    Saved(MailboxId, ThreadId),
    /// A draft only this computer has, with when it was saved. It can't be marked.
    KeptHere(Box<(LocalDraft, SystemTime)>),
}

/// The rows of `threads` and of the drafts `kept` only here, each with its date, newest first.
pub(crate) fn draft_rows(
    threads: Vec<DatedThread>,
    kept: Vec<(LocalDraft, SystemTime)>,
) -> Vec<(DraftRow, Option<SystemTime>)> {
    let kept = kept.into_iter().map(|kept| {
        let saved = kept.1;
        (DraftRow::KeptHere(Box::new(kept)), Some(saved))
    });
    let threads = threads
        .into_iter()
        .map(|((mailbox, thread), date)| (DraftRow::Saved(mailbox, thread), date));
    let mut rows: Vec<_> = kept.chain(threads).collect();
    rows.sort_by_key(|&(_, date)| Reverse(date));
    rows
}

/// Why a list of mail has a draft in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DraftState {
    /// Handed over to be sent.
    Goes(Departure),
    /// Only this computer has it, saved at that time.
    KeptHere(SystemTime),
}

/// What a row shows, to find it again once the list is loaded anew.
pub(crate) enum Shown {
    Message(ThreadRow),
    Draft(u64),
}

pub(crate) enum Rows {
    /// No mailbox to show yet.
    Nothing,
    /// The threads of one or more mailboxes, each with the mailbox it is listed in, newest first.
    Threads(Vec<(MailboxId, ThreadId)>),
    /// The threads of one or more Drafts mailboxes and the drafts kept only here, newest first.
    Drafts(Vec<DraftRow>),
    /// Search results, best first, one message each, then those only a server search found.
    Found(Vec<ThreadRow>, Vec<ServerHit>),
    /// Snoozed threads, the soonest back first, each with when it is back.
    Snoozed(Vec<(ThreadRow, SystemTime)>),
    /// Messages waiting for the server, then scheduled ones, the soonest first, each with when it
    /// goes. They can't be marked.
    Scheduled(Vec<(LocalDraft, Departure)>),
}

/// What a mailbox listed with no rows shows (docs/DESIGN.md, "States").
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Empty {
    /// Its rows are still to come: an account listed is syncing.
    Loading,
    /// It holds no mail, which the inbox says in place of the reader or over the whole sheet.
    Quiet(Quiet),
}

/// What a mark is kept under: the thread in a mailbox, whose newest message changes as mail
/// arrives, or the message among search results.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Mark {
    Thread(ThreadId),
    Message(MessageId),
}

impl Rows {
    fn len(&self) -> usize {
        match self {
            Rows::Nothing => 0,
            Rows::Threads(threads) => threads.len(),
            Rows::Drafts(rows) => rows.len(),
            Rows::Found(rows, hits) => rows.len() + hits.len(),
            Rows::Snoozed(rows) => rows.len(),
            Rows::Scheduled(drafts) => drafts.len(),
        }
    }

    /// The thread a mailbox's list has at `index`.
    fn thread_at(&self, index: usize) -> Option<(MailboxId, ThreadId)> {
        match self {
            Rows::Threads(threads) => threads.get(index).copied(),
            Rows::Drafts(rows) => match rows.get(index)? {
                DraftRow::Saved(mailbox, thread) => Some((*mailbox, *thread)),
                DraftRow::KeptHere(_) => None,
            },
            _ => None,
        }
    }

    fn mark_at(&self, index: usize) -> Option<Mark> {
        match self {
            Rows::Nothing | Rows::Scheduled(_) => None,
            Rows::Threads(_) | Rows::Drafts(_) => {
                self.thread_at(index).map(|(_, thread)| Mark::Thread(thread))
            }
            Rows::Found(rows, _) => rows.get(index).map(|row| Mark::Message(row.message)),
            Rows::Snoozed(rows) => rows.get(index).map(|(row, _)| Mark::Thread(row.thread)),
        }
    }

    /// The marks of `checked` that are listed.
    fn listed(&self, checked: &HashSet<Mark>) -> HashSet<Mark> {
        self.marks()
            .map(|(_, mark)| mark)
            .filter(|mark| checked.contains(mark))
            .collect()
    }

    /// Every row that can be marked, with where it is.
    fn marks(&self) -> impl Iterator<Item = (usize, Mark)> {
        (0..self.len()).filter_map(|index| Some((index, self.mark_at(index)?)))
    }

    fn mark_of(&self, row: &ThreadRow) -> Mark {
        match self {
            Rows::Found(..) => Mark::Message(row.message),
            _ => Mark::Thread(row.thread),
        }
    }
}

pub(crate) struct ThreadList {
    mail: Entity<Mail>,
    row_menu: RowMenu,
    row_buttons: RowButtons,
    on_row_button: OnRowButton,
    rows: Rows,
    /// The days a mailbox's threads are listed under. Any other list has no headings.
    days: Vec<Day>,
    /// What the mailbox listed shows while it has no rows.
    pub(crate) empty: Empty,
    /// Whether the mailbox listed holds the user's own mail, whose rows name who it went to.
    pub(crate) outgoing: bool,
    pages: Vec<(usize, Vec<Option<ThreadRow>>)>,
    /// Rows marked for an action on several at once.
    checked: HashSet<Mark>,
    /// Where a range of marks starts: the row last clicked, marked or moved to.
    pub(crate) anchor: Option<usize>,
    zone: TimeZone,
    now: SystemTime,
    cursor: Option<usize>,
    /// The list's focus, which shows the focus ring on the cursor's row while keys move it.
    pub(crate) focus: Option<FocusHandle>,
    leaving: Option<Leaving>,
    pub(crate) previewed: Option<Previewed>,
}

impl ThreadList {
    pub(crate) fn new(
        mail: Entity<Mail>,
        row_menu: impl Fn(Vec<ThreadRow>, PopupMenu, &mut App) -> PopupMenu + 'static,
        row_buttons: impl Fn(&ThreadRow, &App) -> Vec<RowButton> + 'static,
        on_row_button: impl Fn(RowButton, ThreadRow, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            mail,
            row_menu: Rc::new(row_menu),
            row_buttons: Rc::new(row_buttons),
            on_row_button: Rc::new(on_row_button),
            rows: Rows::Nothing,
            days: Vec::new(),
            empty: Empty::Loading,
            outgoing: false,
            pages: Vec::new(),
            checked: HashSet::new(),
            anchor: None,
            zone: TimeZone::system(),
            now: SystemTime::now(),
            cursor: None,
            focus: None,
            leaving: None,
            previewed: None,
        }
    }

    /// Where the one row of a mailbox's list that isn't in `new` is, if `new` is the list without
    /// it.
    pub(crate) fn removed(&self, new: &Rows) -> Option<usize> {
        match (&self.rows, new) {
            (Rows::Threads(old), Rows::Threads(new)) => removed_index(old, new),
            (Rows::Drafts(old), Rows::Drafts(new)) => removed_index(old, new),
            _ => None,
        }
    }

    /// Draws `row`, which was listed at `at` until now, collapsing out of the list, or stops
    /// drawing one.
    pub(crate) fn set_leaving(&mut self, leaving: Option<(usize, ThreadRow)>) {
        self.leaving = leaving.map(|(at, row)| Leaving {
            at,
            row,
            since: Instant::now(),
        });
    }

    /// Whether a row is drawn collapsing out of the list.
    pub(crate) fn is_collapsing(&self) -> bool {
        self.leaving.is_some()
    }

    /// Whether the row at `at` can be drawn collapsing once `days` head the list without it: only
    /// when it was the last row, or the one that takes its place is under the same heading.
    pub(crate) fn collapses(&self, at: usize, days: &[Day]) -> bool {
        days.is_empty() || self.days.len() == days.len() && section_of(&self.days, at) == section_of(days, at)
    }

    /// Where the row at `index` of the whole list is among its headings.
    pub(crate) fn path(&self, index: usize) -> IndexPath {
        let section = section_of(&self.days, index);
        let first = self.days.get(section).map_or(0, |day| day.first);
        IndexPath::new(index - first).section(section)
    }

    /// The place in the whole list of the row at `path`.
    pub(crate) fn index(&self, path: IndexPath) -> usize {
        self.days.get(path.section).map_or(0, |day| day.first) + path.row
    }

    /// How many day headings stand above the row at `index`.
    pub(crate) fn headings_above(&self, index: usize) -> usize {
        self.days.partition_point(|day| day.first <= index)
    }

    /// The rows at least partly in `view`, a stretch of the whole list, when each is `row` tall and
    /// each day's heading `heading`.
    pub(crate) fn rows_within(&self, view: &Range<Pixels>, row: Pixels, heading: Pixels) -> Range<usize> {
        let top = |index: usize| row * index as f32 + heading * self.headings_above(index) as f32;
        let start = (0..self.len())
            .find(|&index| top(index) + row > view.start)
            .unwrap_or(self.len());
        let end = (start..self.len())
            .find(|&index| top(index) >= view.end)
            .unwrap_or(self.len());
        start..end
    }

    /// Lists `rows`, under the headings of `days`.
    pub(crate) fn set_rows(&mut self, rows: Rows, days: Vec<Day>) {
        self.rows = rows;
        self.days = days;
        self.pages.clear();
        self.now = SystemTime::now();
        if !self.checked.is_empty() {
            self.checked = self.rows.listed(&self.checked);
        }
    }

    /// Lets go of the rows read from the store. The next draw reads those it shows again.
    pub(crate) fn drop_pages(&mut self) {
        self.pages = Vec::new();
    }

    /// The pages of rows held, in order.
    #[cfg(test)]
    pub(crate) fn pages_held(&self) -> Vec<usize> {
        let mut pages: Vec<_> = self.pages.iter().map(|&(page, _)| page).collect();
        pages.sort_unstable();
        pages
    }

    pub(crate) fn checked_count(&self) -> usize {
        self.checked.len()
    }

    pub(crate) fn any_checked(&self) -> bool {
        !self.checked.is_empty()
    }

    pub(crate) fn clear_checked(&mut self) {
        self.checked.clear();
    }

    /// Where the marked rows are, in list order.
    pub(crate) fn checked_indices(&self) -> Vec<usize> {
        if self.checked.is_empty() {
            return Vec::new();
        }
        self.rows
            .marks()
            .filter(|(_, mark)| self.checked.contains(mark))
            .map(|(index, _)| index)
            .collect()
    }

    /// The marked rows as the list has them now, in list order, those no longer listed left out.
    pub(crate) fn checked_rows(&mut self, cx: &App) -> Vec<ThreadRow> {
        self.rows_at(self.checked_indices(), cx)
    }

    fn rows_at(&mut self, at: Vec<usize>, cx: &App) -> Vec<ThreadRow> {
        at.into_iter()
            .filter_map(|index| self.row(index, cx).cloned())
            .collect()
    }

    /// The first of the marked rows that is still listed.
    pub(crate) fn first_checked_row(&mut self, cx: &App) -> Option<ThreadRow> {
        let mut at = self.checked_indices().into_iter();
        at.find_map(|index| self.row(index, cx).cloned())
    }

    /// The first page of the marked rows, enough to say what an action would do to them all.
    pub(crate) fn first_checked_rows(&mut self, cx: &App) -> Vec<ThreadRow> {
        let mut at = self.checked_indices();
        at.truncate(PAGE);
        self.rows_at(at, cx)
    }

    pub(crate) fn check_all(&mut self) {
        self.checked = self.rows.marks().map(|(_, mark)| mark).collect();
    }

    /// The place in the whole list of the row the cursor is on.
    pub(crate) fn cursor(&self) -> Option<usize> {
        self.cursor
    }

    /// An overlay on the row at `index` that opens its context menu, and keeps the row
    /// highlighted while the menu is open.
    fn context_menu(
        &self,
        index: IndexPath,
        row: ThreadRow,
        cx: &Context<ListState<Self>>,
    ) -> impl IntoElement + use<> {
        let (list, fill) = (cx.weak_entity(), self.row_menu.clone());
        div()
            .id(("message-menu", row.message.0))
            .absolute()
            .inset_0()
            .context_menu(move |menu, window, cx| {
                let highlight =
                    move |list: &mut ListState<Self>, on: bool, window: &mut Window, cx: &mut Context<_>| {
                        list.set_right_clicked_index(on.then_some(index), window, cx);
                        cx.notify();
                    };
                let rows = list.update(cx, |list, cx| {
                    highlight(list, true, window, cx);
                    let threads = list.delegate_mut();
                    match threads.is_checked(&row) {
                        true => threads.checked_rows(cx),
                        false => vec![row.clone()],
                    }
                });
                let list = list.clone();
                cx.subscribe_in(&cx.entity(), window, move |_, _, _: &DismissEvent, window, cx| {
                    list.update(cx, |list, cx| highlight(list, false, window, cx))
                        .ok();
                })
                .detach();
                fill(rows.unwrap_or_default(), menu, cx)
            })
    }

    /// The photo of who `row` is listed under, if there is one here. A compact row draws no avatar.
    fn photo(&self, row: &ThreadRow, density: Density, cx: &mut App) -> Option<Photo> {
        let (_, person) = listed_under(row, self.outgoing);
        let person = person.filter(|_| density == Density::Comfortable)?;
        let listed = (row.mailbox, row.message);
        let found = self
            .mail
            .update(cx, |mail, cx| mail.sender_photo(listed, &person.email, cx));
        Some(found?.photo)
    }

    fn listed_row(&self, row: &ThreadRow, date: String) -> MessageRow {
        match self.outgoing {
            true => outgoing_row(row, date),
            false => message_row(row, date),
        }
    }

    /// The check over the row's avatar or dot, which marks it with a click, and the buttons over
    /// its time. Both show under the pointer alone, and neither lets a click through to the row.
    fn controls(
        &self,
        at: usize,
        row: &ThreadRow,
        density: Density,
        checked: bool,
        fill: Option<Hsla>,
        cx: &Context<ListState<Self>>,
    ) -> [AnyElement; 2] {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let lane = theme::dot_lane_width();
        let (from, width, disc) = match density {
            Density::Comfortable => (lane, theme::avatar_size(), theme::avatar_size()),
            Density::Compact => (Rems::default(), lane, theme::lane_check_size()),
        };
        let check = h_flex()
            .id("row-check")
            .test_support()
            .aria_label(if checked {
                text!("row.unselect")
            } else {
                text!("row.select")
            })
            .group("row-check")
            .absolute()
            .left(from)
            .top_0()
            .bottom_0()
            .w(width)
            .justify_center()
            .when(!checked, |target| {
                target.child(
                    check_disc(false, theme)
                        .size(disc)
                        .invisible()
                        .group_hover("row-check", gpui_kit::Styled::visible),
                )
            })
            .on_click(cx.listener(move |list, _, _, cx| {
                cx.stop_propagation();
                list.delegate_mut().toggle_checked(at);
                cx.notify();
            }))
            .into_any_element();
        let over = match fill {
            Some(fill) if fill == theme.background => theme.list_hover,
            _ => theme.background,
        };
        let variant = ButtonCustomVariant::new(cx)
            .foreground(theme.muted_foreground)
            .hover(over)
            .hover_foreground(theme.foreground)
            .active(over);
        let buttons = (self.row_buttons)(row, cx).into_iter().map(|button| {
            let (id, icon, label) = button.parts();
            let (act, row) = (self.on_row_button.clone(), row.clone());
            Button::new(id)
                .custom(variant)
                .icon(icon)
                .size(theme::row_button_size())
                .tab_stop(false)
                .accessibility_label(label.clone())
                .hint(Hint::new(label), cx)
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    act(button, row.clone(), window, cx);
                })
        });
        let buttons = h_flex()
            .absolute()
            .top(theme::row_buttons_top(density))
            .right(space.sm)
            .pl(space.xs)
            .bg(fill.unwrap_or(theme.list_hover))
            .invisible()
            .group_hover(ROW_GROUP, gpui_kit::Styled::visible)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .children(buttons)
            .into_any_element();
        [check, buttons]
    }

    /// Whether the rows just above and below the one at `at`, under the same heading, are marked.
    fn marked_beside(&self, at: usize) -> (bool, bool) {
        let marked = |beside: usize| {
            section_of(&self.days, beside) == section_of(&self.days, at)
                && self
                    .rows
                    .mark_at(beside)
                    .is_some_and(|mark| self.checked.contains(&mark))
        };
        (at.checked_sub(1).is_some_and(marked), marked(at + 1))
    }

    /// The row that left, with only `left` of its height still showing as it closes.
    fn closing_row(&self, leaving: &Leaving, left: Pixels, cx: &mut App) -> Div {
        let density = crate::settings::density(cx);
        let photo = self.photo(&leaving.row, density, cx);
        let date = leaving.row.date;
        let date = date.map_or_default(|date| format::time(date, &self.zone));
        div().w_full().h(left).overflow_hidden().child(
            div()
                .h(theme::message_row_height(density))
                .flex_shrink_0()
                .child(self.listed_row(&leaving.row, date).photo(photo).density(density)),
        )
    }

    /// How far below its place everything after a collapsing row is still drawn.
    fn collapse_offset(&self, window: &Window, cx: &App) -> Pixels {
        let Some(leaving) = &self.leaving else {
            return Pixels::ZERO;
        };
        let elapsed = leaving.since.elapsed();
        if elapsed < COLLAPSE {
            window.request_animation_frame();
        }
        let height = theme::message_row_height(crate::settings::density(cx)).to_pixels(window.rem_size());
        height * collapse_left(elapsed, cx.reduce_motion())
    }

    fn is_checked(&self, row: &ThreadRow) -> bool {
        self.checked.contains(&self.rows.mark_of(row))
    }

    /// Marks the row at `index`, or unmarks it.
    pub(crate) fn toggle_checked(&mut self, index: usize) {
        self.anchor = Some(index);
        let Some(mark) = self.rows.mark_at(index) else {
            return;
        };
        if !self.checked.remove(&mark) {
            self.checked.insert(mark);
        }
    }

    /// Marks the rows from the anchor to `index`, both included.
    pub(crate) fn check_through(&mut self, index: usize) {
        let from = self.anchor.unwrap_or(index);
        for at in from.min(index)..=from.max(index) {
            if let Some(mark) = self.rows.mark_at(at) {
                self.checked.insert(mark);
            }
        }
    }

    pub(crate) fn searching(&self) -> bool {
        matches!(self.rows, Rows::Found(..))
    }

    /// The stored search results listed, or none while it lists a mailbox.
    pub(crate) fn found_rows(&self) -> &[ThreadRow] {
        match &self.rows {
            Rows::Found(rows, _) => rows,
            _ => &[],
        }
    }

    /// The draft at `index`: a message handed over to be sent, or one kept only here.
    pub(crate) fn draft(&self, index: usize) -> Option<(&LocalDraft, DraftState)> {
        match &self.rows {
            Rows::Scheduled(drafts) => drafts
                .get(index)
                .map(|(draft, departure)| (draft, DraftState::Goes(*departure))),
            Rows::Drafts(rows) => match rows.get(index)? {
                DraftRow::KeptHere(kept) => Some((&kept.0, DraftState::KeptHere(kept.1))),
                DraftRow::Saved(..) => None,
            },
            _ => None,
        }
    }

    /// The message only a server search found at `index`.
    pub(crate) fn server_hit(&self, index: usize) -> Option<&ServerHit> {
        match &self.rows {
            Rows::Found(rows, hits) => hits.get(index.checked_sub(rows.len())?),
            _ => None,
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.rows.len()
    }

    pub(crate) fn row(&mut self, index: usize, cx: &App) -> Option<&ThreadRow> {
        match &self.rows {
            Rows::Found(rows, _) => return rows.get(index),
            Rows::Snoozed(rows) => return rows.get(index).map(|(row, _)| row),
            _ => self.rows.thread_at(index)?,
        };
        let page = index / PAGE;
        if !self.pages.iter().any(|(loaded, _)| *loaded == page) {
            let listed = page * PAGE..self.len().min((page + 1) * PAGE);
            let threads: Vec<_> = listed.map(|at| self.rows.thread_at(at)).collect();
            let store = self.mail.read(cx).store();
            let mut mailboxes: Vec<MailboxId> =
                threads.iter().flatten().map(|&(mailbox, _)| mailbox).collect();
            mailboxes.sort_unstable();
            mailboxes.dedup();
            let found: Vec<ThreadRow> = mailboxes
                .into_iter()
                .flat_map(|mailbox| {
                    let of_mailbox: Vec<ThreadId> = threads
                        .iter()
                        .flatten()
                        .filter(|&&(listed, _)| listed == mailbox)
                        .map(|&(_, thread)| thread)
                        .collect();
                    store.thread_rows(mailbox, &of_mailbox).unwrap_or_default()
                })
                .collect();
            let rows = threads
                .iter()
                .map(|&listed| {
                    let (mailbox, thread) = listed?;
                    found
                        .iter()
                        .find(|row| row.mailbox == mailbox && row.thread == thread)
                        .cloned()
                })
                .collect();
            let kept = match self.any_checked() {
                true => PAGES_KEPT_MARKING,
                false => PAGES_KEPT,
            };
            if self.pages.len() >= kept {
                self.pages.drain(..=self.pages.len() - kept);
            }
            self.pages.push((page, rows));
        }
        let (_, rows) = self.pages.iter().find(|(loaded, _)| *loaded == page)?;
        rows.get(index % PAGE)?.as_ref()
    }

    /// Where `row` is now: its thread in a mailbox, or its message among search results.
    pub(crate) fn index_of(&self, row: &ThreadRow) -> Option<usize> {
        match &self.rows {
            Rows::Nothing | Rows::Scheduled(_) => None,
            Rows::Threads(_) | Rows::Drafts(_) => (0..self.len()).find(|&index| {
                let listed = self.rows.thread_at(index);
                listed.is_some_and(|(_, thread)| thread == row.thread)
            }),
            Rows::Found(rows, _) => rows.iter().position(|found| found.message == row.message),
            Rows::Snoozed(rows) => rows.iter().position(|(listed, _)| listed.thread == row.thread),
        }
    }

    pub(crate) fn shown(&mut self, index: usize, cx: &App) -> Option<Shown> {
        if let Some((draft, _)) = self.draft(index) {
            return Some(Shown::Draft(draft.id));
        }
        self.row(index, cx).cloned().map(Shown::Message)
    }

    /// Where `shown` is now.
    pub(crate) fn place_of(&self, shown: &Shown) -> Option<usize> {
        match shown {
            Shown::Message(row) => self.index_of(row),
            Shown::Draft(id) => {
                (0..self.len()).find(|&index| self.draft(index).is_some_and(|(draft, _)| draft.id == *id))
            }
        }
    }

    /// `item`, the row at `at`, as far below its place as a row collapsing above it still is tall,
    /// with that row over it when it is the next one.
    fn slid(&self, item: ListItem, at: usize, window: &Window, cx: &mut App) -> ListItem {
        let Some(leaving) = self.leaving.as_ref().filter(|leaving| at >= leaving.at) else {
            return item;
        };
        let left = self.collapse_offset(window, cx);
        let item = item.relative().top(left);
        if at != leaving.at || f32::from(left) <= 0. {
            return item;
        }
        let ghost = self.closing_row(leaving, left, cx);
        item.child(ghost.absolute().bottom(relative(1.)).left_0())
    }
}

/// Scrolls `list` as little as shows the row the cursor is on, and the heading over the first.
pub(crate) fn reveal_cursor(
    list: &mut ListState<ThreadList>,
    window: &mut Window,
    cx: &mut Context<ListState<ThreadList>>,
) {
    if list.delegate().cursor == Some(0) {
        list.scroll_to_item(IndexPath::default(), ScrollStrategy::Top, window, cx);
    } else {
        list.scroll_to_selected_item(window, cx);
    }
}

/// Which of `days` the row at `index` is listed under: the first when there are none.
fn section_of(days: &[Day], index: usize) -> usize {
    days.partition_point(|day| day.first <= index).saturating_sub(1)
}

pub(crate) fn found(message: StoredMessage) -> ThreadRow {
    ThreadRow {
        thread: message.thread,
        mailbox: message.mailbox,
        message: message.id,
        uid: message.uid,
        from: message.envelope.from,
        to: [message.envelope.to, message.envelope.cc].concat(),
        subject: message.envelope.subject,
        date: message.envelope.date,
        count: 1,
        unread: !message.flags.seen,
        flagged: message.flags.flagged,
        snippet: message.snippet,
    }
}

/// Who a row is listed under, and their first address: its sender, or in an `outgoing` mailbox
/// who it went to.
pub(crate) fn listed_under(row: &ThreadRow, outgoing: bool) -> (String, Option<&Address>) {
    match outgoing {
        true => (format::recipients(&row.to), row.to.first()),
        false => (format::sender(row.from.first()), row.from.first()),
    }
}

/// The heading over the threads of a day, with `above` over its text.
pub(crate) fn day_heading(label: impl Into<SharedString>, above: Pixels, theme: &Theme) -> Div {
    div()
        .h(theme::day_heading_height())
        .pt(above)
        .pl(theme::dot_lane_width())
        .text_role(TextRole::Meta)
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.muted_foreground)
        .child(label.into())
}

/// The row of a thread or message, dated `date`, under its sender's name.
fn message_row(row: &ThreadRow, date: String) -> MessageRow {
    row_under(listed_under(row, false), row, date)
}

/// The row of a thread or message the user wrote, dated `date`, under the names of who it went to.
fn outgoing_row(row: &ThreadRow, date: String) -> MessageRow {
    row_under(listed_under(row, true), row, date)
}

/// The row of a thread or message under `name`, with `person`'s avatar.
fn row_under((name, person): (String, Option<&Address>), row: &ThreadRow, date: String) -> MessageRow {
    MessageRow::new(name, format::subject(row.subject.as_deref()), date)
        .address(person.map_or_default(|person| person.email.clone()))
        .count(row.count)
        .snippet(row.snippet.clone())
        .unread(row.unread)
        .flagged(row.flagged)
}

impl ListDelegate for ThreadList {
    type Item = ListItem;

    fn sections_count(&self, _: &App) -> usize {
        self.days.len().max(1)
    }

    fn items_count(&self, section: usize, _: &App) -> usize {
        let first = self.days.get(section).map_or(0, |day| day.first);
        let next = self.days.get(section + 1).map_or(self.len(), |day| day.first);
        next - first
    }

    fn render_section_header(
        &mut self,
        section: usize,
        window: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Option<impl IntoElement> {
        let day = self.days.get(section)?;
        let label = day.date.map_or_else(
            || text!("message.no_date").into(),
            |date| format::day(date, self.now, &self.zone),
        );
        let moved = self
            .leaving
            .as_ref()
            .is_some_and(|leaving| day.first > leaving.at);
        let top = if moved {
            self.collapse_offset(window, cx)
        } else {
            Pixels::ZERO
        };
        let theme = cx.theme();
        Some(
            day_heading(label.clone(), theme.spacing_tokens().sm, theme)
                .id(("day", section))
                .test_support()
                .aria_label(label)
                .relative()
                .top(top),
        )
    }

    fn render_item(
        &mut self,
        index: IndexPath,
        window: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Option<ListItem> {
        let at = self.index(index);
        let (zone, now) = (self.zone.clone(), self.now);
        let list_focused = self.focus.as_ref().is_some_and(|focus| focus.is_focused(window));
        let (keyboard, selecting) = (window.last_input_was_keyboard(), self.any_checked());
        let (cursor, density) = (self.cursor == Some(at), crate::settings::density(cx));
        let placed = |message: MessageRow| {
            message
                .density(density)
                .cursor(cursor)
                .list_focused(list_focused)
                .focused(list_focused && keyboard)
                .selecting(selecting)
        };
        if let Some(hit) = self.server_hit(at) {
            let envelope = &hit.summary.envelope;
            let date = envelope
                .date
                .map_or_default(|date| format::short(date, now, &zone));
            let id = format!(
                "server/{}/{}/{}",
                hit.account.0,
                hit.mailbox,
                hit.summary.uid.get()
            );
            let message = MessageRow::new(
                format::sender(envelope.from.first()),
                format::subject(envelope.subject.as_deref()),
                date,
            )
            .address(envelope.from.first().map_or_default(|from| from.email.clone()))
            .unread(!hit.summary.flags.seen)
            .flagged(hit.summary.flags.flagged);
            return Some(placed(message).list_item(id, cx));
        }
        if let Some((draft, state)) = self.draft(at) {
            let to = draft.recipients();
            let (id, date) = match state {
                DraftState::KeptHere(saved) => ("kept-here", format::time(saved, &zone)),
                DraftState::Goes(departure) => {
                    let goes = match departure {
                        Departure::At(at) => format::when(at, now, &zone),
                        Departure::WhenOnline => text!("row.when_online").into(),
                        Departure::OnItsWay => text!("row.sending").into(),
                    };
                    ("scheduled", goes)
                }
            };
            let message = MessageRow::new(
                format::recipients(&to),
                format::subject(Some(draft.subject.as_str())),
                date,
            )
            .address(to.first().map_or_default(|to| to.email.clone()))
            .kept_here(matches!(state, DraftState::KeptHere(_)));
            let on_click = cx.listener(|state: &mut ListState<Self>, event: &ClickEvent, _, cx| {
                let modifiers = event.modifiers();
                if !modifiers.shift && !modifiers.secondary(cx) {
                    state.delegate_mut().clear_checked();
                    cx.notify();
                }
            });
            let item = placed(message).list_item((id, draft.id), cx).on_click(on_click);
            return Some(self.slid(item, at, window, cx));
        }
        let row = self.row(at, cx)?.clone();
        let photo = self.photo(&row, density, cx);
        if let Some(Previewed { tab, caught }) = &self.previewed {
            let date = row.date.map_or_default(|date| format::time(date, &zone));
            let categories = &self.mail.read(cx).settings().categories;
            let taken = caught.get(&(row.mailbox, row.thread));
            let label = taken.map(|taken| tab_editor::caught_by(taken, *tab, &row, categories));
            let message = placed(message_row(&row, date).photo(photo)).map(|message| match label {
                Some(label) => message.label(label),
                None => message,
            });
            return Some(message.list_item(("previewed", row.message.0), cx));
        }
        let checked = self.is_checked(&row);
        let marked = checked && self.checked.len() > 1;
        let preview = match marked {
            true => plural!("messages", self.checked.len()).into(),
            false => format::subject(row.subject.as_deref()),
        };
        let dragged = Dragged {
            row: row.clone(),
            marked: checked,
        };
        let row = &row;
        let date = match &self.rows {
            Rows::Snoozed(rows) => rows
                .get(at)
                .map_or_default(|(_, until)| format::when(*until, now, &zone)),
            Rows::Threads(_) | Rows::Drafts(_) => row.date.map_or_default(|date| format::time(date, &zone)),
            _ => row.date.map_or_default(|date| format::short(date, now, &zone)),
        };
        let id = row.message.0;
        let (above, below) = self.marked_beside(at);
        let message = placed(self.listed_row(row, date).photo(photo))
            .checked(checked)
            .joined(checked && above, checked && below)
            .actions(true);
        let controls = self.controls(at, row, density, checked, message.fill(cx.theme()), cx);
        let on_click = cx.listener(move |state: &mut ListState<Self>, event: &ClickEvent, _, cx| {
            let modifiers = event.modifiers();
            let list = state.delegate_mut();
            if modifiers.shift {
                list.check_through(at);
            } else if modifiers.secondary(cx) {
                list.toggle_checked(at);
            } else {
                list.clear_checked();
                list.anchor = Some(at);
            }
            cx.notify();
        });
        let item = message
            .list_item(("message", id), cx)
            .group(ROW_GROUP)
            .on_click(on_click)
            .on_drag(dragged, move |_, _, _, cx| {
                cx.new(|_| DragPreview(preview.clone().into()))
            })
            .child(self.context_menu(index, row.clone(), cx))
            .children(controls);
        Some(self.slid(item, at, window, cx))
    }

    /// Loading rows, or nothing: the inbox says why there is no mail. The last row to leave closes
    /// here when the pointer sent it away.
    fn render_empty(&mut self, window: &mut Window, cx: &mut Context<ListState<Self>>) -> impl IntoElement {
        if self.empty == Empty::Loading && self.previewed.is_none() && !self.searching() {
            return LoadingRows::new(crate::settings::density(cx)).into_any_element();
        }
        let Some(leaving) = &self.leaving else {
            return div().into_any_element();
        };
        let left = self.collapse_offset(window, cx);
        div()
            .pt(theme::day_heading_height())
            .child(self.closing_row(leaving, left, cx))
            .into_any_element()
    }

    fn set_selected_index(
        &mut self,
        index: Option<IndexPath>,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) {
        self.cursor = index.map(|path| self.index(path));
    }
}

#[cfg(test)]
mod tests {
    use engine::{Address, MessageId};

    use super::*;

    #[test]
    fn threads_are_headed_by_the_local_day_of_their_newest_message() {
        let zone = TimeZone::fixed(jiff::tz::Offset::constant(9));
        let hours = |hours: u64| Some(SystemTime::UNIX_EPOCH + Duration::from_secs(hours * 3600));
        let days = days([hours(40), hours(39), hours(38), hours(2), None, None], &zone);
        let first: Vec<usize> = days.iter().map(|day| day.first).collect();
        assert_eq!(first, [0, 2, 3, 4], "the day turns at 15:00 UTC");
        assert!(days[3].date.is_none() && days[..3].iter().all(|day| day.date.is_some()));
        assert_eq!([0, 1, 2, 3, 5].map(|at| section_of(&days, at)), [0, 0, 1, 2, 3]);
    }

    #[test]
    fn a_collapse_ends_and_reduced_motion_skips_it() {
        assert_eq!(collapse_left(Duration::ZERO, false), 1.);
        assert_eq!(collapse_left(10 * COLLAPSE, false), 0.);
        assert_eq!(collapse_left(Duration::ZERO, true), 0.);
    }

    #[test]
    fn a_removed_row_is_found_by_comparing_two_lists() {
        let thread = |n| (MailboxId(1), ThreadId(n));
        let old = [thread(1), thread(2), thread(3)];
        assert_eq!(removed_index(&old, &[thread(2), thread(3)]), Some(0));
        assert_eq!(removed_index(&old, &[thread(1), thread(3)]), Some(1));
        assert_eq!(removed_index(&old, &[thread(1), thread(2)]), Some(2));
        assert_eq!(removed_index(&old, &[thread(1), thread(3), thread(4)]), None);
        assert_eq!(removed_index(&old, &old), None);
    }

    fn row(count: usize, from: Vec<Address>) -> ThreadRow {
        ThreadRow {
            thread: ThreadId(1),
            mailbox: MailboxId(1),
            message: MessageId(1),
            uid: None,
            from,
            to: Vec::new(),
            subject: Some("  ".into()),
            date: None,
            count,
            unread: false,
            flagged: false,
            snippet: String::new(),
        }
    }

    fn ada(name: Option<&str>) -> Vec<Address> {
        vec![Address {
            name: name.map(Into::into),
            email: "ada@example.org".into(),
        }]
    }

    #[test]
    fn a_new_newest_message_keeps_the_thread_marked() {
        let rows = Rows::Threads(vec![(MailboxId(1), ThreadId(1)), (MailboxId(1), ThreadId(2))]);
        let mut newer = row(1, Vec::new());
        newer.message = MessageId(9);
        assert_eq!(rows.mark_of(&row(1, Vec::new())), rows.mark_of(&newer));
        let checked: HashSet<Mark> = rows.mark_at(0).into_iter().collect();
        let reloaded = Rows::Threads(vec![(MailboxId(1), ThreadId(3)), (MailboxId(1), ThreadId(1))]);
        assert_eq!(reloaded.listed(&checked), checked);
    }

    #[test]
    fn rows_take_the_snippet_from_the_store() {
        let mut thread = row(3, ada(Some("Ada Lovelace")));
        thread.snippet = "Noon works.".into();
        thread.unread = true;
        assert_eq!(
            message_row(&thread, "18:00".into()),
            MessageRow::new("Ada Lovelace", "(no subject)", "18:00")
                .address("ada@example.org")
                .count(3)
                .snippet("Noon works.")
                .unread(true)
        );
    }

    #[test]
    fn a_row_of_the_users_own_mail_names_who_it_went_to() {
        let mut sent = row(1, ada(Some("Ada Lovelace")));
        let unaddressed = outgoing_row(&sent, "18:00".into());
        let grace = Address {
            name: Some("Grace Hopper".into()),
            email: "grace@example.org".into(),
        };
        sent.to = [vec![grace], ada(None)].concat();
        assert_eq!(
            [outgoing_row(&sent, "18:00".into()), unaddressed],
            [
                MessageRow::new("Grace Hopper, ada@example.org", "(no subject)", "18:00")
                    .address("grace@example.org"),
                MessageRow::new("(no recipients)", "(no subject)", "18:00"),
            ]
        );
    }

    #[test]
    fn a_sender_with_a_blank_name_is_their_address() {
        assert_eq!(
            message_row(&row(1, ada(Some("  "))), String::new()),
            MessageRow::new("ada@example.org", "(no subject)", "").address("ada@example.org")
        );
    }
}
