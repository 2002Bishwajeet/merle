//! Settings › Appearance: the theme, the list's density, the accent and keys on buttons.

use engine::{Accent, Appearance, Density};
use gpui_kit::Context;

use super::SettingsScreen;
use super::controls::{Group, Row};
use crate::texts::LANGUAGES;

impl SettingsScreen {
    pub(super) fn appearance(&self, cx: &Context<Self>) -> Vec<Group> {
        let settings = self.mail.read(cx).settings();
        let appearance = |value: Appearance, name, line| (value, value.key(), name, line);
        let density = |value: Density, name, line| (value, value.key(), name, line);
        let accents = [
            (Accent::Blue, text!("appearance.blue")),
            (Accent::Green, text!("appearance.green")),
            (Accent::Orange, text!("appearance.orange")),
        ];
        let accent = accents
            .iter()
            .find(|(accent, _)| *accent == settings.accent)
            .map_or_default(|(_, name)| name.clone());
        vec![
            self.radio_setting(
                ("appearance", text!("appearance.theme")),
                settings.appearance,
                &[
                    appearance(
                        Appearance::System,
                        text!("appearance.system"),
                        text!("appearance.system_line"),
                    ),
                    appearance(
                        Appearance::Light,
                        text!("appearance.light"),
                        text!("appearance.light_line"),
                    ),
                    appearance(
                        Appearance::Dark,
                        text!("appearance.dark"),
                        text!("appearance.dark_line"),
                    ),
                    appearance(
                        Appearance::Dusk,
                        text!("appearance.dusk"),
                        text!("appearance.dusk_line"),
                    ),
                ],
                |settings, value| settings.appearance = value,
                cx,
            ),
            self.radio_setting(
                ("density", text!("appearance.density")),
                settings.density,
                &[
                    density(
                        Density::Comfortable,
                        text!("appearance.comfortable"),
                        text!("appearance.comfortable_line"),
                    ),
                    density(
                        Density::Compact,
                        text!("appearance.compact"),
                        text!("appearance.compact_line"),
                    ),
                ],
                |settings, value| settings.density = value,
                cx,
            ),
            Group::default()
                .child(
                    self.menu_setting(
                        ("accent", text!("appearance.accent")),
                        (settings.accent, accent),
                        &accents.map(|(value, name)| (value, value.key().to_owned(), name)),
                        |settings, value| settings.accent = value,
                        cx,
                    )
                    .note(text!("appearance.accent_note")),
                )
                .child(self.language(cx))
                .child(self.switch_row(
                    "show-keys",
                    text!("appearance.show_keys"),
                    settings.show_keys,
                    true,
                    |settings, on| settings.show_keys = on,
                    cx,
                )),
        ]
    }

    /// The language Merle's own texts are in: the system's, or one the user picks by its own name.
    fn language(&self, cx: &Context<Self>) -> Row {
        let chosen = self.mail.read(cx).settings().language.as_deref();
        let chosen = LANGUAGES.iter().find(|language| Some(language.tag) == chosen);
        let system = || text!("language.system");
        let named = LANGUAGES
            .iter()
            .map(|language| (Some(language.tag), language.tag.to_owned(), language.name.into()));
        let options: Vec<_> = [(None, "system".to_owned(), system())]
            .into_iter()
            .chain(named)
            .collect();
        self.menu_setting(
            ("language", text!("language.title")),
            (
                chosen.map(|language| language.tag),
                chosen.map_or_else(system, |language| language.name.into()),
            ),
            &options,
            |settings, tag| settings.language = tag.map(str::to_owned),
            cx,
        )
    }
}
