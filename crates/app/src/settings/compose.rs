//! Settings › Compose: how a message starts, and the identities it is sent from.

use gpui_kit::Context;

use super::SettingsScreen;
use super::controls::Group;

impl SettingsScreen {
    pub(super) fn compose(&self, cx: &Context<Self>) -> Vec<Group> {
        let plain = self.mail.read(cx).settings().compose_plain;
        let plain = self
            .switch_row(
                "plain-text-default",
                "Plain text",
                plain,
                true,
                |settings, on| settings.compose_plain = on,
                cx,
            )
            .note("New messages start without formatting. Each one can still switch.");
        vec![Group::default().child(plain), self.identities(cx)]
    }
}
