use gpui_kit::component::h_flex;
use gpui_kit::{Div, ParentElement as _, Styled as _, div, relative};

/// `address` before and from its @, so the first part can give way and the domain stays readable.
fn halves(address: &str) -> (String, String) {
    let at = address.rfind('@').unwrap_or(address.len());
    let (local, domain) = address.split_at(at);
    (local.to_owned(), domain.to_owned())
}

/// An address on one line, shortened before its @ when it doesn't fit.
pub(crate) fn address_line(address: &str) -> Div {
    let (local, domain) = halves(address);
    h_flex()
        .min_w_0()
        .child(div().min_w_0().truncate().child(local))
        .child(
            div()
                .flex_shrink_0()
                .max_w(relative(0.9))
                .truncate()
                .child(domain),
        )
}

/// An address on one line, or with its @ and domain on a second one when it doesn't fit.
pub(crate) fn address_lines(address: &str) -> Div {
    let (local, domain) = halves(address);
    h_flex()
        .min_w_0()
        .flex_wrap()
        .child(div().max_w_full().truncate().child(local))
        .child(div().max_w_full().truncate().child(domain))
}
