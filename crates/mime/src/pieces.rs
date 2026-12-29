//! Cuts a long HTML body into pieces that can be laid out one at a time.

use std::collections::HashSet;
use std::ops::Range;

use crate::quote::{attributes_of, inner, name_and_attributes, tags};
use crate::sanitize::VOID_ELEMENTS;

/// Elements a cut may go through or follow: each piece opens those around it again.
const WRAPPERS: [&str; 10] = [
    "article",
    "blockquote",
    "center",
    "div",
    "footer",
    "header",
    "main",
    "p",
    "section",
    "table",
];
/// Elements a cut may only go through, for a cell only when it is alone in its row, as those are that
/// lay out a newsletter.
const TABLE_PARTS: [&str; 3] = ["tbody", "td", "tr"];
/// Elements that are kept whole, and that a cut may follow.
const WHOLE: [&str; 9] = ["h1", "h2", "h3", "h4", "h5", "h6", "ol", "pre", "ul"];
/// Style properties of a box that isn't simply below the one before it, or whose height isn't that of
/// its content.
const PLACING: [&str; 9] = [
    "column-count",
    "columns",
    "display",
    "float",
    "height",
    "max-height",
    "min-height",
    "position",
    "transform",
];
/// Values with which those properties do neither.
const NOT_PLACING: [&str; 5] = ["100%", "auto", "block", "none", "relative"];

/// An element that is open where a piece ends.
struct Open {
    /// The bytes of its start tag.
    tag: Range<usize>,
    /// Whether a cut may go through it.
    passes: bool,
    /// Whether a cut may follow it.
    ends: bool,
}

/// Sanitised `html` in well-formed pieces of about `most` bytes. A piece ends after a line or a block
/// that no list, side by side cell or placed box holds, however far that is.
pub fn html_pieces(html: String, most: usize) -> impl Iterator<Item = String> {
    let lone_cells = match html.len() > most {
        true => lone_cells(&html),
        false => HashSet::new(),
    };
    let mut at = 0;
    let mut open: Vec<Open> = Vec::new();
    std::iter::from_fn(move || {
        if at == html.len() {
            return None;
        }
        let mut piece: String = open.iter().map(|open| &html[open.tag.clone()]).collect();
        let end = piece_end(&html, at, most, &lone_cells, &mut open);
        piece.push_str(&html[at..end]);
        for Open { tag, .. } in open.iter().rev() {
            piece.push_str("</");
            piece.push_str(name_and_attributes(inner(&html, tag)).0);
            piece.push('>');
        }
        at = end;
        Some(piece)
    })
}

/// Where the piece of `html` from `start` ends. `open` holds the elements around `start`, and then
/// those around the end.
fn piece_end(
    html: &str,
    start: usize,
    most: usize,
    lone_cells: &HashSet<usize>,
    open: &mut Vec<Open>,
) -> usize {
    for tag in tags(&html[start..]) {
        let tag = start + tag.start..start + tag.end;
        let end = tag.end;
        let (name, attributes) = name_and_attributes(inner(html, &tag));
        let ended = if name.starts_with('/') {
            open.pop().is_some_and(|open| open.ends)
        } else if VOID_ELEMENTS.contains(&name) {
            matches!(name, "br" | "hr")
        } else {
            let below = !is_placed(name, attributes);
            let wraps = WRAPPERS.contains(&name)
                || TABLE_PARTS.contains(&name) && (name != "td" || lone_cells.contains(&tag.start));
            open.push(Open {
                tag,
                passes: below && wraps,
                ends: below && (WRAPPERS.contains(&name) || WHOLE.contains(&name)),
            });
            false
        };
        if ended && end - start >= most && open.iter().all(|open| open.passes) && !only_closes(&html[end..]) {
            return end;
        }
    }
    html.len()
}

