//! The message list: the threads of one mailbox, or search results. A mailbox's rows load from
//! the store a page at a time as the list draws them, so only a few pages are ever in memory.

use std::rc::Rc;
use std::time::SystemTime;

use engine::{MailboxId, ThreadId};
use gpui_kit::component::list::{ListDelegate, ListItem, ListState};
use gpui_kit::component::{ActiveTheme as _, IndexPath};
use gpui_kit::{
    App, AppContext as _, ClickEvent, Context, Entity, IntoElement, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div,
};
use jiff::tz::TimeZone;
use mail_store::{StoredMessage, ThreadRow};

use crate::components::{EmptyState, MessageRow};
use crate::mail::Mail;
use crate::{dates, labels};

const PAGE: usize = 50;
/// A screen holds less than a page of rows, so this covers scrolling back and forth.
const PAGES_KEPT: usize = 4;

/// Messages carried from the list to a mailbox in the sidebar.
pub(crate) struct Dragged {
    pub(crate) rows: Vec<ThreadRow>,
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

pub(crate) enum Rows {
    /// No mailbox to show yet.
    Nothing,
    /// The threads of a mailbox, newest first.
    Mailbox(MailboxId, Vec<ThreadId>),
    /// Search results, best first, one message each.
    Found(Vec<ThreadRow>),
}

pub(crate) struct ThreadList {
    mail: Entity<Mail>,
    clear_search: ClearSearch,
    rows: Rows,
    pages: Vec<(usize, Vec<Option<ThreadRow>>)>,
    /// Rows marked for an action on several at once, in the order they were marked.
    checked: Vec<ThreadRow>,
    /// Where a range of marks starts: the row last clicked, marked or moved to.
    pub(crate) anchor: Option<usize>,
    zone: TimeZone,
    now: SystemTime,
}

impl ThreadList {
    pub(crate) fn new(mail: Entity<Mail>, clear_search: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Self {
            mail,
            clear_search: Rc::new(clear_search),
            rows: Rows::Nothing,
            pages: Vec::new(),
            checked: Vec::new(),
            anchor: None,
            zone: TimeZone::system(),
            now: SystemTime::now(),
        }
    }

