use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, v_flex};
use gpui_kit::{
    App, Div, InteractiveElement as _, IntoElement, ParentElement as _, SharedString, Styled as _,
    TestSupportExt as _, div,
};

use crate::theme::{self, StyledText as _, TextRole};

/// An onboarding step's title and the note under it (docs/DESIGN.md "Onboarding").
pub fn step_heading(
    title: impl Into<SharedString>,
    note: Option<SharedString>,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    v_flex()
        .gap(theme.spacing_tokens().sm)
        .child(
            div()
                .id("step-title")
                .test_support()
                .text_role(TextRole::StepTitle)
                .child(title.into()),
        )
        .children(note.map(|note| {
            div()
                .text_role(TextRole::StepNote)
                .text_color(theme.muted_foreground)
                .child(note)
        }))
}

/// Onboarding's one primary button: a 48 px pill.
pub fn step_button(id: &'static str, label: impl Into<SharedString>) -> Button {
    let height = theme::onboarding_button_height();
    Button::new(id)
        .primary()
        .large()
        .self_start()
        .h(height)
        .px(theme::onboarding_button_padding())
        .rounded(height / 2.)
        .label(label.into())
}

/// A line of `mute` chrome text.
pub fn muted_line(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_role(TextRole::Chrome)
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}
