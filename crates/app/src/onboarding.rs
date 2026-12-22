//! The welcome card a profile without accounts opens on: step 1 of docs/DESIGN.md "Onboarding".

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, v_flex};
use gpui_kit::{
    App, Context, EventEmitter, FocusHandle, Focusable, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window,
    div, svg,
};

use crate::assets::MARK_WAVE_PATH;
use crate::theme::{self, StyledText as _, TextRole};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WelcomeEvent {
    AddAccount,
}

pub struct Welcome {
    button: FocusHandle,
}

impl EventEmitter<WelcomeEvent> for Welcome {}

impl Focusable for Welcome {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.button.clone()
    }
}

impl Welcome {
    /// Opens with the button focused, so Enter goes on.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let button = cx.focus_handle().tab_stop(true);
        button.focus(window, cx);
        Self { button }
    }
}

impl Render for Welcome {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let (side, radius) = theme::mark_size();
        v_flex()
            .id("welcome-page")
            .size_full()
            .bg(theme.sidebar)
            .text_color(theme.foreground)
            .items_center()
            .justify_center()
            .overflow_y_scroll()
            .p(space.xl)
            .child(
                v_flex()
                    .id("welcome")
                    .test_support()
                    .w(theme::welcome_card_width())
                    .max_w_full()
                    .items_center()
                    .gap(space.lg)
                    .child(
                        div()
                            .id("welcome-mark")
                            .test_support()
                            .size(side)
                            .rounded(radius)
                            .bg(theme.primary)
                            .child(
                                svg()
                                    .path(MARK_WAVE_PATH)
                                    .size(side)
                                    .text_color(theme.primary_foreground),
                            ),
                    )
                    .child(
                        v_flex()
                            .items_center()
                            .gap(space.sm)
                            .text_center()
                            .child(
                                div()
                                    .id("welcome-title")
                                    .test_support()
                                    .text_role(TextRole::ViewTitle)
                                    .child("Your mail, fast and private."),
                            )
                            .child(
                                div()
                                    .id("welcome-note")
                                    .test_support()
                                    .text_role(TextRole::List)
                                    .text_color(theme.muted_foreground)
                                    .child(
                                        "All your accounts in one inbox, encrypted on this device, with OpenPGP built in \
                                         and agents only where you let them.",
                                    ),
                            ),
                    )
                    .child(
                        Button::new("welcome-add-account")
                            .primary()
                            .large()
                            .label("Add an account")
                            .track_focus(&self.button)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(WelcomeEvent::AddAccount))),
                    ),
            )
    }
}
