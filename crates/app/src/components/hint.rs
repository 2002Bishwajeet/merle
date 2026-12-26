use gpui_kit::component::button::Button;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{Action, AnyView, App, SharedString, Window};

use crate::settings;

/// A tooltip (docs/DESIGN.md, "Keys"): it names an icon-only button, says why a button is disabled
/// or completes a shortened text. Every tooltip that may name a key is one, so that only this file
/// decides when it does.
pub(crate) struct Hint {
    text: SharedString,
    key: Option<(Box<dyn Action>, SharedString)>,
    beside_label: bool,
}

impl Hint {
    pub(crate) fn new(text: impl Into<SharedString>) -> Self {
        Self {
            text: text.into(),
            key: None,
            beside_label: false,
        }
    }

    /// Ends in the key bound to `action` in `key_context` while `Show keys on buttons` is on. The
    /// tooltip draws in the window's overlay, outside the focused element's key context, so the
    /// context has to be named here.
    pub(crate) fn key(mut self, action: &dyn Action, key_context: impl Into<SharedString>) -> Self {
        self.key = Some((action.boxed_clone(), key_context.into()));
        self
    }

    /// For an enabled button whose label is in view: there is a tooltip only when it shows a key.
    pub(crate) fn beside_label(mut self, beside_label: bool) -> Self {
        self.beside_label = beside_label;
        self
    }

    /// The tooltip of an element that isn't a button.
    pub(crate) fn view(self) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
        move |window, cx| Tooltip::new(self.text.clone()).build(window, cx)
    }
}

pub(crate) trait Hinted {
    fn hint(self, hint: Hint, cx: &App) -> Self;
}

impl Hinted for Button {
    fn hint(self, hint: Hint, cx: &App) -> Self {
        let bound = |action: &dyn Action| {
            let keymap = cx.key_bindings();
            keymap.borrow().bindings_for_action(action).next().is_some()
        };
        let key = hint
            .key
            .filter(|(action, _)| settings::show_keys(cx) && bound(action.as_ref()));
        match key {
            Some((action, context)) => self.tooltip_with_action(hint.text, action.as_ref(), Some(&context)),
            None if hint.beside_label => self,
            None => self.tooltip(hint.text),
        }
    }
}
