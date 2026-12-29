//! Where a reply's quoted history starts, so the reader can fold it away. Only history after
//! the reply's own text is folded: a body that is all quote, or a quote with the reply below
//! it, stays as it is, and so does a forwarded message.

use std::ops::Range;

use crate::html_to_text;

/// Classes and ids mail clients put on the element that holds the quoted message: Gmail,
/// Yahoo, Proton, Thunderbird's attribution line, and Outlook's header block.
const QUOTE_CLASSES: [&str; 5] = [
    "gmail_quote",
    "gmail_quote_container",
    "yahoo_quoted",
    "protonmail_quote",
    "moz-cite-prefix",
];
const QUOTE_IDS: [&str; 2] = ["divRplyFwdMsg", "appendonsend"];

/// The quoted history a body ends with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct History {
    /// The byte offset it starts at.
    pub start: usize,
    /// Whether the body marks what is quoted, so none of the sender's own text is in it. Below an Outlook
    /// header or an "Original Message" separator, answers can stand between the quoted lines.
    pub marked: bool,
}

/// The trailing quote of a plain-text body: the `>` lines that end
/// it with the "… wrote:" line above them, or an Outlook "Original Message" separator.
pub fn text_history(text: &str) -> Option<History> {
    let mut lines = Vec::new();
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        lines.push((offset, line.trim()));
        offset += line.len();
    }
    let separator = lines.iter().position(|(_, line)| is_separator(line));
    let start = match separator {
        Some(separator) => separator,
        None => {
            let mut start = None;
            for (at, (_, line)) in lines.iter().enumerate().rev() {
                if line.starts_with('>') {
                    start = Some(at);
                } else if !line.is_empty() {
                    break;
                }
            }
            let start = start?;
            match lines[..start].iter().rposition(|(_, line)| !line.is_empty()) {
                Some(above) if lines[above].1.ends_with(':') => above,
                _ => start,
            }
        }
    };
    let has_reply = lines[..start].iter().any(|(_, line)| !line.is_empty());
    let forward = is_forward(lines[start..].iter().map(|(_, line)| *line));
    (has_reply && !forward).then(|| History {
        start: lines[start].0,
        marked: separator.is_none(),
    })
}

/// Whether a quote's header block, its first run of non-blank lines, says it is a forwarded
/// message rather than quoted history: a "Forwarded message" banner or a "Subject: Fw:" line.
fn is_forward<'a>(lines: impl Iterator<Item = &'a str>) -> bool {
    lines
        .map(|line| line.trim_start_matches(['>', ' ']).trim())
        .skip_while(|line| line.is_empty())
        .take_while(|line| !line.is_empty())
        .take(8)
        .any(|line| {
            let line = line.to_ascii_lowercase();
            line.contains("forwarded message")
                || line.strip_prefix("subject:").is_some_and(|subject| {
                    let subject = subject.trim_start();
                    subject.starts_with("fw:") || subject.starts_with("fwd:")
                })
        })
}

fn is_separator(line: &str) -> bool {
    line.starts_with("--")
        && line.ends_with("--")
        && line
            .trim_matches('-')
            .trim()
            .eq_ignore_ascii_case("original message")
}

/// The quoted history of an HTML body, before sanitising, from the start tag of the element holding
/// it, when text comes before it and none of the sender's own after it.
pub fn html_history(html: &str) -> Option<History> {
    let (start, quote) = tags(html).find_map(|tag| Some((tag.start, quote_kind(inner(html, &tag))?)))?;
    let has_reply = !html_to_text(&html[..start]).trim().is_empty();
    let folds = has_reply && (quote == Quote::Rest || nothing_below(&html[start..]));
    (folds && !is_forward(html_to_text(&html[start..]).lines())).then_some(History {
        start,
        marked: quote == Quote::Block,
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Quote {
    /// The element holds the quote, or its attribution line.
    Block,
    /// Outlook's reply header: the quoted message is everything from it on.
    Rest,
}

/// Each tag and comment in `html`, as the bytes it spans.
pub(crate) fn tags(html: &str) -> impl Iterator<Item = Range<usize>> + '_ {
    let mut at = 0;
    std::iter::from_fn(move || {
        let start = at + html.get(at..)?.find('<')?;
        let rest = &html[start..];
        let length = if rest.starts_with("<!--") {
            rest.find("-->").map_or(rest.len(), |end| end + 3)
        } else {
            tag_end(rest)? + 1
        };
        at = start + length;
        Some(start..at)
    })
}

/// What is between a tag's angle brackets.
pub(crate) fn inner<'a>(html: &'a str, tag: &Range<usize>) -> &'a str {
    html.get(tag.start + 1..tag.end.saturating_sub(1)).unwrap_or("")
}

