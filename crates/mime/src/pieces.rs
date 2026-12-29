//! Cuts a long HTML body into pieces that can be laid out one at a time.

use std::collections::HashSet;
use std::ops::Range;

use crate::quote::{attributes_of, inner, name_and_attributes, tags};
use crate::sanitize::VOID_ELEMENTS;

/// Elements a cut may go through or follow: each piece opens those around it again.
const WRAPPERS: [&str; 13] = [
    "article",
    "blockquote",
    "center",
    "div",
    "footer",
    "header",
    "main",
    "ol",
    "p",
    "pre",
    "section",
    "table",
    "ul",
];
/// Elements a cut may only go through: text in a style of its own.
const INLINE: [&str; 15] = [
    "a", "b", "code", "del", "em", "font", "i", "ins", "s", "small", "span", "strike", "strong", "tt", "u",
];
/// Elements that are kept whole, and that a cut may follow.
const WHOLE: [&str; 7] = ["h1", "h2", "h3", "h4", "h5", "h6", "li"];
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
    /// The items of a list so far.
    items: usize,
    /// The rows of a table's section still to end that a cell above or in them reaches into.
    spanned: usize,
}

impl Open {
    fn name<'a>(&self, html: &'a str) -> &'a str {
        name_and_attributes(inner(html, &self.tag)).0
    }

    /// Its start tag, for a piece that goes on inside it.
    fn again(&self, html: &str) -> String {
        let tag = &html[self.tag.clone()];
        match tag.strip_prefix("<ol") {
            Some(rest) => {
                let start = number(name_and_attributes(inner(html, &self.tag)).1, "start").unwrap_or(1);
                // Of two attributes with one name, the first counts.
                format!("<ol start=\"{}\"{rest}", start.saturating_add(self.items))
            }
            None => tag.to_owned(),
        }
    }
}

/// Sanitised `html` in well-formed pieces of about `most` bytes. A piece ends after a line, a block, a
/// list item or a table row that no side by side cell or placed box holds, however far that is.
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
        let mut piece: String = open.iter().map(|open| open.again(&html)).collect();
        if open.last().is_some_and(|open| open.name(&html) == "pre") && html[at..].starts_with('\n') {
            // A parser drops the first line break in a <pre>.
            piece.push('\n');
        }
        let end = piece_end(&html, at, most, &lone_cells, &mut open);
        let shown = &html[at..end];
        piece.push_str(match in_pre(&html, &open) {
            true => shown.strip_suffix('\n').unwrap_or(shown),
            false => shown,
        });
        for open in open.iter().rev() {
            piece.push_str("</");
            piece.push_str(open.name(&html));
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
    let full = start + most;
    let mut text = start;
    for tag in tags(&html[start..]) {
        let tag = start + tag.start..start + tag.end;
        if let Some(line) = html.as_bytes().get(full.max(text)..tag.start)
            && let Some(at) = line.iter().position(|byte| *byte == b'\n')
            && in_pre(html, open)
            && open.iter().all(|open| open.passes)
        {
            return after_closes(html, full.max(text) + at + 1, open);
        }
        let end = tag.end;
        text = end;
        let (name, attributes) = name_and_attributes(inner(html, &tag));
        let ended = if name.starts_with('/') {
            let ends = open.pop().is_some_and(|open| open.ends);
            match open.last_mut() {
                Some(section) if name == "/tr" => {
                    section.spanned = section.spanned.saturating_sub(1);
                    section.spanned == 0
                }
                _ => ends,
            }
        } else if VOID_ELEMENTS.contains(&name) {
            matches!(name, "br" | "hr")
        } else {
            let below = !is_placed(name, attributes);
            let wraps = match name {
                // One alone in its row, as in the tables that lay out a newsletter.
                "td" => lone_cells.contains(&tag.start),
                "tr" => open.last().is_none_or(|section| section.spanned == 0),
                _ => WRAPPERS.contains(&name) || name == "tbody" || INLINE.contains(&name),
            };
            match name {
                "li" => {
                    if let Some(list) = open.last_mut() {
                        list.items = list.items.saturating_add(1);
                    }
                }
                "td" | "th" => {
                    if let [.., section, _] = &mut open[..]
                        && let Some(rows) = number(attributes, "rowspan").filter(|rows| *rows > 1)
                    {
                        section.spanned = section.spanned.max(rows);
                    }
                }
                _ => {}
            }
            open.push(Open {
                tag,
                passes: below && wraps,
                ends: below && (WRAPPERS.contains(&name) || WHOLE.contains(&name)),
                items: 0,
                spanned: 0,
            });
            false
        };
        if ended && end >= full && open.iter().all(|open| open.passes) {
            return after_closes(html, end, open);
        }
    }
    html.len()
}

