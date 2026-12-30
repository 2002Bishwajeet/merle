//! The text of a message being written, as it looks while it is typed, and as the HTML it goes out as.
//! Each line is a `div` of its own and each run of list lines a list, so reading that HTML again finds every
//! mark where it was.

use mail_mime::escape_html;

const BULLET: &str = "\u{2022} ";

/// Text and how it looks. A line that starts with "• " or "1. " is a list item.
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct RichText {
    pub text: String,
    /// In order of where they start.
    pub marks: Vec<Mark>,
}

/// How the text from `start` to `end` looks, both counted in UTF-16 units as Kotlin and Swift's `utf16` do.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Mark {
    pub start: u32,
    pub end: u32,
    pub look: Look,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum Look {
    Bold,
    Italic,
    Link { address: String },
}

/// The address a link typed as `typed` goes to: a page, or an email address. `None` for any other kind.
#[uniffi::export]
pub fn link_address(typed: &str) -> Option<String> {
    let typed = typed.trim();
    let lower = typed.to_ascii_lowercase();
    if typed.is_empty() || typed.contains(|c: char| c.is_whitespace() || c.is_control()) {
        return None;
    }
    if ["https://", "http://", "mailto:"].iter().any(|scheme| {
        lower
            .strip_prefix(scheme)
            .is_some_and(|address| !address.is_empty())
    }) {
        return Some(typed.to_owned());
    }
    match () {
        () if lower.contains("://") => None,
        () if engine::is_valid_email(typed) => Some(format!("mailto:{typed}")),
        () if typed.contains('.') => Some(format!("https://{typed}")),
        () => None,
    }
}

impl RichText {
    /// The HTML it goes out as; empty for no text.
    pub(crate) fn html(&self) -> String {
        let mut html = String::new();
        if self.text.is_empty() {
            return html;
        }
        let mut list = None;
        let mut start = 0;
        for line in self.text.split('\n') {
            let item = Item::of(line);
            let kind = item.as_ref().map(|item| item.tag);
            if list != kind {
                html.extend(list.map(|tag| format!("</{tag}>")));
                match &item {
                    Some(Item {
                        tag,
                        number: Some(number),
                        ..
                    }) => html.push_str(&format!("<{tag} start=\"{number}\">")),
                    Some(Item { tag, .. }) => html.push_str(&format!("<{tag}>")),
                    None => {}
                }
                list = kind;
            }
            let marker = item.as_ref().map_or(0, |item| item.marker);
            let (open, close) = if item.is_some() {
                ("<li>", "</li>")
            } else {
                ("<div>", "</div>")
            };
            html.push_str(open);
            self.line_html(&line[marker..], start + units(&line[..marker]), &mut html);
            html.push_str(close);
            start += units(line) + 1;
        }
        html.extend(list.map(|tag| format!("</{tag}>")));
        html
    }

    /// `line`, which starts at `start`, with its marks as elements.
    fn line_html(&self, line: &str, start: u32, html: &mut String) {
        if line.is_empty() {
            html.push_str("<br>");
            return;
        }
        let mut open: Vec<&Look> = Vec::new();
        let mut at = start;
        let mut spaced = true;
        for c in line.chars() {
            let looks = self.looks_at(at);
            if looks != open {
                close_all(&open, html);
                for look in &looks {
                    html.push_str(&opening(look));
                }
                open = looks;
            }
            // HTML shows the first of several spaces only.
            match c {
                ' ' if spaced => html.push_str("&nbsp;"),
                c => html.push_str(&escape_html(c.encode_utf8(&mut [0; 4]))),
            }
            spaced = c == ' ' && !spaced;
            at += unit(c);
        }
        close_all(&open, html);
    }

    /// The marks on the unit at `at`, links outermost.
    fn looks_at(&self, at: u32) -> Vec<&Look> {
        let mut looks: Vec<&Look> = Vec::new();
        for mark in self.marks.iter().filter(|mark| mark.start <= at && at < mark.end) {
            let again = looks.iter().any(|look| order(look) == order(&mark.look));
            let leads = !matches!(&mark.look, Look::Link { address } if link_address(address).is_none());
            if leads && !again {
                looks.push(&mark.look);
            }
        }
        looks.sort_by_key(|look| order(look));
        looks
    }

