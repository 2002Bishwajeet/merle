use std::borrow::Cow;

use engine::Provider;
use gpui_kit::assets::{Assets, icon_assets};
use gpui_kit::{App, AssetSource, Result, SharedString};

/// Inter 4.1 at 400, 500 and 600, the theme's UI face (SIL OFL 1.1, `assets/fonts/OFL.txt`), and its italics at 400
/// and 600 for the text of a message being written: GPUI doesn't slant a face that has none.
const INTER: [&[u8]; 5] = [
    include_bytes!("../assets/fonts/Inter-Regular.ttf"),
    include_bytes!("../assets/fonts/Inter-Medium.ttf"),
    include_bytes!("../assets/fonts/Inter-SemiBold.ttf"),
    include_bytes!("../assets/fonts/Inter-Italic.ttf"),
    include_bytes!("../assets/fonts/Inter-SemiBoldItalic.ttf"),
];

/// The strokes of the Merle mark (`docs/brand/merle-mark.svg` without its square), drawn in a tint.
pub const MARK_WAVE_PATH: &str = "merle-wave.svg";
const MARK_WAVE: &[u8] = include_bytes!("../assets/merle-wave.svg");

/// The name alone, as outlines (`docs/brand/wordmark.svg`), drawn in a tint.
pub const WORDMARK_PATH: &str = "merle-wordmark.svg";
const WORDMARK: &[u8] = include_bytes!("../assets/merle-wordmark.svg");

/// The waves that run off the card of the user's own key, drawn in a tint.
pub(crate) const KEY_WAVES_PATH: &str = "key-waves.svg";
const KEY_WAVES: &[u8] = include_bytes!("../assets/key-waves.svg");

/// The logos of the providers that sign in through the browser, each its provider's trademark
/// (`THIRD_PARTY_NOTICES.md`). Google's SVG blends its colours with CSS, which GPUI can't draw, so
/// its logo ships drawn from that file at 20, 40 and 80 px.
const PROVIDER_LOGOS: [(&str, &[u8]); 4] = [
    (
        "signin/google@1x.png",
        include_bytes!("../assets/signin/google@1x.png"),
    ),
    (
        "signin/google@2x.png",
        include_bytes!("../assets/signin/google@2x.png"),
    ),
    (
        "signin/google@4x.png",
        include_bytes!("../assets/signin/google@4x.png"),
    ),
    (
        "signin/microsoft.svg",
        include_bytes!("../assets/signin/microsoft.svg"),
    ),
];

/// The path of `provider`'s logo for a window that draws `scale` pixels to a point.
pub(crate) fn provider_logo(provider: Provider, scale: f32) -> &'static str {
    let [once, twice, four_times, microsoft] = PROVIDER_LOGOS.map(|(path, _)| path);
    match provider {
        Provider::Google if scale <= 1. => once,
        Provider::Google if scale <= 2. => twice,
        Provider::Google => four_times,
        Provider::Microsoft => microsoft,
    }
}

/// The etchings by Charles Meryon the first launch shows, one per step, in a night print for the
/// dark themes and an Aegean-ink one for the light theme (public domain; credits in
/// `docs/brand/BRAND.md`). They stay encoded in the binary until a step decodes the one it shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Print {
    /// Le Pont-au-Change, 1854: the welcome.
    PontAuChange,
    /// Le Petit Pont, 1850: the address.
    PetitPont,
    /// La Galerie Notre-Dame, 1853: signing in.
    Galerie,
    /// Le Stryge, 1853: sealing letters.
    Stryge,
    /// Saint-Étienne-du-Mont, 1852: the first sync.
    SaintEtienne,
}

impl Print {
    /// The print as a JPEG, the night one when `night`.
    pub fn jpeg(self, night: bool) -> &'static [u8] {
        match (self, night) {
            (Self::PontAuChange, true) => include_bytes!("../assets/onboarding/pont-au-change-night.jpg"),
            (Self::PontAuChange, false) => include_bytes!("../assets/onboarding/pont-au-change-day.jpg"),
            (Self::PetitPont, true) => include_bytes!("../assets/onboarding/petitpont-night.jpg"),
            (Self::PetitPont, false) => include_bytes!("../assets/onboarding/petitpont-day.jpg"),
            (Self::Galerie, true) => include_bytes!("../assets/onboarding/galerie-night.jpg"),
            (Self::Galerie, false) => include_bytes!("../assets/onboarding/galerie-day.jpg"),
            (Self::Stryge, true) => include_bytes!("../assets/onboarding/stryge-night.jpg"),
            (Self::Stryge, false) => include_bytes!("../assets/onboarding/stryge-day.jpg"),
            (Self::SaintEtienne, true) => include_bytes!("../assets/onboarding/stetienne-night.jpg"),
            (Self::SaintEtienne, false) => include_bytes!("../assets/onboarding/stetienne-day.jpg"),
        }
    }
}

