//! The product theme over GPUI Kit's (docs/DESIGN.md): the colour role table in [`palette`]
//! mapped onto GPUI Kit's theme keys in light and dark, the type scale, and the window geometry.
//! Colour and pixel literals live in this module and nowhere else in the app; a test enforces
//! it (#18). Spacing and radius come from GPUI Kit's tokens: `cx.theme().spacing_tokens()`,
//! `cx.theme().radius`.

pub mod accounts;
#[cfg(test)]
mod literals;
mod palette;
pub mod pictures;
pub mod sign_in;

use std::rc::Rc;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use engine::{
    Accent, Appearance, ComposeCorner, Density, MAX_LIST_WIDTH, MIN_LIST_WIDTH, Settings, TextSize,
};
use gpui_kit::base::{Root, RootPlugin, SpacingTokens};
use gpui_kit::component::input::CursorBlink;
use gpui_kit::component::{Theme, ThemeConfig, ThemeConfigColors, ThemeMode, ThemeRegistry};
use gpui_kit::{
    App, BoxShadow, Context, DefiniteLength, Div, Empty, FontFeatures, FontWeight, Global, Hsla, IntoElement,
    Pixels, Point, Rems, Render, Rgba, SharedString, Size, Stateful, Styled, Subscription, UnderlineStyle,
    Window, point, px, relative, rems, size,
};

use crate::assets::Etching;
use palette::{DARK_AVATARS, LIGHT_AVATARS, PALETTE, Palette, Roles};

const LIGHT: &str = "rust-mail Light";
const DARK: &str = "rust-mail Dark";
const DUSK: &str = "rust-mail Dusk";

/// Installs the product palette as GPUI Kit's light and dark themes and applies the current mode.
/// Call once after `gpui_kit::init`.
pub fn init(cx: &mut App) {
    Root::register_plugin::<RemSize>(cx, |_, _| RemSize);
    install(Appearance::default(), Accent::default(), Theme::global_mut(cx));
    let mode = Theme::global(cx).mode;
    Theme::change(mode, None, cx);
}

/// How much larger than usual the text size in effect draws everything.
struct TextScale(f32);

impl Global for TextScale {}

/// What `size` makes of today's sizes (docs/DESIGN.md, "Settings").
pub fn text_scale(size: TextSize) -> f32 {
    match size {
        TextSize::Smaller => 0.93,
        TextSize::Default => 1.,
        TextSize::Larger => 1.07,
        TextSize::Large => 1.14,
        TextSize::Largest => 1.25,
    }
}

fn scale_in_effect(cx: &App) -> f32 {
    cx.try_global::<TextScale>().map_or(1., |scale| scale.0)
}

/// How much larger than usual `window` draws, for what isn't sized in rems.
pub fn zoom(window: &Window) -> f32 {
    f32::from(window.rem_size()) / REM_SIZE
}

/// How large the element being drawn comes out beside the rest of its window: 1, or
/// [`mail_picture_scale`] in the mail window Appearance shows. For what a component that is drawn
/// there has in pixels.
pub(crate) fn drawn_at(window: &Window, cx: &App) -> f32 {
    zoom(window) / scale_in_effect(cx)
}

/// GPUI Kit's spacing for the element being drawn, at the scale of [`drawn_at`].
pub(crate) fn spacing(window: &Window, cx: &App) -> SpacingTokens {
    let scale = drawn_at(window, cx);
    let mut space = Theme::global(cx).spacing_tokens();
    for gap in [
        &mut space.xxs,
        &mut space.xs,
        &mut space.sm,
        &mut space.md,
        &mut space.lg,
        &mut space.xl,
        &mut space.xxl,
    ] {
        *gap *= scale;
    }
    space
}

/// Keeps every window's rem at [`REM_SIZE`] and its text at [`BASE_FONT_SIZE`], both as large as
/// the chosen text size makes them. It is registered after Kit's own root plugin, so its `prepare`
/// runs after Kit sets the rem to the font size.
struct RemSize;

impl Render for RemSize {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

impl RootPlugin for RemSize {
    fn prepare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.set_rem_size(px(REM_SIZE * scale_in_effect(cx)));
        // Changing reduced motion only redraws the windows, so a draw is where to see it.
        let blink = caret_blink(cx.reduce_motion());
        if Theme::global(cx).cursor_blink != blink {
            Theme::global_mut(cx).cursor_blink = blink;
            Theme::sync_base(cx);
        }
    }

    fn style(&self, surface: &mut Stateful<Div>, _: &mut Window, cx: &mut App) {
        surface.style().text.font_size = Some(px(BASE_FONT_SIZE * scale_in_effect(cx)).into());
    }
}

/// Applies the appearance, accent and text size the user chose, in every window. Does nothing before
/// `gpui_kit::init`, as in tests that open the mail without any UI.
pub fn apply(settings: &Settings, cx: &mut App) {
    cx.set_global(TextScale(text_scale(settings.text_size)));
    if !cx.has_global::<ThemeRegistry>() {
        return;
    }
    install(settings.appearance, settings.accent, Theme::global_mut(cx));
    show_appearance(settings.appearance, None, cx);
}

/// Shows the windows light, dark or Dusk as the user chose, or light or dark as the OS has it.
/// [`apply`] has installed Dusk as the dark theme by then.
pub fn show_appearance(appearance: Appearance, window: Option<&mut Window>, cx: &mut App) {
    match appearance {
        Appearance::System => Theme::sync_system_appearance(window, cx),
        Appearance::Light => Theme::change(ThemeMode::Light, window, cx),
        Appearance::Dark | Appearance::Dusk => Theme::change(ThemeMode::Dark, window, cx),
    }
}

/// GPUI Kit keeps `list.active` at 20% alpha at most, so its selected list items draw `accent`
/// in place of the active highlight. `accent` also paints Ghost button and menu item hover, so
/// it holds `active`; a list row draws its own state over it (`MessageRow`).
fn install(appearance: Appearance, accent: Accent, theme: &mut Theme) {
    let (light, dark, dusk) = product_themes(&PALETTE, accent);
    theme.light_theme = light;
    theme.dark_theme = if appearance == Appearance::Dusk {
        dusk
    } else {
        dark
    };
    theme.list.active_highlight = false;
    theme.cursor_blink = caret_blink(false);
    theme.notification.width = toast_width();
}

/// The caret blinks until 10 s without a key or click, and not at all with reduced motion.
fn caret_blink(reduce_motion: bool) -> CursorBlink {
    if reduce_motion {
        CursorBlink::steady()
    } else {
        CursorBlink::blinking(Duration::from_millis(500)).with_idle_timeout(Duration::from_secs(10))
    }
}

/// The opaque fill of a checked row or a chosen option: the `selected` role.
pub fn selected_fill(theme: &Theme) -> Hsla {
    theme.sidebar_accent
}

/// How a misspelt word is underlined: a wave in the `error` role, apart from a link's straight line.
pub fn misspelt(theme: &Theme) -> UnderlineStyle {
    UnderlineStyle {
        thickness: px(1.),
        color: Some(theme.danger),
        wavy: true,
    }
}

/// GPUI Kit's light, dark and Dusk themes for `palette` with `accent`.
fn product_themes(palette: &Palette, accent: Accent) -> (Rc<ThemeConfig>, Rc<ThemeConfig>, Rc<ThemeConfig>) {
    let palette = accented(palette, accent);
    let theme = |name: &'static str, mode, roles: &Roles| {
        let mut config = ThemeConfig::default();
        config.name = SharedString::new_static(name);
        config.mode = mode;
        config.font_size = Some(BASE_FONT_SIZE);
        config.font_family = Some(SharedString::new_static("Inter"));
        config.radius = Some(8);
        config.radius_lg = Some(12);
        config.shadow = Some(false);
        config.colors = colors(roles);
        Rc::new(config)
    };
    (
        theme(LIGHT, ThemeMode::Light, &palette.light),
        theme(DARK, ThemeMode::Dark, &palette.dark),
        theme(DUSK, ThemeMode::Dark, &palette.dusk),
    )
}

/// `palette` with `accent` in `cta` and `unread_dot`, a lighter shade in Dark and Dusk, whose
/// `cta-ink` is dark. Blue is the table's own.
fn accented(palette: &Palette, accent: Accent) -> Palette {
    let mut palette = *palette;
    let (colour, light_colour) = match accent {
        Accent::Blue => return palette,
        Accent::Green => ("#15803d", "#4ade80"),
        Accent::Orange => ("#c2410c", "#fb923c"),
    };
    for (roles, colour) in [
        (&mut palette.light, colour),
        (&mut palette.dark, light_colour),
        (&mut palette.dusk, light_colour),
    ] {
        roles.cta = colour;
        roles.unread_dot = colour;
    }
    palette
}