/// Whether `html`, from a quote's first element on, has no text outside a blockquote once a
/// blockquote or a marked element has ended, as an inline or bottom-posted reply has.
fn nothing_below(html: &str) -> bool {
    let mut divs = Vec::new();
    let mut blockquotes = 0_usize;
    let mut ended = false;
    let mut text_from = 0;
    for tag in tags(html).chain(std::iter::once(html.len()..html.len())) {
        let text = &html[text_from..tag.start];
        text_from = tag.end;
        if ended && blockquotes == 0 && !is_blank(text) {
            return false;
        }
        let inner = inner(html, &tag);
        let (name, _) = name_and_attributes(inner);
        match name.strip_prefix('/') {
            Some(name) if name.eq_ignore_ascii_case("blockquote") && blockquotes > 0 => {
                blockquotes -= 1;
                ended = true;
            }
            Some(name) if name.eq_ignore_ascii_case("div") => ended |= divs.pop().unwrap_or(false),
            None if name.eq_ignore_ascii_case("blockquote") => blockquotes += 1,
            None if name.eq_ignore_ascii_case("div") => divs.push(quote_kind(inner).is_some()),
            Some(_) | None => {}
        }
    }
    true
}

fn is_blank(text: &str) -> bool {
    text.split("&nbsp;").all(|part| part.trim().is_empty())
}

/// The index of the `>` closing the tag `tag` starts with, skipping quoted attribute values.
fn tag_end(tag: &str) -> Option<usize> {
    let mut quote = None;
    for (at, byte) in tag.bytes().enumerate() {
        match (quote, byte) {
            (None, b'"' | b'\'') => quote = Some(byte),
            (Some(open), _) if open == byte => quote = None,
            (None, b'>') => return Some(at),
            _ => {}
        }
    }
    None
}

pub(crate) fn name_and_attributes(tag: &str) -> (&str, &str) {
    tag.split_once(|c: char| c.is_ascii_whitespace())
        .unwrap_or((tag, ""))
}

fn quote_kind(tag: &str) -> Option<Quote> {
    let (name, attributes) = name_and_attributes(tag);
    let blockquote = name.eq_ignore_ascii_case("blockquote");
    if !blockquote && !name.eq_ignore_ascii_case("div") {
        return None;
    }
    attributes_of(attributes).find_map(|(name, value)| match name.to_ascii_lowercase().as_str() {
        "class" => value
            .split_ascii_whitespace()
            .any(|class| {
                QUOTE_CLASSES
                    .iter()
                    .any(|quote| class.eq_ignore_ascii_case(quote))
            })
            .then_some(Quote::Block),
        "id" => QUOTE_IDS
            .iter()
            .any(|id| value.eq_ignore_ascii_case(id))
            .then_some(Quote::Rest),
        "type" => (blockquote && value.eq_ignore_ascii_case("cite")).then_some(Quote::Block),
        _ => None,
    })
}

