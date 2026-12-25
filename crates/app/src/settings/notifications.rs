//! Settings › Notifications. The switches are the tray menu's, kept with the notification queue (#22).

use gpui_kit::Context;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::switch::Switch;

use super::SettingsScreen;
use super::controls::{Field, Section};
use crate::desktop;

impl SettingsScreen {
    pub(super) fn notifications(&self, cx: &Context<Self>) -> Vec<Section> {
        let notify = Switch::new("notify-new-mail")
            .small()
            .checked(desktop::notifies(cx))
            .on_click(cx.listener(|this, on: &bool, _, cx| {
                desktop::set_notifies(*on, cx);
                this.stamp(cx);
            }));
        let keep_running = Switch::new("keep-running")
            .small()
            .checked(desktop::wants_to_keep_running(cx))
            .on_click(cx.listener(|this, on: &bool, _, cx| {
                desktop::set_keep_running(*on, cx);
                this.stamp(cx);
            }));
        vec![
            Section::new("Desktop")
                .description("How Merle tells you about mail outside its window.")
                .child(
                    Field::new("New mail")
                        .description("Show a notification when mail arrives in an Inbox.")
                        .control(notify),
                )
                .child(
                    Field::new("Keep running in the tray")
                        .description("Closing the window leaves Merle syncing and notifying.")
                        .control(keep_running),
                ),
        ]
    }
}