    /// `text` with the marks `html`, made of it by [`RichText::html`], gives it. HTML of any other make leaves
    /// it without.
    pub(crate) fn read(text: String, html: &str) -> Self {
        let marks = marks(&text, html).unwrap_or_default();
        Self { text, marks }
    }
}

/// A line of a list: its element, the number it starts at, and how many bytes its marker takes.
struct Item {
    tag: &'static str,
    number: Option<u32>,
    marker: usize,
}

impl Item {
    fn of(line: &str) -> Option<Self> {
        if line.starts_with(BULLET) {
            return Some(Self {
                tag: "ul",
                number: None,
                marker: BULLET.len(),
            });
        }
        let (number, _) = line.split_once(". ")?;
        let is_number = (1..=4).contains(&number.len()) && number.bytes().all(|digit| digit.is_ascii_digit());
        Some(Self {
            tag: "ol",
            number: Some(number.parse().ok().filter(|_| is_number)?),
            marker: number.len() + 2,
        })
    }
}

fn order(look: &Look) -> u8 {
    match look {
        Look::Link { .. } => 0,
        Look::Bold => 1,
        Look::Italic => 2,
    }
}

fn opening(look: &Look) -> String {
    match look {
        Look::Bold => "<b>".to_owned(),
        Look::Italic => "<i>".to_owned(),
        Look::Link { address } => format!("<a href=\"{}\">", escape_html(address)),
    }
}

fn close_all(open: &[&Look], html: &mut String) {
    for look in open.iter().rev() {
        html.push_str(match look {
            Look::Bold => "</b>",
            Look::Italic => "</i>",
            Look::Link { .. } => "</a>",
        });
    }
}

fn unit(c: char) -> u32 {
    if c.len_utf16() == 1 { 1 } else { 2 }
}

fn units(text: &str) -> u32 {
    text.chars().map(unit).sum()
}

/// The marks in `html`, walked beside the lines of `text`; `None` where the two part.
fn marks(text: &str, html: &str) -> Option<Vec<Mark>> {
    let mut lines = text.split('\n');
    let mut marks: Vec<Mark> = Vec::new();
    let mut open: Vec<(u32, Look)> = Vec::new();
    let (mut at, mut line_end) = (0, None);
    let mut rest = html;
    while !rest.is_empty() {
        if let Some(tag) = rest.strip_prefix('<') {
            let (tag, after) = tag.split_once('>')?;
            rest = after;
            match tag {
                "div" | "li" => {
                    let line = lines.next()?;
                    at = line_end.map_or(0, |end: u32| end + 1);
                    line_end = Some(at + units(line));
                    at += units(&line[..Item::of(line).map_or(0, |item| item.marker)]);
                }
                "/div" | "/li" if line_end == Some(at) => {}
                "br" | "ul" | "/ul" | "/ol" => {}
                "b" => open.push((at, Look::Bold)),
                "i" => open.push((at, Look::Italic)),
                "/b" | "/i" | "/a" => {
                    let (start, look) = open.pop()?;
                    // Other marks starting or ending inside it cut it in two.
                    match marks
                        .iter_mut()
                        .find(|mark| mark.end == start && mark.look == look)
                    {
                        Some(before) => before.end = at,
                        None => marks.push(Mark { start, end: at, look }),
                    }
                }
                _ if tag.starts_with("ol start=") => {}
                _ => {
                    let address = tag.strip_prefix("a href=\"")?.strip_suffix('"')?;
                    let address = unescaped(address);
                    open.push((at, Look::Link { address }));
                }
            }
        } else if rest.starts_with('&') {
            rest = &rest[rest.find(';')? + 1..];
            at += 1;
        } else {
            let c = rest.chars().next()?;
            rest = &rest[c.len_utf8()..];
            at += unit(c);
        }
    }
    marks.sort_by_key(|mark| (mark.start, order(&mark.look)));
    (lines.next().is_none() && open.is_empty()).then_some(marks)
}

