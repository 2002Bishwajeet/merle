use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::sidebar::SidebarMenuItem;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::{
    App, Div, ElementId, InteractiveElement as _, ParentElement as _, SharedString, Styled as _, Window, div,
    prelude::FluentBuilder as _,
};

use crate::theme::{StyledText as _, TextRole};

type DropTarget = Rc<dyn Fn(&App) -> Div>;

/// A mailbox in the sidebar with its unread count. Add it to a `SidebarMenu` with `.child(row)`.
pub struct MailboxRow {
    id: ElementId,
    name: SharedString,
    icon: IconName,
    unread: usize,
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
            unread: 0,
            active: false,
            drop_target: None,
        }
    }

    /// Names the row's element, for mailboxes of the same name in different accounts.
    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = id.into();
        self
    }

    pub fn unread(mut self, unread: usize) -> Self {
        self.unread = unread;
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

    /// "Inbox, 12 unread", or just the name when nothing is unread.
    pub fn accessibility_label(&self) -> SharedString {
        match self.unread {
            0 => self.name.clone(),
            unread => format!("{}, {unread} unread", self.name).into(),
        }
    }
}

impl From<MailboxRow> for SidebarMenuItem {
    fn from(row: MailboxRow) -> Self {
        let count: Option<SharedString> = (row.unread > 0).then(|| row.unread.to_string().into());
        let target = row.drop_target.clone();
        SidebarMenuItem::new(row.name.clone())
            .id(row.id.clone())
            .accessibility_label(row.accessibility_label())
            .icon(Icon::new(row.icon))
            .active(row.active)
            .when(count.is_some() || target.is_some(), |item| {
                item.suffix(move |_, cx| {
                    let count = div()
                        .text_role(TextRole::Meta)
                        .text_color(cx.theme().muted_foreground)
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
    fn a_mailbox_with_nothing_unread_is_just_its_name() {
        assert_eq!(
            MailboxRow::new("Sent", IconName::Send).accessibility_label(),
            "Sent"
        );
    }
}
