//! The drawings Appearance and Compose pick by (docs/DESIGN.md, "Settings"): a small window in each theme's
//! colours, rows of each density, the accents' discs, and the places a new message opens in. In rems, so they
//! grow with the text size.

use engine::{Accent, Appearance, ComposePlace, Density};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{
    AnyElement, App, Div, Hsla, IntoElement as _, ParentElement as _, PathBuilder, Rems, Styled as _, canvas,
    div, point, prelude::FluentBuilder as _, relative, rems,
};

use super::{REM_SIZE, Swatch, swatches};

fn at(pixels: f32) -> Rems {
    rems(pixels / REM_SIZE)
}

/// A box `width` by `height` at `left`, `top` of its parent.
fn mark(left: f32, top: f32, width: f32, height: f32, colour: Hsla) -> Div {
    div()
        .absolute()
        .left(at(left))
        .top(at(top))
        .w(at(width))
        .h(at(height))
        .rounded(at(2.))
        .bg(colour)
}

/// The mail window in `appearance`'s colours, whatever theme is on; System is light and dark split
/// across the middle.
pub fn theme_picture(appearance: Appearance, accent: Accent, cx: &App) -> AnyElement {
    let sets = swatches(appearance, accent);
    let (Some(&left), Some(&right)) = (sets.first(), sets.last()) else {
        return div().into_any_element();
    };
    let split = sets.len() > 1;
    let radius = cx.theme().radius_lg;
    div()
        .absolute()
        .inset_0()
        .rounded(radius)
        .bg(left.frame)
        .when(split, |picture| picture.children(dark_half(right.frame, radius)))
        .child(mark(10., 10., 12., 12., left.cta))
        .child(mark(30., 11., 44., 4., left.ink))
        .child(mark(30., 21., 44., 4., left.mute))
        .child(panel(right, split))
        .into_any_element()
}

/// The right of a split picture, its edge slanting from 55% at the top to 45% at the bottom.
fn dark_half(colour: Hsla, radius: gpui_kit::Pixels) -> [AnyElement; 2] {
    let square = div()
        .absolute()
        .top_0()
        .bottom_0()
        .left(relative(0.55))
        .right_0()
        .rounded_r(radius)
        .bg(colour);
    let slant = canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let mut path = PathBuilder::fill();
            // A pixel past the right edge, over the seam with the square beside it.
            let edge = bounds.right() + gpui_kit::px(1.);
            path.move_to(point(edge, bounds.top()));
            path.line_to(point(edge, bounds.bottom()));
            path.line_to(point(bounds.left(), bounds.bottom()));
            path.line_to(point(bounds.right(), bounds.top()));
            path.close();
            if let Ok(path) = path.build() {
                window.paint_path(path, colour);
            }
        },
    )
    .absolute()
    .top_0()
    .bottom_0()
    .left(relative(0.45))
    .w(relative(0.1));
    [square.into_any_element(), slant.into_any_element()]
}

/// The reader's side of a theme picture: a sheet with three lines and the primary button.
fn panel(set: Swatch, split: bool) -> Div {
    div()
        .absolute()
        .top(at(10.))
        .bottom(at(6.))
        .left(relative(if split { 0.57 } else { 0.53 }))
        .right(at(6.))
        .rounded(at(6.))
        .border_1()
        .border_color(set.line)
        .bg(set.sheet)
        .child(mark(8., 10., 32., 4., set.ink))
        .child(mark(8., 20., 40., 4., set.mute))
        .child(mark(8., 30., 40., 4., set.mute))
        .child(mark(8., 44., 24., 8., set.cta))
}

/// Rows of the list at `density`, in the theme that is on: two lines with a photo's disc, or one.
pub fn rows_picture(density: Density, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let (ink, mute) = (theme.foreground, theme.muted_foreground.opacity(0.5));
    let rows = match density {
        Density::Comfortable => [9., 31.]
            .into_iter()
            .flat_map(|top| {
                [
                    mark(12., top, 16., 16., theme.primary.opacity(0.2)).rounded_full(),
                    mark(36., top + 2., 64., 4., ink),
                    mark(36., top + 10., 108., 4., mute),
                ]
            })
            .collect::<Vec<_>>(),
        Density::Compact => [10., 20., 30., 40.]
            .into_iter()
            .flat_map(|top| [mark(12., top, 44., 4., ink), mark(64., top, 92., 4., mute)])
            .collect(),
    };
    div().absolute().inset_0().children(rows).into_any_element()
}

/// The mail window with a new message at `place` over it, in the theme that is on.
pub fn compose_picture(place: ComposePlace, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let (ink, mute) = (theme.foreground, theme.muted_foreground.opacity(0.5));
    // Across, all is a part of the tile's width, which the window decides.
    let across = |pixels: f32| relative(pixels / 168.);
    let line =
        |inset: f32, top: f32, part: f32, colour: Hsla| mark(inset, top, 0., 3., colour).w(relative(part));
    let sheet = |left: f32, width: f32, top: f32, bottom: f32| {
        div()
            .absolute()
            .left(across(left))
            .w(across(width))
            .top(at(top))
            .bottom(at(bottom))
            .rounded(at(6.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
    };
    let reader = || sheet(67., 94., 11., 7.);
    let message = match place {
        ComposePlace::Beside => sheet(7., 56., 43., 7.),
        ComposePlace::RightCorner => sheet(95., 62., 43., 11.),
        ComposePlace::Large => sheet(27., 114., 15., 15.),
        ComposePlace::InReader => reader(),
    };
    let list = [14., 23., 32., 41.].map(|top| line(0., top, 0.27, mute).left(across(11.)));
    div()
        .absolute()
        .inset_0()
        .children(list)
        .child(
            reader()
                .child(line(9., 10., 0.55, ink))
                .child(line(9., 19., 0.8, mute))
                .child(line(9., 28., 0.8, mute)),
        )
        .child(
            message
                .border_color(theme.primary)
                .child(line(7., 9., 0.55, ink))
                .child(line(7., 19., 0.75, mute))
                .child(mark(7., 0., 16., 7., theme.primary).top_auto().bottom(at(6.))),
        )
        .into_any_element()
}

/// The accent's own colour in the set that is on.
pub fn accent_colour(appearance: Appearance, accent: Accent, cx: &App) -> Hsla {
    let shown = match appearance {
        Appearance::Dusk => Appearance::Dusk,
        _ if cx.theme().is_dark() => Appearance::Dark,
        _ => Appearance::Light,
    };
    swatches(shown, accent)
        .first()
        .map_or(cx.theme().primary, |set| set.cta)
}

/// An accent's disc; the chosen one has a ring around it.
pub fn disc(colour: Hsla, chosen: bool, cx: &App) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(at(26.))
        .rounded_full()
        .when(chosen, |ring| ring.border_2().border_color(cx.theme().primary))
        .child(div().size(at(18.)).rounded_full().bg(colour))
}
