//! Rich-text mail, written as Markdown (#56): its HTML part, and the clean plain-text alternative
//! sent with it. A line break the user types is a line break, as in any mail client.

use markdown::mdast::{List, ListItem, Node};
use markdown::{Constructs, ParseOptions};

/// What the user writes: emphasis, links, lists, headings, quotes, code and images, but no raw
/// HTML, link definitions, indented code or underlined headings, which plain mail text trips.
fn options() -> ParseOptions {
    ParseOptions {
        constructs: Constructs {
            code_indented: false,
            definition: false,
            heading_setext: false,
            html_flow: false,
            html_text: false,
            gfm_autolink_literal: true,
            gfm_strikethrough: true,
            ..Constructs::default()
        },
        ..ParseOptions::default()
    }
}

fn parse(markdown: &str) -> Vec<Node> {
    match markdown::to_mdast(markdown, &options()) {
        Ok(Node::Root(root)) => root.children,
        // Only MDX, which is off, fails to parse.
        _ => vec![Node::Text(markdown::mdast::Text {
            value: markdown.to_owned(),
            position: None,
        })],
    }
}

/// The `text/html` body for `markdown`.
pub fn markdown_to_html(markdown: &str) -> String {
    let mut html = String::new();
    for node in parse(markdown) {
        block_html(&node, false, &mut html);
    }
    html
}

/// The `text/plain` body for `markdown`: its words without the markup, links followed by their
/// address, list items by their marker.
pub fn markdown_to_text(markdown: &str) -> String {
    blocks_text(&parse(markdown), "\n\n")
}

/// `text` safe inside HTML text and quoted attribute values.
pub fn escape_html(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#39;"),
            c => escaped.push(c),
        }
    }
    escaped
}

/// Plain text as HTML that shows it the same: escaped, with its line breaks.
pub fn text_to_html(text: &str) -> String {
    escape_html(text).replace('\n', "<br>\n")
}

fn linkable(url: &str) -> bool {
    let lower = url.trim_start().to_ascii_lowercase();
    ["http://", "https://", "mailto:"]
        .iter()
        .any(|scheme| lower.starts_with(scheme))
}

fn block_html(node: &Node, tight: bool, out: &mut String) {
    match node {
        Node::Paragraph(paragraph) if tight => inline_html(&paragraph.children, out),
        Node::Paragraph(paragraph) => {
            out.push_str("<p>");
            inline_html(&paragraph.children, out);
            out.push_str("</p>\n");
        }
        Node::Heading(heading) => {
            out.push_str(&format!("<h{}>", heading.depth));
            inline_html(&heading.children, out);
            out.push_str(&format!("</h{}>\n", heading.depth));
        }
        Node::Blockquote(quote) => {
            out.push_str("<blockquote>\n");
            for child in &quote.children {
                block_html(child, false, out);
            }
            out.push_str("</blockquote>\n");
        }
        Node::List(list) => list_html(list, out),
        Node::Code(code) => {
            out.push_str("<pre><code>");
            out.push_str(&escape_html(&code.value));
            out.push_str("</code></pre>\n");
        }
        Node::ThematicBreak(_) => out.push_str("<hr>\n"),
        other => inline_html(std::slice::from_ref(other), out),
    }
}

fn list_html(list: &List, out: &mut String) {
    let tag = if list.ordered { "ol" } else { "ul" };
    match list.start {
        Some(start) if list.ordered && start != 1 => out.push_str(&format!("<ol start=\"{start}\">\n")),
        _ => out.push_str(&format!("<{tag}>\n")),
    }
    for item in &list.children {
        let Node::ListItem(item) = item else { continue };
        out.push_str("<li>");
        let mut children = item.children.iter().peekable();
        while let Some(child) = children.next() {
            block_html(child, !item.spread, out);
            if !item.spread && children.peek().is_some() {
                out.push('\n');
            }
        }
        out.push_str("</li>\n");
    }
    out.push_str(&format!("</{tag}>\n"));
}

fn inline_html(nodes: &[Node], out: &mut String) {
    for node in nodes {
        match node {
            Node::Text(text) => out.push_str(&text_to_html(&text.value)),
            Node::Emphasis(emphasis) => wrap_html("em", &emphasis.children, out),
            Node::Strong(strong) => wrap_html("strong", &strong.children, out),
            Node::Delete(delete) => wrap_html("s", &delete.children, out),
            Node::InlineCode(code) => {
                out.push_str("<code>");
                out.push_str(&escape_html(&code.value));
                out.push_str("</code>");
            }
            Node::Break(_) => out.push_str("<br>\n"),
            Node::Link(link) if linkable(&link.url) => {
                out.push_str(&format!("<a href=\"{}\">", escape_html(&link.url)));
                inline_html(&link.children, out);
                out.push_str("</a>");
            }
            Node::Link(link) => inline_html(&link.children, out),
            Node::Image(image) if image.url.starts_with("cid:") || linkable(&image.url) => {
                out.push_str(&format!(
                    "<img src=\"{}\" alt=\"{}\">",
                    escape_html(&image.url),
                    escape_html(&image.alt)
                ));
            }
            Node::Image(image) => out.push_str(&escape_html(&image.alt)),
            Node::Html(html) => out.push_str(&text_to_html(&html.value)),
            other => {
                if let Some(children) = other.children() {
                    inline_html(children, out);
                }
            }
        }
    }
}

