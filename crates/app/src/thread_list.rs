//! The message list: the threads of one mailbox or of several listed together, or search results.
//! A mailbox's rows load from the store a page at a time as the list draws them, so only a few
//! pages are ever in memory.

use std::collections::HashSet;
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime};

use engine::{Address, LocalDraft, MailboxId, MessageId, ServerHit, ThreadId};
use gpui_kit::component::list::{ListDelegate, ListItem, ListState};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu};
use gpui_kit::component::{ActiveTheme as _, IndexPath};
use gpui_kit::{
    AnyElement, App, AppContext as _, ClickEvent, Context, DismissEvent, Entity, FocusHandle,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, relative,
};
use jiff::tz::TimeZone;
use mail_store::{StoredMessage, ThreadRow};

use crate::components::{EmptyState, LoadingRows, MessageRow};
use crate::mail::Mail;
use crate::{dates, labels, theme};

const PAGE: usize = 50;
/// A screen holds less than a page of rows, so this covers scrolling back and forth.
const PAGES_KEPT: usize = 4;

/// How long a row takes to collapse once its thread leaves the list (docs/DESIGN.md, "Motion").
pub(crate) const COLLAPSE: Duration = Duration::from_millis(140);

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

/// Where the one thread that is in `old` and not in `new` was, if `new` is `old` without it.
pub(crate) fn removed_index(old: &[(MailboxId, ThreadId)], new: &[(MailboxId, ThreadId)]) -> Option<usize> {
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

type ClearSearch = Rc<dyn Fn(&mut Window, &mut App)>;
/// Fills the context menu of the rows it acts on: the one clicked, or every marked one when that
/// is marked.
type RowMenu = Rc<dyn Fn(Vec<ThreadRow>, PopupMenu, &mut App) -> PopupMenu>;

pub(crate) enum Rows {
    /// No mailbox to show yet.
    Nothing,
    /// The threads of one or more mailboxes, each with the mailbox it is listed in, newest first.
    Threads(Vec<(MailboxId, ThreadId)>),
    /// Search results, best first, one message each, then those only a server search found.
    Found(Vec<ThreadRow>, Vec<ServerHit>),
    /// Snoozed threads, the soonest back first, each with when it is back.
    Snoozed(Vec<(ThreadRow, SystemTime)>),
    /// Scheduled messages, the soonest first, each with when it goes. They can't be marked.
    Scheduled(Vec<(LocalDraft, SystemTime)>),
}

/// What a mailbox listed with no rows shows (docs/DESIGN.md, "States").
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Empty {
    /// Its rows are still to come: an account listed is syncing.
    Loading,
    /// Inbox zero.
    Zero,
    /// Any other mailbox, in one sentence.
    Folder(SharedString),
}

/// What a mark is kept under: the thread in a mailbox, whose newest message changes as mail
/// arrives, or the message among search results.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Mark {
    Thread(ThreadId),
    Message(MessageId),
}

impl Rows {
    fn mark_at(&self, index: usize) -> Option<Mark> {
        match self {
            Rows::Nothing | Rows::Scheduled(_) => None,
            Rows::Threads(threads) => threads.get(index).map(|&(_, thread)| Mark::Thread(thread)),
            Rows::Found(rows, _) => rows.get(index).map(|row| Mark::Message(row.message)),
            Rows::Snoozed(rows) => rows.get(index).map(|(row, _)| Mark::Thread(row.thread)),
        }
    }

    /// The marks of `checked` that are listed.
    fn listed(&self, checked: &HashSet<Mark>) -> HashSet<Mark> {
        self.marks().filter(|mark| checked.contains(mark)).collect()
    }

    fn marks(&self) -> Box<dyn Iterator<Item = Mark> + '_> {
        match self {
            Rows::Nothing | Rows::Scheduled(_) => Box::new(std::iter::empty()),
            Rows::Threads(threads) => Box::new(threads.iter().map(|&(_, thread)| Mark::Thread(thread))),
            Rows::Found(rows, _) => Box::new(rows.iter().map(|row| Mark::Message(row.message))),
            Rows::Snoozed(rows) => Box::new(rows.iter().map(|(row, _)| Mark::Thread(row.thread))),
        }
    }

    fn mark_of(&self, row: &ThreadRow) -> Mark {
        match self {
            Rows::Found(..) => Mark::Message(row.message),
            Rows::Nothing | Rows::Threads(..) | Rows::Snoozed(_) | Rows::Scheduled(_) => {
                Mark::Thread(row.thread)
            }
        }
    }
}

