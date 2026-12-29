//! The drawings Appearance picks by (docs/DESIGN.md, "Settings"): a small window in each theme's
//! colours, rows of each density and the accents' discs. In rems, so they grow with the text size.

use engine::{Accent, Appearance, Density};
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
