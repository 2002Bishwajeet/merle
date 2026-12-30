//! The geometry of the account button and its menu, the pages that add and change an account on the
//! sheet, and Settings › Accounts (docs/DESIGN.md, "Accounts").

use gpui_kit::component::Theme;
use gpui_kit::{Hsla, Pixels, Rems, Rgba, Size, px, rems, size};

use super::REM_SIZE;

/// The account button's hit area; its avatar is [`button_avatar`] and hover shows as the ring around it.
pub fn button_size() -> Rems {
    rems(40. / REM_SIZE)
}

pub fn button_avatar() -> Rems {
    rems(32. / REM_SIZE)
}

/// The dot on the account button while the shown account needs the user, and the ring that cuts it
/// out of the avatar.
pub fn trouble_dot() -> (Pixels, Pixels) {
    (px(12.), px(2.))
}

/// How far the trouble dot sits inside the button's corner.
pub fn trouble_dot_inset() -> Pixels {
    px(2.)
}

/// The plus on the account button while its account has no photo, and the ring that cuts it out
/// of the avatar.
pub fn photo_badge() -> (Pixels, Pixels) {
    (px(16.), px(2.))
}

pub fn menu_width() -> Rems {
    rems(320. / REM_SIZE)
}

/// How tall the menu grows before it scrolls: eight accounts.
pub fn menu_max_height() -> Pixels {
    px(560.)
}

/// The shown account's avatar at the top of the menu, and the other accounts'.
pub fn menu_avatars() -> (Rems, Rems) {
    (rems(56. / REM_SIZE), rems(32. / REM_SIZE))
}

/// The width beside the avatars in the menu, so a long address shortens instead of widening it.
pub fn menu_text_width(avatar: Rems) -> Rems {
    rems(320. / REM_SIZE - 2.75) - avatar
}

/// The least height of a menu row that names an account, or adds one.
pub fn menu_row_height() -> Rems {
    rems(52. / REM_SIZE)
}

/// The column of a page: how wide, and how far from the sheet's left and top.
pub fn page_column() -> (Rems, Rems, Rems) {
    (rems(440. / REM_SIZE), rems(56. / REM_SIZE), rems(80. / REM_SIZE))
}

/// Where a page's back button sits, its label over the column's left edge.
pub fn page_back() -> (Rems, Rems) {
    (rems(46. / REM_SIZE), rems(20. / REM_SIZE))
}

/// The etching beside the pages that ask one question: how big, and how far from the sheet's right
/// and top.
pub fn page_art() -> (Size<Pixels>, Pixels, Pixels) {
    (size(px(340.), px(272.)), px(96.), px(104.))
}

/// The narrowest window that leaves the etching its room beside the column.
pub fn page_art_below() -> Rems {
    rems(1200. / REM_SIZE)
}

/// The colour of the etching's ink: `cta`, softer on a dark sheet.
pub fn etching_tint(theme: &Theme) -> Hsla {
    theme
        .primary
        .opacity(if theme.mode.is_dark() { 0.82 } else { 0.92 })
}

/// The corner radius of a page's fields and buttons.
pub fn control_radius() -> Pixels {
    px(10.)
}

/// The corner radius of a small button, in a row or a menu.
pub fn small_radius() -> Pixels {
    px(8.)
}

/// The corner radius of the card that says why the server can't be used.
pub fn note_radius() -> Pixels {
    px(12.)
}

/// The ring around a field in use.
pub fn field_ring() -> Pixels {
    px(2.)
}

/// How far the choices of a segmented control sit inside its track.
pub fn choice_inset() -> Pixels {
    px(3.)
}

/// The edge of an outline button.
pub fn button_edge(theme: &Theme) -> Hsla {
    let edge = if theme.mode.is_dark() {
        "#3a3d44"
    } else {
        "#cbd3dd"
    };
    Rgba::try_from(edge).map_or(theme.border, Hsla::from)
}

/// The account's avatar on a page, and on the one that says it is in.
pub fn page_avatars() -> (Rems, Rems) {
    (rems(40. / REM_SIZE), rems(64. / REM_SIZE))
}

/// The tick on the added account's avatar: its size, the ring around it, and how far it hangs out.
pub fn tick() -> (Pixels, Pixels, Pixels) {
    (px(26.), px(3.), px(4.))
}

/// "Your photo": how wide the dialog is, and the circle a picture is placed in.
pub fn photo_dialog_width() -> Pixels {
    px(480.)
}

pub fn photo_circle() -> Rems {
    rems(168. / REM_SIZE)
}

/// How wide a ring around [`photo_circle`] covers the corners of its square.
pub fn photo_corners() -> Rems {
    rems(36. / REM_SIZE)
}

pub fn port_width() -> Rems {
    rems(64. / REM_SIZE)
}

pub fn progress_height() -> Pixels {
    px(4.)
}

/// The height of an account's row in Settings › Accounts.
pub fn account_row_height() -> Rems {
    rems(72. / REM_SIZE)
}

pub fn settings_avatar() -> Rems {
    rems(40. / REM_SIZE)
}

pub fn settings_add_height() -> Rems {
    rems(56. / REM_SIZE)
}

/// An account's photo in its open row.
pub fn settings_photo() -> Rems {
    rems(88. / REM_SIZE)
}

/// The camera on [`settings_photo`].
pub fn settings_photo_badge() -> Rems {
    rems(28. / REM_SIZE)
}

/// The field with the name others see.
pub fn name_field_width() -> Rems {
    rems(360. / REM_SIZE)
}

/// The most room a settings row gives to the words of its state.
pub fn row_state_width() -> Rems {
    rems(340. / REM_SIZE)
}

/// The widest a settings note runs.
pub fn settings_note_width() -> Rems {
    rems(560. / REM_SIZE)
}

/// A column of the junk filter's switches.
pub fn junk_column() -> Rems {
    rems(144. / REM_SIZE)
}

/// An item of an account's `⋯` menu.
pub fn menu_item_height() -> Rems {
    rems(32. / REM_SIZE)
}
