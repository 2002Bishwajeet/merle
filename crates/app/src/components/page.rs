//! What the pages on the sheet that ask one thing at a time are built from: the account pages.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _, h_flex, v_flex,
};
use gpui_kit::{
    App, ClickEvent, Div, Entity, Focusable as _, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled, TestSupportExt as _, Window, div,
    prelude::FluentBuilder as _,
};

use super::{Avatar, muted_line};
use crate::mail::AccountState;
use crate::theme::{self, StyledText as _, TextRole};

/// A page's title and the line under it.
pub(crate) fn page_heading(title: impl Into<SharedString>, note: Option<SharedString>, cx: &App) -> Div {
    let theme = cx.theme();
    let title = title.into();
    v_flex()
        .gap(theme.spacing_tokens().xs)
        .child(
            div()
                .id("page-title")
                .test_support()
                .aria_label(title.clone())
                .text_role(TextRole::ViewTitle)
                .child(title),
        )
        .children(note.map(|note| {
            div()
                .text_role(TextRole::List)
                .text_color(theme.muted_foreground)
                .child(note)
        }))
}

/// A page's primary button. While `busy` it is quiet and can't be pressed again.
pub(crate) fn page_button(id: &'static str, label: impl Into<SharedString>, busy: bool, cx: &App) -> Button {
    let theme = cx.theme();
    Button::new(id)
        .primary()
        .h(theme::form_control_height())
        .px(theme.spacing_tokens().lg)
        .rounded(theme::accounts::control_radius())
        .label(label.into())
        .disabled(busy)
        .when(busy, |button| {
            button.bg(theme.muted).text_color(theme.muted_foreground)
        })
}

/// The button beside the primary one that leaves without doing it.
pub(crate) fn page_cancel(id: &'static str, cx: &App) -> Button {
    Button::new(id)
        .ghost()
        .h(theme::form_control_height())
        .px(cx.theme().spacing_tokens().lg)
        .rounded(theme::accounts::control_radius())
        .label(text!("dialog.cancel"))
}

/// A small outline button, for the fix in a row and the second choices of a page.
pub(crate) fn small_button(id: impl Into<SharedString>, label: impl Into<SharedString>, cx: &App) -> Button {
    let theme = cx.theme();
    Button::new(id.into())
        .outline()
        .h(theme::control_height())
        .px(theme.spacing_tokens().md)
        .rounded(theme::accounts::small_radius())
        .border_color(theme::accounts::button_edge(theme))
        .label(label.into())
}

/// The one filled button of a row, for what it asks of the user first.
pub(crate) fn first_button(id: impl Into<SharedString>, label: impl Into<SharedString>, cx: &App) -> Button {
    Button::new(id.into())
        .primary()
        .h(theme::control_height())
        .px(cx.theme().spacing_tokens().md)
        .rounded(theme::accounts::small_radius())
        .label(label.into())
}

/// A page's text field on `field`, ringed in `cta` while it is typed in and in `error` while it is
/// `wrong`. A `big` one is alone on its page.
pub(crate) fn page_field(
    state: &Entity<InputState>,
    big: bool,
    wrong: bool,
    window: &Window,
    cx: &App,
) -> Input {
    let theme = cx.theme();
    let space = theme.spacing_tokens();
    let edge = match (wrong, state.focus_handle(cx).is_focused(window)) {
        (true, _) => theme.danger,
        (false, true) => theme.primary,
        (false, false) => theme.muted,
    };
    let (height, padding, role) = match big {
        true => (theme::onboarding_input_height(), space.lg, TextRole::StepNote),
        false => (theme::form_control_height(), space.md, TextRole::List),
    };
    let input = Input::new(state)
        .large()
        .focus_bordered(false)
        .bg(theme.muted)
        .border(theme::accounts::field_ring())
        .border_color(edge)
        .rounded(theme::accounts::control_radius())
        .px(padding)
        .text_size(role.size());
    Styled::h(input, height)
}

