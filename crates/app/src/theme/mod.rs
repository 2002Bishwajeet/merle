//! The product theme over GPUI Kit's (docs/DESIGN.md, "Type, colour, spacing"): cool neutrals and
//! one blue-violet accent in light and dark, the type scale, and the window geometry. Colour and
//! pixel literals live in this module and nowhere else in the app; a test enforces it (#18).
//! Spacing and radius come from GPUI Kit's tokens: `cx.theme().spacing_tokens()`, `cx.theme().radius`.

#[cfg(test)]
mod literals;

use std::rc::Rc;
use std::sync::{Arc, LazyLock};

use engine::{Accent, Appearance, Settings};
use gpui_kit::component::{Theme, ThemeConfig, ThemeMode, ThemeRegistry};
use gpui_kit::{
    App, Context, FontFeatures, FontWeight, Pixels, Rems, Size, Styled, Subscription, Window, px, rems, size,
};

const THEMES: &str = include_str!("rust-mail.json");
const LIGHT: &str = "rust-mail Light";
const DARK: &str = "rust-mail Dark";

/// Installs the product palette as GPUI Kit's light and dark themes and applies the current mode.
/// Call once after `gpui_kit::init`.
pub fn init(cx: &mut App) {
    install(Accent::default(), cx);
    let mode = Theme::global(cx).mode;
    Theme::change(mode, None, cx);
}

/// Applies the appearance and accent the user chose, in every window. Does nothing before
/// `gpui_kit::init`, as in tests that open the mail without any UI.
pub fn apply(settings: &Settings, cx: &mut App) {
    if !cx.has_global::<ThemeRegistry>() {
        return;
    }
    install(settings.accent, cx);
    show_appearance(settings.appearance, None, cx);
}

/// Shows the windows light or dark as the user chose, or as the OS has it.
pub fn show_appearance(appearance: Appearance, window: Option<&mut Window>, cx: &mut App) {
    match appearance {
        Appearance::System => Theme::sync_system_appearance(window, cx),
        Appearance::Light => Theme::change(ThemeMode::Light, window, cx),
        Appearance::Dark => Theme::change(ThemeMode::Dark, window, cx),
    }
}

fn install(accent: Accent, cx: &mut App) {
    let Some((light, dark)) = product_themes(ThemeRegistry::global_mut(cx), accent) else {
        return;
    };
    let theme = Theme::global_mut(cx);
    theme.light_theme = light;
    theme.dark_theme = dark;
}

/// The bundled themes with `accent` in place of the blue-violet, registered under names of
/// their own the first time they are asked for.
fn product_themes(
    registry: &mut ThemeRegistry,
    accent: Accent,
) -> Option<(Rc<ThemeConfig>, Rc<ThemeConfig>)> {
    let (light, dark) = (
        format!("{LIGHT}{}", suffix(accent)),
        format!("{DARK}{}", suffix(accent)),
    );
    if !registry.themes().contains_key(light.as_str()) {
        registry.load_themes_from_str(&accented(accent)).ok()?;
    }
    let themes = registry.themes();
    Some((
        themes.get(light.as_str())?.clone(),
        themes.get(dark.as_str())?.clone(),
    ))
}

fn suffix(accent: Accent) -> String {
    match accent {
        Accent::Violet => String::new(),
        other => format!(" {}", other.key()),
    }
}

/// The bundled theme file with `accent`'s colours and theme names.
fn accented(accent: Accent) -> String {
    let mut themes = THEMES
        .replace(&format!("\"{LIGHT}\""), &format!("\"{LIGHT}{}\"", suffix(accent)))
        .replace(&format!("\"{DARK}\""), &format!("\"{DARK}{}\"", suffix(accent)));
    for (violet, colour) in VIOLET.iter().zip(accent_colours(accent)) {
        themes = themes.replace(violet, colour);
    }
    themes
}

/// The blue-violet in the bundled themes: light primary, hover and pressed, then dark primary,
/// hover, pressed and focus ring. Selections and the selected row are these with an alpha.
const VIOLET: [&str; 7] = [
    "#5a55d8", "#514cca", "#4843bb", "#6560e0", "#5b56d4", "#524dc7", "#7a76ea",
];