    pub(crate) fn set_rows(&mut self, rows: Rows) {
        self.rows = rows;
        self.pages.clear();
        self.now = SystemTime::now();
        let mut checked = std::mem::take(&mut self.checked);
        checked.retain(|row| self.index_of(row).is_some());
        self.checked = checked;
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

    /// The marked rows as the list has them now, those no longer listed left out.
    pub(crate) fn checked_rows(&mut self, cx: &App) -> Vec<ThreadRow> {
        let checked = std::mem::take(&mut self.checked);
        let fresh: Vec<ThreadRow> = checked
            .iter()
            .filter_map(|row| {
                let index = self.index_of(row)?;
                self.row(index, cx).cloned()
            })
            .collect();
        self.checked = fresh.clone();
        fresh
    }

    fn is_checked(&self, row: &ThreadRow) -> bool {
        self.checked.iter().any(|checked| checked.message == row.message)
    }

    /// Marks the row at `index`, or unmarks it.
    pub(crate) fn toggle_checked(&mut self, index: usize, cx: &App) {
        self.anchor = Some(index);
        let Some(row) = self.row(index, cx).cloned() else {
            return;
        };
        match self
            .checked
            .iter()
            .position(|checked| checked.message == row.message)
        {
            Some(at) => drop(self.checked.remove(at)),
            None => self.checked.push(row),
        }
    }

    /// Marks the rows from the anchor to `index`, both included.
    pub(crate) fn check_through(&mut self, index: usize, cx: &App) {
        let from = self.anchor.unwrap_or(index);
        for at in from.min(index)..=from.max(index) {
            if let Some(row) = self.row(at, cx).cloned()
                && !self.is_checked(&row)
            {
                self.checked.push(row);
            }
        }
    }

    pub(crate) fn searching(&self) -> bool {
        matches!(self.rows, Rows::Found(_))
    }

    /// The search results listed, or none while it lists a mailbox.
    pub(crate) fn found_rows(&self) -> &[ThreadRow] {
        match &self.rows {
            Rows::Found(rows) => rows,
            Rows::Nothing | Rows::Mailbox(..) => &[],
        }
    }

    pub(crate) fn len(&self) -> usize {
        match &self.rows {
            Rows::Nothing => 0,
            Rows::Mailbox(_, threads) => threads.len(),
            Rows::Found(rows) => rows.len(),
        }
    }

    pub(crate) fn row(&mut self, index: usize, cx: &App) -> Option<&ThreadRow> {
        let (mailbox, threads) = match &self.rows {
            Rows::Nothing => return None,
            Rows::Found(rows) => return rows.get(index),
            Rows::Mailbox(mailbox, threads) => (*mailbox, threads),
        };
        let page = index / PAGE;
        if !self.pages.iter().any(|(loaded, _)| *loaded == page) {
            let threads = threads.get(page * PAGE..threads.len().min((page + 1) * PAGE))?;
            let found = self
                .mail
                .read(cx)
                .store()
                .thread_rows(mailbox, threads)
                .unwrap_or_default();
            let rows = threads
                .iter()
                .map(|thread| found.iter().find(|row| row.thread == *thread).cloned())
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
            Rows::Nothing => None,
            Rows::Mailbox(_, threads) => threads.iter().position(|thread| *thread == row.thread),
            Rows::Found(rows) => rows.iter().position(|found| found.message == row.message),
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
        subject: message.envelope.subject,
        date: message.envelope.date,
        count: 1,
        unread: !message.flags.seen,
        flagged: message.flags.flagged,
    }
}

fn sender(row: &ThreadRow) -> String {
    let name = labels::sender(row.from.first());
    match row.count {
        0 | 1 => name,
        count => format!("{name} ({count})"),
    }
}

impl ListDelegate for ThreadList {
    type Item = ListItem;

    fn items_count(&self, _: usize, _: &App) -> usize {
        self.len()
    }

    fn render_item(
        &mut self,
        index: IndexPath,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Option<ListItem> {
        let (zone, now) = (self.zone.clone(), self.now);
        let at = index.row;
        let row = self.row(at, cx)?.clone();
        let checked = self.is_checked(&row);
        let dragged = match checked {
            true => self.checked.clone(),
            false => vec![row.clone()],
        };
        let preview = match dragged.as_slice() {
            [only] => labels::subject(only.subject.as_deref()),
            many => format!("{} messages", many.len()),
        };
        let row = &row;
        let date = row
            .date
            .map(|date| dates::short(date, now, &zone))
            .unwrap_or_default();
        let id = row.message.0;
        let message = MessageRow::new(sender(row), labels::subject(row.subject.as_deref()), date)
            .unread(row.unread)
            .flagged(row.flagged)
            .checked(checked);
        let on_click = cx.listener(move |state: &mut ListState<Self>, event: &ClickEvent, _, cx| {
            let modifiers = event.modifiers();
            let list = state.delegate_mut();
            if modifiers.shift {
                list.check_through(at, cx);
            } else if modifiers.secondary(cx) {
                list.toggle_checked(at, cx);
            } else {
                list.clear_checked();
                list.anchor = Some(at);
            }
            cx.notify();
        });
        Some(
            message
                .list_item(("message", id), cx)
                .on_click(on_click)
                .on_drag(Dragged { rows: dragged }, move |_, _, _, cx| {
                    cx.new(|_| DragPreview(preview.clone().into()))
                }),
        )
    }

    fn render_empty(&mut self, _: &mut Window, _: &mut Context<ListState<Self>>) -> impl IntoElement {
        if !self.searching() {
            return EmptyState::new("No messages here.");
        }
        let clear_search = self.clear_search.clone();
        EmptyState::new("No messages match.").action("clear-search", "Clear search", move |_, window, cx| {
            clear_search(window, cx)
        })
    }

    fn set_selected_index(&mut self, _: Option<IndexPath>, _: &mut Window, _: &mut Context<ListState<Self>>) {
    }
}

#[cfg(test)]
mod tests {
    use engine::{Address, MessageId};

    use super::*;

    fn row(count: usize, from: Vec<Address>) -> ThreadRow {
        ThreadRow {
            thread: ThreadId(1),
            mailbox: MailboxId(1),
            message: MessageId(1),
            uid: None,
            from,
            subject: Some("  ".into()),
            date: None,
            count,
            unread: false,
            flagged: false,
        }
    }

    fn ada(name: Option<&str>) -> Vec<Address> {
        vec![Address {
            name: name.map(Into::into),
            email: "ada@example.org".into(),
        }]
    }

    #[test]
    fn a_thread_of_several_counts_them() {
        assert_eq!(sender(&row(3, ada(Some("Ada Lovelace")))), "Ada Lovelace (3)");
    }

    #[test]
    fn a_sender_with_a_blank_name_is_their_address() {
        assert_eq!(sender(&row(1, ada(Some("  ")))), "ada@example.org");
    }
}