/// What went wrong, in `error`, under the field it is about.
pub(crate) fn error_line(message: impl Into<SharedString>, cx: &App) -> Div {
    let theme = cx.theme();
    h_flex()
        .items_start()
        .gap(theme.spacing_tokens().sm)
        .text_role(TextRole::Chrome)
        .text_color(theme.danger)
        .child(
            Icon::new(IconName::CircleAlert)
                .flex_shrink_0()
                .size(TextRole::Chrome.line_height()),
        )
        .child(div().flex_1().min_w_0().child(message.into()))
}

/// A card between a page's questions: `icon`, a title, what to do about it, and more under them.
pub(crate) fn note_card(
    icon: Icon,
    title: impl Into<SharedString>,
    text: impl Into<SharedString>,
    cx: &App,
) -> (Div, Div) {
    let theme = cx.theme();
    let space = theme.spacing_tokens();
    let card = h_flex()
        .items_start()
        .gap(space.sm)
        .p(space.md)
        .pr(space.lg)
        .border_1()
        .border_color(theme.border)
        .rounded(theme::accounts::note_radius())
        .child(
            icon.flex_shrink_0()
                .size(TextRole::Label.line_height())
                .py(space.xxs),
        );
    let words = v_flex()
        .flex_1()
        .min_w_0()
        .items_start()
        .gap(space.xs)
        .child(
            div()
                .text_role(TextRole::List)
                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                .child(title.into()),
        )
        .child(
            div()
                .text_role(TextRole::List)
                .text_color(theme.muted_foreground)
                .child(text.into()),
        );
    (card, words)
}

/// One of a few choices side by side on a [`choices`] track; the chosen one is a `sheet` tile with
/// a `cta` edge.
pub(crate) fn choice(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    chosen: bool,
    cx: &App,
) -> Button {
    let theme = cx.theme();
    let (fill, edge, text) = match chosen {
        true => (theme.background, theme.primary, theme.foreground),
        false => (theme.muted, theme.muted, theme.muted_foreground),
    };
    Button::new(id.into())
        .ghost()
        .flex_auto()
        .h_full()
        .px(theme.spacing_tokens().sm)
        .rounded(theme::accounts::small_radius())
        .border_1()
        .border_color(edge)
        .bg(fill)
        .text_color(text)
        .selected(chosen)
        .label(label.into())
}

/// The `field` track [`choice`]s sit on.
pub(crate) fn choices(cx: &App) -> Div {
    let theme = cx.theme();
    h_flex()
        .items_stretch()
        .p(theme::accounts::choice_inset())
        .bg(theme.muted)
        .rounded(theme::accounts::control_radius())
}

/// `field` under its label: a heading of its own, or `quiet` in a form of several.
pub(crate) fn labelled_field(
    label: impl Into<SharedString>,
    quiet: bool,
    field: impl IntoElement,
    cx: &App,
) -> Div {
    let (space, label) = (cx.theme().spacing_tokens(), label.into());
    v_flex()
        .min_w_0()
        .gap(if quiet { space.xs } else { space.sm })
        .child(match quiet {
            true => muted_line(label, cx),
            false => div().text_role(TextRole::Label).child(label),
        })
        .child(field)
}

/// The account's letter and, quietly beside it, the offer of a photo, on a setup page. `None` while
/// none is offered.
pub(crate) fn photo_offer(
    state: &AccountState,
    id: &'static str,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Option<Div> {
    let letter = state.photo_offer()?;
    let (_, size) = theme::accounts::menu_avatars();
    Some(
        h_flex()
            .gap(cx.theme().spacing_tokens().md)
            .child(Avatar::new(&letter, &state.email()).diameter(size))
            .child(
                Button::new(id)
                    .ghost()
                    .h(theme::control_height())
                    .rounded(theme::accounts::small_radius())
                    .label(text!("accounts.add_photo"))
                    .on_click(on_click),
            ),
    )
}
