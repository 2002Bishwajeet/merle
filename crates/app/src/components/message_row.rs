use gpui_kit::assets::IconName;
use gpui_kit::component::list::ListItem;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, Theme, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, Div, ElementId, FontWeight, Hsla, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, RenderOnce, SharedString, Styled, TestSupportExt as _, Window, div,
    prelude::FluentBuilder as _,
};

use super::Avatar;
use crate::theme::{self, StyledText as _, TextRole};

pub use engine::Density;

/// The hover group of a message row, whose meta gives way to buttons.
pub(crate) const ROW_GROUP: &str = "message-row";

/// Marks a draft the server doesn't have.
const KEPT_HERE: &str = "On this computer";

/// A message in a list (docs/DESIGN.md, "List row"). Unread is shown by weight, ink and the
/// unread dot in its own lane. A check covers the avatar (comfortable) or the dot (compact) once
/// the row is checked, and every edge is drawn over the row, so no state moves the text.
#[derive(IntoElement, Debug, Clone, PartialEq)]
pub struct MessageRow {
    sender: SharedString,
    address: SharedString,
    count: usize,
    subject: SharedString,
    snippet: SharedString,
    label: Option<SharedString>,
    kept_here: bool,
    date: SharedString,
    unread: bool,
    flagged: bool,
    checked: bool,
    joined: (bool, bool),
    selecting: bool,
    cursor: bool,
    list_focused: bool,
    focused: bool,
    actions: bool,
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
            kept_here: false,
            date: date.into(),
            unread: false,
            flagged: false,
            checked: false,
            joined: (false, false),
            selecting: false,
            cursor: false,
            list_focused: false,
            focused: false,
            actions: false,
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

