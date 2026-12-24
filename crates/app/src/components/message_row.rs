use gpui_kit::assets::IconName;
use gpui_kit::component::list::ListItem;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, Theme, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, Div, ElementId, FontWeight, Hsla, InteractiveElement as _, IntoElement,
    ParentElement as _, RenderOnce, SharedString, Styled as _, TestSupportExt as _, Window, div,
    prelude::FluentBuilder as _,
};

use super::Avatar;
use crate::theme::{self, StyledText as _, TextRole};

pub use engine::Density;

/// A message in a list (docs/DESIGN.md, "List row"). Unread is shown by weight, ink and the
/// unread dot; the leading lane holds the sender's avatar (comfortable) or the dot (compact), and
/// a check in its place once the row is checked, so the text never moves.
#[derive(IntoElement, Debug, Clone, PartialEq)]
pub struct MessageRow {
    sender: SharedString,
    address: SharedString,
    count: usize,
    subject: SharedString,
    snippet: SharedString,
    label: Option<SharedString>,
    date: SharedString,
    unread: bool,
    flagged: bool,
    checked: bool,
    cursor: bool,
    focused: bool,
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
            address: SharedString::default(),
            count: 1,
            subject: subject.into(),
            snippet: SharedString::default(),
            label: None,
            date: date.into(),
            unread: false,
            flagged: false,
            checked: false,
            cursor: false,
            focused: false,
            density: Density::default(),
        }
    }

    /// The sender's address, which picks the avatar's tint. The sender's name stands in for it
    /// until it is set.
    pub fn address(mut self, address: impl Into<SharedString>) -> Self {
        self.address = address.into();
        self
    }

    /// How many messages the row's thread holds.
    pub fn count(mut self, count: usize) -> Self {
        self.count = count;
        self
    }

    pub fn snippet(mut self, snippet: impl Into<SharedString>) -> Self {
        self.snippet = snippet.into();
        self
    }

    /// A label chip at the end of a comfortable row's second line.
    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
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

    /// The selected row: the `selected` fill and an `ink` bar inside its left edge.
    pub fn cursor(mut self, cursor: bool) -> Self {
        self.cursor = cursor;
        self
    }

    /// Whether the row carries keyboard focus, drawn as the focus ring.
    pub fn focused(mut self, focused: bool) -> Self {
        self.focused = focused;
        self
    }

    pub fn density(mut self, density: Density) -> Self {
        self.density = density;
        self
    }

    /// The colour and weight of the sender and subject: `ink` at 600 when unread, `mute` at 400
    /// once read. The time takes the colour too.
    pub fn emphasis(&self, theme: &Theme) -> (Hsla, FontWeight) {
        if self.unread {
            (theme.foreground, FontWeight::SEMIBOLD)
        } else {
            (theme.muted_foreground, FontWeight::NORMAL)
        }
    }

    /// The thread count after the sender, "· 3", or nothing for a single message.
    fn count_label(&self) -> Option<SharedString> {
        (self.count > 1).then(|| format!("· {}", self.count).into())
    }

    /// What assistive technology reads for the row: "Unread, Flagged, Ada Lovelace, 3 messages,
    /// Invoice 7, 18:00".
    pub fn accessibility_label(&self) -> SharedString {
        let checked = if self.checked { "Selected, " } else { "" };
        let unread = if self.unread { "Unread, " } else { "" };
        let flagged = if self.flagged { "Flagged, " } else { "" };
        let count = match self.count {
            0 | 1 => String::new(),
            count => format!("{count} messages, "),
        };
        format!(
            "{checked}{unread}{flagged}{}, {count}{}, {}",
            self.sender, self.subject, self.date
        )
        .into()
    }

    /// The row inside a list item under `id`, which draws hover.
    pub fn list_item(self, id: impl Into<ElementId>) -> ListItem {
        ListItem::new(id)
            .p_0()
            .accessibility_label(self.accessibility_label())
            .child(self)
    }

    /// The leading lane: the avatar with the unread dot in the gutter before it (comfortable), or the dot
    /// alone (compact), and the check in their place once the row is checked.
    fn lane(&self, theme: &Theme) -> Div {
        let dot = || {
            div()
                .id("unread-dot")
                .test_support()
                .size(theme::unread_dot_size())
                .rounded(theme.radius_full())
                .bg(theme.primary)
        };
        let address = if self.address.is_empty() {
            &self.sender
        } else {
            &self.address
        };
        match self.density {
            Density::Comfortable => div()
                .relative()
                .flex_shrink_0()
                .size(theme::avatar_size())
                .map(|lane| {
                    if self.checked {
                        lane.child(
                            h_flex()
                                .size_full()
                                .justify_center()
                                .rounded(theme.radius_full())
                                .bg(theme.foreground)
                                .child(Icon::new(IconName::Check).small().text_color(theme.background)),
                        )
                    } else {
                        lane.child(Avatar::new(&self.sender, address))
                    }
                })
                .when(self.unread, |lane| {
                    let gutter = theme.spacing_tokens().md;
                    lane.child(
                        h_flex()
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .left(-gutter)
                            .w(gutter)
                            .justify_center()
                            .child(dot()),
                    )
                }),
            Density::Compact => h_flex()
                .flex_shrink_0()
                .w(theme::dot_lane_width())
                .justify_center()
                .map(|lane| match (self.checked, self.unread) {
                    (true, _) => lane.child(
                        Icon::new(IconName::Check)
                            .xsmall()
                            .flex_shrink_0()
                            .text_color(theme.foreground),
                    ),
                    (false, true) => lane.child(dot()),
                    (false, false) => lane,
                }),
        }
    }
}

