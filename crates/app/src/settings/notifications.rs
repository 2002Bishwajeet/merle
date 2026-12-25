//! Settings › Notifications. The switches are the tray menu's, kept with the notification queue (#22).

use gpui_kit::component::Sizable as _;
use gpui_kit::component::switch::Switch;
use gpui_kit::{App, Context};

use super::SettingsScreen;
use super::controls::{Group, Row, rows};
use crate::desktop;

impl SettingsScreen {
    pub(super) fn notifications(&self, cx: &Context<Self>) -> Vec<Group> {
        let row = |id: &'static str, name: &'static str, on, set: fn(bool, &mut App)| {
            Row::new(name)
                .control(
                    Switch::new(id)
                        .small()
                        .checked(on)
                        .accessibility_label(name)
                        .on_click(cx.listener(move |_, on: &bool, _, cx| {
                            let on = *on;
                            let kept = desktop::change(|cx| set(on, cx), cx);
                            cx.spawn(async move |this, cx| {
                                if let Ok(kept) = kept.recv().await {
                                    this.update(cx, |this, cx| this.report(id, kept, cx)).ok();
                                }
                            })
                            .detach();
                        })),
                )
                .failed(self.failed(id, cx))
        };
        let notify = row(
            "notify-new-mail",
            "New mail",
            desktop::notifies(cx),
            desktop::set_notifies,
        )
        .note("Shows a notification when mail arrives in an Inbox.");
        let keep_running = row(
            "keep-running",
            "Keep running in the tray",
            desktop::wants_to_keep_running(cx),
            desktop::set_keep_running,
        )
        .note("Closing the window leaves Merle syncing and notifying.");
        vec![Group::default().child(rows([notify, keep_running], cx))]
    }
}
