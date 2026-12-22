use std::borrow::Cow;

use gpui_kit::assets::{Assets, icon_assets};
use gpui_kit::{App, AssetSource, Result, SharedString};

/// Inter 4.1 at 400, 500 and 600, the theme's UI face (SIL OFL 1.1, `assets/fonts/OFL.txt`).
const INTER: [&[u8]; 3] = [
    include_bytes!("../assets/fonts/Inter-Regular.ttf"),
    include_bytes!("../assets/fonts/Inter-Medium.ttf"),
    include_bytes!("../assets/fonts/Inter-SemiBold.ttf"),
];

/// The top bar's mark: the envelope-flap stroke of the monogram placeholder (docs/DESIGN.md,
/// "Shell"), drawn in `cta-ink` over a `cta` square.
pub const MARK: &str = "brand/mark.svg";
const MARK_SVG: &[u8] = include_bytes!("../assets/brand/mark.svg");

/// The strokes of the Merle mark (`docs/brand/merle-mark.svg` without its square), drawn in a tint.
pub const MARK_WAVE_PATH: &str = "merle-wave.svg";
const MARK_WAVE: &[u8] = include_bytes!("../assets/merle-wave.svg");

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
        Lock,
        LockOpen,
        ShieldCheck,
        ShieldAlert,
        ShieldQuestionMark,
        ImageOff,
        Flag,
        MailOpen,
        OctagonAlert,
        Download,
        FileImage,
        FileArchive,
        MailX,
        TextQuote,
        FolderInput,
        FolderPlus,
        MailCheck,
        AlarmClock,
        AlarmClockOff,
        CalendarClock,
        Bold,
        Italic,
        Link,
        List,
        ListOrdered
    ]
);

/// GPUI Kit's component icons plus the mailbox, toolbar and trust icons the app uses.
pub struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if path == MARK {
            return Ok(Some(Cow::Borrowed(MARK_SVG)));
        }
        if path == MARK_WAVE_PATH {
            return Ok(Some(Cow::Borrowed(MARK_WAVE)));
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
    fn the_bundled_fonts_load() {
        let faces = INTER.map(|bytes| {
            let face = face(bytes);
            let name = |id| {
                face.localized_strings(id)
                    .english_or_first()
                    .map(|name| name.to_string())
            };
            let family = name(StringId::TYPOGRAPHIC_FAMILY_NAME).or_else(|| name(StringId::FAMILY_NAME));
            (family, face.attributes().weight.value())
        });
        let inter = || Some("Inter".to_owned());
        assert_eq!(faces, [(inter(), 400.), (inter(), 500.), (inter(), 600.)]);
        assert!(text_system().all_font_names().iter().any(|name| name == "Inter"));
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
    fn loads_the_mark() {
        assert!(AppAssets.load(MARK_WAVE_PATH).unwrap().is_some());
    }

    #[test]
    fn loads_mailbox_icons() {
        assert!(AppAssets.load("icons/trash.svg").unwrap().is_some());
    }

    #[test]
    fn loads_trust_icons() {
        assert!(AppAssets.load("icons/shield-check.svg").unwrap().is_some());
    }

    #[test]
    fn loads_the_monogram_mark() {
        let mark = AppAssets.load(MARK).unwrap().expect("the mark is bundled");
        assert!(std::str::from_utf8(&mark).unwrap().starts_with("<svg"));
    }

    #[test]
    fn falls_back_to_component_icons() {
        assert!(AppAssets.load("icons/inbox.svg").unwrap().is_some());
    }
}