fn wrap_html(tag: &str, children: &[Node], out: &mut String) {
    out.push_str(&format!("<{tag}>"));
    inline_html(children, out);
    out.push_str(&format!("</{tag}>"));
}

fn blocks_text(nodes: &[Node], between: &str) -> String {
    nodes.iter().map(block_text).collect::<Vec<_>>().join(between)
}

fn block_text(node: &Node) -> String {
    match node {
        Node::Paragraph(paragraph) => inline_text(&paragraph.children),
        Node::Heading(heading) => inline_text(&heading.children),
        Node::Blockquote(quote) => blocks_text(&quote.children, "\n\n")
            .lines()
            .map(|line| {
                if line.is_empty() {
                    ">".to_owned()
                } else {
                    format!("> {line}")
                }
            })
            .collect::<Vec<_>>()
            .join("\n"),
        Node::List(list) => list_text(list),
        Node::Code(code) => code.value.clone(),
        Node::ThematicBreak(_) => "----".to_owned(),
        other => inline_text(std::slice::from_ref(other)),
    }
}

fn list_text(list: &List) -> String {
    let start = list.start.unwrap_or(1);
    let items = list.children.iter().filter_map(|item| match item {
        Node::ListItem(item) => Some(item),
        _ => None,
    });
    let between = if list.spread { "\n\n" } else { "\n" };
    items
        .zip(start..)
        .map(|(item, number)| {
            let marker = if list.ordered {
                format!("{number}. ")
            } else {
                "- ".to_owned()
            };
            item_text(item, &marker)
        })
        .collect::<Vec<_>>()
        .join(between)
}

fn item_text(item: &ListItem, marker: &str) -> String {
    let indent = " ".repeat(marker.chars().count());
    let between = if item.spread { "\n\n" } else { "\n" };
    blocks_text(&item.children, between)
        .lines()
        .enumerate()
        .map(|(index, line)| match (index, line) {
            (0, line) => format!("{marker}{line}"),
            (_, "") => String::new(),
            (_, line) => format!("{indent}{line}"),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn inline_text(nodes: &[Node]) -> String {
    let mut out = String::new();
    for node in nodes {
        match node {
            Node::Text(text) => out.push_str(&text.value),
            Node::InlineCode(code) => out.push_str(&code.value),
            Node::Html(html) => out.push_str(&html.value),
            Node::Break(_) => out.push('\n'),
            Node::Link(link) => {
                let text = inline_text(&link.children);
                let address = link.url.strip_prefix("mailto:").unwrap_or(&link.url);
                if text == link.url || text == address || !linkable(&link.url) {
                    out.push_str(&text);
                } else {
                    out.push_str(&format!("{text} <{}>", link.url));
                }
            }
            Node::Image(image) if image.alt.is_empty() => out.push_str("[image]"),
            Node::Image(image) => out.push_str(&format!("[image: {}]", image.alt)),
            other => {
                if let Some(children) = other.children() {
                    out.push_str(&inline_text(children));
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emphasis_links_and_lists_become_html() {
        assert_eq!(
            markdown_to_html(
                "Hi **Ada**, *see* [the notes](https://example.org/n?a=1&b=2).\n\n- one\n- two\n\n3. three\n4. four"
            ),
            "<p>Hi <strong>Ada</strong>, <em>see</em> <a href=\"https://example.org/n?a=1&amp;b=2\">the notes</a>.</p>\n\
             <ul>\n<li>one</li>\n<li>two</li>\n</ul>\n\
             <ol start=\"3\">\n<li>three</li>\n<li>four</li>\n</ol>\n"
        );
    }

    #[test]
    fn a_typed_line_break_is_a_line_break() {
        assert_eq!(markdown_to_html("Thanks,\nAda"), "<p>Thanks,<br>\nAda</p>\n");
    }

    #[test]
    fn typed_html_is_shown_not_run() {
        assert_eq!(
            markdown_to_html("<script>alert(1)</script> & <b>x</b>"),
            "<p>&lt;script&gt;alert(1)&lt;/script&gt; &amp; &lt;b&gt;x&lt;/b&gt;</p>\n"
        );
    }

    #[test]
    fn only_web_and_mail_links_are_links() {
        assert_eq!(
            markdown_to_html("[a](javascript:alert(1)) [b](mailto:ada@example.org)"),
            "<p>a <a href=\"mailto:ada@example.org\">b</a></p>\n"
        );
    }

    #[test]
    fn an_inline_image_points_at_its_part() {
        assert_eq!(
            markdown_to_html("![chart.png](cid:abc@rust-mail)"),
            "<p><img src=\"cid:abc@rust-mail\" alt=\"chart.png\"></p>\n"
        );
    }

    #[test]
    fn the_text_part_has_no_markup() {
        assert_eq!(
            markdown_to_text(
                "Hi **Ada**, *see* [the notes](https://example.org/n) or https://example.org.\n\
                 Thanks\n\n- one\n- two\n  more\n\n1. first\n\n> quoted\n\n![chart.png](cid:x)"
            ),
            "Hi Ada, see the notes <https://example.org/n> or https://example.org.\nThanks\n\n\
             - one\n- two\n  more\n\n1. first\n\n> quoted\n\n[image: chart.png]"
        );
    }

    #[test]
    fn a_nested_list_is_indented_in_the_text_part() {
        assert_eq!(
            markdown_to_text("1. one\n   - a\n   - b\n2. two"),
            "1. one\n   - a\n   - b\n2. two"
        );
    }
}