fn unescaped(address: &str) -> String {
    address
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(text: &str) -> RichText {
        RichText {
            text: text.to_owned(),
            marks: Vec::new(),
        }
    }

    fn mark(start: u32, end: u32, look: Look) -> Mark {
        Mark { start, end, look }
    }

    fn link(address: &str) -> Look {
        Look::Link {
            address: address.to_owned(),
        }
    }

    #[test]
    fn what_was_formatted_goes_out_as_html_and_reads_back_the_same() {
        for (text, marks, html) in [
            ("", vec![], ""),
            (
                "Hi Nora,\n\nSee you",
                vec![],
                "<div>Hi Nora,</div><div><br></div><div>See you</div>",
            ),
            // In the middle of a word and against punctuation, where Markdown's asterisks stay asterisks.
            (
                "on Thursday:x",
                vec![mark(3, 12, Look::Bold)],
                "<div>on <b>Thursday:</b>x</div>",
            ),
            (
                "2 * 3 * 4 < 25 & \"so\"",
                vec![],
                "<div>2 * 3 * 4 &lt; 25 &amp; &quot;so&quot;</div>",
            ),
            (
                "abcd",
                vec![mark(0, 3, Look::Bold), mark(1, 4, Look::Italic)],
                "<div><b>a</b><b><i>bc</i></b><i>d</i></div>",
            ),
            (
                "To buy\n• milk\n• 🥐 and tea\n1. one\n2. two\nEnd",
                vec![mark(7 + 9, 7 + 9 + 2, Look::Bold)],
                "<div>To buy</div><ul><li>milk</li><li><b>🥐</b> and tea</li></ul><ol start=\"1\"><li>one</li>\
                 <li>two</li></ol><div>End</div>",
            ),
            (
                "the map",
                vec![mark(4, 7, link("https://example.org/?a=1&b=\"2\""))],
                "<div>the <a href=\"https://example.org/?a=1&amp;b=&quot;2&quot;\">map</a></div>",
            ),
        ] {
            let rich = RichText {
                text: text.to_owned(),
                marks,
            };
            assert_eq!(rich.html(), html);
            assert_eq!(RichText::read(text.to_owned(), html), rich);
        }
    }

    #[test]
    fn spaces_in_a_row_all_show() {
        let rich = plain("  a   b");
        assert_eq!(rich.html(), "<div>&nbsp; a &nbsp; b</div>");
        assert_eq!(RichText::read(rich.text.clone(), &rich.html()), rich);
    }

    #[test]
    fn marks_past_the_end_or_over_a_list_marker_do_no_harm() {
        let rich = RichText {
            text: "• ab\nc".to_owned(),
            marks: vec![mark(0, 99, Look::Bold)],
        };
        assert_eq!(rich.html(), "<ul><li><b>ab</b></li></ul><div><b>c</b></div>");
    }

    #[test]
    fn html_of_another_make_leaves_the_text_as_it_is() {
        for html in [
            "<p><b>ab</b></p>",
            "<div><b>ab</div>",
            "<div>abc</div>",
            "<div>ab</div><div>c</div>",
            "<div",
        ] {
            assert_eq!(RichText::read("ab".to_owned(), html), plain("ab"));
        }
    }

    #[test]
    fn a_link_leads_to_a_page_or_an_address_only() {
        for (typed, address) in [
            (" example.org/a ", Some("https://example.org/a")),
            ("HTTP://example.org", Some("HTTP://example.org")),
            ("ada@example.org", Some("mailto:ada@example.org")),
            ("javascript:alert(1)", None),
            ("file:///etc/passwd", None),
            ("two words.org", None),
            ("https://", None),
            ("", None),
        ] {
            assert_eq!(link_address(typed).as_deref(), address, "{typed}");
        }
        let scripted = RichText {
            text: "ab".to_owned(),
            marks: vec![mark(0, 2, link("javascript:alert(1)"))],
        };
        assert_eq!(scripted.html(), "<div>ab</div>");
    }
}