/// GPUI Kit's theme keys from the roles. Keys left out fall back, in GPUI Kit, to one set here:
/// hover and pressed shades to their base, `popover`, `list` and `tab` to `background`, `input`
/// and the other borders to `border`, `link`, `progress_bar` and `drop_target` to `primary`.
fn colors(roles: &Roles) -> ThemeConfigColors {
    let role = |value: &'static str| Some(SharedString::new_static(value));
    let clear = |value: &str| Some(SharedString::from(format!("{value}00")));
    let mut colors = ThemeConfigColors::default();

    colors.sidebar = role(roles.frame);
    colors.title_bar = role(roles.frame);

    colors.background = role(roles.sheet);
    colors.danger_foreground = role(roles.sheet);
    colors.scrollbar = clear(roles.sheet);

    colors.muted = role(roles.field);
    colors.group_box = role(roles.field);
    colors.skeleton = role(roles.field);

    colors.border = role(roles.line);
    colors.switch = role(roles.line);

    colors.foreground = role(roles.ink);
    colors.caret = role(roles.ink);
    colors.warning = role(roles.ink);

    colors.muted_foreground = role(roles.mute);
    colors.scrollbar_thumb = role(roles.mute);

    colors.accent = role(roles.active);
    colors.list_active = role(roles.selected);
    colors.list_active_border = role(roles.selected);
    colors.sidebar_accent = role(roles.selected);
    colors.selection = role(roles.selected);

    colors.list_hover = role(roles.active);
    colors.secondary_hover = role(roles.active);
    colors.secondary_active = role(roles.active);

    colors.secondary = role(roles.chip);

    colors.primary = role(roles.cta);
    colors.ring = role(roles.cta);
    colors.primary_foreground = role(roles.cta_ink);

    colors.success = role(roles.ok);

    colors.chart_1 = role(roles.labels[0]);
    colors.chart_2 = role(roles.labels[1]);
    colors.chart_3 = role(roles.labels[2]);
    colors.chart_4 = role(roles.labels[3]);

    colors.danger = role(roles.error);
    colors.button_danger = role(roles.error);
    colors.button_danger_hover = role(roles.error);
    colors.button_danger_active = role(roles.error);
    colors.button_danger_foreground = role(roles.sheet);
    colors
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

/// The smaller of the two window sizes screens are checked at.
#[cfg(test)]
pub fn narrow_window_size() -> Size<Pixels> {
    size(px(900.), px(700.))
}

/// A window that leaves the compose pane at the narrowest it is checked at.
#[cfg(test)]
pub fn compose_narrow_window_size() -> Size<Pixels> {
    size(px(560.), px(700.))
}

/// The width of the message list column for a saved `width`, held between 308 and 504 px.
pub fn message_list_width(width: u32) -> Rems {
    let width = width.clamp(MIN_LIST_WIDTH, MAX_LIST_WIDTH);
    rems(f32::from(u16::try_from(width).unwrap_or(u16::MAX)) / REM_SIZE)
}

/// The list column's width for a pointer `from_edge` pixels from its left edge, in the pixels
/// `Settings::list_width` keeps, held between 308 and 504 px.
pub fn list_width_at(from_edge: Pixels, rem_size: Pixels) -> u32 {
    let base = f32::from(from_edge) / f32::from(rem_size) * REM_SIZE;
    #[rustfmt::skip]
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // guard: held at 0 or more, and a pixel width is far below u32::MAX
    let width = base.round().max(0.) as u32;
    width.clamp(MIN_LIST_WIDTH, MAX_LIST_WIDTH)
}

/// How wide `text` draws in the size of [`TextRole::Label`] and [`TextRole::List`].
pub(crate) fn label_width(text: SharedString, weight: FontWeight, window: &Window) -> Pixels {
    let mut style = window.text_style();
    style.font_weight = weight;
    let run = style.to_run(text.len());
    let size = TextRole::Label.size().to_pixels(window.rem_size());
    let line = window.text_system().layout_line(text, size, &[run], None);
    line.width.ceil()
}

/// How wide the widest of `labels` draws at the weight of [`TextRole::List`].
pub(crate) fn widest_label<const N: usize>(labels: [SharedString; N], window: &Window) -> Pixels {
    labels
        .into_iter()
        .map(|label| label_width(label, TextRole::List.weight(), window))
        .fold(Pixels::ZERO, Pixels::max)
}

/// Below this window width, 1000 px, one pane shows at a time: the list,
/// or the reader over it.
pub fn one_pane_below() -> Rems {
    rems(1000. / REM_SIZE)
}

/// Whether the window is narrower than `one_pane_below`.
pub fn one_pane(window: &gpui_kit::Window) -> bool {
    window.viewport_size().width < one_pane_below().to_pixels(window.rem_size())
}

/// Below this window width, 1120 px, the sidebar shrinks to its icons,
/// leaving the reader room.
pub fn compact_sidebar_below() -> Rems {
    rems(1120. / REM_SIZE)
}

/// The height of the top bar and of every pane header, so their titles share a baseline.
pub fn header_height() -> Rems {
    rems(48. / REM_SIZE)
}

/// Where macOS draws the traffic lights over the transparent title bar: 16 px in, and centred in
/// the 48 px top bar, as AppKit's buttons are 16 px tall.
pub fn traffic_lights() -> Point<Pixels> {
    point(px(16.), px(16.))
}

/// The room the top bar leaves on its left for the macOS traffic lights.
pub fn traffic_lights_inset() -> Rems {
    rems(80. / REM_SIZE)
}

/// The keyboard sheet's width, where the window has room for it.
pub fn keyboard_sheet_width() -> Rems {
    rems(860. / REM_SIZE)
}

/// What the keyboard sheet leaves clear between itself and the window's edges.
pub fn keyboard_sheet_margin() -> Pixels {
    px(32.)
}

/// How tall the keyboard sheet's columns and foot may be for the dialog around them to stay inside its margin:
/// less the margins, the dialog's `padding`, twice, its title (1.25 rem), the gap under that (0.5 rem) and its border.
pub fn keyboard_sheet_height(window: Pixels, padding: Pixels, rem: Pixels) -> Pixels {
    window - keyboard_sheet_margin() * 2. - padding * 2. - rems(1.75).to_pixels(rem) - px(2.)
}

/// The most of a list of folders, or of messages left out, "Import mail" shows without scrolling.
pub fn import_list_height() -> Rems {
    rems(240. / REM_SIZE)
}

/// The most of the list of known senders Settings shows without scrolling: five of its rows.
pub fn known_senders_height() -> Rems {
    settings_row_height() * 5.
}

/// The height of chrome controls: the top bar's search field and toolbar buttons.
pub fn control_height() -> Rems {
    rems(32. / REM_SIZE)
}

/// The height of form controls, onboarding's and the sidebar's Compose button.
pub fn form_control_height() -> Rems {
    rems(40. / REM_SIZE)
}

/// The widest the top bar's search field draws over a list that fills the window.
pub fn search_width() -> Rems {
    rems(560. / REM_SIZE)
}

/// Where the top bar's mark starts.
pub fn top_bar_inset() -> Rems {
    rems(16. / REM_SIZE)
}

/// The height of the name beside the top bar's mark.
pub fn top_bar_wordmark_height() -> Pixels {
    px(17.)
}

/// Where the list's title, day headings and avatars start in its column.
pub fn list_text_inset() -> Rems {
    rems(32. / REM_SIZE)
}

/// The padding beside the reader's toolbar, so its first icon stands over the subject.
pub fn toolbar_inset() -> Pixels {
    px(26.)
}

/// The side of the top bar's mark.
pub fn top_bar_mark_size() -> Rems {
    rems(24. / REM_SIZE)
}

/// The corner radius of the top bar's search field and of Compose.
pub fn field_radius() -> Pixels {
    px(10.)
}

/// The room beside the list's rows, which the search field above and the toast below line up with.
pub fn list_gutter() -> Pixels {
    px(8.)
}

/// The width of a toast: a list column's at its preferred width, less its gutters.
pub fn toast_width() -> Pixels {
    px(376.)
}

/// The height of a toast: one line and its button.
pub fn toast_height() -> Pixels {
    px(44.)
}

/// The room above and below the text of a toast that is as high as what it holds.
pub fn toast_padding() -> Rems {
    rems(14. / REM_SIZE)
}

/// How far from the window's left edge a toast sits: under the list's rows, or centred under the
/// one pane.
pub fn toast_left(window: &Window) -> Pixels {
    let (width, rem) = (window.viewport_size().width, window.rem_size());
    let sidebar = match width < compact_sidebar_below().to_pixels(rem) {
        true => rail_width(),
        false => sidebar_width(),
    };
    match width < one_pane_below().to_pixels(rem) {
        true => sidebar + (width - sidebar - toast_width()) / 2.,
        false => sidebar + list_gutter(),
    }
}

/// How far from the window's bottom edge a toast sits: above the drafts `folded` under the list.
pub fn toast_bottom(folded: bool, window: &Window) -> Pixels {
    let edge = px(16.);
    match folded {
        true => compose_strip_height().to_pixels(window.rem_size()) + edge,
        false => edge,
    }
}

/// The sidebar's width beside the sheet. In pixels, so GPUI Kit animates it to the icon rail.
pub fn sidebar_width() -> Pixels {
    px(232.)
}

/// The width of the icon rail the sidebar shrinks to.
pub fn rail_width() -> Pixels {
    px(56.)
}

/// The height of a sidebar row.
pub fn sidebar_row_height() -> Rems {
    rems(32. / REM_SIZE)
}

/// The height of the list's header: its title over one line on what is listed.
pub fn list_header_height() -> Rems {
    rems(64. / REM_SIZE)
}

/// The height of a day heading in the list.
pub fn day_heading_height() -> Rems {
    rems(28. / REM_SIZE)
}

/// The corner radius of the sheet the mail sits on.
pub fn sheet_radius() -> Pixels {
    px(16.)
}

/// The width of the welcome card.
pub fn welcome_card_width() -> Rems {
    rems(440. / REM_SIZE)
}

/// The height of an appearance swatch on the first sync step.
pub fn swatch_height() -> Rems {
    rems(72. / REM_SIZE)
}

/// The first launch's geometry (docs/DESIGN.md "Onboarding"). The welcome text starts 96 px from
/// the left and 112 px from the top, clear of macOS's traffic lights over a transparent title bar.
pub fn welcome_inset() -> (Rems, Rems) {
    (rems(96. / REM_SIZE), rems(112. / REM_SIZE))
}

/// The widest the welcome's note runs.
pub fn welcome_text_width() -> Rems {
    rems(560. / REM_SIZE)
}

/// The side of the mark on the welcome, and its corner radius: 15 of the mark's 64.
pub fn welcome_mark_size() -> (Pixels, Pixels) {
    (px(52.), px(52. * 15. / 64.))
}

/// The height of the wordmark beside the welcome's mark, the height of its 34 px set name.
pub fn welcome_wordmark_height() -> Pixels {
    px(26.)
}

/// The wordmark's width for its height: `docs/brand/wordmark.svg`'s view box.
pub fn wordmark_aspect() -> f32 {
    49.101 / 15.082
}

/// Where the welcome's etching is anchored when it is cropped to cover the window: 60% across,
/// at the bottom, so the bridge stays in view and the sky takes the text. A `narrow` window, below
/// [`step_art_below`], shows it from halfway, which keeps the towers clear of the text.
pub fn welcome_art_anchor(narrow: bool) -> (f32, f32) {
    (if narrow { 0.5 } else { 0.6 }, 1.)
}

/// How strongly the welcome's etching is inked: in full up to the usual text size, fainter as
/// larger text runs further over the drawing, down to 0.4 at the largest.
pub fn welcome_art_opacity(rem: Pixels) -> f32 {
    (1. - (f32::from(rem) / REM_SIZE - 1.) * 2.4).clamp(0.4, 1.)
}

/// The height of onboarding's one primary button, a pill.
pub fn onboarding_button_height() -> Pixels {
    px(48.)
}

/// The room beside the label in onboarding's pill button.
pub fn onboarding_button_padding() -> Rems {
    rems(24. / REM_SIZE)
}

/// The height of onboarding's address and password fields.
pub fn onboarding_input_height() -> Rems {
    rems(52. / REM_SIZE)
}

/// The width of a step's left column, beside the art panel.
pub fn step_column_width() -> Rems {
    rems(600. / REM_SIZE)
}

/// A step column's padding: top, left and right.
pub fn step_column_padding() -> (Rems, Rems, Rems) {
    (rems(64. / REM_SIZE), rems(96. / REM_SIZE), rems(72. / REM_SIZE))
}

/// The widest a step's content runs: the column less its padding.
pub fn step_content_width() -> Rems {
    rems(432. / REM_SIZE)
}

/// Below this window width, 1000 px, the art panel is hidden and the column takes the window.
pub fn step_art_below() -> Rems {
    rems(1000. / REM_SIZE)
}

/// One segment of the step progress: 28×4.
pub fn step_segment_size() -> Size<Pixels> {
    size(px(28.), px(4.))
}

/// The height of the first sync's progress bar.
pub fn first_sync_bar_height() -> Pixels {
    px(6.)
}

/// How far a step's content rises as it fades in, and how long it takes.
pub fn step_rise() -> (Pixels, std::time::Duration) {
    (px(12.), std::time::Duration::from_millis(200))
}

/// How long one step's print takes to cross-fade into the next.
pub fn art_fade() -> std::time::Duration {
    std::time::Duration::from_millis(450)
}

/// Where a folder with no mail puts what it says (docs/DESIGN.md, "States"), in its pane.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct QuietLayout {
    /// The words' left and top, and as far from the right.
    pub words: Point<Pixels>,
    /// The middle of the etching, from the right and the top.
    pub art: Point<Pixels>,
    pub art_scale: f32,
}

