use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::progress::Progress;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::{
    App, InteractiveElement as _, IntoElement, ParentElement as _, RenderOnce, SharedString,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window, div,
};

use crate::theme::{self, StyledText as _, TextRole};

/// The neutral strip under the list header while an account's mail isn't coming: what is wrong and
/// the one thing to do about it, with the whole story in its tooltip (docs/DESIGN.md, "States").
/// The element `sync-strip`, labelled with its sentence.
#[derive(IntoElement)]
pub(crate) struct SyncStrip {
    glyph: IconName,
    /// Lasts until the user acts, so its glyph is in `error`.
    urgent: bool,
    sentence: SharedString,
    detail: Option<SharedString>,
    button: Button,
}

impl SyncStrip {
    pub(crate) fn offline(sentence: impl Into<SharedString>, button: Button) -> Self {
        Self {
            glyph: IconName::WifiOff,
            urgent: false,
            sentence: sentence.into(),
            detail: None,
            button,
        }
    }

    pub(crate) fn refused(sentence: impl Into<SharedString>, button: Button) -> Self {
        Self {
            glyph: IconName::KeyRound,
            urgent: true,
            ..Self::offline(sentence, button)
        }
    }

    pub(crate) fn stopped(sentence: impl Into<SharedString>, button: Button) -> Self {
        Self {
            glyph: IconName::CircleAlert,
            ..Self::refused(sentence, button)
        }
    }

    pub(crate) fn detail(mut self, detail: Option<impl Into<SharedString>>) -> Self {
        self.detail = detail.map(Into::into);
        self
    }
}

impl RenderOnce for SyncStrip {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let (height, radius, button_height) = theme::sync_strip_size();
        let colour = match self.urgent {
            true => theme.danger,
            false => theme.muted_foreground,
        };
        let detail = self.detail.unwrap_or_else(|| self.sentence.clone());
        h_flex()
            .id("sync-strip")
            .test_support()
            .aria_label(self.sentence.clone())
            .tooltip(move |window, cx| Tooltip::new(detail.clone()).build(window, cx))
            .flex_shrink_0()
            .h(height)
            .mx(space.sm)
            .mb(space.sm)
            .px(space.xs)
            .gap(space.sm)
            .rounded(radius)
            .bg(theme.muted)
            .text_role(TextRole::Chrome)
            .child(Icon::new(self.glyph).small().flex_shrink_0().text_color(colour))
            .child(div().flex_1().min_w_0().truncate().child(self.sentence))
            .child(
                self.button
                    .ghost()
                    .small()
                    .h(button_height)
                    .font_medium()
                    .flex_shrink_0(),
            )
    }
}

/// How far the first fetch of a mailbox is, under its list header: a `mute` line, and a bar once
/// the server has said how much there is. The element `fetch-line`, labelled with its line.
#[derive(IntoElement)]
pub(crate) struct FetchLine {
    line: SharedString,
    percent: f32,
}

impl FetchLine {
    pub(crate) fn new(line: impl Into<SharedString>, percent: f32) -> Self {
        Self {
            line: line.into(),
            percent,
        }
    }
}

impl RenderOnce for FetchLine {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        v_flex()
            .id("fetch-line")
            .test_support()
            .aria_label(self.line.clone())
            .flex_shrink_0()
            .pl(theme::list_text_inset())
            .pr(space.md)
            .pb(space.sm)
            .gap(space.sm)
            .child(
                div()
                    .text_role(TextRole::Meta)
                    .text_color(theme.muted_foreground)
                    .truncate()
                    .child(self.line),
            )
            .child(
                Progress::new("fetch-bar")
                    .with_size(theme::fetch_bar_height())
                    .value(self.percent)
                    .accessibility_label("Fetching mail"),
            )
    }
}
