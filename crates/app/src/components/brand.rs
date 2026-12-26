//! The mark and the wordmark (docs/brand/BRAND.md), drawn in the theme's colours.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{App, Div, Length, ParentElement as _, Pixels, Styled as _, Svg, div, svg};

use crate::assets::{MARK_WAVE_PATH, WORDMARK_PATH};
use crate::theme;

/// The wave on its square, `side` across.
pub(crate) fn mark(side: impl Into<Length>, radius: Pixels, cx: &App) -> Div {
    let theme = cx.theme();
    let side = side.into();
    div()
        .flex_none()
        .size(side)
        .rounded(radius)
        .bg(theme.primary)
        .child(
            svg()
                .path(MARK_WAVE_PATH)
                .size(side)
                .text_color(theme.primary_foreground),
        )
}

/// The name alone, `height` tall.
pub(crate) fn wordmark(height: Pixels, cx: &App) -> Svg {
    svg()
        .path(WORDMARK_PATH)
        .flex_none()
        .h(height)
        .w(height * theme::wordmark_aspect())
        .text_color(cx.theme().foreground)
}