/// An empty folder over the whole sheet; `narrow` in a one-pane window.
pub(crate) fn quiet_sheet(narrow: bool) -> QuietLayout {
    QuietLayout {
        words: point(px(56.), px(64.)),
        art: match narrow {
            true => point(px(206.), px(350.)),
            false => point(px(266.), px(346.)),
        },
        art_scale: if narrow { 0.85 } else { 1. },
    }
}

/// The empty Inbox in the reader, its headline where a letter's subject would be, or in a `narrow`
/// one-pane window under the list header.
pub(crate) fn quiet_inbox(narrow: bool) -> QuietLayout {
    let (words, art) = match narrow {
        true => (point(px(32.), px(36.)), px(330.)),
        false => (point(px(36.), px(68.)), px(388.)),
    };
    QuietLayout {
        words,
        art: point(px(232.), art),
        art_scale: 1.,
    }
}

/// The widest the line under an empty folder's headline runs.
pub(crate) fn quiet_line_width() -> Pixels {
    px(340.)
}

/// How wide an etching draws. Its file has twice as many pixels, or all its scan has.
pub(crate) fn etching_width(etching: Etching) -> Pixels {
    px(match etching {
        Etching::Birds | Etching::Smoke | Etching::Bridge => 340.,
        Etching::ClockTower => 140.,
        Etching::Arch | Etching::Tracery => 316.,
        Etching::Towers | Etching::Stryge => 262.,
    })
}

/// The colour an etching's ink takes: `cta`, a little softer on the dark sheet.
pub(crate) fn etching_tint(theme: &Theme) -> Hsla {
    match theme.mode.is_dark() {
        true => theme.primary.opacity(0.9),
        false => theme.primary,
    }
}

/// How long an etching takes to appear once the last letter leaves.
pub(crate) fn etching_fade() -> std::time::Duration {
    std::time::Duration::from_millis(200)
}

/// The strip that says why an account's mail is not coming: its height, its corner radius and the
/// height of its button.
pub(crate) fn sync_strip_size() -> (Pixels, Pixels, Pixels) {
    (px(36.), px(10.), px(28.))
}

/// Where the strip sits over an empty folder: from the left and the top, and how wide.
pub(crate) fn quiet_strip_bounds() -> (Point<Pixels>, Pixels) {
    (point(px(44.), px(16.)), px(392.))
}

/// The height of the bar that says how far the first fetch is.
pub(crate) fn fetch_bar_height() -> Pixels {
    px(2.)
}

/// The roles an appearance swatch draws, from the set it previews.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Swatch {
    pub frame: Hsla,
    pub sheet: Hsla,
    pub line: Hsla,
    pub cta: Hsla,
    pub ink: Hsla,
    pub mute: Hsla,
}

/// What `appearance` looks like with `accent`: its set, or for System light beside dark.
pub fn swatches(appearance: Appearance, accent: Accent) -> Vec<Swatch> {
    let palette = accented(&PALETTE, accent);
    let swatch = |roles: &Roles| {
        // The table's values are `#rrggbb`, which the role table tests parse.
        let colour = |value: &str| Rgba::try_from(value).map_or_default(Hsla::from);
        Swatch {
            frame: colour(roles.frame),
            sheet: colour(roles.sheet),
            line: colour(roles.line),
            cta: colour(roles.cta),
            ink: colour(roles.ink),
            mute: colour(roles.mute),
        }
    };
    match appearance {
        Appearance::System => vec![swatch(&palette.light), swatch(&palette.dark)],
        Appearance::Light => vec![swatch(&palette.light)],
        Appearance::Dark => vec![swatch(&palette.dark)],
        Appearance::Dusk => vec![swatch(&palette.dusk)],
    }
}

/// The width of the sender column in a compact message row.
pub fn sender_column_width() -> Rems {
    rems(122. / REM_SIZE)
}

/// The most of a compact row's text the sender column takes, so a narrow list keeps room for
/// the subject.
pub fn sender_column_max_width() -> DefiniteLength {
    relative(0.35)
}

/// The height of a message row: 68 px with two lines comfortable, 36 px compact.
pub fn message_row_height(density: Density) -> Rems {
    match density {
        Density::Comfortable => rems(68. / REM_SIZE),
        Density::Compact => rems(36. / REM_SIZE),
    }
}

/// The diameter of a sender's avatar, the leading lane of a comfortable message row.
pub fn avatar_size() -> Rems {
    rems(36. / REM_SIZE)
}

