use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Disableable as _, Icon, Placement};
use gpui_kit::{
    Action, App, ElementId, IntoElement, RenderOnce, SharedString, Styled as _, Window,
    prelude::FluentBuilder as _,
};

use crate::theme;

/// A quiet 32 px toolbar command. Clicking it dispatches `action`, and its tooltip shows the
/// label with the key bound to that action in `key_context` (docs/DESIGN.md, "Keyboard
/// everything"), and while it is disabled, why. The tooltip draws in the window's overlay,
/// outside the focused element's key context, so the context has to be named here for the key to
/// show. The tooltip opens below the button, away from the window edge a toolbar sits against.
#[derive(IntoElement)]
pub struct ToolbarButton {
    id: ElementId,
    icon: IconName,
    label: SharedString,
    action: Box<dyn Action>,
    key_context: SharedString,
    icon_only: bool,
    disabled_because: Option<SharedString>,
}

impl ToolbarButton {
    pub fn new(
        id: impl Into<ElementId>,
        icon: IconName,
        label: impl Into<SharedString>,
        action: &dyn Action,
        key_context: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            icon,
            label: label.into(),
            action: action.boxed_clone(),
            key_context: key_context.into(),
            icon_only: false,
            disabled_because: None,
        }
    }

    /// Draws the icon alone; the label stays the accessible name and the tooltip.
    pub fn icon_only(mut self, icon_only: bool) -> Self {
        self.icon_only = icon_only;
        self
    }

    /// Disables the button while `reason` is `Some`, and says why in its tooltip.
    pub fn disabled_because(mut self, reason: Option<impl Into<SharedString>>) -> Self {
        self.disabled_because = reason.map(Into::into);
        self
    }

    /// The tooltip's text, before the key: the label, and why the button is disabled.
    fn tooltip(&self) -> SharedString {
        match &self.disabled_because {
            Some(reason) => format!("{} · {reason}", self.label).into(),
            None => self.label.clone(),
        }
    }
}

impl RenderOnce for ToolbarButton {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let tooltip = self.tooltip();
        let action = self.action;
        Button::new(self.id)
            .ghost()
            .icon(Icon::new(self.icon))
            .map(|button| match self.icon_only {
                true => button.size(theme::control_height()),
                false => button.label(self.label.clone()).h(theme::control_height()),
            })
            .accessibility_label(self.label)
            .tooltip_with_action(tooltip, action.as_ref(), Some(&self.key_context))
            .tooltip_placement(Placement::Bottom)
            .disabled(self.disabled_because.is_some())
            .on_click(move |_, window, cx| window.dispatch_action(action.boxed_clone(), cx))
    }
}
