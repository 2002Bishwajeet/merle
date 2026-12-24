//! The colours and measures of the buttons that sign in at a provider in the browser. They are the
//! providers' own, not roles of the palette, since both forbid drawing their logo on any other
//! button: <https://developers.google.com/identity/branding-guidelines> and
//! <https://learn.microsoft.com/en-us/entra/identity-platform/howto-add-branding-in-apps>.

use engine::Provider;
use gpui_kit::component::Theme;
use gpui_kit::{Hsla, Pixels, px, rgb};

pub struct SignInColours {
    pub fill: Hsla,
    pub stroke: Hsla,
    pub ink: Hsla,
}

impl SignInColours {
    pub fn of(provider: Provider, theme: &Theme) -> Self {
        let (fill, stroke, ink) = match (provider, theme.mode.is_dark()) {
            (Provider::Google, false) => (0xffffff, 0x747775, 0x1f1f1f),
            (Provider::Google, true) => (0x131314, 0x8e918f, 0xe3e3e3),
            (Provider::Microsoft, false) => (0xffffff, 0x8c8c8c, 0x5e5e5e),
            (Provider::Microsoft, true) => (0x2f2f2f, 0x2f2f2f, 0xffffff),
        };
        Self {
            fill: rgb(fill).into(),
            stroke: rgb(stroke).into(),
            ink: rgb(ink).into(),
        }
    }

    /// The fill under the pointer, and while it is pressed.
    pub fn hover_and_pressed(&self) -> (Hsla, Hsla) {
        let tinted = |amount| self.fill.blend(self.ink.opacity(amount));
        (tinted(0.08), tinted(0.16))
    }
}

/// The side of the provider's logo and the space between it and the label.
pub fn sign_in_logo(provider: Provider) -> (Pixels, Pixels) {
    match provider {
        Provider::Google => (px(20.), px(10.)),
        Provider::Microsoft => (px(21.), px(12.)),
    }
}