/// How far from a message row's left edge its avatar or text starts: the lane of the unread dot,
/// and in a compact row of the check.
pub fn dot_lane_width() -> Rems {
    rems(24. / REM_SIZE)
}

/// The width of a loading row's bar for its time.
pub fn time_slot_width() -> Rems {
    rems(36. / REM_SIZE)
}

/// The check in a compact message row's lane.
pub fn lane_check_size() -> Rems {
    rems(14. / REM_SIZE)
}

/// The side of the buttons a hovered message row shows.
pub fn row_button_size() -> Rems {
    rems(28. / REM_SIZE)
}

/// How far from a message row's top its buttons start: centred on the line that holds the time.
pub fn row_buttons_top(density: Density) -> Rems {
    match density {
        Density::Comfortable => rems(10. / REM_SIZE),
        Density::Compact => rems(4. / REM_SIZE),
    }
}

/// How far the focus edge of a checked row sits inside it, and that edge's corner radius.
pub fn checked_focus_inset(radius: Pixels) -> (Pixels, Pixels) {
    let inset = px(2.);
    (inset, radius - inset)
}

/// The height of a label chip.
pub fn chip_height() -> Rems {
    rems(20. / REM_SIZE)
}

/// The corner radius of a label chip.
pub fn chip_radius() -> Pixels {
    px(4.)
}

/// An avatar's fill and its initial, `avatar-1` to `avatar-4` by `index` modulo four.
pub fn avatar_colours(theme: &Theme, index: usize) -> (Hsla, Hsla) {
    let avatars = if theme.is_dark() {
        DARK_AVATARS
    } else {
        LIGHT_AVATARS
    };
    // The table's values are `#rrggbb`, which `an_avatars_initial_is_readable` parses.
    let colour = |value: &str| Rgba::try_from(value).map_or_default(Hsla::from);
    let (fill, initial) = avatars[index % 4];
    (colour(fill), colour(initial))
}

/// The narrowest a message row's snippet draws. With less room beside the subject it wraps onto a
/// hidden second line rather than drawing a lone ellipsis.
pub fn snippet_min_width() -> Rems {
    rems(56. / REM_SIZE)
}

/// The height of the gallery's mailbox frame. The sidebar lists its rows virtually, so it needs
/// a definite height to draw them.
pub fn gallery_mailboxes_height() -> Rems {
    rems(182. / REM_SIZE)
}

/// The narrowest the reader header or the remote content bar's text draws before the button
/// beside it wraps underneath.
pub fn reader_wrap_width() -> Rems {
    rems(140. / REM_SIZE)
}

/// The narrowest what the remote content bar says draws, before the buttons beside it wrap
/// underneath.
pub fn remote_text_min_width() -> Rems {
    rems(72. / REM_SIZE)
}

/// The widest the reader's text runs, 640 px, to keep lines readable.
pub fn reader_text_width() -> Rems {
    rems(640. / REM_SIZE)
}

/// The reader's padding on its left and right.
pub fn reader_inset() -> Rems {
    rems(36. / REM_SIZE)
}

/// The widest a block of the reader draws, its [`reader_inset`] on both sides included, so the
/// header, bars and body share one left edge and one right edge.
pub fn reader_column_width() -> Rems {
    rems(836. / REM_SIZE)
}

/// What a message that sets its own colours is painted on, in both themes.
pub fn paper() -> Hsla {
    gpui_kit::white()
}

/// The width of a line drawn by hand.
pub fn hairline() -> Pixels {
    px(1.)
}

/// The padding around the buttons of a segmented control.
pub fn segment_inset() -> Pixels {
    px(2.)
}

/// The width of the calendar leaf that says the day of a meeting.
pub fn leaf_width() -> Rems {
    rems(48. / REM_SIZE)
}

/// The height of the bar at the reader's foot that holds Reply.
pub fn reader_footer_height() -> Rems {
    rems(60. / REM_SIZE)
}

/// The most of the reader header's sender line the name takes, so the address beside it is
/// what shortens first.
pub fn reader_sender_max_width() -> DefiniteLength {
    relative(0.6)
}

/// The diameter of the sender's avatar in the reader header.
pub fn reader_avatar_size() -> Rems {
    rems(40. / REM_SIZE)
}

/// The button around the reader's avatar, and the margin that keeps the avatar where it is without one.
pub fn reader_avatar_button() -> (Rems, Rems) {
    (rems(48. / REM_SIZE), rems(-4. / REM_SIZE))
}

/// The height of the reader's one-line remote content bar.
pub fn remote_bar_height() -> Rems {
    rems(28. / REM_SIZE)
}

/// The window width below which the reader toolbar's buttons drop their labels and keep their icons
/// and tooltips, and the room their words have at that width: in another language than English, words
/// that need more need as much more window. 1280 px, and 808 px in `one_pane`, where the button back to the list is one of them.
pub fn toolbar_labels_from(one_pane: bool) -> (Rems, Rems) {
    let (window, words) = match one_pane {
        true => (808., 345.),
        false => (1280., 288.),
    };
    (rems(window / REM_SIZE), rems(words / REM_SIZE))
}

/// The tallest each side of the open message its thread grows, three folded messages, before it
/// scrolls and leaves the rest to the message.
pub fn thread_list_height() -> Rems {
    rems(168. / REM_SIZE)
}

/// The height of a folded message of a thread.
pub fn fold_height() -> Rems {
    rems(56. / REM_SIZE)
}

/// The height of a marked message listed in the reader.
pub fn marked_row_height() -> Rems {
    rems(52. / REM_SIZE)
}

/// The width of the senders' column in the reader's list of marked messages.
pub fn marked_sender_width() -> Rems {
    rems(132. / REM_SIZE)
}

/// How far above and below the lines on screen the reader lays out a plain-text body, so a
/// scroll doesn't uncover lines still to be laid out.
pub fn plain_text_overdraw() -> Pixels {
    px(600.)
}

/// The diameter of the unread dot in a message row.
pub fn unread_dot_size() -> Rems {
    rems(8. / REM_SIZE)
}

/// The narrowest the text being typed into a recipient field draws before it wraps under the
/// chips.
pub fn recipient_input_width() -> Rems {
    rems(140. / REM_SIZE)
}

/// The narrowest the To, Cc, Bcc and Subject labels in the compose pane draw.
pub fn compose_label_width() -> Rems {
    rems(56. / REM_SIZE)
}

/// The height of a To, Cc, Bcc or Subject row in the compose pane (docs/DESIGN.md, "Compose").
pub fn compose_row_height() -> Rems {
    rems(44. / REM_SIZE)
}

/// The height of the compose pane's bottom bar.
pub fn compose_bar_height() -> Rems {
    rems(56. / REM_SIZE)
}

/// The least the text of a message being written takes, whatever stands under it.
pub fn compose_body_min_height() -> Rems {
    rems(88. / REM_SIZE)
}

/// The least of the message that stays in view over the reply to it.
pub fn original_min_height() -> Rems {
    rems(200. / REM_SIZE)
}

/// The least a reply under its message takes (docs/DESIGN.md, "Compose").
pub fn reply_min_height() -> Rems {
    rems(300. / REM_SIZE)
}

/// The most a new message's panel takes in its corner, or where one pane is shown.
pub fn compose_panel_size(corner: ComposeCorner, one_pane: bool) -> Size<Rems> {
    let (width, height) = match corner {
        _ if one_pane => (560., 440.),
        ComposeCorner::Left => (600., 472.),
        ComposeCorner::Right => (540., 472.),
    };
    size(rems(width / REM_SIZE), rems(height / REM_SIZE))
}

/// How far a new message's panel in its corner stands from the sides of the window, and from its bottom.
pub fn compose_panel_inset(corner: ComposeCorner, one_pane: bool) -> Size<Pixels> {
    let beside = corner == ComposeCorner::Left && !one_pane;
    size(px(16.), px(if beside { 8. } else { 16. }))
}

/// The most a new message takes in Large.
pub fn compose_large_size() -> Size<Rems> {
    size(rems(880. / REM_SIZE), rems(700. / REM_SIZE))
}

/// The room between a new message in Large and the edges of a smaller window.
pub fn compose_large_inset() -> Size<Pixels> {
    size(px(16.), px(16.))
}

/// The width of the text column in Large.
pub fn compose_large_text_width() -> Rems {
    rems(640. / REM_SIZE)
}

/// The height of the top strip of a new message's panel.
pub fn compose_strip_height() -> Rems {
    rems(44. / REM_SIZE)
}

/// The height of a draft's tab in that strip.
pub fn compose_tab_height() -> Rems {
    rems(36. / REM_SIZE)
}

/// The widest a draft's name is on its tab before it is cut short.
pub fn compose_tab_max_width() -> Rems {
    rems(140. / REM_SIZE)
}

/// The most the strip of the drafts folded under the list takes.
pub fn folded_drafts_width() -> Rems {
    rems(376. / REM_SIZE)
}

