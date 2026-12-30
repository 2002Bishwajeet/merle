use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, Theme, WindowExt as _, h_flex, v_flex};
use gpui_kit::{
    Anchor, App, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    SharedString, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window, div,
    prelude::FluentBuilder as _,
};

use super::{Hint, Hinted as _};
use crate::settings;
use crate::texts::in_english;
use crate::theme::{self, StyledText as _, TextRole};

struct UndoToast;

/// The key the Undo button shows while `Show keys on buttons` is on.
const UNDO_HINT: &str = if crate::MACOS { "\u{2318}Z" } else { "Ctrl Z" };

/// The sentence of a toast after an action: `verb`, then the `subject` in quotes when there is
/// one ("Verb · object", docs/DESIGN.md).
pub fn toast_text(verb: &str, subject: Option<&str>) -> String {
    match subject {
        Some(subject) => format!("{verb} \u{b7} \"{subject}\""),
        None => verb.to_owned(),
    }
}

/// The toast after an undoable action such as Archive: `message` and an Undo button for five
/// seconds (docs/DESIGN.md, "Motion"), or until closed after `.autohide(false)`, under the
/// list, clear of the reader's Reply.
/// Undo closes the toast and then runs `on_undo`, which may close it too; a newer toast of
/// either kind replaces an older one.
/// Show it with `window.push_notification(undo_toast(…), cx)`.
pub fn undo_toast(
    window: &Window,
    message: impl Into<SharedString>,
    on_undo: impl Fn(&mut Window, &mut App) + 'static,
    cx: &mut App,
) -> Notification {
    let on_undo = Rc::new(on_undo);
    status_toast(window, message, cx)
        .action(move |_, _, cx| {
            let on_undo = on_undo.clone();
            let undo = text!("action.undo");
            Button::new("undo")
                .ghost()
                .child(
                    div()
                        .text_role(TextRole::Label)
                        .text_color(cx.theme().primary)
                        .child(undo.clone()),
                )
                .accessibility_label(undo)
                .when(settings::show_keys(cx), |button| {
                    button.child(Kbd::label(UNDO_HINT))
                })
                .on_click(cx.listener(move |toast, _, window, cx| {
                    toast.dismiss(window, cx);
                    let on_undo = on_undo.clone();
                    window.defer(cx, move |window, cx| on_undo(window, cx));
                }))
        })
        .autohide(true)
}

/// A toast with no Undo, in the undo toast's place: it replaces the undo toast, so one action
/// never shows two. The whole stack of toasts moves beside the sidebar, not the toast inside it: a
/// click on the stack's empty part takes the focus, and the row under it then does nothing.
/// Its one line has room for the English texts; in another language it takes a second one for more.
pub fn status_toast(window: &Window, message: impl Into<SharedString>, cx: &mut App) -> Notification {
    let message = message.into();
    Theme::global_mut(cx).notification.margins.left = theme::toast_left(window);
    Notification::new()
        .id::<UndoToast>()
        .placement(Anchor::BottomLeft)
        .map(|toast| match in_english() {
            true => toast.h(theme::toast_height()),
            false => toast
                .min_h(theme::toast_height())
                .py(cx.theme().spacing_tokens().xs),
        })
        .content(move |_, _, _| sentence(&message).into_any_element())
        .autohide(true)
}

/// `toast`, which says `message`, grown by a button under the message for one more thing to do:
/// its label, which the toast's width may cut, and its tooltip.
pub fn with_offer(
    toast: Notification,
    message: impl Into<SharedString>,
    (offer, hint): (impl Into<SharedString>, impl Into<SharedString>),
    on_accept: impl Fn(&mut Window, &mut App) + 'static,
) -> Notification {
    let (message, on_accept) = (message.into(), Rc::new(on_accept));
    let (offer, hint) = (offer.into(), hint.into());
    toast
        .h_auto()
        .py(theme::toast_padding())
        .content(move |_, _, cx| {
            let on_accept = on_accept.clone();
            v_flex()
                .gap(cx.theme().spacing_tokens().sm)
                .child(sentence(&message))
                .child(
                    h_flex().child(
                        Button::new("toast-offer")
                            .outline()
                            .small()
                            .max_w_full()
                            .label(offer.clone())
                            .hint(Hint::new(hint.clone()), cx)
                            .on_click(move |_, window, cx| on_accept(window, cx)),
                    ),
                )
                .into_any_element()
        })
}

/// A toast's message that changes while the toast is up, as a countdown does.
pub struct ToastMessage(SharedString);

impl ToastMessage {
    pub fn new(message: impl Into<SharedString>) -> Self {
        Self(message.into())
    }

    pub fn say(&mut self, message: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.0 = message.into();
        cx.notify();
    }
}

impl Render for ToastMessage {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        sentence(&self.0)
    }
}

/// `toast`, saying `message` whatever that says next: a toast pushed again would come in again.
pub fn with_message(toast: Notification, message: Entity<ToastMessage>) -> Notification {
    toast.content(move |_, _, _| message.clone().into_any_element())
}

fn sentence(message: &SharedString) -> impl IntoElement + use<> {
    div()
        .id("toast-message")
        .test_support()
        .aria_label(message.clone())
        .text_role(TextRole::List)
        .map(|line| match in_english() {
            true => line.truncate(),
            false => line.line_clamp(2),
        })
        .child(message.clone())
}

/// Closes the undo toast, once what it offers to undo was undone or can no longer be.
pub fn dismiss_undo_toast(window: &mut Window, cx: &mut App) {
    window.remove_notification::<UndoToast>(cx);
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AppContext as _, Empty, Pixels, TestAppContext, WindowOptions};

    use super::*;
    use crate::texts::tests::in_the_test_language;

    /// How high the text of a toast that says `message` is.
    async fn height(message: &str, cx: &mut TestAppContext) -> Pixels {
        let opening =
            cx.update(|cx| gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| cx.new(|_| Empty)));
        let (window, _) = opening.await.unwrap();
        cx.update_window(window, |_, window, cx| {
            window.push_notification(undo_toast(window, message.to_owned(), |_, _| {}, cx), cx);
        })
        .unwrap();
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.find("toast-message").bounds().size.height
        })
        .unwrap()
    }

    #[gpui_kit::test]
    async fn a_toast_with_no_room_in_its_line_takes_a_second_one_but_in_english(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::init(cx);
        });
        let long = "Scheduled for the day after tomorrow at eight in the morning";
        let line = height("Sent", cx).await;
        assert_eq!(height(long, cx).await, line, "English");
        in_the_test_language();
        assert_eq!(
            (height("Sent", cx).await, height(long, cx).await),
            (line, line * 2.)
        );
    }
}