/// Where the start tags of the cells of `html` are that have no other beside them.
fn lone_cells(html: &str) -> HashSet<usize> {
    let mut lone = HashSet::new();
    let mut rows: Vec<Vec<usize>> = Vec::new();
    for tag in tags(html) {
        match name_and_attributes(inner(html, &tag)).0 {
            "tr" => rows.push(Vec::new()),
            "td" | "th" => {
                if let Some(row) = rows.last_mut() {
                    row.push(tag.start);
                }
            }
            "/tr" => {
                if let Some([cell]) = rows.pop().as_deref() {
                    lone.insert(*cell);
                }
            }
            _ => {}
        }
    }
    lone
}

/// Whether nothing but end tags is left in `html`.
fn only_closes(html: &str) -> bool {
    html.split('>')
        .all(|part| part.trim().is_empty() || part.trim_start().starts_with("</"))
}

/// Whether an element stands elsewhere than below what comes before it, or has a height or columns of
/// its own.
fn is_placed(name: &str, attributes: &str) -> bool {
    attributes_of(attributes).any(|(attribute, value)| match attribute {
        "align" => name == "table" && matches!(value, "left" | "right"),
        "colspan" | "rowspan" => value != "1",
        "height" => !value.ends_with('%'),
        "style" => value.split(';').any(|rule| {
            let (property, value) = rule.split_once(':').unwrap_or_default();
            let is = |other: &&str| property.trim().eq_ignore_ascii_case(other);
            let harmless = |other: &&str| value.trim().eq_ignore_ascii_case(other);
            PLACING.iter().any(is) && !NOT_PLACING.iter().any(harmless)
        }),
        _ => false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pieces(html: &str, most: usize) -> Vec<String> {
        html_pieces(html.to_owned(), most).collect()
    }

    #[test]
    fn a_long_body_is_cut_between_its_blocks_and_lines() {
        for (html, wanted) in [
            (
                "<div dir=\"ltr\"><p>One</p><p>Two</p></div>",
                &[
                    "<div dir=\"ltr\"><p>One</p></div>",
                    "<div dir=\"ltr\"><p>Two</p></div>",
                ],
            ),
            (
                "<blockquote>One<br>Two &gt; one</blockquote>",
                &[
                    "<blockquote>One<br></blockquote>",
                    "<blockquote>Two &gt; one</blockquote>",
                ],
            ),
            (
                "<table><tr><td>1</td></tr></table><ul><li>a</li><li>b</li></ul>",
                &[
                    "<table><tr><td>1</td></tr></table>",
                    "<ul><li>a</li><li>b</li></ul>",
                ],
            ),
            (
                "<table width=\"600\"><tr><td style=\"display:block\"><p>One</p><p>Two</p></td></tr></table>",
                &[
                    "<table width=\"600\"><tr><td style=\"display:block\"><p>One</p></td></tr></table>",
                    "<table width=\"600\"><tr><td style=\"display:block\"><p>Two</p></td></tr></table>",
                ],
            ),
        ] {
            assert_eq!(pieces(html, 1), wanted, "{html}");
        }
    }

    #[test]
    fn what_stands_side_by_side_is_not_cut() {
        for html in [
            "<table><tr><td><p>One</p></td><td><p>Two</p></td></tr></table>",
            "<table><tr><td colspan=\"2\"><p>One</p><p>Two</p></td></tr></table>",
            "<div style=\"color:red; Display: flex\"><p>One</p><p>Two</p></div>",
            "<div style=\"float:left\"><p>One</p></div>Two",
            "<table align=\"left\"><tr><td>One</td></tr></table>Two",
            "<b>One<br>Two</b>",
        ] {
            assert_eq!(pieces(html, 1), [html]);
        }
    }

    #[test]
    fn a_body_shorter_than_a_piece_stays_whole() {
        let html = "<div style=\"line-height:1.5\"><p>One</p><p>Two</p></div>";
        assert_eq!(pieces(html, html.len()), [html]);
        assert_eq!(pieces("", 1), [""; 0]);
    }
}
