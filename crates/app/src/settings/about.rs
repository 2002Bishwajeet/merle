//! Settings › About: the version, the licence, where the mail is kept, and updates, whose state
//! `update` keeps.

use std::rc::Rc;

use engine::UpdateChannel;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::{Context, ParentElement as _, div};

use super::controls::{Choice, Choose, Group, Row, radios, rows};
use super::{SettingsScreen, checks_updates};
use crate::theme::{StyledText as _, TextRole};
use crate::update::{
    PACKAGE_MANAGER, RESTART, State, Updates, channel, channel_switched, check_now, headline, restart,
};

const CHANNEL: &str = "update-channel";

impl SettingsScreen {
    pub(super) fn about(&self, cx: &Context<Self>) -> Vec<Group> {
        let database = self.mail.read(cx).database().display().to_string();
        let value = |text: &'static str| div().text_role(TextRole::List).child(text);
        let merle = [
            Row::new("Version").control(value(env!("CARGO_PKG_VERSION"))),
            Row::new("Licence")
                .note("Merle is free software.")
                .control(value("AGPL-3.0-or-later")),
            Row::new("Mail store").note(database),
            Row::new("Encrypted with SQLCipher").note("The mail store's key is in the system keyring."),
            Row::new("Artwork").note(
                "Etchings by Charles Meryon: The Met, Rijksmuseum, Art Institute of Chicago, public domain.",
            ),
        ];
        vec![
            Group::default().child(rows(merle, cx)),
            self.updates(cx),
            self.channels(cx),
        ]
    }

    /// The daily check's switch, and where the updater is with Check now, or Restart to update once
    /// an update is ready.
    fn updates(&self, cx: &Context<Self>) -> Group {
        let state = cx.try_global::<Updates>().map(|updates| &updates.state);
        let action = if matches!(state, Some(State::Ready(_))) {
            Button::new("restart-to-update")
                .primary()
                .label(RESTART)
                .on_click(|_, _, cx| restart(cx))
        } else {
            Button::new("check-now")
                .outline()
                .label("Check now")
                .disabled(state.is_none_or(State::busy))
                .on_click(|_, _, cx| check_now(cx))
        };
        let status = Row::new(headline(state)).control(action);
        let status = match state {
            Some(State::Available(_)) => status.note(format!("{PACKAGE_MANAGER}.")),
            _ => status,
        };
        let automatic = self
            .switch_row(
                "check-updates",
                "Check for updates automatically",
                checks_updates(cx),
                true,
                |settings, on| settings.check_updates = on,
                cx,
            )
            .note("Once a day, from GitHub. They download in the background and install on restart.");
        Group::new("Updates").child(rows([status, automatic], cx))
    }

    fn channels(&self, cx: &Context<Self>) -> Group {
        let followed = channel(cx);
        let channels = [
            (UpdateChannel::Stable, "Stable", "Finished versions."),
            (UpdateChannel::Beta, "Beta", "New versions early, to test."),
            (
                UpdateChannel::Alpha,
                "Alpha",
                "Every change within hours, with the least testing.",
            ),
        ];
        let this = cx.weak_entity();
        let choose: Choose = Rc::new(move |at, _, cx| {
            let (value, ..) = channels[at];
            this.update(cx, |this, cx| {
                let saved = this.save(CHANNEL, |settings| settings.update_channel = Some(value), cx);
                if saved && value != followed {
                    channel_switched(cx);
                }
            })
            .ok();
        });
        Group::new("Channel")
            .note("After a switch, Merle waits for a version newer than this one.")
            .child(radios(
                CHANNEL,
                channels
                    .map(|(value, name, line)| Choice::new(format!("{CHANNEL}-{}", value.key()), name, line)),
                channels.iter().position(|(value, ..)| *value == followed),
                choose,
                cx,
            ))
            .children(self.failed(CHANNEL, cx))
    }
}
