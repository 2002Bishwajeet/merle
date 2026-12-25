//! Settings › About: the version, the licence, where the mail is kept, and updates, whose state
//! `update` keeps.

use engine::{Settings, UpdateChannel};
use gpui_kit::component::button::{Button, ButtonGroup, ButtonVariants as _};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, v_flex};
use gpui_kit::{Context, ParentElement as _, Styled as _, div};

use super::controls::{Field, Section, segment};
use super::{SettingsScreen, checks_updates};
use crate::theme::{StyledText as _, TextRole};
use crate::update::{
    PACKAGE_MANAGER, RESTART, State, Updates, channel, channel_switched, check_now, headline, restart,
};

impl SettingsScreen {
    pub(super) fn about(&self, cx: &Context<Self>) -> Vec<Section> {
        let database = self.mail.read(cx).database().display().to_string();
        let value = |text: &'static str| div().text_role(TextRole::List).child(text);
        vec![
            Section::new("Merle")
                .description("Merle is free software.")
                .child(Field::new("Version").control(value(env!("CARGO_PKG_VERSION"))))
                .child(Field::new("Licence").control(value("AGPL-3.0-or-later")))
                .child(
                    Field::new("Mail store").description(
                        v_flex()
                            .child(div().text_color(cx.theme().foreground).child(database))
                            .child("Encrypted with SQLCipher. Its key is in the system keyring."),
                    ),
                )
                .child(Field::new("Artwork").description(
                    "Etchings by Charles Meryon (1850–54): The Met, Rijksmuseum, Art Institute of Chicago, \
                     public domain.",
                )),
            updates(cx),
        ]
    }
}

/// The About view's updates: the daily check's switch, the channel, where the updater is, and
/// Check now, or Restart to update once an update is ready.
fn updates(cx: &Context<SettingsScreen>) -> Section {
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
    let mut status = Field::new(headline(state)).control(action);
    if matches!(state, Some(State::Available(_))) {
        status = status.description(format!("{PACKAGE_MANAGER}."));
    }
    let automatic = Switch::new("check-updates")
        .small()
        .checked(checks_updates(cx))
        .on_click(cx.listener(|screen, on: &bool, _, cx| {
            let on = *on;
            screen.save(|settings: &mut Settings| settings.check_updates = on, cx);
        }));
    let followed = channel(cx);
    let channels = [
        (UpdateChannel::Stable, "Stable"),
        (UpdateChannel::Beta, "Beta"),
        (UpdateChannel::Alpha, "Alpha"),
    ]
    .map(|(value, label)| {
        segment(
            format!("update-channel-{}", value.key()),
            label,
            value == followed,
            cx,
        )
        .on_click(cx.listener(move |screen, _, _, cx| {
            screen.save(|settings| settings.update_channel = Some(value), cx);
            if value != followed {
                channel_switched(cx);
            }
        }))
    });
    Section::new("Updates")
        .description("Merle checks GitHub for a newer version.")
        .child(
            Field::new("Check for updates automatically")
                .description(
                    "Once a day, from GitHub. Updates download in the background and install when you restart.",
                )
                .control(automatic),
        )
        .child(
            Field::new("Channel")
                .description(
                    "Stable gets finished versions. Beta gets them early, to test. Alpha gets every change \
                     within hours, with the least testing. After a switch, Merle waits for a version \
                     newer than this one.",
                )
                .control(ButtonGroup::new("update-channel").outline().children(channels)),
        )
        .child(status)
}
