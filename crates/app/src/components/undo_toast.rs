use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme as _, WindowExt as _};
use gpui_kit::{Anchor, App, IntoElement as _, ParentElement as _, SharedString, Styled as _, Window, div};

use crate::theme::{self, StyledText as _, TextRole};

struct UndoToast;

/// The key the Undo button's hint shows.
const UNDO_HINT: &str = if cfg!(target_os = "macos") {
    "\u{2318}Z"
} else {
    "Ctrl Z"
};

/// The sentence of a toast after an action: `verb`, then the `subject` in quotes when there is
/// one ("Verb · object", docs/DESIGN.md).
pub fn toast_text(verb: &str, subject: Option<&str>) -> String {
    match subject {
        Some(subject) => format!("{verb} \u{b7} \"{subject}\""),
        None => verb.to_owned(),
    }
}

/// The toast after an undoable action such as Archive: `message`, an Undo button and its key for
/// five seconds (docs/DESIGN.md, "Motion"), or until closed after `.autohide(false)`, under the
/// list, clear of the reader's Reply.
/// Undo closes the toast and then runs `on_undo`, which may close it too; a newer toast of
/// either kind replaces an older one.
/// Show it with `window.push_notification(undo_toast(…), cx)`.
pub fn undo_toast(
    window: &Window,
    message: impl Into<SharedString>,
    on_undo: impl Fn(&mut Window, &mut App) + 'static,
) -> Notification {
    let on_undo = Rc::new(on_undo);
    status_toast(window, message)
        .action(move |_, _, cx| {
            let on_undo = on_undo.clone();
            Button::new("undo")
                .ghost()
                .child(
                    div()
                        .text_role(TextRole::Label)
                        .text_color(cx.theme().primary)
                        .child("Undo"),
                )
                .accessibility_label("Undo")
                .child(Kbd::label(UNDO_HINT))
                .on_click(cx.listener(move |toast, _, window, cx| {
                    toast.dismiss(window, cx);
                    let on_undo = on_undo.clone();
                    window.defer(cx, move |window, cx| on_undo(window, cx));
                }))
        })
        .autohide(true)
}

/// A toast with no Undo, in the undo toast's place: it replaces the undo toast, so one action
/// never shows two.
pub fn status_toast(window: &Window, message: impl Into<SharedString>) -> Notification {
    let message = message.into();
    Notification::new()
        .id::<UndoToast>()
        .placement(Anchor::BottomLeft)
        .left(theme::toast_left(window))
        .h(theme::toast_height())
        .content(move |_, _, _| {
            div()
                .text_role(TextRole::List)
                .truncate()
                .child(message.clone())
                .into_any_element()
        })
        .autohide(true)
}

/// Closes the undo toast, once what it offers to undo was undone or can no longer be.
pub fn dismiss_undo_toast(window: &mut Window, cx: &mut App) {
    window.remove_notification::<UndoToast>(cx);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toast_text_names_the_verb_and_the_subject() {
        assert_eq!(
            toast_text("Archived", Some("Weekly Digest")),
            "Archived \u{b7} \"Weekly Digest\""
        );
        assert_eq!(toast_text("Archived", None), "Archived");
    }
}
