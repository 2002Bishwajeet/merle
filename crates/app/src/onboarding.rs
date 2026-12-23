//! The first launch of docs/DESIGN.md "Onboarding": the welcome card a profile without accounts
//! opens on (step 1), and once the account is added, the first sync with Appearance and Density
//! (step 3).

use engine::{AccountId, Appearance, Density};
use gpui_kit::component::button::{Button, ButtonGroup, ButtonVariants as _};
use gpui_kit::component::progress::Progress;
use gpui_kit::component::{ActiveTheme as _, Selectable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Subscription,
    TestSupportExt as _, Window, div, prelude::FluentBuilder as _, relative, svg,
};

use crate::assets::MARK_WAVE_PATH;
use crate::mail::{Mail, Status};
use crate::settings::segment;
use crate::theme::{self, StyledText as _, Swatch, TextRole};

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FirstSyncEvent {
    Continue,
}

/// "Getting your mail": the new account's first sync at its true ratio, with Appearance and
/// Density applied and saved as they are picked. Continue is there from the start, since the
/// newest mail is fetched first.
pub struct FirstSync {
    mail: Entity<Mail>,
    account: AccountId,
    button: FocusHandle,
    _observing: Subscription,
}

impl EventEmitter<FirstSyncEvent> for FirstSync {}

impl Focusable for FirstSync {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.button.clone()
    }
}

impl FirstSync {
    /// Follows `account`'s sync, with Continue focused so Enter goes on.
    pub fn new(mail: Entity<Mail>, account: AccountId, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let button = cx.focus_handle().tab_stop(true);
        button.focus(window, cx);
        let observing = cx.observe(&mail, |_, _, cx| cx.notify());
        Self {
            mail,
            account,
            button,
            _observing: observing,
        }
    }

    /// The bar's percent and the line under it, from the account's last progress report.
    fn progress(&self, cx: &App) -> (f32, String) {
        let mail = self.mail.read(cx);
        let Some(state) = mail
            .accounts()
            .iter()
            .find(|state| state.account.id == self.account)
        else {
            return (0., String::new());
        };
        match (&state.status, &state.progress) {
            (Status::Syncing, Some(progress)) => (progress.percent(), progress.headers_line()),
            (Status::UpToDate, _) => (100., "Up to date".to_owned()),
            _ => (0., state.status_line().unwrap_or_default()),
        }
    }

    fn save(&self, change: impl FnOnce(&mut engine::Settings), cx: &mut Context<Self>) {
        if let Err(error) = self.mail.update(cx, |mail, cx| mail.change_settings(change, cx)) {
            log::warn!("can't save the settings: {error}");
        }
    }

    fn swatch(&self, appearance: Appearance, label: &'static str, cx: &Context<Self>) -> Button {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let settings = self.mail.read(cx).settings();
        let chosen = settings.appearance == appearance;
        let sets = theme::swatches(appearance, settings.accent);
        let last = sets.len().saturating_sub(1);
        let radius = theme.radius_lg;
        // The halves are rounded themselves and the edge drawn over them, since clipping keeps
        // square corners.
        let preview = h_flex()
            .relative()
            .w_full()
            .h(theme::swatch_height())
            .children(sets.into_iter().enumerate().map(|(index, set): (usize, Swatch)| {
                h_flex()
                    .flex_1()
                    .h_full()
                    .items_start()
                    .gap(space.xs)
                    .p(space.sm)
                    .bg(set.frame)
                    .when(index == 0, |half| half.rounded_l(radius))
                    .when(index == last, |half| half.rounded_r(radius))
                    .child(
                        div()
                            .w(relative(0.3))
                            .h(space.sm)
                            .rounded(theme.radius)
                            .bg(set.cta),
                    )
                    .child(
                        div()
                            .flex_1()
                            .h_full()
                            .rounded(theme.radius)
                            .bg(set.sheet)
                            .border_1()
                            .border_color(set.line),
                    )
            }))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(radius)
                    .map(|edge| match chosen {
                        true => edge.border_2().border_color(theme.primary),
                        false => edge.border_1().border_color(theme.border),
                    }),
            );
        Button::new(format!("first-sync-appearance-{}", appearance.key()))
            .ghost()
            .selected(chosen)
            .accessibility_label(label)
            .flex_1()
            .h_auto()
            .p_0()
            .bg(theme.sidebar)
            .child(
                v_flex().w_full().gap(space.sm).child(preview).child(
                    div()
                        .w_full()
                        .text_center()
                        .text_role(TextRole::List)
                        .text_color(if chosen {
                            theme.foreground
                        } else {
                            theme.muted_foreground
                        })
                        .child(label),
                ),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.save(|settings| settings.appearance = appearance, cx);
            }))
    }
}

