use gpui_kit::assets::IconName;
use gpui_kit::component::list::ListItem;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, Theme, h_flex, v_flex};
use gpui_kit::{
    App, ElementId, FontWeight, Hsla, IntoElement, ParentElement as _, RenderOnce, SharedString, Styled as _,
    Window, div, prelude::FluentBuilder as _,
};

use crate::theme::{self, StyledText as _, TextRole};

pub use engine::Density;

/// A message in a list. Unread is shown by weight, ink and a dot in the accent colour, flagged by
/// a flag beside the date.
#[derive(IntoElement)]
pub struct MessageRow {
    sender: SharedString,
    subject: SharedString,
    snippet: SharedString,
    date: SharedString,
    unread: bool,
    flagged: bool,
    checked: bool,
    cursor: bool,
    density: Density,
}

impl MessageRow {
    pub fn new(
        sender: impl Into<SharedString>,
        subject: impl Into<SharedString>,
        date: impl Into<SharedString>,
    ) -> Self {
        Self {
            sender: sender.into(),
            subject: subject.into(),
            snippet: SharedString::default(),
            date: date.into(),
            unread: false,
            flagged: false,
            checked: false,
            cursor: false,
            density: Density::default(),
        }
    }

    pub fn snippet(mut self, snippet: impl Into<SharedString>) -> Self {
        self.snippet = snippet.into();
        self
    }

    pub fn unread(mut self, unread: bool) -> Self {
        self.unread = unread;
        self
    }

    pub fn flagged(mut self, flagged: bool) -> Self {
        self.flagged = flagged;
        self
    }

    /// Marked for an action on several messages at once.
    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }

    /// The selected row: filled with the opaque `selected` role over the list item's own hover
    /// fill.
    pub fn cursor(mut self, cursor: bool) -> Self {
        self.cursor = cursor;
        self
    }

    pub fn density(mut self, density: Density) -> Self {
        self.density = density;
        self
    }

    /// The colour and weight of the sender and subject: `ink` at 600 when unread, `mute` at 400
    /// once read. The date takes the colour too.
    pub fn emphasis(&self, theme: &Theme) -> (Hsla, FontWeight) {
        if self.unread {
            (theme.foreground, FontWeight::SEMIBOLD)
        } else {
            (theme.muted_foreground, FontWeight::NORMAL)
        }
    }

    /// What assistive technology reads for the row: "Unread, Flagged, Ada Lovelace, Invoice 7,
    /// 18:00".
    pub fn accessibility_label(&self) -> SharedString {
        let checked = if self.checked { "Selected, " } else { "" };
        let unread = if self.unread { "Unread, " } else { "" };
        let flagged = if self.flagged { "Flagged, " } else { "" };
        format!(
            "{checked}{unread}{flagged}{}, {}, {}",
            self.sender, self.subject, self.date
        )
        .into()
    }

    /// The row inside a list item under `id`, which draws hover and selection.
    pub fn list_item(self, id: impl Into<ElementId>, cx: &App) -> ListItem {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let cursor = self.cursor;
        ListItem::new(id)
            .when(self.checked, |item| item.bg(theme.list_hover))
            .when(cursor, |item| {
                item.child(div().absolute().inset_0().bg(theme::selected_fill(theme)))
            })
            .accessibility_label(self.accessibility_label())
            .py(space.sm)
            .px(space.md)
            .child(self)
    }
}

impl RenderOnce for MessageRow {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let (ink, weight) = self.emphasis(theme);
        let sender = || {
            h_flex()
                .min_w_0()
                .gap(space.xs)
                .when(self.checked, |sender| {
                    sender.child(
                        Icon::new(IconName::Check)
                            .xsmall()
                            .flex_shrink_0()
                            .text_color(theme.primary),
                    )
                })
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(ink)
                        .font_weight(weight)
                        .child(self.sender.clone()),
                )
        };
        let date = h_flex()
            .flex_shrink_0()
            .gap(space.xs)
            .text_role(TextRole::Meta)
            .text_color(ink)
            .when(self.flagged, |date| {
                date.child(Icon::new(IconName::Flag).xsmall().text_color(theme.primary))
            })
            .child(self.date.clone());
        let summary = h_flex()
            .flex_wrap()
            .h(TextRole::List.line_height())
            .overflow_hidden()
            .gap(space.sm)
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(ink)
                    .font_weight(weight)
                    .child(self.subject.clone()),
            )
            .when(!self.snippet.is_empty(), |summary| {
                summary.child(
                    div()
                        .flex_1()
                        .min_w(theme::snippet_min_width())
                        .truncate()
                        .text_role(TextRole::Chrome)
                        .text_color(theme.muted_foreground)
                        .child(self.snippet.clone()),
                )
            });
        let unread_lane = h_flex()
            .w(theme::unread_dot_size())
            .h(TextRole::List.line_height())
            .flex_shrink_0()
            .when(self.unread, |lane| {
                lane.child(
                    div()
                        .size(theme::unread_dot_size())
                        .rounded(theme.radius_full())
                        .bg(theme.primary),
                )
            });

        h_flex()
            .items_start()
            .gap(space.sm)
            .text_role(TextRole::List)
            .child(unread_lane)
            .child(match self.density {
                Density::Comfortable => v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(h_flex().gap(space.sm).child(sender().flex_1()).child(date))
                    .child(summary),
                Density::Compact => h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(space.md)
                    .child(sender().w(theme::sender_column_width()).flex_shrink_0())
                    .child(summary.flex_1().min_w_0())
                    .child(date),
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unread_rows_say_so_first() {
        let row = MessageRow::new("Ada Lovelace", "Invoice 7", "18:00").unread(true);
        assert_eq!(
            row.accessibility_label(),
            "Unread, Ada Lovelace, Invoice 7, 18:00"
        );
    }

    #[test]
    fn checked_rows_say_so_first() {
        let row = MessageRow::new("Ada Lovelace", "Invoice 7", "18:00")
            .unread(true)
            .checked(true);
        assert_eq!(
            row.accessibility_label(),
            "Selected, Unread, Ada Lovelace, Invoice 7, 18:00"
        );
    }

    #[test]
    fn flagged_rows_say_so() {
        let row = MessageRow::new("Ada Lovelace", "Invoice 7", "18:00").flagged(true);
        assert_eq!(
            row.accessibility_label(),
            "Flagged, Ada Lovelace, Invoice 7, 18:00"
        );
    }

    #[test]
    fn read_rows_leave_the_state_out() {
        let row = MessageRow::new("Ada Lovelace", "Invoice 7", "Dec 8").snippet("Your invoice is ready");
        assert_eq!(row.accessibility_label(), "Ada Lovelace, Invoice 7, Dec 8");
    }

    #[test]
    fn rows_start_without_the_cursor() {
        assert!(!MessageRow::new("a", "b", "c").cursor);
        assert!(MessageRow::new("a", "b", "c").cursor(true).cursor);
    }

    #[test]
    fn rows_start_comfortable() {
        assert_eq!(MessageRow::new("a", "b", "c").density, Density::Comfortable);
    }
}