/// How far a new message's panel rises as it fades in or sinks as it is folded, and how long it takes.
pub fn compose_panel_rise() -> (Pixels, std::time::Duration) {
    (px(12.), std::time::Duration::from_millis(160))
}

/// What a shadow and the scrim are tinted with: `ink`, or in the dark, where ink is light, `frame`.
fn shade(theme: &Theme) -> Hsla {
    if theme.is_dark() {
        theme.sidebar
    } else {
        theme.foreground
    }
}

/// The shadow under a surface that floats over the mail.
pub fn floating_shadow(theme: &Theme) -> Vec<BoxShadow> {
    let (near, far) = if theme.is_dark() { (0.6, 0.8) } else { (0.08, 0.18) };
    let shade = shade(theme);
    vec![
        BoxShadow::new(px(0.), px(2.), shade.opacity(near)).blur_radius(px(4.)),
        BoxShadow::new(px(0.), px(12.), shade.opacity(far)).blur_radius(px(16.)),
    ]
}

/// What covers the window behind a surface that has to be left first.
pub fn scrim(theme: &Theme) -> Hsla {
    shade(theme).opacity(if theme.is_dark() { 0.7 } else { 0.32 })
}

/// The height of the strip of tabs over an Inbox's list.
pub fn tab_strip_height() -> Rems {
    rems(36. / REM_SIZE)
}

/// The space on each side of a tab's name, which its click and its focus ring reach over.
pub fn tab_padding() -> Rems {
    rems(8. / REM_SIZE)
}

/// The thickness of the line under the tab shown.
pub fn tab_underline() -> Pixels {
    px(2.)
}

/// The height of the buttons after the tabs, and the width of the one that adds a tab.
pub fn tab_button_size() -> Rems {
    rems(28. / REM_SIZE)
}

/// The arrow of the button for the tabs without room.
pub fn tab_arrow_size() -> Rems {
    rems(14. / REM_SIZE)
}

/// The widest a category's name is over the list before it is cut short.
pub fn category_tab_max_width() -> Rems {
    rems(140. / REM_SIZE)
}

/// The height of a tab's row in the tab editor.
pub fn tab_row_height() -> Rems {
    rems(48. / REM_SIZE)
}

/// The room for the grip before a tab's name in the tab editor.
pub fn tab_grip_width() -> Rems {
    rems(22. / REM_SIZE)
}

/// How far the tab editor's text is from the sheet's sides.
pub fn tab_editor_inset() -> Rems {
    rems(36. / REM_SIZE)
}

/// The widest the tab editor's column is.
pub fn tab_editor_width() -> Rems {
    rems(720. / REM_SIZE)
}

/// The least room for the name of a kind of rule before its field.
pub fn rule_label_width() -> Rems {
    rems(92. / REM_SIZE)
}

/// The height of a rule's chip and the avatar in it.
pub fn rule_chip() -> (Rems, Rems) {
    (rems(28. / REM_SIZE), rems(20. / REM_SIZE))
}

/// The least room to type a rule after its chips: with less it goes on a line of its own.
pub fn rule_input_width() -> Rems {
    rems(80. / REM_SIZE)
}

/// The widest a row's label chip is before it is cut short.
pub fn label_chip_width() -> Rems {
    rems(140. / REM_SIZE)
}

/// The least a text field of a rule gets beside its menus: with less room it wraps under them.
pub fn rule_value_width() -> Rems {
    rems(160. / REM_SIZE)
}

/// The least of the approval card the HTML an agent asks to send gets: past it the card scrolls.
pub fn agent_preview_min_height() -> Rems {
    rems(280. / REM_SIZE)
}

/// The tallest the quoted message below a draft's text grows before it scrolls.
pub fn quote_height() -> Rems {
    rems(196. / REM_SIZE)
}

/// How far inside its field GPUI Kit draws text, for text that lines up with a borderless one.
pub fn text_inset() -> Rems {
    rems(10. / REM_SIZE)
}

/// The room over and under the text of a message being written, which GPUI Kit's fields have too.
pub fn text_inset_above() -> Pixels {
    px(8.)
}

/// How far the items of a list stand in from the text around them, and the room between an item and its mark.
pub fn list_indent() -> Pixels {
    px(24.)
}

pub fn list_mark_gap() -> Pixels {
    px(8.)
}

/// How far a quoted line stands in, past its bar.
pub fn quote_indent() -> Pixels {
    px(14.)
}

pub fn quote_bar_width() -> Pixels {
    px(2.)
}

/// The most an image in the text of a message being written takes of the pane.
pub fn inline_image_height() -> Pixels {
    px(320.)
}

/// The room kept in the text for an image that isn't there yet, or can't be shown.
pub fn unknown_image_size() -> Size<Pixels> {
    size(px(160.), px(120.))
}

/// The room over and under an image in the text.
pub fn inline_image_margin() -> Pixels {
    px(4.)
}

/// The height of the field an identity's signature is typed in: six lines.
pub fn signature_height() -> Rems {
    rems(136. / REM_SIZE)
}

/// The one column every settings view is.
pub fn settings_width() -> Rems {
    rems(720. / REM_SIZE)
}

/// How far the settings column stands from the sheet's sides and from its top, less below
/// [`one_pane_below`].
pub fn settings_inset(narrow: bool) -> (Rems, Rems) {
    let (side, top) = if narrow { (28., 32.) } else { (56., 36.) };
    (rems(side / REM_SIZE), rems(top / REM_SIZE))
}

/// About's geometry (docs/DESIGN.md "Settings"): its columns together, the least and the most the left
/// one takes, and the right one, which goes under the left where both don't fit.
pub fn about_columns() -> [Rems; 4] {
    [926., 320., 466., 380.].map(|width| rems(width / REM_SIZE))
}

/// The height of the print over About.
pub fn about_print_height() -> Rems {
    rems(248. / REM_SIZE)
}

/// How much of the print over About the towers take, from its right edge. The rest is sky.
pub fn about_towers() -> DefiniteLength {
    relative(0.42)
}

/// The widest window, in device pixels, whose print over About is drawn from its half size.
pub fn about_halved_below() -> Pixels {
    px(1432.)
}

/// The height of the wordmark on About's print, beside a mark of [`welcome_mark_size`].
pub fn about_wordmark_height() -> Pixels {
    px(34.)
}

/// How thick the ring is that rounds a picture off at the sheet's corners.
pub fn sheet_corner_ring() -> Pixels {
    sheet_radius() / 2.
}

/// The least height of a settings row.
pub fn settings_row_height() -> Rems {
    rems(56. / REM_SIZE)
}

/// The padding of the card a key is shown on: at its sides, and at its top and bottom.
pub fn key_card_padding() -> (Rems, Rems) {
    (rems(24. / REM_SIZE), rems(20. / REM_SIZE))
}

/// The waves on a key's card: how far under its top, how wide and how high.
pub fn key_waves() -> (Rems, Rems, Rems) {
    (rems(56. / REM_SIZE), rems(324. / REM_SIZE), rems(92. / REM_SIZE))
}

/// The least height of an account's row in Settings › Agents, and its avatar.
pub fn agents_row_height() -> Rems {
    rems(60. / REM_SIZE)
}

pub fn agents_avatar() -> Rems {
    rems(32. / REM_SIZE)
}

/// How far what an open row holds stands in, under the account's name.
pub fn agents_indent() -> Rems {
    rems(44. / REM_SIZE)
}

/// A person agents may write to.
pub fn agents_chip_height() -> Rems {
    rems(28. / REM_SIZE)
}

/// The columns of that table: Read, Draft, Ask to send and Change.
pub fn agents_columns() -> [Rems; 4] {
    [64., 64., 112., 80.].map(|width| rems(width / REM_SIZE))
}

/// The height of the picture on a settings tile.
pub fn settings_tile_height() -> Rems {
    rems(104. / REM_SIZE)
}

/// The field that finds a person among other people's keys.
pub fn find_key_width() -> Rems {
    rems(240. / REM_SIZE)
}

/// A closed row of other people's keys, with the rule over it: the list draws only those in view, so
/// each is as high as the next.
pub fn person_row_height(rem_size: Pixels) -> Pixels {
    settings_row_height().to_pixels(rem_size) + px(1.)
}

/// The height of a theme tile's picture.
pub fn theme_tile_height() -> Rems {
    rems(92. / REM_SIZE)
}

/// The height of a row tile's picture.
pub fn row_tile_height() -> Rems {
    rems(56. / REM_SIZE)
}

/// The widest Appearance's choices run.
pub fn appearance_width() -> Rems {
    rems(360. / REM_SIZE)
}

/// The desktop with a sample notification in Settings › Notifications.
pub fn sample_desktop() -> Size<Rems> {
    size(rems(372. / REM_SIZE), rems(200. / REM_SIZE))
}

/// The bar along the top of that desktop.
pub fn sample_bar_height() -> Rems {
    rems(28. / REM_SIZE)
}

/// Merle's icon in that bar: its side and its corner radius.
pub fn sample_icon() -> (Rems, Pixels) {
    (rems(16. / REM_SIZE), px(4.))
}