/// Each accent in [`VIOLET`]'s order, dark enough for white text in both modes.
fn accent_colours(accent: Accent) -> [&'static str; 7] {
    match accent {
        Accent::Violet => VIOLET,
        Accent::Blue => [
            "#2563eb", "#1d4ed8", "#1e40af", "#2563eb", "#1d4ed8", "#1e40af", "#60a5fa",
        ],
        Accent::Green => [
            "#15803d", "#166534", "#14532d", "#15803d", "#166534", "#14532d", "#4ade80",
        ],
        Accent::Orange => [
            "#c2410c", "#9a3412", "#7c2d12", "#c2410c", "#9a3412", "#7c2d12", "#fb923c",
        ],
    }
}

/// Switches between the light and dark theme whenever the OS appearance changes, unless the
/// user chose one.
pub fn follow_system_appearance<T: 'static>(window: &mut Window, cx: &mut Context<T>) -> Subscription {
    cx.observe_window_appearance(window, |_, window, cx| {
        if crate::settings::appearance(cx) == Appearance::System {
            Theme::sync_system_appearance(Some(window), cx);
        }
    })
}

/// The size a new main window opens at.
pub fn window_size() -> Size<Pixels> {
    size(px(1280.), px(800.))
}

/// The width of the message list column beside the reader.
pub fn message_list_width() -> Rems {
    rems(24.)
}

/// Below this window width the sidebar shrinks to its icons, leaving the reader room.
pub fn compact_sidebar_below() -> Rems {
    rems(70.)
}

/// The width of the account setup form.
pub fn setup_form_width() -> Rems {
    rems(28.)
}

/// The width of the sender column in a compact message row.
pub fn sender_column_width() -> Rems {
    rems(8.)
}

/// The narrowest a message row's snippet draws. With less room beside the subject it wraps onto a
/// hidden second line rather than drawing a lone ellipsis.
pub fn snippet_min_width() -> Rems {
    rems(6.)
}

/// The height of the gallery's mailbox frame. The sidebar lists its rows virtually, so it needs
/// a definite height to draw them.
pub fn gallery_mailboxes_height() -> Rems {
    rems(10.)
}

/// The narrowest the reader header or the remote content bar's text draws before the button
/// beside it wraps underneath.
pub fn reader_wrap_width() -> Rems {
    rems(10.)
}

/// The widest the reader's simplified text runs, to keep lines readable.
pub fn reader_text_width() -> Rems {
    rems(42.)
}

/// The tallest the reader's list of a thread's messages grows, about five compact rows, before it
/// scrolls and leaves the rest to the message.
pub fn thread_list_height() -> Rems {
    rems(12.)
}

/// How far above and below the lines on screen the reader lays out a plain-text body, so a
/// scroll doesn't uncover lines still to be laid out.
pub fn plain_text_overdraw() -> Pixels {
    px(600.)
}

/// The diameter of the unread dot in a message row.
pub fn unread_dot_size() -> Rems {
    rems(0.5)
}

/// The narrowest the text being typed into a recipient field draws before it wraps under the
/// chips.
pub fn recipient_input_width() -> Rems {
    rems(10.)
}

/// The width of the To, Cc, Bcc and Subject labels in the compose pane.
pub fn compose_label_width() -> Rems {
    rems(4.)
}

/// The tallest the quoted message below a draft's text grows before it scrolls.
pub fn quote_height() -> Rems {
    rems(14.)
}

/// The tallest Settings' list of contacts' keys grows, about six keys, before it scrolls. It
/// lists them virtually, as Autocrypt keeps a key for every sender that offers one.
pub fn contact_keys_height() -> Rems {
    rems(20.)
}

/// The padding around the Save and Open buttons laid over an image preview.
pub fn preview_actions_inset() -> Pixels {
    px(2.)
}

/// The theme's base font size in pixels, `font.size` in `rust-mail.json`: rems are this many
/// pixels.
const BASE_FONT_SIZE: f32 = 14.;

/// A row of the type table in docs/DESIGN.md ("Type, shape and space"). Sizes are in rems of the
/// theme's base font, so they follow interface zoom with the rest of GPUI Kit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextRole {
    /// Times, counts, group labels and chips: 12/16 at 400, with tabular figures.
    Meta,
    /// App-owned chrome such as snippets, notices, the trust line and descriptions: 13/18 at 400.
    Chrome,
    /// List rows, nav, controls and field labels: 14/20 at 400.
    List,
    /// The reader's body: 15 with a 1.7 line height, at 400.
    Reader,
    /// Pane titles and settings section titles: 16/24 at 600.
    PaneTitle,
    /// The reader's subject: 22/28 at 600.
    Subject,
    /// Onboarding step titles and the settings view title: 24/32 at 600.
    ViewTitle,
}

