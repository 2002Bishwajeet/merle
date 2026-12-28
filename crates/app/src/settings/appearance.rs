//! Settings › Appearance: the theme, the list's density, the accent and keys on buttons.

use engine::{Accent, Appearance, Density};
use gpui_kit::Context;

use super::SettingsScreen;
use super::controls::Group;

impl SettingsScreen {
    pub(super) fn appearance(&self, cx: &Context<Self>) -> Vec<Group> {
        let settings = self.mail.read(cx).settings();
        let appearance = |value: Appearance, name, line| (value, value.key(), name, line);
        let density = |value: Density, name, line| (value, value.key(), name, line);
        let accents = [
            (Accent::Blue, "Blue"),
            (Accent::Green, "Green"),
            (Accent::Orange, "Orange"),
        ];
        let accent = accents
            .iter()
            .find(|(accent, _)| *accent == settings.accent)
            .map_or_default(|(_, name)| *name);
        vec![
            self.radio_setting(
                ("appearance", "Theme"),
                settings.appearance,
                &[
                    appearance(
                        Appearance::System,
                        "System",
                        "Light or dark, as the system has it.",
                    ),
                    appearance(Appearance::Light, "Light", "Dark text on light surfaces."),
                    appearance(Appearance::Dark, "Dark", "Light text on near-black surfaces."),
                    appearance(
                        Appearance::Dusk,
                        "Dusk",
                        "Dark, with more separation between surfaces.",
                    ),
                ],
                |settings, value| settings.appearance = value,
                cx,
            ),
            self.radio_setting(
                ("density", "Density"),
                settings.density,
                &[
                    density(
                        Density::Comfortable,
                        "Comfortable",
                        "The subject stands under the sender.",
                    ),
                    density(Density::Compact, "Compact", "A line each, so more messages fit."),
                ],
                |settings, value| settings.density = value,
                cx,
            ),
            Group::default()
                .child(
                    self.menu_setting(
                        ("accent", "Accent"),
                        (settings.accent, accent.into()),
                        &accents.map(|(value, name)| (value, value.key().to_owned(), name.into())),
                        |settings, value| settings.accent = value,
                        cx,
                    )
                    .note("For the unread dot and the main button."),
                )
                .child(self.switch_row(
                    "show-keys",
                    "Show keys on buttons",
                    settings.show_keys,
                    true,
                    |settings, on| settings.show_keys = on,
                    cx,
                )),
        ]
    }
}
