use gpui_kit::component::{ActiveTheme as _, Theme, h_flex, v_flex};
use gpui_kit::{
    App, Div, InteractiveElement as _, IntoElement, ParentElement as _, RenderOnce,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window, div, relative,
};

use super::Density;
use crate::theme::{self, TextRole};

/// Enough rows to fill the list at either density in the tallest window it is drawn in.
const ROWS: usize = 32;
/// How much of the row's second line the subject's bar fills.
const SUBJECT_SHARE: f32 = 0.7;

/// A flat `field` bar standing in for a value as tall as `role`'s text, with no shimmer
/// (docs/DESIGN.md, "Loading").
pub fn loading_bar(role: TextRole, theme: &Theme) -> Div {
    div()
        .flex_shrink_0()
        .h(role.size())
        .rounded(theme.radius)
        .bg(theme.skeleton)
}

/// The message list before its first rows arrive: bars where each row's sender, time and subject
/// will be, rows at their real height and pitch. Each row is the element `loading-row`.
#[derive(IntoElement)]
pub struct LoadingRows {
    density: Density,
}

impl LoadingRows {
    pub fn new(density: Density) -> Self {
        Self { density }
    }
}

impl RenderOnce for LoadingRows {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let line = || h_flex().h(TextRole::List.line_height()).gap(space.sm);
        let sender = || loading_bar(TextRole::List, theme).w(theme::sender_column_width());
        let time = || loading_bar(TextRole::Meta, theme).w(theme::time_slot_width());
        let row = |index: usize| {
            let row = h_flex()
                .id(("loading-row", index))
                .test_support()
                .w_full()
                .h(theme::message_row_height(self.density))
                .flex_shrink_0()
                .px(space.md);
            match self.density {
                Density::Comfortable => row
                    .gap(space.md)
                    .child(
                        div()
                            .flex_shrink_0()
                            .size(theme::avatar_size())
                            .rounded(theme.radius_full())
                            .bg(theme.skeleton),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(space.xs)
                            .child(line().child(sender()).child(div().flex_1()).child(time()))
                            .child(
                                line().child(loading_bar(TextRole::List, theme).w(relative(SUBJECT_SHARE))),
                            ),
                    ),
                Density::Compact => row
                    .gap(space.sm)
                    .child(div().flex_shrink_0().w(theme::dot_lane_width()))
                    .child(
                        line()
                            .flex_1()
                            .min_w_0()
                            .gap(space.md)
                            .child(sender())
                            .child(loading_bar(TextRole::List, theme).flex_1())
                            .child(time()),
                    ),
            }
        };
        v_flex()
            .id("loading-rows")
            .test_support()
            .aria_label("Loading messages")
            .size_full()
            .overflow_hidden()
            .children((0..ROWS).map(row))
    }
}
