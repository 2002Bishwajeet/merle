//! The question what a link in the text says and where it goes.

use std::ops::Range;

use engine::document::{IMAGE, LINE_BREAK};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, WindowExt as _, v_flex};
use gpui_kit::{App, AppContext as _, Entity, ParentElement as _, SharedString, Styled as _, Window, div};

use crate::editor::Editor;
use crate::theme::{StyledText as _, TextRole};

/// `typed` as an address to link to: one without a scheme is a web page, or a mailbox. Empty for no link, `None` for
/// what no mail app would open.
fn address(typed: &str) -> Option<String> {
    let typed = typed.trim();
    if typed.is_empty() {
        return Some(String::new());
    }
    if typed.contains(char::is_whitespace) {
        return None;
    }
    let lower = typed.to_ascii_lowercase();
    if ["https://", "http://", "mailto:"]
        .iter()
        .any(|scheme| lower.starts_with(scheme) && lower.len() > scheme.len())
    {
        return Some(typed.to_owned());
    }
    if engine::is_valid_email(typed) {
        return Some(format!("mailto:{typed}"));
    }
    let host = typed.split(['/', '?', '#']).next().unwrap_or_default();
    (host.contains('.') && !typed.contains("://")).then(|| format!("https://{typed}"))
}

/// Asks for the text and the address of `link` in `editor`, the one being changed or the selected text to link. No
/// address takes the link off, and no text shows the address.
pub(super) fn edit(editor: &Entity<Editor>, link: (Range<usize>, String), window: &mut Window, cx: &mut App) {
    if window.has_active_dialog(cx) {
        return;
    }
    let (range, linked) = link;
    let editor = editor.clone();
    window.defer(cx, move |window, cx| open(&editor, range, linked, window, cx));
}

fn open(editor: &Entity<Editor>, range: Range<usize>, linked: String, window: &mut Window, cx: &mut App) {
    let selected = editor.read(cx).value();
    let selected = selected.get(range.clone()).unwrap_or_default().to_owned();
    let exists = !linked.is_empty();
    // Several lines keep their breaks and images stay: only where they go is asked.
    let asks_text = !selected.contains(['\n', LINE_BREAK, IMAGE]);
    let text = cx.new(|cx| InputState::new(window, cx).default_value(selected.clone()));
    let goes_to = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder("example.org")
            .default_value(linked)
    });
    let first = if selected.is_empty() { &text } else { &goes_to }.clone();
    let editor = editor.downgrade();
    window.open_alert_dialog(cx, move |alert, _, cx| {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let label = |name: SharedString| div().text_role(TextRole::Label).child(name);
        let fields = v_flex()
            .pt(space.sm)
            .gap(space.sm)
            .children(asks_text.then(|| {
                v_flex()
                    .gap(space.xs)
                    .child(label(text!("link.text")))
                    .child(Input::new(&text).aria_label(text!("link.text")))
            }))
            .child(
                v_flex()
                    .gap(space.xs)
                    .child(label(text!("link.address")))
                    .child(Input::new(&goes_to).aria_label(text!("link.address"))),
            );
        let (editor, text, goes_to) = (editor.clone(), text.clone(), goes_to.clone());
        let (range, selected) = (range.clone(), selected.clone());
        alert
            .title(if exists {
                text!("link.edit")
            } else {
                text!("link.add")
            })
            .description(fields)
            .ok_text(if exists {
                text!("dialog.save")
            } else {
                text!("link.add_button")
            })
            .cancel_text(text!("dialog.cancel"))
            .show_cancel(true)
            .on_ok(move |_, window, cx| {
                let typed = goes_to.read(cx).value();
                let Some(address) = address(&typed) else {
                    window.push_notification(text!("link.not_an_address", typed = typed), cx);
                    return false;
                };
                let shown = if asks_text {
                    text.read(cx).value()
                } else {
                    selected.clone().into()
                };
                let shown = if shown.is_empty() { typed.trim() } else { &shown };
                editor
                    .update(cx, |editor, cx| {
                        editor.set_link(range.clone(), shown, &address, cx);
                        editor.focus(window, cx);
                    })
                    .ok();
                true
            })
    });
    first.update(cx, |field, cx| field.focus(window, cx));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_without_a_scheme_is_a_web_page_or_a_mailbox() {
        let addresses = [
            "",
            " https://example.org/a ",
            "example.org/a?b",
            "ada@example.org",
            "mailto:ada@example.org",
            "javascript:alert(1)",
            "file:///etc/hosts",
            "https://",
            "two words.org",
            "word",
        ]
        .map(address);
        let expected = [
            Some(""),
            Some("https://example.org/a"),
            Some("https://example.org/a?b"),
            Some("mailto:ada@example.org"),
            Some("mailto:ada@example.org"),
            None,
            None,
            None,
            None,
            None,
        ];
        assert_eq!(addresses.each_ref().map(Option::as_deref), expected);
    }
}