    /// Whether only this computer has the draft: said by a chip in a comfortable row and a glyph
    /// before a compact row's time.
    pub fn kept_here(mut self, kept_here: bool) -> Self {
        self.kept_here = kept_here;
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

    /// Whether the rows `above` and `below` are checked too: the corners between them are square,
    /// so checked neighbours read as one block.
    pub fn joined(mut self, above: bool, below: bool) -> Self {
        self.joined = (above, below);
        self
    }

    /// Whether any row of the list is checked: the reader then lists those, so no row is drawn open.
    pub fn selecting(mut self, selecting: bool) -> Self {
        self.selecting = selecting;
        self
    }

    /// The row the cursor is on, drawn open: on the reader's paper with an edge.
    pub fn cursor(mut self, cursor: bool) -> Self {
        self.cursor = cursor;
        self
    }

    /// Whether the list has the keyboard, which turns the cursor's edge `cta`.
    pub fn list_focused(mut self, list_focused: bool) -> Self {
        self.list_focused = list_focused;
        self
    }

    /// Whether a key moved the cursor here, which draws its edge at full strength.
    pub fn focused(mut self, focused: bool) -> Self {
        self.focused = focused;
        self
    }

    /// Whether buttons are laid over the row's meta while the pointer is on it.
    pub(crate) fn actions(mut self, actions: bool) -> Self {
        self.actions = actions;
        self
    }

    pub fn density(mut self, density: Density) -> Self {
        self.density = density;
        self
    }

    /// The weight of the sender and subject: 600 when unread, 400 once read.
    pub fn weight(&self) -> FontWeight {
        if self.unread {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::NORMAL
        }
    }

    /// The thread count after the sender, or nothing for a single message.
    fn count_label(&self) -> Option<SharedString> {
        (self.count > 1).then(|| self.count.to_string().into())
    }

    /// What assistive technology reads for the row: "Unread, Flagged, Ada Lovelace, 3 messages,
    /// Invoice 7, 18:00".
    pub fn accessibility_label(&self) -> SharedString {
        let checked = if self.checked { "Selected, " } else { "" };
        let unread = if self.unread { "Unread, " } else { "" };
        let flagged = if self.flagged { "Flagged, " } else { "" };
        let kept_here = match self.kept_here {
            true => format!("{KEPT_HERE}, "),
            false => String::new(),
        };
        let count = match self.count {
            0 | 1 => String::new(),
            count => format!("{count} messages, "),
        };
        format!(
            "{checked}{unread}{flagged}{kept_here}{}, {count}{}, {}",
            self.sender, self.subject, self.date
        )
        .into()
    }

    /// The row inside a list item under `id`, which draws hover.
    pub fn list_item(self, id: impl Into<ElementId>, cx: &App) -> ListItem {
        let radius = self.radius(cx.theme());
        self.corners(ListItem::new(id), radius)
            .p_0()
            .accessibility_label(self.accessibility_label())
            .child(self)
    }

    fn radius(&self, theme: &Theme) -> Pixels {
        match self.density {
            Density::Comfortable => theme.radius_lg,
            Density::Compact => theme.radius,
        }
    }

    fn corners<E: Styled>(&self, element: E, radius: Pixels) -> E {
        let (above, below) = self.joined;
        let element = if above { element } else { element.rounded_t(radius) };
        if below { element } else { element.rounded_b(radius) }
    }

    /// The row's own fill, over the list item's: none where the item draws hover.
    pub(crate) fn fill(&self, theme: &Theme) -> Option<Hsla> {
        if self.checked {
            Some(theme::selected_fill(theme))
        } else if self.cursor && !self.selecting {
            Some(theme.background)
        } else if self.cursor {
            Some(theme.sidebar)
        } else {
            None
        }
    }

    /// The edge of the row the cursor is on. A checked row's sits inside its fill, so it never
    /// draws a line across the block it is joined into.
    fn edge(&self, theme: &Theme) -> Option<Div> {
        if !self.cursor || (self.selecting && !self.list_focused) {
            return None;
        }
        let radius = self.radius(theme);
        let edge = div()
            .absolute()
            .map(|edge| match self.checked {
                true => {
                    let (inset, radius) = theme::checked_focus_inset(radius);
                    edge.inset(inset).rounded(radius)
                }
                false => edge.inset_0().rounded(radius),
            })
            .map(|edge| match self.focused {
                true => edge.border_2(),
                false => edge.border_1(),
            })
            .border_color(match self.list_focused {
                true => theme.ring,
                false => theme.border,
            });
        Some(edge)
    }

    /// The unread dot, centred in the lane before the row's content, and in a checked compact row
    /// the check in its place.
    fn lane(&self, theme: &Theme) -> Div {
        let compact = self.density == Density::Compact;
        h_flex()
            .absolute()
            .left_0()
            .top_0()
            .bottom_0()
            .w(theme::dot_lane_width())
            .justify_center()
            .map(|lane| match (compact && self.checked, self.unread) {
                (true, _) => lane.child(check_disc(true, theme).size(theme::lane_check_size())),
                (false, true) => lane.child(
                    div()
                        .id("unread-dot")
                        .test_support()
                        .size(theme::unread_dot_size())
                        .rounded(theme.radius_full())
                        .bg(theme.primary),
                ),
                (false, false) => lane,
            })
    }

    fn avatar(&self, theme: &Theme) -> AnyElement {
        if self.checked {
            return check_disc(true, theme)
                .size(theme::avatar_size())
                .into_any_element();
        }
        let address = if self.address.is_empty() {
            &self.sender
        } else {
            &self.address
        };
        Avatar::new(&self.sender, address).into_any_element()
    }

    /// The flag and the time at the row's right edge, hidden under the buttons of a hovered row.
    fn meta(&self, theme: &Theme) -> Div {
        h_flex()
            .flex_shrink_0()
            .gap(theme.spacing_tokens().sm)
            .text_role(TextRole::Meta)
            .when(self.actions, |meta| {
                meta.group_hover(ROW_GROUP, gpui_kit::Styled::invisible)
            })
            .when(self.kept_here && self.density == Density::Compact, |meta| {
                meta.child(
                    div()
                        .id("kept-here-glyph")
                        .test_support()
                        .text_color(theme.muted_foreground)
                        .child(Icon::new(IconName::Monitor).xsmall()),
                )
            })
            .when(self.flagged, |meta| {
                meta.child(
                    Icon::new(IconName::StarFill)
                        .xsmall()
                        .text_color(theme.foreground),
                )
            })
            .child(
                div()
                    .id("message-time")
                    .test_support()
                    .text_color(match self.unread {
                        true => theme.foreground,
                        false => theme.muted_foreground,
                    })
                    .child(self.date.clone()),
            )
    }
}

/// A round check: `cta` once a row is checked, and an outline that offers it before.
pub(crate) fn check_disc(checked: bool, theme: &Theme) -> Div {
    let (fill, check) = match checked {
        true => (theme.primary, theme.primary_foreground),
        false => (theme.background, theme.primary),
    };
    h_flex()
        .flex_shrink_0()
        .justify_center()
        .rounded(theme.radius_full())
        .border_1()
        .border_color(theme.primary)
        .bg(fill)
        .child(Icon::new(IconName::Check).xsmall().text_color(check))
}

impl RenderOnce for MessageRow {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let weight = self.weight();
        let sender = h_flex()
            .min_w_0()
            .gap(space.sm)
            .child(
                div()
                    .min_w_0()
                    .truncate()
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
                    .truncate()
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
                        .child(self.snippet.clone()),
                )
            });
        let text: AnyElement = match self.density {
            Density::Comfortable => v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    h_flex()
                        .h(TextRole::List.line_height())
                        .gap(space.md)
                        .child(sender.flex_1())
                        .child(self.meta(theme)),
                )
                .child(
                    h_flex().gap(space.sm).child(summary).when_some(
                        self.label
                            .clone()
                            .or_else(|| self.kept_here.then(|| KEPT_HERE.into())),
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
                    ),
                )
                .into_any_element(),
            Density::Compact => h_flex()
                .flex_1()
                .min_w_0()
                .gap(space.sm)
                .child(
                    sender
                        .w(theme::sender_column_width())
                        .max_w(theme::sender_column_max_width())
                        .flex_shrink_0(),
                )
                .child(summary)
                .child(self.meta(theme))
                .into_any_element(),
        };

        let radius = self.radius(theme);
        self.corners(h_flex(), radius)
            .relative()
            .w_full()
            .h(theme::message_row_height(self.density))
            .pl(theme::dot_lane_width())
            .pr(space.md)
            .gap(space.md)
            .text_role(TextRole::List)
            .text_color(theme.foreground)
            .when_some(self.fill(theme), gpui_kit::Styled::bg)
            .child(self.lane(theme))
            .when(self.density == Density::Comfortable, |row| {
                row.child(self.avatar(theme))
            })
            .child(
                div()
                    .id("message-text")
                    .test_support()
                    .flex_1()
                    .min_w_0()
                    .child(text),
            )
            .children(self.edge(theme))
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
    fn a_row_kept_here_says_so() {
        let row = MessageRow::new("Ada Lovelace", "Invoice 7", "18:00").kept_here(true);
        assert_eq!(
            row.accessibility_label(),
            "On this computer, Ada Lovelace, Invoice 7, 18:00"
        );
    }

    #[test]
    fn read_rows_leave_the_state_out() {
        let row = MessageRow::new("Ada Lovelace", "Invoice 7", "Dec 8").snippet("Your invoice is ready");
        assert_eq!(row.accessibility_label(), "Ada Lovelace, Invoice 7, Dec 8");
    }

    #[test]
    fn a_thread_count_reads_as_the_bare_count() {
        let row = MessageRow::new("Ada Lovelace", "Invoice 7", "18:00").count(3);
        assert_eq!(row.count_label().as_deref(), Some("3"));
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
}