pub(crate) struct ThreadList {
    mail: Entity<Mail>,
    clear_search: ClearSearch,
    row_menu: RowMenu,
    rows: Rows,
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
}

impl ThreadList {
    pub(crate) fn new(
        mail: Entity<Mail>,
        clear_search: impl Fn(&mut Window, &mut App) + 'static,
        row_menu: impl Fn(Vec<ThreadRow>, PopupMenu, &mut App) -> PopupMenu + 'static,
    ) -> Self {
        Self {
            mail,
            clear_search: Rc::new(clear_search),
            row_menu: Rc::new(row_menu),
            rows: Rows::Nothing,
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
        }
    }

    /// The threads listed, when this is a mailbox's list.
    pub(crate) fn threads(&self) -> &[(MailboxId, ThreadId)] {
        match &self.rows {
            Rows::Threads(threads) => threads,
            _ => &[],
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

    pub(crate) fn set_rows(&mut self, rows: Rows) {
        self.rows = rows;
        self.pages.clear();
        self.now = SystemTime::now();
        if !self.checked.is_empty() {
            self.checked = self.rows.listed(&self.checked);
        }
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

    /// The marked rows as the list has them now, in list order, those no longer listed left out.
    pub(crate) fn checked_rows(&mut self, cx: &App) -> Vec<ThreadRow> {
        #[allow(clippy::needless_collect)] // guard: `row` borrows self mutably while the marks borrow it
        let at: Vec<usize> = self
            .rows
            .marks()
            .enumerate()
            .filter(|(_, mark)| self.checked.contains(mark))
            .map(|(index, _)| index)
            .collect();
        at.into_iter()
            .filter_map(|index| self.row(index, cx).cloned())
            .collect()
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

    fn listed_row(&self, row: &ThreadRow, date: String) -> MessageRow {
        match self.outgoing {
            true => outgoing_row(row, date),
            false => message_row(row, date),
        }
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

    /// The scheduled message at `index`, with when it goes.
    pub(crate) fn scheduled(&self, index: usize) -> Option<&(LocalDraft, SystemTime)> {
        match &self.rows {
            Rows::Scheduled(drafts) => drafts.get(index),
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
        match &self.rows {
            Rows::Nothing => 0,
            Rows::Threads(threads) => threads.len(),
            Rows::Found(rows, hits) => rows.len() + hits.len(),
            Rows::Snoozed(rows) => rows.len(),
            Rows::Scheduled(drafts) => drafts.len(),
        }
    }

    pub(crate) fn row(&mut self, index: usize, cx: &App) -> Option<&ThreadRow> {
        let threads = match &self.rows {
            Rows::Nothing | Rows::Scheduled(_) => return None,
            Rows::Found(rows, _) => return rows.get(index),
            Rows::Snoozed(rows) => return rows.get(index).map(|(row, _)| row),
            Rows::Threads(threads) => threads,
        };
        let page = index / PAGE;
        if !self.pages.iter().any(|(loaded, _)| *loaded == page) {
            let threads = threads.get(page * PAGE..threads.len().min((page + 1) * PAGE))?;
            let store = self.mail.read(cx).store();
            let mut mailboxes: Vec<MailboxId> = threads.iter().map(|&(mailbox, _)| mailbox).collect();
            mailboxes.sort_unstable();
            mailboxes.dedup();
            let found: Vec<ThreadRow> = mailboxes
                .into_iter()
                .flat_map(|mailbox| {
                    let of_mailbox: Vec<ThreadId> = threads
                        .iter()
                        .filter(|&&(listed, _)| listed == mailbox)
                        .map(|&(_, thread)| thread)
                        .collect();
                    store.thread_rows(mailbox, &of_mailbox).unwrap_or_default()
                })
                .collect();
            let rows = threads
                .iter()
                .map(|&(mailbox, thread)| {
                    found
                        .iter()
                        .find(|row| row.mailbox == mailbox && row.thread == thread)
                        .cloned()
                })
                .collect();
            if self.pages.len() == PAGES_KEPT {
                self.pages.remove(0);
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
            Rows::Threads(threads) => threads.iter().position(|&(_, thread)| thread == row.thread),
            Rows::Found(rows, _) => rows.iter().position(|found| found.message == row.message),
            Rows::Snoozed(rows) => rows.iter().position(|(listed, _)| listed.thread == row.thread),
        }
    }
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

/// The row of a thread or message, dated `date`, under its sender's name.
fn message_row(row: &ThreadRow, date: String) -> MessageRow {
    row_under(labels::sender(row.from.first()), row.from.first(), row, date)
}

/// The row of a thread or message the user wrote, dated `date`, under the names of who it went to.
fn outgoing_row(row: &ThreadRow, date: String) -> MessageRow {
    let to = labels::recipients(&row.to, "(no recipients)");
    row_under(to, row.to.first(), row, date)
}

/// The row of a thread or message under `name`, with `person`'s avatar.
fn row_under(name: String, person: Option<&Address>, row: &ThreadRow, date: String) -> MessageRow {
    MessageRow::new(name, labels::subject(row.subject.as_deref()), date)
        .address(person.map_or_default(|person| person.email.clone()))
        .count(row.count)
        .snippet(row.snippet.clone())
        .unread(row.unread)
        .flagged(row.flagged)
}

impl ListDelegate for ThreadList {
    type Item = ListItem;

    fn items_count(&self, _: usize, _: &App) -> usize {
        self.len()
    }

    fn render_item(
        &mut self,
        index: IndexPath,
        window: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Option<ListItem> {
        let (zone, now) = (self.zone.clone(), self.now);
        let keyboard = window.last_input_was_keyboard()
            && self.focus.as_ref().is_some_and(|focus| focus.is_focused(window));
        let cursor = self.cursor;
        let focused = |at: usize| keyboard && cursor == Some(at);
        if let Some(hit) = self.server_hit(index.row) {
            let envelope = &hit.summary.envelope;
            let date = envelope
                .date
                .map_or_default(|date| dates::short(date, now, &zone));
            let id = format!(
                "server/{}/{}/{}",
                hit.account.0,
                hit.mailbox,
                hit.summary.uid.get()
            );
            let message = MessageRow::new(
                labels::sender(envelope.from.first()),
                labels::subject(envelope.subject.as_deref()),
                date,
            )
            .address(envelope.from.first().map_or_default(|from| from.email.clone()))
            .unread(!hit.summary.flags.seen)
            .flagged(hit.summary.flags.flagged)
            .density(crate::settings::density(cx))
            .cursor(self.cursor == Some(index.row))
            .focused(focused(index.row));
            return Some(message.list_item(id));
        }
        if let Some((draft, at)) = self.scheduled(index.row) {
            let to = labels::recipients(
                draft.to.iter().chain(&draft.cc).chain(&draft.bcc),
                "(no recipients)",
            );
            let message = MessageRow::new(
                to,
                labels::subject(Some(draft.subject.as_str())),
                dates::when(*at, now, &zone),
            )
            .density(crate::settings::density(cx))
            .cursor(self.cursor == Some(index.row))
            .focused(focused(index.row));
            return Some(message.list_item(("scheduled", draft.id)));
        }
        let at = index.row;
        let row = self.row(at, cx)?.clone();
        let checked = self.is_checked(&row);
        let marked = checked && self.checked.len() > 1;
        let preview = match marked {
            true => format!("{} messages", self.checked.len()),
            false => labels::subject(row.subject.as_deref()),
        };
        let dragged = Dragged {
            row: row.clone(),
            marked: checked,
        };
        let row = &row;
        let date = match &self.rows {
            Rows::Snoozed(rows) => rows
                .get(at)
                .map_or_default(|(_, until)| dates::when(*until, now, &zone)),
            _ => row.date.map_or_default(|date| dates::short(date, now, &zone)),
        };
        let id = row.message.0;
        let message = self
            .listed_row(row, date)
            .density(crate::settings::density(cx))
            .cursor(self.cursor == Some(at))
            .focused(focused(at))
            .checked(checked);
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
            .list_item(("message", id))
            .on_click(on_click)
            .on_drag(dragged, move |_, _, _, cx| {
                cx.new(|_| DragPreview(preview.clone().into()))
            })
            .child(self.context_menu(index, row.clone(), cx));
        let Some(leaving) = self.leaving.as_ref().filter(|leaving| at >= leaving.at) else {
            return Some(item);
        };
        let elapsed = leaving.since.elapsed();
        if elapsed < COLLAPSE {
            window.request_animation_frame();
        }
        let density = crate::settings::density(cx);
        let height = theme::message_row_height(density).to_pixels(window.rem_size());
        let left = height * collapse_left(elapsed, cx.reduce_motion());
        let item = item.relative().top(left);
        if at != leaving.at || f32::from(left) <= 0. {
            return Some(item);
        }
        let date = leaving
            .row
            .date
            .map_or_default(|date| dates::short(date, now, &zone));
        let ghost = div()
            .absolute()
            .bottom(relative(1.))
            .left_0()
            .w_full()
            .h(left)
            .overflow_hidden()
            .child(
                div()
                    .h(height)
                    .flex_shrink_0()
                    .child(self.listed_row(&leaving.row, date).density(density)),
            );
        Some(item.child(ghost))
    }

    fn render_empty(&mut self, _: &mut Window, cx: &mut Context<ListState<Self>>) -> impl IntoElement {
        let empty: AnyElement = match (&self.rows, &self.empty) {
            (Rows::Snoozed(_), _) => {
                EmptyState::empty("Nothing is snoozed. Press B to snooze a thread.").into_any_element()
            }
            (Rows::Scheduled(_), _) => EmptyState::empty("Nothing is scheduled.").into_any_element(),
            (Rows::Found(..), _) => {
                let clear_search = self.clear_search.clone();
                EmptyState::empty("No messages match.")
                    .action("clear-search", "Clear search", move |_, window, cx| {
                        clear_search(window, cx);
                    })
                    .into_any_element()
            }
            (_, Empty::Loading) => LoadingRows::new(crate::settings::density(cx)).into_any_element(),
            (_, Empty::Zero) => EmptyState::zero("Archived mail is in Archive").into_any_element(),
            (_, Empty::Folder(sentence)) => EmptyState::empty(sentence.clone()).into_any_element(),
        };
        empty
    }

    fn set_selected_index(
        &mut self,
        index: Option<IndexPath>,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) {
        self.cursor = index.map(|index| index.row);
    }
}

#[cfg(test)]
mod tests {
    use engine::{Address, MessageId};

    use super::*;

    #[test]
    fn the_collapse_takes_140_ms_and_eases_out() {
        assert_eq!(collapse_left(Duration::ZERO, false), 1.);
        assert_eq!(collapse_left(Duration::from_millis(140), false), 0.);
        assert_eq!(collapse_left(Duration::from_millis(500), false), 0.);
        assert!(collapse_left(Duration::from_millis(70), false) < 0.5);
    }

    #[test]
    fn reduced_motion_collapses_instantly() {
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
    fn found_rows_take_the_snippet_from_the_store() {
        let message = StoredMessage {
            id: MessageId(1),
            mailbox: MailboxId(1),
            uid: None,
            thread: ThreadId(1),
            body_fetched: true,
            flags: engine::Flags::default(),
            modseq: None,
            envelope: engine::Envelope::default(),
            snippet: "Noon works.".into(),
        };
        assert_eq!(found(message).snippet, "Noon works.");
    }

    #[test]
    fn a_sender_with_a_blank_name_is_their_address() {
        assert_eq!(
            message_row(&row(1, ada(Some("  "))), String::new()),
            MessageRow::new("ada@example.org", "(no subject)", "").address("ada@example.org")
        );
    }
}