impl TextRole {
    pub fn size(self) -> Rems {
        rems(self.metrics().0 / BASE_FONT_SIZE)
    }

    pub fn line_height(self) -> Rems {
        rems(self.metrics().1 / BASE_FONT_SIZE)
    }

    pub fn weight(self) -> FontWeight {
        self.metrics().2
    }

    /// Whether the role's digits are tabular, so times and counts line up.
    fn tabular(self) -> bool {
        self == Self::Meta
    }

    fn metrics(self) -> (f32, f32, FontWeight) {
        match self {
            Self::Meta => (12., 16., FontWeight::NORMAL),
            Self::Chrome => (13., 18., FontWeight::NORMAL),
            Self::List => (14., 20., FontWeight::NORMAL),
            Self::Reader => (15., 15. * 1.7, FontWeight::NORMAL),
            Self::PaneTitle => (16., 24., FontWeight::SEMIBOLD),
            Self::Subject => (22., 28., FontWeight::SEMIBOLD),
            Self::ViewTitle => (24., 32., FontWeight::SEMIBOLD),
        }
    }
}

/// Inter's tabular figures, shared by every element that asks for them.
fn tabular_figures() -> FontFeatures {
    static TABULAR: LazyLock<FontFeatures> =
        LazyLock::new(|| FontFeatures(Arc::new(vec![("tnum".into(), 1)])));
    TABULAR.clone()
}

/// Sets an element's text from a [`TextRole`], and tabular figures for times, counts and sizes.
pub trait StyledText: Styled + Sized {
    fn text_role(self, role: TextRole) -> Self {
        let styled = self
            .text_size(role.size())
            .line_height(role.line_height())
            .font_weight(role.weight());
        if role.tabular() {
            styled.tabular_figures()
        } else {
            styled
        }
    }

    fn tabular_figures(self) -> Self {
        self.font_features(tabular_figures())
    }
}

impl<E: Styled> StyledText for E {}

#[cfg(test)]
mod tests {
    use gpui_kit::{Hsla, Rgba};

    use super::*;

    fn themes() -> (Theme, Theme) {
        themes_with(Accent::Violet)
    }

    fn themes_with(accent: Accent) -> (Theme, Theme) {
        let (light, dark) =
            product_themes(&mut ThemeRegistry::default(), accent).expect("bundled themes load");
        let applied = |config: Rc<ThemeConfig>| {
            let mut theme = Theme::default();
            theme.apply_config(&config);
            theme
        };
        (applied(light), applied(dark))
    }

    fn base_font_size() -> Pixels {
        themes().0.font_size
    }

    fn pixels(length: Rems) -> f32 {
        f32::from(length * base_font_size())
    }

