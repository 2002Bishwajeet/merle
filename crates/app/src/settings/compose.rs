//! Settings › Compose: how a message starts, and the identities it is sent from.

use gpui_kit::Context;

use super::SettingsScreen;
use super::controls::{Field, Section};

impl SettingsScreen {
    pub(super) fn compose(&self, cx: &Context<Self>) -> Vec<Section> {
        let plain = self.mail.read(cx).settings().compose_plain;
        vec![
            Section::new("New messages")
                .description("How a message starts.")
                .child(
                    Field::new("Plain text")
                        .description("Write new messages without formatting. Each message can still switch.")
                        .control(self.toggle(
                            "plain-text-default",
                            plain,
                            true,
                            |settings, on| {
                                settings.compose_plain = on;
                            },
                            cx,
                        )),
                ),
            self.identities(cx),
        ]
    }
}