/// The `name=value` pairs of a start tag's attributes; bare names have an empty value.
pub(crate) fn attributes_of(mut rest: &str) -> impl Iterator<Item = (&str, &str)> {
    std::iter::from_fn(move || {
        rest = rest.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == '/');
        if rest.is_empty() {
            return None;
        }
        let name_end = rest
            .find(|c: char| c.is_ascii_whitespace() || c == '=' || c == '/')
            .unwrap_or(rest.len());
        let name = &rest[..name_end];
        rest = rest[name_end..].trim_start();
        let Some(after) = rest.strip_prefix('=') else {
            return Some((name, ""));
        };
        let after = after.trim_start();
        let (value, next) = match after.chars().next() {
            Some(quote @ ('"' | '\'')) => {
                let body = &after[1..];
                let end = body.find(quote).unwrap_or(body.len());
                (&body[..end], body.get(end + 1..).unwrap_or(""))
            }
            _ => {
                let end = after
                    .find(|c: char| c.is_ascii_whitespace())
                    .unwrap_or(after.len());
                (&after[..end], &after[end..])
            }
        };
        rest = next;
        Some((name, value))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folded_text(text: &str) -> Option<&str> {
        text_history(text).map(|history| &text[..history.start])
    }

    fn folded_html(html: &str) -> Option<&str> {
        html_history(html).map(|history| &html[..history.start])
    }

    #[test]
    fn the_quote_a_text_reply_ends_with_is_folded_and_nothing_else() {
        for (what, text, shown) in [
            (
                "trailing quote",
                "Sounds good.\n\nOn Mon, 2 Nov 2026, Bob wrote:\n> Shall we ship?\n>\n> Bob\n",
                Some("Sounds good.\n\n"),
            ),
            (
                "quote without an attribution",
                "Yes.\n\n> Shall we ship?\n",
                Some("Yes.\n\n"),
            ),
            (
                "reply written below the quote",
                "> Shall we ship?\n\nYes, Friday.\n",
                None,
            ),
            (
                "message that is all quote",
                "Bob wrote:\n> Shall we ship?\n",
                None,
            ),
            ("message without a quote", "Hi Alice,\n\nSee you at noon.\n", None),
            (
                "outlook original message separator",
                "Done.\r\n\r\n-----Original Message-----\r\nFrom: Bob\r\nShall we ship?\r\n",
                Some("Done.\r\n\r\n"),
            ),
            (
                "outlook plain text forward",
                "FYI\r\n\r\n-----Original Message-----\r\nFrom: Bob\r\nSent: Monday\r\n\
                    Subject: FW: Launch plan\r\n\r\nThe plan.\r\n",
                None,
            ),
            (
                "apple mail plain text forward",
                "FYI\n\nBegin forwarded message:\n\n> From: Bob\n> Subject: Plan\n>\n> The plan.\n",
                None,
            ),
            (
                "reply quoting a forward",
                "Thanks.\n\nOn Mon, Bob wrote:\n> FYI\n>\n> ---------- Forwarded message ---------\n> Plan\n",
                Some("Thanks.\n\n"),
            ),
        ] {
            assert_eq!(folded_text(text), shown, "{what}");
        }
    }

    #[test]
    fn the_quote_an_html_reply_ends_with_is_folded_and_nothing_else() {
        for (what, html, shown) in [
            (
                "gmail forward",
                "<div dir=ltr>FYI<br><div class=gmail_quote><div class=gmail_attr>\
                    ---------- Forwarded message ---------<br>From: Bob<br>Subject: Plan</div>\
                    <br><div>The plan.</div></div></div>",
                None,
            ),
            (
                "outlook forward",
                "<p>FYI</p><hr><div id=divRplyFwdMsg><b>From:</b> Bob<br><b>Sent:</b> Monday<br>\
                    <b>Subject:</b> FW: Launch plan</div><p>The plan.</p>",
                None,
            ),
            (
                "gmail quote",
                "<div dir=\"ltr\">Sounds good.</div><br><div class=\"gmail_quote gmail_quote_container\">\
                    <div class=\"gmail_attr\">On Mon, Bob wrote:</div><blockquote>Ship?</blockquote></div>",
                Some("<div dir=\"ltr\">Sounds good.</div><br>"),
            ),
            (
                "apple mail cite",
                "<p>Yes.</p><blockquote type=cite><p>Ship?</p></blockquote>",
                Some("<p>Yes.</p>"),
            ),
            (
                "outlook reply header",
                "<p>Done.</p><hr><div id='divRplyFwdMsg'><b>From:</b> Bob</div><p>Ship?</p>",
                Some("<p>Done.</p><hr>"),
            ),
            (
                "marker inside an attribute value or a comment",
                "<p title='<div class=gmail_quote>'>Hi</p><!-- <blockquote type=cite> --><p>Bye</p>",
                None,
            ),
            (
                "html body that is all quote",
                "<div class=\"gmail_quote\">Ship?</div>",
                None,
            ),
            (
                "html reply written between and below quotes",
                "<p>Hi,</p><div class=moz-cite-prefix>Bob wrote:</div>\
                    <blockquote type=cite>Q1</blockquote><p>Answer 1</p>\
                    <blockquote type=cite>Q2</blockquote><p>Answer 2</p>",
                None,
            ),
            (
                "gmail reply written inside the quote",
                "<div>Hi,</div><div class=gmail_quote><div class=gmail_attr>Bob wrote:</div>\
                    <blockquote class=gmail_quote>Q1</blockquote><div>Answer 1</div>\
                    <blockquote class=gmail_quote>Q2</blockquote></div>",
                None,
            ),
            (
                "nested quote with only blank lines below",
                "<p>Yes.</p><div class=\"moz-cite-prefix\">On Mon, Bob wrote:<br></div>\
                    <blockquote type=\"cite\"><div class=moz-cite-prefix>Ann wrote:</div>\
                    <blockquote type=cite>Lunch?</blockquote>Ship?</blockquote>\n<br>&nbsp;\n</body>",
                Some("<p>Yes.</p>"),
            ),
            (
                "plain blockquote",
                "<p>As they say:</p><blockquote>Ship it.</blockquote>",
                None,
            ),
        ] {
            assert_eq!(folded_html(html), shown, "{what}");
        }
    }

    #[test]
    fn history_under_an_outlook_header_or_separator_is_not_marked_as_quoted() {
        for (body, marked) in [
            ("Yes.\n\nBob wrote:\n> Ship?\n", true),
            (
                "See below.\n\n-----Original Message-----\nShip?\nFriday.\n",
                false,
            ),
        ] {
            assert_eq!(text_history(body).unwrap().marked, marked, "{body}");
        }
        for (body, marked) in [
            ("<p>Yes.</p><blockquote type=cite>Ship?</blockquote>", true),
            (
                "<p>See below.</p><div id=divRplyFwdMsg>From: Bob</div><p>Ship?</p><p>Friday.</p>",
                false,
            ),
            (
                "<p>See below.</p><div id=appendonsend></div><p>Ship?</p><p>Friday.</p>",
                false,
            ),
        ] {
            assert_eq!(html_history(body).unwrap().marked, marked, "{body}");
        }
    }
}
