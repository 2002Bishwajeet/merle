use htmd::element_handler::{Context, Element, HandlerResult, Handlers};
use htmd::{HtmlToMarkdown, options::Options};

use mail_mime::MAX_HTML_BYTES;

const TRUNCATED: &str = "*Message truncated.*";

/// Markdown for the simplified reader: text, headings, lists and links. Images are left out
/// (remote ones stay blocked) with any link around nothing else, and layout tables become a run of blocks instead of a grid.
pub fn to_markdown(html: &str) -> String {
    let end = html.floor_char_boundary(MAX_HTML_BYTES);
    let cut = end < html.len();
    let markdown = HtmlToMarkdown::builder()
        .options(Options {
            bare_pre_as_code_block: true,
            ..Options::default()
        })
        .skip_tags(vec!["img", "head", "style", "script", "title"])
        .add_handler(
            vec!["table", "thead", "tbody", "tfoot", "tr", "td", "th", "center"],
            as_blocks,
        )
        .add_handler(vec!["a"], link_with_text)
        .build()
        .convert(&html[..end])
        .unwrap_or_default();
    if cut {
        format!("{markdown}\n\n{TRUNCATED}")
    } else {
        markdown
    }
}

#[allow(clippy::unnecessary_wraps)] // guard: htmd handlers must return Option
fn as_blocks(handlers: &dyn Handlers, element: &Element) -> Option<HandlerResult> {
    let content = handlers.walk_children_content(element.node, Context::BLOCK);
    let content = content.trim_matches('\n');
    Some(if content.trim().is_empty() {
        String::new().into()
    } else {
        format!("\n\n{content}\n\n").into()
    })
}

fn link_with_text(handlers: &dyn Handlers, element: &Element) -> Option<HandlerResult> {
    let link = handlers.fallback(element)?;
    let text = link
        .content
        .strip_prefix('[')
        .and_then(|link| link.split_once("]("))
        .map(|(text, _)| text);
    let without_text = text.is_some_and(|text| text.replace("&#10;", "").trim().is_empty());
    Some(if without_text { String::new().into() } else { link })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deeply_nested_sanitised_html_converts() {
        let depth = 10_000;
        let body = format!("{}deep{}", "<div>".repeat(depth), "</div>".repeat(depth));
        let html = mail_mime::sanitize_html(&body, &[]);
        assert_eq!(to_markdown(&html.html), "deep");
    }

    #[test]
    fn a_huge_body_is_cut_off() {
        let html = "<p>é</p>".repeat(MAX_HTML_BYTES);
        assert!(to_markdown(&html).ends_with(TRUNCATED));
    }

    #[test]
    fn a_cut_inside_a_multibyte_character_does_not_panic() {
        let html = format!("<p>x{}", "日".repeat(MAX_HTML_BYTES));
        assert!(!html.is_char_boundary(MAX_HTML_BYTES));
        assert!(to_markdown(&html).ends_with(TRUNCATED));
    }

    #[test]
    fn keeps_headings_and_links() {
        assert_eq!(
            to_markdown(r#"<h1>Digest</h1><p>Read <a href="https://example.com/">more</a></p>"#),
            "# Digest\n\nRead [more](https://example.com/)"
        );
    }

    #[test]
    fn leaves_images_out() {
        assert_eq!(to_markdown(r#"<p>a<img src="remote:0" alt="logo">b</p>"#), "ab");
    }

    #[test]
    fn a_link_around_only_an_image_is_left_out() {
        let link = |content: &str| to_markdown(&format!(r#"<a href="https://example.com/">{content}</a>"#));
        assert_eq!(
            [
                r#"<img src="remote:0">"#,
                "\n <img>\n ",
                "<div><img></div>",
                "](<img>"
            ]
            .map(link),
            ["", "", "", r"[\](](https://example.com/)"]
        );
    }

    #[test]
    fn layout_tables_become_blocks() {
        assert_eq!(
            to_markdown("<table><tr><td>Story one</td><td>Story two</td></tr></table>"),
            "Story one\n\nStory two"
        );
    }

    #[test]
    fn preformatted_text_becomes_a_code_block() {
        assert_eq!(
            to_markdown("<pre>fn f() -&gt; Option&lt;u64&gt; {\n    None\n}</pre>"),
            "```\nfn f() -> Option<u64> {\n    None\n}\n```"
        );
    }

    #[test]
    fn preformatted_text_in_a_layout_table_becomes_a_code_block() {
        assert_eq!(
            to_markdown("<table><tr><td><pre>a {\n    b\n}</pre></td></tr></table>"),
            "```\na {\n    b\n}\n```"
        );
    }

    #[test]
    fn empty_cells_leave_no_blank_lines() {
        assert_eq!(
            to_markdown("<table><tr><td></td><td> </td><td>Text</td></tr></table>"),
            "Text"
        );
    }
}
