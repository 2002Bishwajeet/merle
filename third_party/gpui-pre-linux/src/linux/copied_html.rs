// Modified by Merle: new file, the HTML a program copied with its text (third_party/README.md, #210).
use gpui::ClipboardItem;

pub(crate) const MIME_TYPE: &str = "text/html";

/// The copied `text`, with its HTML, if it has any, after `text/html,` in the metadata.
pub(crate) fn with_html(text: String, html: Option<Vec<u8>>) -> ClipboardItem {
    match html.map(String::from_utf8) {
        Some(Ok(html)) if !html.is_empty() => {
            ClipboardItem::new_string_with_metadata(text, format!("{MIME_TYPE},{html}"))
        }
        _ => ClipboardItem::new_string(text),
    }
}

#[cfg(test)]
mod tests {
    use super::with_html;

    #[test]
    fn copied_text_brings_the_html_it_was_copied_with() {
        let cases: [(Option<&[u8]>, _); 4] = [
            (Some(b"<b>one</b>"), Some("text/html,<b>one</b>")),
            (Some(b""), None),
            (Some(b"\xff\xfe<"), None),
            (None, None),
        ];
        for (html, metadata) in cases {
            let item = with_html("one".into(), html.map(Into::into));
            assert_eq!((item.text().as_deref(), item.metadata().map(String::as_str)), (Some("one"), metadata));
        }
    }
}