/// `end`, or where the end tags that follow it do, so that no piece starts with an empty element.
fn after_closes(html: &str, mut end: usize, open: &mut Vec<Open>) -> usize {
    loop {
        let rest = html[end..].trim_start();
        if rest.is_empty() {
            return html.len();
        }
        let Some(close) = rest.starts_with("</").then(|| rest.find('>')).flatten() else {
            return end;
        };
        open.pop();
        end = html.len() - rest.len() + close + 1;
    }
}

fn in_pre(html: &str, open: &[Open]) -> bool {
    open.iter().any(|open| open.name(html) == "pre")
}

fn number(attributes: &str, name: &str) -> Option<usize> {
    attributes_of(attributes)
        .find_map(|(attribute, value)| (attribute == name).then(|| value.parse().ok())?)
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
        let cases: [(&str, &[&str]); 6] = [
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
                    "<ul><li>a</li></ul>",
                    "<ul><li>b</li></ul>",
                ],
            ),
            ("<b>One<br>Two</b>", &["<b>One<br></b>", "<b>Two</b>"]),
            (
                "<font face=\"Arial\"><p>One</p></font><span><p>Two</p></span>",
                &[
                    "<font face=\"Arial\"><p>One</p></font>",
                    "<span><p>Two</p></span>",
                ],
            ),
            (
                "<table width=\"600\"><tr><td style=\"display:block\"><p>One</p><p>Two</p></td></tr></table>",
                &[
                    "<table width=\"600\"><tr><td style=\"display:block\"><p>One</p></td></tr></table>",
                    "<table width=\"600\"><tr><td style=\"display:block\"><p>Two</p></td></tr></table>",
                ],
            ),
        ];
        for (html, wanted) in cases {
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
            "<ul><li><p>One</p><p>Two</p></li></ul>",
            "<table><tr><td>One</td><td><pre>Two\nThree</pre></td></tr></table>",
        ] {
            assert_eq!(pieces(html, 1), [html]);
        }
    }

    #[test]
    fn a_table_is_cut_between_rows_that_no_cell_joins() {
        let row = |cells: &str| format!("<tr height=\"20\">{cells}</tr>");
        let [one, two, three, four] = [
            "<td>1</td><td>a</td>",
            "<td rowspan=\"2\">2</td><td>b</td>",
            "<td><p>c</p><p>d</p></td>",
            "<td>4</td><td>e</td>",
        ]
        .map(row);
        let table = |rows: &str| format!("<table border=\"1\"><tbody>{rows}</tbody></table>");
        let joined = format!("{two}{three}");
        assert_eq!(
            pieces(&table(&format!("{one}{joined}{four}")), 1),
            [one, joined, four].map(|rows| table(&rows))
        );
    }

    #[test]
    fn preformatted_text_is_cut_between_its_lines() {
        assert_eq!(
            pieces("<pre>One\nTwo\n\n<b>Three</b>\n</pre>Four", 1),
            [
                "<pre>One</pre>",
                "<pre>Two</pre>",
                "<pre>\n\n<b>Three</b>\n</pre>",
                "Four"
            ]
        );
        let accents = "<pre>\u{e9}\u{e9}\u{e9}\n\u{e9}</pre>";
        for most in 1..accents.len() {
            assert!(pieces(accents, most).concat().ends_with("\u{e9}</pre>"));
        }
    }

    #[test]
    fn a_numbered_list_goes_on_counting() {
        assert_eq!(
            pieces("<ol start=\"4\"><li>a</li><li>b</li><li>c</li></ol>", 1),
            [
                "<ol start=\"4\"><li>a</li></ol>",
                "<ol start=\"5\" start=\"4\"><li>b</li></ol>",
                "<ol start=\"6\" start=\"4\"><li>c</li></ol>",
            ]
        );
    }

    #[test]
    fn a_body_shorter_than_a_piece_stays_whole() {
        let html = "<div style=\"line-height:1.5\"><p>One</p><p>Two</p></div>";
        assert_eq!(pieces(html, html.len()), [html]);
        assert_eq!(pieces("", 1), [""; 0]);
    }
}
