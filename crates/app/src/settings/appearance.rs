//! Settings › Appearance: the theme, the list's density and the accent.

use engine::{Accent, Appearance, Density};
use gpui_kit::Context;

use super::SettingsScreen;
use super::controls::Section;

impl SettingsScreen {
    pub(super) fn appearance(&self, cx: &Context<Self>) -> Vec<Section> {
        let appearances = [
            (Appearance::System, "System"),
            (Appearance::Light, "Light"),
            (Appearance::Dark, "Dark"),
            (Appearance::Dusk, "Dusk"),
        ]
        .map(|(value, label)| (value, label, format!("appearance-{}", value.key())));
        let densities = [
            (Density::Comfortable, "Comfortable"),
            (Density::Compact, "Compact"),
        ]
        .map(|(value, label)| (value, label, format!("density-{}", value.key())));
        let accents = [
            (Accent::Blue, "Blue"),
            (Accent::Green, "Green"),
            (Accent::Orange, "Orange"),
        ]
        .map(|(value, label)| (value, label, format!("accent-{}", value.key())));
        vec![
            Section::new("Theme")
                .description(
                    "Light, dark, dusk with more separation between surfaces, or light or dark as the system has it.",
                )
                .child(self.segmented(
                    "appearance",
                    |settings| settings.appearance,
                    appearances,
                    |settings, value| settings.appearance = value,
                    cx,
                )),
            Section::new("Density")
                .description("Comfortable shows the subject under the sender; compact fits more messages.")
                .child(self.segmented(
                    "density",
                    |settings| settings.density,
                    densities,
                    |settings, value| settings.density = value,
                    cx,
                )),
            Section::new("Accent")
                .description("For the unread dot and the main button.")
                .child(self.segmented(
                    "accent",
                    |settings| settings.accent,
                    accents,
                    |settings, value| settings.accent = value,
                    cx,
                )),
        ]
    }
}
