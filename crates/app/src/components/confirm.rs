//! The alert dialogs that ask before doing something, and the one that asks for a name. Neither
//! opens over a dialog that is already open.

use std::rc::Rc;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::ButtonVariant;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::{AnyElement, App, AppContext as _, FocusHandle, IntoElement as _, SharedString, Window};

/// What a dialog says. Its cancel button reads "Cancel" unless told otherwise.
pub(crate) struct Ask {
    title: SharedString,
    description: SharedString,
    ok: SharedString,
    cancel: SharedString,
    danger: bool,
    wrap: fn(SharedString) -> AnyElement,
    focus: Option<FocusHandle>,
}

impl Ask {
    pub(crate) fn new(
        title: impl Into<SharedString>,
        description: impl Into<SharedString>,
        ok: impl Into<SharedString>,
    ) -> Self {
        Self {
            title: title.into(),
            description: description.into(),
            ok: ok.into(),
            cancel: text!("dialog.cancel"),
            danger: false,
            wrap: |description| description.into_any_element(),
            focus: None,
        }
    }

    /// The answer destroys something.
    pub(crate) fn danger(mut self) -> Self {
        self.danger = true;
        self
    }

    pub(crate) fn cancel(mut self, cancel: impl Into<SharedString>) -> Self {
        self.cancel = cancel.into();
        self
    }

    /// Draws the description with `wrap`, not as plain text.
    pub(crate) fn wrapped(mut self, wrap: fn(SharedString) -> AnyElement) -> Self {
        self.wrap = wrap;
        self
    }

    /// Moves the focus to `focus` before asking, so that it returns there.
    pub(crate) fn focusing(mut self, focus: &FocusHandle) -> Self {
        self.focus = Some(focus.clone());
        self
    }
}

/// Asks, and runs `on_ok` once the user agrees and the dialog is gone, so that it may ask the next
/// question.
pub(crate) fn confirm(
    ask: Ask,
    on_ok: impl Fn(&(), &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let on_ok = Rc::new(on_ok);
    let (description, wrap) = (ask.description.clone(), ask.wrap);
    open(
        ask,
        move || wrap(description.clone()),
        move |window, cx| {
            let on_ok = on_ok.clone();
            window.defer(cx, move |window, cx| on_ok(&(), window, cx));
            true
        },
        window,
        cx,
    );
}

/// Asks for a line of text in a field starting at `initial`, which the description of `ask`
/// labels. What `problem` finds wrong is said and keeps the dialog open; otherwise `on_ok` gets
/// the trimmed text.
pub(crate) fn ask_text(
    ask: Ask,
    initial: String,
    problem: impl Fn(&str) -> Option<&'static str> + 'static,
    on_ok: impl Fn(&String, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let input = cx.new(|cx| InputState::new(window, cx).default_value(initial));
    let (field, label, on_ok) = (input.clone(), ask.description.clone(), Rc::new(on_ok));
    let typed = input.clone();
    let opened = open(
        ask,
        move || Input::new(&field).aria_label(label.clone()).into_any_element(),
        move |window, cx| {
            let text = typed.read(cx).value().trim().to_owned();
            if let Some(problem) = problem(&text) {
                window.push_notification(problem, cx);
                return false;
            }
            let on_ok = on_ok.clone();
            window.defer(cx, move |window, cx| on_ok(&text, window, cx));
            true
        },
        window,
        cx,
    );
    if opened {
        input.update(cx, |input, cx| input.focus(window, cx));
    }
}

/// Returns whether the dialog opened. `answer` says whether it may close.
fn open(
    ask: Ask,
    body: impl Fn() -> AnyElement + 'static,
    answer: impl Fn(&mut Window, &mut App) -> bool + 'static,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    if window.has_active_dialog(cx) {
        return false;
    }
    if let Some(focus) = &ask.focus {
        focus.focus(window, cx);
    }
    let answer = Rc::new(answer);
    window.open_alert_dialog(cx, move |alert, _, _| {
        let answer = answer.clone();
        let alert = alert
            .title(ask.title.clone())
            .description(body())
            .ok_text(ask.ok.clone())
            .cancel_text(ask.cancel.clone())
            .show_cancel(true)
            .on_ok(move |_, window, cx| answer(window, cx));
        match ask.danger {
            true => alert.ok_variant(ButtonVariant::Danger),
            false => alert,
        }
    });
    true
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AnyWindowHandle, Empty, TestAppContext, WindowOptions};

    use super::*;

    type Said = Rc<RefCell<Vec<String>>>;

    async fn window(cx: &mut TestAppContext) -> AnyWindowHandle {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::init(cx);
        });
        let opening =
            cx.update(|cx| gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| cx.new(|_| Empty)));
        opening.await.expect("open a window").0
    }

    fn act(cx: &mut TestAppContext, window: AnyWindowHandle, act: impl FnOnce(&mut Window, &mut App)) {
        cx.update_window(window, |_, window, cx| {
            act(window, cx);
            window.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();
    }

    fn ask(said: &Said, question: &'static str, window: &mut Window, cx: &mut App) {
        let said = said.clone();
        let next = move |_: &(), window: &mut Window, cx: &mut App| {
            said.borrow_mut().push(question.into());
            if question == "first" {
                ask(&said, "next", window, cx);
            }
        };
        confirm(Ask::new(question, "note", "Go"), next, window, cx);
    }

    #[gpui_kit::test]
    async fn a_second_question_waits_for_the_first(cx: &mut TestAppContext) {
        let window = window(cx).await;
        let said = Said::default();
        act(cx, window, |window, cx| {
            ask(&said, "first", window, cx);
            ask(&said, "second", window, cx);
        });
        for _ in 0..3 {
            act(cx, window, |window, cx| {
                if window.has_active_dialog(cx) {
                    window.click("ok", cx);
                }
            });
        }
        assert_eq!(*said.borrow(), ["first", "next"]);
    }

    #[gpui_kit::test]
    async fn a_refused_name_keeps_the_prompt_open(cx: &mut TestAppContext) {
        let window = window(cx).await;
        let said = Said::default();
        let taken = said.clone();
        act(cx, window, |window, cx| {
            ask_text(
                Ask::new("New folder", "Folder name", "Create"),
                String::new(),
                |name| name.is_empty().then_some("Give the folder a name."),
                move |name, _, _| taken.borrow_mut().push(name.clone()),
                window,
                cx,
            );
        });
        act(cx, window, |window, cx| window.click("ok", cx));
        act(cx, window, |window, cx| {
            assert!(window.has_active_dialog(cx));
            window.input(" Taxes ", cx);
        });
        act(cx, window, |window, cx| window.click("ok", cx));
        assert_eq!(*said.borrow(), ["Taxes"]);
    }
}