/// The notification on that desktop.
pub fn sample_notification_width() -> Rems {
    rems(316. / REM_SIZE)
}

/// The avatar on that notification.
pub fn sample_avatar() -> Rems {
    rems(36. / REM_SIZE)
}

/// The least width of the choices beside that desktop; without it they stand over it.
pub fn notification_choices_min_width() -> Rems {
    rems(190. / REM_SIZE)
}

/// The rows of mail that show whose photo a choice brings.
pub fn photo_sample_width() -> Rems {
    rems(320. / REM_SIZE)
}

/// The least width of the choices beside those rows; without it they stand over them.
pub fn photo_choices_min_width() -> Rems {
    rems(300. / REM_SIZE)
}

/// The track quiet hours are set on.
pub fn quiet_track_height() -> Rems {
    rems(36. / REM_SIZE)
}

/// An end of the band on that track: how wide it can be taken, and the bar that shows it.
pub fn quiet_handle() -> (Rems, Size<Rems>) {
    let bar = size(rems(3. / REM_SIZE), rems(14. / REM_SIZE));
    (rems(24. / REM_SIZE), bar)
}

/// How large the mail window beside Appearance's choices is drawn.
pub(crate) fn mail_picture_scale() -> f32 {
    0.7
}

/// How far that window's left and top edges stand in from the sheet's: beside the choices, and level
/// with the first of them.
pub(crate) fn mail_picture_place() -> (Rems, Rems) {
    let (side, top) = settings_inset(false);
    let (gap, under_title) = (rems(64. / REM_SIZE), rems(24. / REM_SIZE));
    (
        side + appearance_width() + gap,
        top + TextRole::ViewTitle.line_height() + under_title,
    )
}

/// The height of that window over the choices, below [`one_pane_below`].
pub(crate) fn mail_picture_band_height() -> Rems {
    rems(236. / REM_SIZE)
}

/// The room beside the label of a toolbar button, as GPUI Kit pads it.
pub(crate) fn toolbar_button_padding() -> Rems {
    rems(10. / REM_SIZE)
}

/// The padding around the Save and Open buttons laid over an image preview.
pub fn preview_actions_inset() -> Pixels {
    px(2.)
}

/// The base font size in pixels, `font_size` in `product_themes`. Text with no size of its own draws
/// at this size.
const BASE_FONT_SIZE: f32 = 14.;

/// What a rem is in pixels in every window. GPUI Kit sizes its controls in rems tuned to 16 px, so
/// its buttons and inputs draw their labels at 14 px (`text_sm`, 0.875 rem), the size docs/DESIGN.md
/// gives. Kit sets the window's rem to the theme's font size, so [`RemSize`] sets it back and gives
/// the root surface the base font size.
pub(crate) const REM_SIZE: f32 = 16.;

/// A row of the type table in docs/DESIGN.md ("Type, shape and space"). Sizes are in rems of
/// [`REM_SIZE`] pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextRole {
    /// Times, counts and group labels: 12/16 at 400, with tabular figures.
    Meta,
    /// Label chips: 11/16 at 500.
    Chip,
    /// App-owned chrome such as snippets, notices, the trust line and descriptions: 13/18 at 400.
    Chrome,
    /// List rows, nav, controls and field labels: 14/20 at 400.
    List,
    /// The reader's body: 15 with a 1.7 line height, at 400.
    Reader,
    /// Pane titles: 16/24 at 600.
    PaneTitle,
    /// Settings section titles: 16/24 at 500.
    SectionTitle,
    /// Field labels: 14/20 at 500.
    Label,
    /// The fingerprint of the user's own key: 16/26 at 400.
    Fingerprint,
    /// The reader's subject: 22/28 at 600.
    Subject,
    /// The settings view title: 24/32 at 600.
    ViewTitle,
    /// The lead line under the welcome headline: 18/28 at 400.
    Lead,
    /// The note under an onboarding step title: 16/24 at 400.
    StepNote,
    /// Onboarding step titles: 32/40 at 600.
    StepTitle,
    /// The welcome headline: 56/60 at 600.
    Display,
}

impl TextRole {
    pub fn size(self) -> Rems {
        rems(self.metrics().0 / REM_SIZE)
    }