impl RenderOnce for MessageRow {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let (ink, weight) = self.emphasis(theme);
        let lane = self.lane(theme);
        let sender = h_flex()
            .min_w_0()
            .gap(space.xs)
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(ink)
                    .font_weight(weight)
                    .child(self.sender.clone()),
            )
            .when_some(self.count_label(), |sender, count| {
                sender.child(
                    div()
                        .flex_shrink_0()
                        .text_role(TextRole::Meta)
                        .text_color(theme.muted_foreground)
                        .child(count),
                )
            });
        let flag = h_flex()
            .flex_shrink_0()
            .w(theme::flag_slot_width())
            .justify_center()
            .when(self.flagged, |slot| {
                slot.child(Icon::new(IconName::Flag).xsmall().text_color(theme.foreground))
            });
        let time = h_flex()
            .id("message-time")
            .test_support()
            .flex_shrink_0()
            .min_w(theme::time_slot_width())
            .justify_end()
            .text_role(TextRole::Meta)
            .text_color(ink)
            .child(self.date.clone());
        let summary = h_flex()
            .flex_1()
            .min_w_0()
            .flex_wrap()
            .h(TextRole::List.line_height())
            .overflow_hidden()
            .gap(space.sm)
            .child(
                div()
                    .id("message-subject")
                    .test_support()
                    .min_w_0()
                    .when(
                        self.density == Density::Comfortable && !self.snippet.is_empty(),
                        |subject| subject.max_w(theme::subject_max_width()),
                    )
                    .truncate()
                    .text_color(ink)
                    .font_weight(weight)
                    .child(self.subject.clone()),
            )
            .when(!self.snippet.is_empty(), |summary| {
                summary.child(
                    div()
                        .id("message-snippet")
                        .test_support()
                        .flex_1()
                        .min_w(theme::snippet_min_width())
                        .truncate()
                        .text_role(TextRole::Chrome)
                        .text_color(theme.muted_foreground)
                        .child(format!("— {}", self.snippet)),
                )
            });
        let text: AnyElement =
            match self.density {
                Density::Comfortable => v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(space.xs)
                    .child(
                        h_flex()
                            .gap(space.sm)
                            .child(sender.flex_1())
                            .child(flag)
                            .child(time),
                    )
                    .child(h_flex().gap(space.sm).child(summary).when_some(
                        self.label.clone(),
                        |line, label| {
                            line.child(
                                h_flex()
                                    .id("label-chip")
                                    .test_support()
                                    .flex_shrink_0()
                                    .h(theme::chip_height())
                                    .px(space.sm)
                                    .rounded(theme::chip_radius())
                                    .bg(theme.secondary)
                                    .text_role(TextRole::Chip)
                                    .text_color(theme.foreground)
                                    .child(label),
                            )
                        },
                    ))
                    .into_any_element(),
                Density::Compact => h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(space.md)
                    .child(
                        sender
                            .w(theme::sender_column_width())
                            .max_w(theme::sender_column_max_width())
                            .flex_shrink_0(),
                    )
                    .child(summary)
                    .child(h_flex().flex_shrink_0().gap(space.sm).child(flag).child(time))
                    .into_any_element(),
            };

        h_flex()
            .relative()
            .w_full()
            .h(theme::message_row_height(self.density))
            .px(space.md)
            .gap(match self.density {
                Density::Comfortable => space.md,
                Density::Compact => space.sm,
            })
            .text_role(TextRole::List)
            .when(self.checked, |row| row.bg(theme.list_hover))
            .when(self.cursor, |row| {
                row.bg(theme::selected_fill(theme)).child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .bottom_0()
                        .w(theme::cursor_bar_width())
                        .bg(theme.foreground),
                )
            })
            .when(self.focused, |row| {
                row.child(div().absolute().inset_0().border_2().border_color(theme.ring))
            })
            .child(lane)
            .child(
                div()
                    .id("message-text")
                    .test_support()
                    .flex_1()
                    .min_w_0()
                    .child(text),
            )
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
    fn a_thread_count_reads_as_a_dot_and_the_count() {
        let row = MessageRow::new("Ada Lovelace", "Invoice 7", "18:00").count(3);
        assert_eq!(row.count_label().as_deref(), Some("· 3"));
        assert_eq!(
            row.accessibility_label(),
            "Ada Lovelace, 3 messages, Invoice 7, 18:00"
        );
    }

    #[test]
    fn a_single_message_has_no_count() {
        assert_eq!(MessageRow::new("a", "b", "c").count(1).count_label(), None);
        assert_eq!(MessageRow::new("a", "b", "c").count(0).count_label(), None);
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
