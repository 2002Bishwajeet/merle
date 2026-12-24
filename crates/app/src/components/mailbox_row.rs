use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::sidebar::SidebarMenuItem;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::{
    App, Div, ElementId, FontWeight, InteractiveElement as _, ParentElement as _, SharedString,
    StyleRefinement, Styled as _, Window, div, prelude::FluentBuilder as _,
};

use crate::theme::{self, StyledText as _, TextRole};

type DropTarget = Rc<dyn Fn(&App) -> Div>;

/// What a sidebar row counts beside its name (docs/DESIGN.md, "Counts").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Count {
    #[default]
    None,
    Unread(usize),
    /// Every message, as Drafts shows.
    Total(usize),
}

impl Count {
    fn shown(self) -> Option<usize> {
        match self {
            Count::Unread(count) | Count::Total(count) if count > 0 => Some(count),
            _ => None,
        }
    }
}

/// A mailbox in the sidebar with its count. Add it to a `SidebarMenu` with `.child(row.item(cx))`.
pub struct MailboxRow {
    id: ElementId,
    name: SharedString,
    icon: IconName,
    count: Count,
    active: bool,
    drop_target: Option<DropTarget>,
}

impl MailboxRow {
    /// A row whose element id is its name.
    pub fn new(name: impl Into<SharedString>, icon: IconName) -> Self {
        let name = name.into();
        Self {
            id: name.clone().into(),
            name,
            icon,
            count: Count::None,
            active: false,
            drop_target: None,
        }
    }

    /// Names the row's element, for mailboxes of the same name in different accounts.
    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = id.into();
        self
    }

    pub fn unread(self, unread: usize) -> Self {
        self.count(Count::Unread(unread))
    }

    pub fn count(mut self, count: Count) -> Self {
        self.count = count;
        self
    }

    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    /// Takes what is dragged over the row, as long as it is a `T`; the row shows it can.
    pub fn on_drop<T: 'static>(mut self, handler: impl Fn(&T, &mut Window, &mut App) + 'static) -> Self {
        let handler = Rc::new(handler);
        self.drop_target = Some(Rc::new(move |_| {
            let handler = handler.clone();
            div()
                .drag_over::<T>(|over, _, _, cx| over.bg(cx.theme().tokens.drop_target))
                .on_drop(move |dropped: &T, window, cx| handler(dropped, window, cx))
        }));
        self
    }

    /// "Inbox, 12 unread", "Drafts, 2", or just the name when there is nothing to count.
    pub fn accessibility_label(&self) -> SharedString {
        match (self.count, self.count.shown()) {
            (Count::Unread(_), Some(unread)) => format!("{}, {unread} unread", self.name).into(),
            (_, Some(total)) => format!("{}, {total}", self.name).into(),
            (_, None) => self.name.clone(),
        }
    }

    /// The sidebar item: a 32 px row with a `mute` icon and a 14/400 label, and the active row a
    /// `selected` pill with a `cta` icon and its label at 600 in `ink`.
    pub fn item(self, cx: &App) -> SidebarMenuItem {
        let row = self;
        let count: Option<SharedString> = row.count.shown().map(|count| count.to_string().into());
        let target = row.drop_target.clone();
        let active_label = StyleRefinement::default().font_weight(FontWeight::SEMIBOLD);
        let theme = cx.theme();
        let (icon_colour, count_colour) = match row.active {
            true => (theme.primary, theme.foreground),
            false => (theme.muted_foreground, theme.muted_foreground),
        };
        SidebarMenuItem::new(row.name.clone())
            .id(row.id.clone())
            .accessibility_label(row.accessibility_label())
            .icon(Icon::new(row.icon).text_color(icon_colour))
            .min_h(theme::sidebar_row_height())
            .text_role(TextRole::List)
            .active(row.active)
            .when(row.active, |item| item.label_style(active_label))
            .when(count.is_some() || target.is_some(), |item| {
                item.suffix(move |_, cx| {
                    let count = div()
                        .text_role(TextRole::Meta)
                        .font_weight(FontWeight::NORMAL)
                        .text_color(count_colour)
                        .children(count.clone());
                    match &target {
                        Some(target) => target(cx)
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_end()
                            .rounded(cx.theme().radius)
                            .child(count),
                        None => div().child(count),
                    }
                })
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unread_mail_is_part_of_the_name_read_aloud() {
        let row = MailboxRow::new("Inbox", IconName::Inbox).unread(12);
        assert_eq!(row.accessibility_label(), "Inbox, 12 unread");
    }

    #[test]
    fn a_total_is_read_aloud_without_unread() {
        let row = MailboxRow::new("Drafts", IconName::FilePen).count(Count::Total(2));
        assert_eq!(row.accessibility_label(), "Drafts, 2");
    }

    #[test]
    fn a_mailbox_with_nothing_unread_is_just_its_name() {
        assert_eq!(
            MailboxRow::new("Sent", IconName::Send).accessibility_label(),
            "Sent"
        );
    }
}