    fn luminance(color: Rgba) -> f32 {
        let linear = |channel: f32| {
            if channel <= 0.040_45 {
                channel / 12.92
            } else {
                ((channel + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(color.r) + 0.7152 * linear(color.g) + 0.0722 * linear(color.b)
    }

    fn over(top: Hsla, bottom: Hsla) -> Rgba {
        let (top, bottom) = (top.to_rgb(), bottom.to_rgb());
        let mix = |a: f32, b: f32| a * top.a + b * (1. - top.a);
        Rgba {
            r: mix(top.r, bottom.r),
            g: mix(top.g, bottom.g),
            b: mix(top.b, bottom.b),
            a: 1.,
        }
    }

    /// WCAG 2.2 contrast ratio of `text` drawn on `surface`, which may be translucent over `ground`.
    fn contrast(text: Hsla, surface: Hsla, ground: Hsla) -> f32 {
        let surface = over(surface, ground);
        let text = luminance(over(text, surface.into()));
        let surface = luminance(surface);
        (text.max(surface) + 0.05) / (text.min(surface) + 0.05)
    }

    fn assert_readable(theme: &Theme) {
        let ground = theme.background;
        let pairs = [
            ("foreground", theme.foreground, theme.background, 7.),
            ("muted text", theme.muted_foreground, theme.background, 4.5),
            ("muted text on muted", theme.muted_foreground, theme.muted, 4.5),
            (
                "muted text in the sidebar",
                theme.muted_foreground,
                theme.sidebar,
                4.5,
            ),
            (
                "muted text on a selected row",
                theme.muted_foreground,
                theme.list_active,
                4.5,
            ),
            ("text on a selected row", theme.foreground, theme.list_active, 7.),
            (
                "active mailbox",
                theme.sidebar_accent_foreground,
                theme.sidebar_accent,
                7.,
            ),
            ("primary button", theme.primary_foreground, theme.primary, 4.5),
            ("error text", theme.danger, theme.background, 4.5),
            ("danger button", theme.danger_foreground, theme.danger, 4.5),
            ("focus ring", theme.ring, theme.background, 3.),
            ("unread dot", theme.primary, theme.background, 3.),
        ];
        for (name, text, surface, minimum) in pairs {
            let ratio = contrast(text, surface, ground);
            assert!(
                ratio >= minimum,
                "{} {name}: {ratio:.2} < {minimum}",
                theme.theme_name()
            );
        }
    }

    #[test]
    fn the_bundled_themes_cover_light_and_dark() {
        let (light, dark) = themes();
        assert_eq!((light.is_dark(), dark.is_dark()), (false, true));
    }

    #[test]
    fn light_theme_text_meets_wcag_aa() {
        assert_readable(&themes().0);
    }

    #[test]
    fn dark_theme_text_meets_wcag_aa() {
        assert_readable(&themes().1);
    }

    #[test]
    fn every_accent_meets_wcag_aa_in_light_and_dark() {
        for &accent in Accent::ALL {
            let (light, dark) = themes_with(accent);
            assert_readable(&light);
            assert_readable(&dark);
        }
    }

    #[test]
    fn an_accent_changes_the_primary_colour_alone() {
        let ((violet, _), (blue, _)) = (themes(), themes_with(Accent::Blue));
        assert!(violet.primary != blue.primary && violet.background == blue.background);
    }

    #[test]
    fn the_accent_is_blue_violet() {
        let (light, dark) = themes();
        for accent in [light.primary, dark.primary] {
            assert!((0.62..=0.75).contains(&accent.h), "hue {}", accent.h * 360.);
        }
    }

    #[test]
    fn neutrals_have_a_slight_cool_tint() {
        let (light, dark) = themes();
        for neutral in [light.border, light.muted_foreground, dark.background, dark.muted] {
            assert!((0.55..=0.7).contains(&neutral.h), "hue {}", neutral.h * 360.);
            assert!(neutral.s > 0. && neutral.s <= 0.25, "saturation {}", neutral.s);
        }
    }

    #[test]
    fn overlays_alone_cast_shadows() {
        let (light, dark) = themes();
        assert!(!light.shadow && !dark.shadow);
    }

    const ROLES: [TextRole; 7] = [
        TextRole::Meta,
        TextRole::Chrome,
        TextRole::List,
        TextRole::Reader,
        TextRole::PaneTitle,
        TextRole::Subject,
        TextRole::ViewTitle,
    ];

    #[test]
    fn the_base_font_size_is_14() {
        let (light, dark) = themes();
        assert_eq!((light.font_size, dark.font_size), (px(14.), px(14.)));
        assert_eq!(base_font_size(), px(BASE_FONT_SIZE));
    }

    #[test]
    fn the_bundled_face_is_the_ui_font() {
        let (light, dark) = themes();
        assert_eq!(
            (light.font_family.as_ref(), dark.font_family.as_ref()),
            ("Inter", "Inter")
        );
    }

    #[test]
    fn the_type_scale_follows_the_design_table() {
        let scale = ROLES.map(|role| {
            let round = |length: Rems| (pixels(length) * 100.).round() / 100.;
            (round(role.size()), round(role.line_height()), role.weight().0)
        });
        assert_eq!(
            scale,
            [
                (12., 16., 400.),
                (13., 18., 400.),
                (14., 20., 400.),
                (15., 25.5, 400.),
                (16., 24., 600.),
                (22., 28., 600.),
                (24., 32., 600.),
            ]
        );
    }

    #[test]
    fn times_use_tabular_figures() {
        assert!(TextRole::Meta.tabular());
        assert_eq!(tabular_figures().tag_value_list(), [("tnum".to_owned(), 1)]);
    }

    #[test]
    fn body_text_keeps_proportional_figures() {
        assert!(!TextRole::Reader.tabular() && !TextRole::List.tabular());
    }

    #[test]
    fn every_role_has_room_for_its_text() {
        for role in ROLES {
            assert!(role.line_height().0 > role.size().0, "{role:?}");
        }
    }
}