    pub fn line_height(self) -> Rems {
        rems(self.metrics().1 / REM_SIZE)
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
            Self::Chip => (11., 16., FontWeight::MEDIUM),
            Self::Chrome => (13., 18., FontWeight::NORMAL),
            Self::List => (14., 20., FontWeight::NORMAL),
            Self::Reader => (15., 15. * 1.7, FontWeight::NORMAL),
            Self::PaneTitle => (16., 24., FontWeight::SEMIBOLD),
            Self::SectionTitle => (16., 24., FontWeight::MEDIUM),
            Self::Label => (14., 20., FontWeight::MEDIUM),
            Self::Fingerprint => (16., 26., FontWeight::NORMAL),
            Self::Subject => (22., 28., FontWeight::SEMIBOLD),
            Self::ViewTitle => (24., 32., FontWeight::SEMIBOLD),
            Self::Lead => (18., 28., FontWeight::NORMAL),
            Self::StepNote => (16., 24., FontWeight::NORMAL),
            Self::StepTitle => (32., 40., FontWeight::SEMIBOLD),
            Self::Display => (56., 60., FontWeight::SEMIBOLD),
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

/// The relative luminance WCAG measures contrast with.
#[cfg(test)]
pub(crate) fn luminance(color: Rgba) -> f32 {
    let linear = |channel: f32| {
        if channel <= 0.040_45 {
            channel / 12.92
        } else {
            ((channel + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(color.r) + 0.7152 * linear(color.g) + 0.0722 * linear(color.b)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use gpui_kit::component::input::{Input, InputState};
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AnyWindowHandle, AppContext as _, Background, Entity, Hsla, Rgba, TestAppContext};

    use super::*;

    #[test]
    fn the_focus_edge_is_the_accent_and_an_avatars_initial_is_readable() {
        for accent in Accent::ALL {
            let (light, dark, dusk) = themes_with(*accent);
            for theme in [light, dark, dusk] {
                assert_eq!(theme.ring, theme.primary, "{}", theme.theme_name());
                for index in 0..4 {
                    let (fill, initial) = avatar_colours(&theme, index);
                    let ratio = contrast(initial, fill, theme.background);
                    assert!(ratio >= 4.5, "{} avatar {index}: {ratio:.2}", theme.theme_name());
                }
            }
        }
    }

    #[test]
    fn the_welcome_etching_fades_only_under_larger_text() {
        let inked = |scale: f32| welcome_art_opacity(px(REM_SIZE * scale));
        assert_eq!((inked(0.93), inked(1.), inked(1.25)), (1., 1., 0.4));
        assert!(inked(1.14) < inked(1.07));
    }

    #[test]
    fn list_width_breakpoints_and_drag_stay_between_308_and_504_px() {
        let rem = px(REM_SIZE);
        let at = |pixels: f32| list_width_at(px(pixels), rem);
        assert_eq!((at(-50.), at(10.), at(392.), at(5000.)), (308, 308, 392, 504));
        assert_eq!(list_width_at(px(2. * 392.), px(2. * REM_SIZE)), 392);
        assert_eq!(
            (
                message_list_width(0),
                message_list_width(392),
                message_list_width(u32::MAX)
            ),
            (
                rems(308. / REM_SIZE),
                rems(392. / REM_SIZE),
                rems(504. / REM_SIZE)
            )
        );
        assert_eq!(one_pane_below(), rems(1000. / REM_SIZE));
    }

    fn themes() -> (Theme, Theme, Theme) {
        themes_with(Accent::default())
    }

    fn themes_with(accent: Accent) -> (Theme, Theme, Theme) {
        themes_from(&PALETTE, accent)
    }

    fn themes_from(palette: &Palette, accent: Accent) -> (Theme, Theme, Theme) {
        let (light, dark, dusk) = product_themes(palette, accent);
        let applied = |config: Rc<ThemeConfig>| {
            let mut theme = Theme::default();
            theme.apply_config(&config);
            theme
        };
        (applied(light), applied(dark), applied(dusk))
    }

    /// Every role's value in `roles`, by its DESIGN.md name.
    fn named(roles: &Roles) -> [(&'static str, &'static str); 19] {
        let [label_1, label_2, label_3, label_4] = roles.labels;
        [
            ("frame", roles.frame),
            ("sheet", roles.sheet),
            ("field", roles.field),
            ("line", roles.line),
            ("ink", roles.ink),
            ("mute", roles.mute),
            ("selected", roles.selected),
            ("active", roles.active),
            ("kbd", roles.kbd),
            ("chip", roles.chip),
            ("cta", roles.cta),
            ("cta-ink", roles.cta_ink),
            ("unread-dot", roles.unread_dot),
            ("ok", roles.ok),
            ("label-1", label_1),
            ("label-2", label_2),
            ("label-3", label_3),
            ("label-4", label_4),
            ("error", roles.error),
        ]
    }

    fn hex(value: &str) -> Hsla {
        Rgba::try_from(value).expect("a role is #rrggbb").into()
    }

    /// The role-to-key mapping: each GPUI Kit colour the app or its components draw, and the
    /// role it comes from.
    fn assert_keys_follow(theme: &Theme, roles: &Roles) {
        let keys = [
            ("sidebar", theme.sidebar, roles.frame),
            ("title_bar", theme.title_bar, roles.frame),
            ("background", theme.background, roles.sheet),
            ("popover", theme.popover, roles.sheet),
            ("list", theme.colors.list, roles.sheet),
            ("danger.foreground", theme.danger_foreground, roles.sheet),
            ("muted", theme.muted, roles.field),
            ("group_box", theme.group_box, roles.field),
            ("skeleton", theme.skeleton, roles.field),
            ("muted (Kbd)", theme.muted, roles.kbd),
            ("border", theme.border, roles.line),
            ("input", theme.input, roles.line),
            ("sidebar.border", theme.sidebar_border, roles.line),
            ("switch", theme.switch, roles.line),
            ("foreground", theme.foreground, roles.ink),
            ("popover.foreground", theme.popover_foreground, roles.ink),
            ("caret", theme.caret, roles.ink),
            ("warning", theme.warning, roles.ink),
            ("muted.foreground", theme.muted_foreground, roles.mute),
            ("scrollbar.thumb", theme.scrollbar_thumb, roles.mute),
            ("accent", theme.accent, roles.active),
            (
                "accent (button and menu hover)",
                theme.tokens.accent.color,
                roles.active,
            ),
            ("list.active.border", theme.list_active_border, roles.selected),
            ("sidebar.accent", theme.sidebar_accent, roles.selected),
            ("selection", theme.selection, roles.selected),
            ("list.hover", theme.list_hover, roles.active),
            ("secondary.hover", theme.secondary_hover, roles.active),
            ("secondary.active", theme.secondary_active, roles.active),
            ("secondary", theme.secondary, roles.chip),
            ("primary", theme.primary, roles.cta),
            ("primary (unread dot)", theme.primary, roles.unread_dot),
            ("primary.foreground", theme.primary_foreground, roles.cta_ink),
            ("success", theme.success, roles.ok),
            ("chart.1", theme.chart_1, roles.labels[0]),
            ("chart.2", theme.chart_2, roles.labels[1]),
            ("chart.3", theme.chart_3, roles.labels[2]),
            ("chart.4", theme.chart_4, roles.labels[3]),
            ("danger", theme.danger, roles.error),
        ];
        for (key, colour, role) in keys {
            assert_eq!(colour, hex(role), "{} {key}", theme.theme_name());
        }
        assert_eq!(theme.scrollbar, hex(roles.sheet).opacity(0.), "scrollbar track");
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
                theme.sidebar_accent,
                4.5,
            ),
            (
                "text on a selected row",
                theme.sidebar_accent_foreground,
                theme.sidebar_accent,
                7.,
            ),
            ("text on hover", theme.accent_foreground, theme.accent, 7.),
            (
                "active mailbox",
                theme.sidebar_accent_foreground,
                theme.sidebar_accent,
                7.,
            ),
            ("primary button", theme.primary_foreground, theme.primary, 4.5),
            ("error text", theme.danger, theme.background, 4.5),
            ("danger button", theme.danger_foreground, theme.danger, 4.5),
            (
                "solid danger button",
                theme.button_danger_foreground,
                theme.button_danger,
                4.5,
            ),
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
    fn a_misspelt_words_underline_stands_out_in_every_theme() {
        for &accent in Accent::ALL {
            let (light, dark, dusk) = themes_with(accent);
            for theme in [light, dark, dusk] {
                let UnderlineStyle { color, wavy, .. } = misspelt(&theme);
                let color = color.unwrap();
                let ratio = contrast(color, theme.background, theme.background);
                assert!(
                    wavy && color != theme.link && ratio >= 3.,
                    "{}, {accent:?}: {ratio:.2}",
                    theme.theme_name()
                );
            }
        }
    }

    #[test]
    fn every_accent_meets_wcag_aa_in_light_and_dark() {
        for &accent in Accent::ALL {
            let (light, dark, dusk) = themes_with(accent);
            assert_readable(&light);
            assert_readable(&dark);
            assert_readable(&dusk);
        }
    }

    #[test]
    fn an_accent_changes_cta_and_the_unread_dot_alone() {
        let green = accented(&PALETTE, Accent::Green);
        for (accented, roles) in [
            (green.light, PALETTE.light),
            (green.dark, PALETTE.dark),
            (green.dusk, PALETTE.dusk),
        ] {
            let changed: Vec<&str> = named(&accented)
                .into_iter()
                .zip(named(&roles))
                .filter(|(accented, roles)| accented != roles)
                .map(|((role, _), _)| role)
                .collect();
            assert_eq!(changed, ["cta", "unread-dot"]);
        }
    }

    #[test]
    fn the_kit_keys_follow_the_role_table() {
        let (light, dark, dusk) = themes();
        assert_keys_follow(&light, &PALETTE.light);
        assert_keys_follow(&dark, &PALETTE.dark);
        assert_keys_follow(&dusk, &PALETTE.dusk);
    }

    #[test]
    fn a_second_table_rethemes_the_app() {
        let roles = |ink, ground, cta| Roles {
            frame: ground,
            sheet: "#fbf8f3",
            field: "#f2ede4",
            line: "#e2dacd",
            ink,
            mute: "#6b6257",
            selected: "#ebe4d8",
            active: "#f0eadf",
            kbd: "#f2ede4",
            chip: "#e8e1d4",
            cta,
            cta_ink: "#fffdf9",
            unread_dot: cta,
            ok: "#2f6b3a",
            labels: ["#f3dccb", "#dfe8d3", "#e6dcc8", "#e0d9d0"],
            error: "#a33a2a",
        };
        let second = Palette {
            light: roles("#1f1b16", "#f5f1ea", "#b4552f"),
            dark: roles("#f1ece4", "#1c1a17", "#c4653f"),
            dusk: roles("#f1ece4", "#1a1c1f", "#c4653f"),
        };
        let ((light, dark, _), (before, _, _)) = (themes_from(&second, Accent::default()), themes());
        assert_keys_follow(&light, &second.light);
        assert_keys_follow(&dark, &second.dark);
        assert!(light.background != before.background && light.primary != before.primary);
    }

    #[test]
    fn the_selected_row_differs_from_hover_in_every_theme() {
        let (light, dark, dusk) = themes();
        for (name, theme, roles) in [
            ("light", &light, PALETTE.light),
            ("dark", &dark, PALETTE.dark),
            ("dusk", &dusk, PALETTE.dusk),
        ] {
            assert_ne!(roles.selected, roles.active, "{name}");
            assert_eq!(selected_fill(theme), hex(roles.selected), "{name} selected");
            assert_eq!(theme.list_hover, hex(roles.active), "{name} hover");
            assert_ne!(selected_fill(theme), theme.list_hover, "{name}");
            assert_ne!(selected_fill(theme), theme.accent, "{name}");
        }
    }

    /// The role table shipped as placeholders for days after the palette was picked, so the
    /// document and the code are compared.
    #[test]
    fn the_role_table_is_the_one_in_design_md() {
        let design = include_str!("../../../../docs/DESIGN.md");
        let hexes = |cell: &str| -> Vec<String> {
            cell.split('`')
                .filter(|value| value.starts_with('#'))
                .map(str::to_owned)
                .collect()
        };
        let documented = |role: &str| {
            let row = design
                .lines()
                .find(|line| line.starts_with(&format!("| `{role}`")))
                .unwrap_or_else(|| panic!("DESIGN.md has no row for {role}"));
            let cells: Vec<&str> = row.trim_matches('|').split('|').collect();
            (hexes(cells[2]), hexes(cells[3]))
        };
        let coded = |names: &[&str]| {
            let of = |roles: &Roles| -> Vec<String> {
                let named = named(roles);
                let value = |name| named.iter().find(|(role, _)| *role == name).unwrap().1;
                names.iter().map(|&name| value(name).to_owned()).collect()
            };
            (of(&PALETTE.light), of(&PALETTE.dark))
        };
        for role in [
            "frame",
            "sheet",
            "field",
            "line",
            "ink",
            "mute",
            "selected",
            "active",
            "kbd",
            "chip",
            "unread-dot",
            "ok",
            "error",
        ] {
            assert_eq!(coded(&[role]), documented(role), "{role}");
        }
        assert_eq!(coded(&["cta", "cta-ink"]), documented("cta"));
        let labels = ["label-1", "label-2", "label-3", "label-4"];
        assert_eq!(coded(&labels), documented("label-1…4"));
    }

    /// GPUI Kit has no key of its own for `kbd` (its `Kbd` draws on `muted`) or `unread-dot`
    /// (the dot draws `primary`), so each must equal the role whose key it shares.
    #[test]
    fn roles_without_a_kit_key_equal_the_role_they_share_one_with() {
        for accent in Accent::ALL {
            let palette = accented(&PALETTE, *accent);
            for roles in [palette.light, palette.dark, palette.dusk] {
                assert_eq!((roles.kbd, roles.unread_dot), (roles.field, roles.cta));
            }
        }
    }

    #[test]
    fn every_text_role_reaches_4_5_to_1_on_its_roles() {
        for (mode, roles) in [
            ("light", PALETTE.light),
            ("dark", PALETTE.dark),
            ("dusk", PALETTE.dusk),
        ] {
            let mut pairs = Vec::new();
            for ground in ["frame", "sheet", "field", "selected", "active"] {
                pairs.push(("ink", ground));
                pairs.push(("mute", ground));
            }
            pairs.extend([
                ("mute", "kbd"),
                ("cta-ink", "cta"),
                ("ink", "chip"),
                ("ink", "label-1"),
                ("ink", "label-2"),
                ("ink", "label-3"),
                ("ink", "label-4"),
                ("error", "sheet"),
                ("ok", "sheet"),
                ("error", "selected"),
                ("ok", "selected"),
            ]);
            let role = |name| {
                let (_, value) = named(&roles)
                    .into_iter()
                    .find(|(role, _)| *role == name)
                    .expect("a role DESIGN.md names");
                hex(value)
            };
            for (text, ground) in pairs {
                let ratio = contrast(role(text), role(ground), role(ground));
                assert!(ratio >= 4.5, "{mode} {text} on {ground}: {ratio:.2}");
            }
        }
    }

    #[test]
    fn no_role_is_violet_or_indigo() {
        for accent in Accent::ALL {
            let palette = accented(&PALETTE, *accent);
            for (role, value) in named(&palette.light)
                .into_iter()
                .chain(named(&palette.dark))
                .chain(named(&palette.dusk))
            {
                let colour = hex(value);
                let hue = colour.h * 360.;
                assert!(
                    !((255.0..=330.0).contains(&hue) && colour.s > 0.15),
                    "{role} {value}: hue {hue}, saturation {}",
                    colour.s
                );
            }
        }
    }

    #[gpui_kit::test]
    fn choosing_dusk_rethemes_the_app_and_system_never_picks_it(cx: &mut gpui_kit::TestAppContext) {
        let name =
            |cx: &mut gpui_kit::TestAppContext| cx.update(|cx| Theme::global(cx).theme_name().to_string());
        let choose = |appearance, cx: &mut gpui_kit::TestAppContext| {
            let settings = Settings {
                appearance,
                ..Settings::default()
            };
            cx.update(|cx| apply(&settings, cx));
        };
        cx.update(|cx| {
            gpui_kit::init(cx);
            init(cx);
        });
        choose(Appearance::Dark, cx);
        assert_eq!(name(cx), DARK);
        choose(Appearance::Dusk, cx);
        assert_eq!(name(cx), DUSK);
        choose(Appearance::System, cx);
        cx.update(|cx| {
            assert_eq!(Theme::global(cx).dark_theme.name, DARK);
            assert_eq!(Theme::global(cx).light_theme.name, LIGHT);
        });
    }

    struct Field(Entity<InputState>);

    impl Render for Field {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            Input::new(&self.0)
        }
    }

    /// Moves the test clock in small steps, since each blink timer starts the next.
    fn pass(millis: u64, cx: &mut TestAppContext) {
        for _ in 0..millis / 100 {
            cx.executor().advance_clock(Duration::from_millis(100));
            cx.run_until_parked();
        }
    }

    /// A window whose only text field has the focus.
    async fn focused_field(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<InputState>) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            init(cx);
        });
        let opening = cx.update(|cx| {
            gpui_kit::open_window(gpui_kit::WindowOptions::default(), cx, |window, cx| {
                let state = cx.new(|cx| InputState::new(window, cx));
                cx.new(|_| Field(state))
            })
        });
        let (window, field) = opening.await.expect("open a window");
        let state = cx.update(|cx| field.read(cx).0.clone());
        cx.update_window(window, |_, window, cx| {
            window.activate_window();
            state.update(cx, |state, cx| state.focus(window, cx));
            window.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();
        (window, state)
    }

    fn caret_shown(window: AnyWindowHandle, cx: &mut TestAppContext) -> bool {
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            let caret = Background::from(Theme::global(cx).caret);
            let widest = 2. * window.scale_factor();
            window
                .painted_quads()
                .iter()
                .any(|quad| quad.background == caret && quad.bounds.size.width.as_f32() <= widest)
        })
        .unwrap()
    }

    #[gpui_kit::test]
    async fn an_idle_caret_stays_visible_without_redraws_until_a_key(cx: &mut TestAppContext) {
        let (window, state) = focused_field(cx).await;
        let redraws = Rc::new(Cell::new(0));
        let _watch = cx.update(|cx| {
            let redraws = redraws.clone();
            cx.observe(&state, move |_, _| redraws.set(redraws.get() + 1))
        });

        assert!(caret_shown(window, cx));
        pass(500, cx);
        assert!(!caret_shown(window, cx), "a focused field blinks");

        pass(10_000, cx);
        redraws.set(0);
        pass(3_000, cx);
        assert_eq!(redraws.get(), 0, "an idle field still asks for frames");
        assert!(caret_shown(window, cx), "an idle caret is visible");

        cx.simulate_keystrokes(window, "a");
        assert!(caret_shown(window, cx));
        pass(300, cx);
        assert!(!caret_shown(window, cx), "a key starts the blinking again");
    }

    #[gpui_kit::test]
    async fn a_caret_does_not_blink_with_reduced_motion(cx: &mut TestAppContext) {
        let (window, _) = focused_field(cx).await;
        cx.update(|cx| cx.set_reduce_motion(true));
        cx.run_until_parked();
        for _ in 0..3 {
            pass(500, cx);
            assert!(caret_shown(window, cx));
        }

        cx.update(|cx| cx.set_reduce_motion(false));
        cx.run_until_parked();
        pass(500, cx);
        assert!(!caret_shown(window, cx), "motion allowed again, the caret blinks");
    }

    #[gpui_kit::test]
    fn the_idle_caret_policy_survives_every_appearance_and_accent(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            init(cx);
        });
        let policy =
            CursorBlink::blinking(Duration::from_millis(500)).with_idle_timeout(Duration::from_secs(10));
        for appearance in [
            Appearance::System,
            Appearance::Light,
            Appearance::Dark,
            Appearance::Dusk,
        ] {
            for accent in Accent::ALL {
                let settings = Settings {
                    appearance,
                    accent: *accent,
                    ..Settings::default()
                };
                cx.update(|cx| {
                    apply(&settings, cx);
                    // The caret reads the Base layer's copy of the theme.
                    assert_eq!(gpui_kit::base::Theme::global(cx).cursor_blink, policy);
                });
            }
        }
    }

    #[gpui_kit::test]
    async fn each_text_size_sets_the_rem_of_a_window(cx: &mut gpui_kit::TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            init(cx);
        });
        let opening = cx.update(|cx| {
            gpui_kit::open_window(gpui_kit::WindowOptions::default(), cx, |_, cx| cx.new(|_| Empty))
        });
        let (window, _) = opening.await.expect("open a window");
        let mut zooms = Vec::new();
        for text_size in TextSize::ALL {
            let settings = Settings {
                text_size: *text_size,
                ..Settings::default()
            };
            cx.update(|cx| {
                apply(&settings, cx);
                cx.refresh_windows();
            });
            cx.run_until_parked();
            cx.update_window(window, |_, window, cx| {
                window.draw(cx).clear(cx);
                zooms.push((zoom(window) * 100.).round());
            })
            .unwrap();
        }
        assert_eq!(zooms, [93., 100., 107., 114., 125.]);
    }

    #[test]
    fn a_theme_swatch_draws_its_own_text_colours() {
        let [light, dark, dusk, system] = [
            Appearance::Light,
            Appearance::Dark,
            Appearance::Dusk,
            Appearance::System,
        ]
        .map(|appearance| swatches(appearance, Accent::Blue));
        assert_eq!(system, [light[0], dark[0]]);
        assert!(light[0] != dark[0] && dark[0] != dusk[0] && light[0] != dusk[0]);
        assert!(light[0].ink != dark[0].ink);
        for set in [light[0], dark[0], dusk[0]] {
            assert!(set.ink != set.sheet && set.mute != set.sheet && set.ink != set.mute);
        }
    }

    #[gpui_kit::test]
    async fn a_window_draws_rems_at_16_px(cx: &mut gpui_kit::TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            init(cx);
        });
        let opening = cx.update(|cx| {
            gpui_kit::open_window(gpui_kit::WindowOptions::default(), cx, |_, cx| cx.new(|_| Empty))
        });
        let (window, _) = opening.await.expect("open a window");
        cx.run_until_parked();
        cx.update_window(window, |_, window, _| {
            assert_eq!(window.rem_size(), px(REM_SIZE));
        })
        .unwrap();
    }
}