/// Pieces cut out of Meryon's plates, one for each folder that says it is empty and one for the
/// pages that add an account (public domain; credits in `docs/brand/BRAND.md`). Each ships once, as the darkness of its ink, and takes
/// the theme's colour when it is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Etching {
    /// Birds over the Seine, from Le Pont-au-Change: the Inbox.
    Birds,
    /// The bell tower of Saint-Étienne-du-Mont: Snoozed and Scheduled.
    ClockTower,
    /// An arch of the Pont-au-Change: Sent.
    Arch,
    /// Tracery half drawn, from La Galerie Notre-Dame: Drafts.
    Tracery,
    /// Two towers of the Conciergerie, from Le Pont-au-Change: Archive.
    Towers,
    /// The chimera of Le Stryge: Junk.
    Stryge,
    /// A plume of smoke, from Le Pont-au-Change: Trash.
    Smoke,
    /// The arches of Le Petit Pont: beside the pages that add an account.
    Bridge,
}

impl Etching {
    /// The ink as a grey WebP, white where it is darkest.
    pub(crate) fn webp(self) -> &'static [u8] {
        match self {
            Self::Birds => include_bytes!("../assets/quiet/birds.webp"),
            Self::ClockTower => include_bytes!("../assets/quiet/clock.webp"),
            Self::Arch => include_bytes!("../assets/quiet/arch.webp"),
            Self::Tracery => include_bytes!("../assets/quiet/tracery.webp"),
            Self::Towers => include_bytes!("../assets/quiet/towers.webp"),
            Self::Stryge => include_bytes!("../assets/quiet/stryge.webp"),
            Self::Smoke => include_bytes!("../assets/quiet/smoke.webp"),
            Self::Bridge => include_bytes!("../assets/accounts/bridge.webp"),
        }
    }
}

/// Registers the bundled faces with the text system. The system's faces stay loaded, so text in
/// scripts Inter lacks (CJK, Arabic, Hebrew, Devanagari, Thai) falls back to them.
pub fn load_fonts(cx: &App) -> Result<()> {
    cx.text_system().add_fonts(INTER.map(Cow::Borrowed).into())
}

icon_assets!(
    MailIcons,
    [
        Send,
        FilePen,
        Archive,
        Trash,
        FileText,
        Reply,
        ReplyAll,
        Forward,
        Paperclip,
        SquarePen,
        PictureInPicture2,
        BookUser,
        Lock,
        LockOpen,
        Monitor,
        ShieldCheck,
        BadgeCheck,
        ShieldAlert,
        ShieldQuestionMark,
        ImageOff,
        Flag,
        MailOpen,
        Mail,
        OctagonAlert,
        Download,
        FileImage,
        FileArchive,
        MailX,
        TextQuote,
        FolderInput,
        ListFilter,
        ArrowUp,
        ArrowDown,
        FolderPlus,
        MailCheck,
        AlarmClock,
        AlarmClockOff,
        BellOff,
        CalendarClock,
        CalendarPlus,
        Bold,
        Italic,
        Link,
        List,
        ListOrdered,
        KeyRound,
        Image,
        WifiOff,
        Clock,
        Plug,
        Server,
        Pencil,
        Camera,
        Save,
        Maximize2,
        Minimize2,
        Ban,
        GripVertical
    ]
);