impl Render for FirstSync {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let (percent, line) = self.progress(cx);
        let density = self.mail.read(cx).settings().density;
        let section = |title: &'static str| {
            v_flex()
                .gap(space.sm)
                .child(div().text_role(TextRole::Label).child(title))
        };
        let densities = [
            (Density::Comfortable, "Comfortable"),
            (Density::Compact, "Compact"),
        ];
        v_flex()
            .id("first-sync-page")
            .size_full()
            .bg(theme.sidebar)
            .text_color(theme.foreground)
            .items_center()
            .justify_center()
            .overflow_y_scroll()
            .p(space.xl)
            .child(
                v_flex()
                    .id("first-sync")
                    .test_support()
                    .w(theme::welcome_card_width())
                    .max_w_full()
                    .gap(space.xl)
                    .child(
                        v_flex()
                            .gap(space.xs)
                            .child(div().text_role(TextRole::ViewTitle).child("Getting your mail"))
                            .child(
                                div()
                                    .text_role(TextRole::Chrome)
                                    .text_color(theme.muted_foreground)
                                    .child("The newest mail comes first, so you can start reading now."),
                            ),
                    )
                    .child(
                        v_flex()
                            .gap(space.sm)
                            .child(
                                Progress::new("first-sync-bar")
                                    .value(percent)
                                    .accessibility_label("Getting your mail"),
                            )
                            .child(
                                div()
                                    .id("first-sync-line")
                                    .test_support()
                                    .aria_label(line.clone())
                                    .text_role(TextRole::Chrome)
                                    .tabular_figures()
                                    .text_color(theme.muted_foreground)
                                    .child(line),
                            ),
                    )
                    .child(
                        section("Appearance").child(
                            h_flex()
                                .gap(space.sm)
                                .child(self.swatch(Appearance::Light, "Light", cx))
                                .child(self.swatch(Appearance::Dark, "Dark", cx))
                                .child(self.swatch(Appearance::System, "System", cx)),
                        ),
                    )
                    .child(
                        section("Density").child(
                            ButtonGroup::new("first-sync-density")
                                .outline()
                                .w_full()
                                .children(densities.map(|(value, label)| {
                                    segment(
                                        format!("first-sync-density-{}", value.key()),
                                        label,
                                        value == density,
                                        cx,
                                    )
                                    .large()
                                    .flex_1()
                                    .h(theme::form_control_height())
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            this.save(|settings| settings.density = value, cx);
                                        },
                                    ))
                                })),
                        ),
                    )
                    .child(
                        h_flex().justify_end().child(
                            Button::new("first-sync-continue")
                                .primary()
                                .large()
                                .h(theme::form_control_height())
                                .label("Continue")
                                .track_focus(&self.button)
                                .on_click(cx.listener(|_, _, _, cx| cx.emit(FirstSyncEvent::Continue))),
                        ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use engine::SyncEvent;
    use gpui_kit::component::{Theme, ThemeMode};
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AnyWindowHandle, AppContext as _, TestAppContext, WindowOptions};

    use super::*;

    struct Opened {
        _directory: tempfile::TempDir,
        mail: Entity<Mail>,
        account: AccountId,
        window: AnyWindowHandle,
        view: Entity<FirstSync>,
    }

    /// The first sync step over a demo account, as if just added.
    async fn open(cx: &mut TestAppContext) -> Opened {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::init(cx);
        });
        let directory = tempfile::tempdir().unwrap();
        let profile = crate::Profile::scratch(directory.path());
        let mut store = mail_store::Store::open(&profile.database, &profile.key).unwrap();
        let account = crate::demo::seed(&mut store, 0).unwrap();
        drop(store);
        let mail = cx.update(|cx| Mail::open(profile, cx)).unwrap();
        let shared = mail.clone();
        let opening = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, move |window, cx| {
                cx.new(move |cx| FirstSync::new(shared, account, window, cx))
            })
        });
        let (window, view) = opening.await.expect("open the first sync window");
        Opened {
            _directory: directory,
            mail,
            account,
            window,
            view,
        }
    }

    impl Opened {
        /// Reports `event` for the account and answers with the bar's percent and the shown line.
        fn report(&self, cx: &mut TestAppContext, event: SyncEvent) -> (f32, Option<String>) {
            self.mail
                .update(cx, |mail, cx| mail.report_sync(self.account, event, cx));
            cx.run_until_parked();
            let line = cx
                .update_window(self.window, |_, window, cx| {
                    window.render_frame(cx);
                    window.find("first-sync-line").label().map(str::to_owned)
                })
                .unwrap();
            (cx.update(|cx| self.view.read(cx).progress(cx).0), line)
        }

        fn click(&self, cx: &mut TestAppContext, id: &'static str) {
            cx.update_window(self.window, |_, window, cx| {
                window.render_frame(cx);
                window.click(id, cx);
            })
            .unwrap();
            cx.run_until_parked();
        }
    }

    fn progress(done: usize, total: usize) -> SyncEvent {
        SyncEvent::Progress {
            mailbox: "INBOX".into(),
            done,
            total,
        }
    }

    #[gpui_kit::test]
    async fn first_sync_shows_the_true_ratio_and_updates_as_batches_land(cx: &mut TestAppContext) {
        let opened = open(cx).await;
        let first = opened.report(cx, progress(3120, 5040));
        let next = opened.report(cx, progress(4000, 5040));
        let done = opened.report(cx, SyncEvent::Watching);
        assert_eq!(
            [first, next, done],
            [
                (61.9, Some("Inbox · 3,120 of 5,040 headers".to_owned())),
                (79.3, Some("Inbox · 4,000 of 5,040 headers".to_owned())),
                (100., Some("Up to date".to_owned())),
            ]
        );
    }

    #[gpui_kit::test]
    async fn first_sync_appearance_and_density_apply_live_and_are_saved(cx: &mut TestAppContext) {
        let opened = open(cx).await;
        opened.click(cx, "first-sync-appearance-dark");
        opened.click(cx, "first-sync-density-compact");
        let dark = cx.update(|cx| {
            let kept = opened.mail.read(cx).store().settings().unwrap();
            (
                Theme::global(cx).mode,
                kept.appearance,
                kept.density,
                crate::settings::density(cx),
            )
        });
        opened.click(cx, "first-sync-appearance-light");
        let light = cx.update(|cx| {
            let kept = opened.mail.read(cx).store().settings().unwrap();
            (Theme::global(cx).mode, kept.appearance)
        });
        assert_eq!(
            (dark, light),
            (
                (
                    ThemeMode::Dark,
                    Appearance::Dark,
                    Density::Compact,
                    Density::Compact
                ),
                (ThemeMode::Light, Appearance::Light)
            )
        );
    }

    #[gpui_kit::test]
    async fn first_sync_continue_is_enabled_at_once_and_opens_the_inbox(cx: &mut TestAppContext) {
        let opened = open(cx).await;
        opened.report(cx, progress(0, 5040));
        let (continued, events) = async_channel::unbounded();
        cx.update(|cx| {
            cx.subscribe(&opened.view, move |_, event: &FirstSyncEvent, _| {
                continued.try_send(*event).ok();
            })
            .detach();
        });
        let focused = cx
            .update_window(opened.window, |_, window, cx| {
                window.render_frame(cx);
                window.find("first-sync-continue").focused()
            })
            .unwrap();
        opened.click(cx, "first-sync-continue");
        assert_eq!(
            (focused, events.try_recv()),
            (Some(true), Ok(FirstSyncEvent::Continue))
        );
    }
}
