use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Placement, h_flex};
use gpui_kit::{
    Action, App, ElementId, FontWeight, IntoElement, ParentElement as _, Pixels, RenderOnce, SharedString,
    Styled as _, Window, prelude::FluentBuilder as _,
};

use super::{Hint, Hinted as _};
use crate::theme::{self, StyledText as _, TextRole};

/// A quiet 32 px toolbar command. Clicking it dispatches `action`, which has its key in
/// `key_context`. The icon alone has a tooltip with the label, and while the button is disabled it
/// says why. The tooltip opens below the button, away from the window edge a toolbar sits against.
#[derive(IntoElement)]
pub struct ToolbarButton {
    id: ElementId,
    icon: IconName,
    label: SharedString,
    action: Box<dyn Action>,
    key_context: SharedString,
    icon_only: bool,
    disabled_because: Option<SharedString>,
    pictured: bool,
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
            pictured: false,
        }
    }

    /// Draws the icon alone; the label stays the accessible name and the tooltip.
    pub fn icon_only(mut self, icon_only: bool) -> Self {
        self.icon_only = icon_only;
        self
    }

    /// The room the label takes.
    pub(crate) fn words(&self, window: &Window) -> Pixels {
        theme::label_width(self.label.clone(), FontWeight::MEDIUM, window)
    }

    /// Disables the button while `reason` is `Some`, and says why in its tooltip.
    pub fn disabled_because(mut self, reason: Option<impl Into<SharedString>>) -> Self {
        self.disabled_because = reason.map(Into::into);
        self
    }

    /// Only draws the button, for a picture of a toolbar: the pointer, the keyboard and a screen
    /// reader pass over it.
    pub(crate) fn pictured(mut self) -> Self {
        self.pictured = true;
        self
    }

    fn picture(self, window: &Window, cx: &App) -> impl IntoElement {
        h_flex()
            .flex_none()
            .justify_center()
            .h(theme::control_height())
            .gap(theme::spacing(window, cx).sm)
            .text_role(TextRole::List)
            .text_color(cx.theme().secondary_foreground)
            .child(Icon::new(self.icon))
            .map(|button| match self.icon_only {
                true => button.w(theme::control_height()),
                false => button.px(theme::toolbar_button_padding()).child(self.label),
            })
    }

    fn hint(&self) -> Hint {
        let hint = match &self.disabled_because {
            Some(reason) => Hint::new(format!("{} · {reason}", self.label)),
            None => Hint::new(self.label.clone()).beside_label(!self.icon_only),
        };
        hint.key(self.action.as_ref(), self.key_context.clone())
    }
}

impl RenderOnce for ToolbarButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        if self.pictured {
            return self.picture(window, cx).into_any_element();
        }
        let hint = self.hint();
        let action = self.action;
        Button::new(self.id)
            .ghost()
            .icon(Icon::new(self.icon))
            .map(|button| match self.icon_only {
                true => button.size(theme::control_height()),
                false => button.label(self.label.clone()).h(theme::control_height()),
            })
            .accessibility_label(self.label)
            .hint(hint, cx)
            .tooltip_placement(Placement::Bottom)
            .disabled(self.disabled_because.is_some())
            .on_click(move |_, window, cx| window.dispatch_action(action.boxed_clone(), cx))
            .into_any_element()
    }
}
