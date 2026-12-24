use engine::Provider;
use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, h_flex};
use gpui_kit::{
    App, InteractiveElement as _, IntoElement as _, ParentElement as _, SharedString, Styled as _,
    TestSupportExt as _, Window, div, img,
};

use super::page_button;
use crate::assets::provider_logo;
use crate::theme::sign_in::{SignInColours, sign_in_logo};
use crate::theme::{self, StyledText as _, TextRole};

/// How far a sign-in in the browser is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BrowserSignIn {
    Ready,
    /// The provider's page is open in the browser.
    Waiting,
    /// The provider let the user in, and the mail server is being asked.
    Checking,
}

/// The button that signs in at `provider` in the browser: its logo on its own colours, with a label
/// it approves. The logo belongs to that label only, so the button that waits has none.
pub(crate) fn provider_button(
    id: &'static str,
    provider: Provider,
    progress: BrowserSignIn,
    window: &Window,
    cx: &App,
) -> Button {
    let name = provider.name();
    match progress {
        BrowserSignIn::Waiting => return page_button(id, format!("Waiting for {name}…"), true, cx),
        BrowserSignIn::Checking => return page_button(id, "Signing in…", true, cx),
        BrowserSignIn::Ready => {}
    }
    let theme = cx.theme();
    let colours = SignInColours::of(provider, theme);
    let (hover, pressed) = colours.hover_and_pressed();
    let (side, gap) = sign_in_logo(provider);
    let label = SharedString::from(format!("Sign in with {name}"));
    let variant = ButtonCustomVariant::new(cx)
        .color(colours.stroke)
        .foreground(colours.ink)
        .hover(hover)
        .active(pressed);
    Button::new(id)
        .custom(variant)
        .h(theme::form_control_height())
        .px(theme.spacing_tokens().md)
        .rounded(theme::accounts::control_radius())
        .bg(colours.fill)
        .border_1()
        .border_color(colours.stroke)
        .accessibility_label(label.clone())
        .child(
            h_flex()
                .gap(gap)
                .child(
                    div()
                        .id("provider-logo")
                        .test_support()
                        .flex_none()
                        .size(side)
                        .child(img(provider_logo(provider, window.scale_factor())).size_full()),
                )
                .child(div().text_role(TextRole::Label).child(label))
                .into_any_element(),
        )
}