/// GPUI Kit's component icons plus the mailbox, toolbar and trust icons the app uses.
pub struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match path {
            MARK_WAVE_PATH => return Ok(Some(Cow::Borrowed(MARK_WAVE))),
            WORDMARK_PATH => return Ok(Some(Cow::Borrowed(WORDMARK))),
            KEY_WAVES_PATH => return Ok(Some(Cow::Borrowed(KEY_WAVES))),
            _ => {}
        }
        if let Some((_, logo)) = PROVIDER_LOGOS.iter().find(|(name, _)| *name == path) {
            return Ok(Some(Cow::Borrowed(*logo)));
        }
        match MailIcons.load(path)? {
            Some(icon) => Ok(Some(icon)),
            None => Assets.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths = Assets.list(path)?;
        paths.extend(MailIcons.list(path)?);
        paths.sort();
        paths.dedup();
        Ok(paths)
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{FontWeight, TextSystem, font, px};
    use skrifa::attribute::Style as FaceStyle;
    use skrifa::instance::{LocationRef, Size};
    use skrifa::string::StringId;
    use skrifa::{FontRef, MetadataProvider as _};

    use super::*;

    const SEMIBOLD: &[u8] = INTER[2];

    /// The platform's text system, with the system's faces, and the bundled ones added.
    fn text_system() -> TextSystem {
        let text_system = TextSystem::new(gpui_kit::platform::current_platform(true).text_system());
        text_system
            .add_fonts(INTER.map(Cow::Borrowed).into())
            .expect("the bundled faces load");
        text_system
    }

    fn face(bytes: &[u8]) -> FontRef<'_> {
        FontRef::new(bytes).expect("a TrueType face")
    }

    #[test]
    fn google_s_logo_is_drawn_from_a_picture_at_least_as_sharp_as_the_screen() {
        let sizes = [(1., 20), (1.25, 40), (2., 40), (3., 80), (4., 80)].map(|(scale, side)| {
            let logo = AppAssets.load(provider_logo(Provider::Google, scale)).unwrap();
            let picture = image::load_from_memory(&logo.expect("a logo")).expect("a picture");
            ((picture.width(), picture.height()), (side, side))
        });
        assert!(sizes.iter().all(|(drawn, wanted)| drawn == wanted), "{sizes:?}");
    }

    #[test]
    fn the_bundled_faces_are_inter_in_three_weights_and_two_italics() {
        let faces = INTER.map(|bytes| {
            let face = face(bytes);
            let name = |id| {
                face.localized_strings(id)
                    .english_or_first()
                    .map(|name| name.to_string())
            };
            let family = name(StringId::TYPOGRAPHIC_FAMILY_NAME).or_else(|| name(StringId::FAMILY_NAME));
            let italic = face.attributes().style != FaceStyle::Normal;
            (family, face.attributes().weight.value(), italic)
        });
        let inter = |weight, italic| (Some("Inter".to_owned()), weight, italic);
        let upright = [400., 500., 600.].map(|weight| inter(weight, false));
        assert_eq!(faces[..3], upright);
        assert_eq!(faces[3..], [inter(400., true), inter(600., true)]);
    }

    #[test]
    fn semibold_resolves_to_the_bundled_inter_semibold() {
        let face = face(SEMIBOLD);
        let glyph = face.charmap().map('n').expect("Inter has an n");
        let bundled = face
            .glyph_metrics(Size::unscaled(), LocationRef::default())
            .advance_width(glyph)
            .expect("an advance");
        // At one em in font units, an advance in pixels is the advance in font units.
        let em = px(f32::from(
            face.metrics(Size::unscaled(), LocationRef::default())
                .units_per_em,
        ));
        let text_system = text_system();
        let advance = |weight| {
            let font_id = text_system.resolve_font(&gpui_kit::Font {
                weight,
                ..font("Inter")
            });
            f32::from(text_system.advance(font_id, em, 'n').expect("an advance").width).round()
        };
        assert_eq!(advance(FontWeight::SEMIBOLD), bundled.round());
        assert_ne!(advance(FontWeight::NORMAL), advance(FontWeight::SEMIBOLD));
    }

    #[test]
    fn the_marks_the_apps_icons_and_the_components_ones_load() {
        for path in [
            MARK_WAVE_PATH,
            WORDMARK_PATH,
            "icons/trash.svg",
            "icons/maximize-2.svg",
            "icons/minimize-2.svg",
            "icons/picture-in-picture-2.svg",
            "icons/inbox.svg",
        ] {
            assert!(AppAssets.load(path).unwrap().is_some(), "{path}");
        }
    }

    #[test]
    fn every_print_is_a_jpeg_in_both_lights() {
        let prints = [
            Print::PontAuChange,
            Print::PetitPont,
            Print::Galerie,
            Print::Stryge,
            Print::SaintEtienne,
        ];
        for print in prints {
            for night in [true, false] {
                assert!(print.jpeg(night).starts_with(&[0xff, 0xd8]), "{print:?} {night}");
            }
            assert_ne!(print.jpeg(true), print.jpeg(false), "{print:?}");
        }
    }
}
