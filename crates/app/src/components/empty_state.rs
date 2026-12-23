use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    App, ClickEvent, ElementId, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    RenderOnce, SharedString, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window,
    prelude::FluentBuilder as _,
};

use crate::theme::{StyledText as _, TextRole};

type ClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Variant {
    Quiet,
    Empty,
    Zero,
    Error,
}

/// What a pane shows when it has nothing to show, centred on the pane (docs/DESIGN.md, "States").
/// Its text block is the element `empty-state`, labelled with its sentence.
#[derive(IntoElement)]
pub struct EmptyState {
    variant: Variant,
    message: SharedString,
    line: Option<SharedString>,
    action: Option<(ElementId, SharedString, ClickHandler)>,
}

impl EmptyState {
    fn new(variant: Variant, message: impl Into<SharedString>) -> Self {
        Self {
            variant,
            message: message.into(),
            line: None,
            action: None,
        }
    }

    /// No selection: a `mute` key hint and nothing else.
    pub fn quiet(hint: impl Into<SharedString>) -> Self {
        Self::new(Variant::Quiet, hint)
    }

    /// An empty folder: one sentence.
    pub fn empty(sentence: impl Into<SharedString>) -> Self {
        Self::new(Variant::Empty, sentence)
    }

    /// Inbox zero: "You're all caught up" at 16/500 over one `mute` line.
    pub fn zero(line: impl Into<SharedString>) -> Self {
        Self {
            line: Some(line.into()),
            ..Self::new(Variant::Zero, "You're all caught up")
        }
    }

    /// A block that failed: one sentence saying what failed and when it was last good, after a
    /// small `error` glyph, and a Retry text button.
    pub fn error(
        sentence: impl Into<SharedString>,
        retry: impl Into<ElementId>,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self::new(Variant::Error, sentence).action(retry, "Retry", handler)
    }

    pub fn action(
        mut self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.action = Some((id.into(), label.into(), Rc::new(handler)));
        self
    }
}

impl RenderOnce for EmptyState {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let sentence = match self.variant {
            Variant::Quiet => h_flex()
                .text_role(TextRole::Chrome)
                .text_color(theme.muted_foreground)
                .child(self.message.clone()),
            Variant::Empty => h_flex()
                .text_role(TextRole::List)
                .text_color(theme.foreground)
                .child(self.message.clone()),
            Variant::Zero => h_flex()
                .text_role(TextRole::PaneTitle)
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.foreground)
                .child(self.message.clone()),
            Variant::Error => h_flex()
                .gap(space.sm)
                .text_role(TextRole::List)
                .text_color(theme.foreground)
                .child(Icon::new(IconName::CircleAlert).small().text_color(theme.danger))
                .child(self.message.clone()),
        };
        let block = v_flex()
            .id("empty-state")
            .test_support()
            .aria_label(self.message)
            .items_center()
            .text_center()
            .gap(space.xs)
            .child(sentence)
            .when_some(self.line, |block, line| {
                block.child(
                    h_flex()
                        .text_role(TextRole::Chrome)
                        .text_color(theme.muted_foreground)
                        .child(line),
                )
            })
            .when_some(self.action, |block, (id, label, handler)| {
                block.child(
                    Button::new(id)
                        .ghost()
                        .small()
                        .mt(space.sm)
                        .label(label)
                        .on_click(move |event, window, cx| handler(event, window, cx)),
                )
            });
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .p(space.xxl)
            .child(block)
    }
}
