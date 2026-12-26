use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::progress::Progress;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::{
    App, InteractiveElement as _, IntoElement, ParentElement as _, RenderOnce, SharedString,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window, div,
};

use engine::Protocol;

use crate::mail::{AccountState, Status, SyncProgress};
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

/// The bar of a fetch under way.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum FetchBar {
    /// Nothing is counted yet: a part of it travels, or stands still with reduced motion.
    Waiting,
    /// This much is here, from 0 to 100.
    At(f32),
}

impl FetchBar {
    pub(crate) fn progress(self, id: &'static str, label: &'static str) -> Progress {
        let bar = Progress::new(id).accessibility_label(label);
        match self {
            Self::Waiting => bar.loading(true),
            Self::At(percent) => bar.value(percent),
        }
    }
}

/// What the page of a new account shows of its first sync: a bar, gone while the sync is stopped,
/// and the line under it. `counted` puts a count in words, and `done` says that the mail is here,
/// once no older mail is left to fetch.
pub(crate) fn first_sync(
    state: &AccountState,
    counted: impl FnOnce(&SyncProgress) -> String,
    done: &str,
) -> (Option<FetchBar>, String) {
    let count = match state.status {
        Status::UpToDate => &state.left,
        _ => &state.progress,
    };
    match (&state.status, count) {
        (Status::Syncing | Status::UpToDate, Some(count)) => {
            (Some(FetchBar::At(count.percent())), counted(count))
        }
        (Status::Syncing, None) => {
            let sought = match state.account.protocol {
                Protocol::Imap => "folders",
                _ => "mail",
            };
            let signed_in = || format!("Signed in. Looking for your {sought}…");
            (
                Some(FetchBar::Waiting),
                state.sync_line().unwrap_or_else(signed_in),
            )
        }
        (Status::UpToDate, None) => (Some(FetchBar::At(100.)), done.to_owned()),
        _ => (None, state.status_line().unwrap_or_default()),
    }
}

/// How far the first fetch of a mailbox is, under its list header: a `mute` line over its bar. The
/// element `fetch-line`, labelled with its line.
#[derive(IntoElement)]
pub(crate) struct FetchLine {
    line: SharedString,
    bar: FetchBar,
}

impl FetchLine {
    pub(crate) fn new(line: impl Into<SharedString>, bar: FetchBar) -> Self {
        Self {
            line: line.into(),
            bar,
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
            .py(space.sm)
            .gap(space.sm)
            .child(
                div()
                    .text_role(TextRole::Meta)
                    .text_color(theme.muted_foreground)
                    .truncate()
                    .child(self.line),
            )
            .child(
                self.bar
                    .progress("fetch-bar", "Fetching mail")
                    .with_size(theme::fetch_bar_height()),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AppContext as _, Context, Render, TestAppContext, WindowOptions};

    use super::*;

    struct Waiting;

    impl Render for Waiting {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            FetchLine::new("Looking for your folders…", FetchBar::Waiting)
        }
    }

    #[gpui_kit::test]
    async fn a_waiting_bar_stands_still_with_reduced_motion(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::init(cx);
        });
        let opening =
            cx.update(|cx| gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| cx.new(|_| Waiting)));
        let (window, _) = opening.await.expect("open a window");
        let mut travels = |reduced| {
            cx.update(|cx| cx.set_reduce_motion(reduced));
            let frames = [300, 300].map(|ms| {
                cx.executor().advance_clock(Duration::from_millis(ms));
                cx.update_window(window, |_, window, cx| {
                    window.render_frame(cx);
                    let quads = window.painted_quads();
                    quads.iter().map(|quad| quad.bounds).collect::<Vec<_>>()
                })
                .unwrap()
            });
            assert!(frames[1].len() > 1, "a bar on its track: {:?}", frames[1]);
            frames[0] != frames[1]
        };
        assert_eq!([travels(false), travels(true)], [true, false]);
    }
}
