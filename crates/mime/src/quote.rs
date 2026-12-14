//! Where a reply's quoted history starts, so the reader can fold it away. Only history after
//! the reply's own text is folded: a body that is all quote, or a quote with the reply below
//! it, stays as it is.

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

/// The byte offset in a plain-text body where its trailing quote starts: the `>` lines that end
/// it with the "… wrote:" line above them, or an Outlook "Original Message" separator.
pub fn text_quote_start(text: &str) -> Option<usize> {
    let mut lines = Vec::new();
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        lines.push((offset, line.trim()));
        offset += line.len();
    }
    let start = match lines.iter().position(|(_, line)| is_separator(line)) {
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
    has_reply.then(|| lines[start].0)
}

fn is_separator(line: &str) -> bool {
    line.starts_with("--")
        && line.ends_with("--")
        && line
            .trim_matches('-')
            .trim()
            .eq_ignore_ascii_case("original message")
}

/// The byte offset in an HTML body, before sanitising, of the start tag of the element holding
/// its quoted history, when text comes before it.
pub fn html_quote_start(html: &str) -> Option<usize> {
    let start = first_quote_tag(html)?;
    (!html_to_text(&html[..start]).trim().is_empty()).then_some(start)
}

fn first_quote_tag(html: &str) -> Option<usize> {
    let mut at = 0;
    while let Some(found) = html[at..].find('<') {
        let start = at + found;
        let rest = &html[start..];
        if rest.starts_with("<!--") {
            at = start + rest.find("-->").map_or(rest.len(), |end| end + 3);
            continue;
        }
        let end = tag_end(rest)?;
        if is_quote_tag(&rest[1..end]) {
            return Some(start);
        }
        at = start + end + 1;
    }
    None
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

fn is_quote_tag(tag: &str) -> bool {
    let (name, attributes) = tag
        .split_once(|c: char| c.is_ascii_whitespace())
        .unwrap_or((tag, ""));
    let blockquote = name.eq_ignore_ascii_case("blockquote");
    if !blockquote && !name.eq_ignore_ascii_case("div") {
        return false;
    }
    attributes_of(attributes).any(|(name, value)| match name.to_ascii_lowercase().as_str() {
        "class" => value.split_ascii_whitespace().any(|class| {
            QUOTE_CLASSES
                .iter()
                .any(|quote| class.eq_ignore_ascii_case(quote))
        }),
        "id" => QUOTE_IDS.iter().any(|id| value.eq_ignore_ascii_case(id)),
        "type" => blockquote && value.eq_ignore_ascii_case("cite"),
        _ => false,
    })
}

/// The `name=value` pairs of a start tag's attributes; bare names have an empty value.
fn attributes_of(mut rest: &str) -> impl Iterator<Item = (&str, &str)> {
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
        text_quote_start(text).map(|start| &text[..start])
    }

    fn folded_html(html: &str) -> Option<&str> {
        html_quote_start(html).map(|start| &html[..start])
    }

    #[test]
    fn a_trailing_quote_is_folded_with_its_attribution() {
        let text = "Sounds good.\n\nOn Mon, 2 Nov 2026, Bob wrote:\n> Shall we ship?\n>\n> Bob\n";
        assert_eq!(folded_text(text), Some("Sounds good.\n\n"));
    }

    #[test]
    fn a_quote_without_an_attribution_is_folded_from_its_first_line() {
        let text = "Yes.\n\n> Shall we ship?\n";
        assert_eq!(folded_text(text), Some("Yes.\n\n"));
    }

    #[test]
    fn a_reply_written_below_the_quote_is_not_folded() {
        assert_eq!(folded_text("> Shall we ship?\n\nYes, Friday.\n"), None);
    }

    #[test]
    fn a_message_that_is_all_quote_is_not_folded() {
        assert_eq!(folded_text("Bob wrote:\n> Shall we ship?\n"), None);
    }

    #[test]
    fn a_message_without_a_quote_is_not_folded() {
        assert_eq!(folded_text("Hi Alice,\n\nSee you at noon.\n"), None);
    }

    #[test]
    fn an_outlook_original_message_separator_is_folded() {
        let text = "Done.\r\n\r\n-----Original Message-----\r\nFrom: Bob\r\nShall we ship?\r\n";
        assert_eq!(folded_text(text), Some("Done.\r\n\r\n"));
    }

    #[test]
    fn a_gmail_quote_is_folded() {
        let html = "<div dir=\"ltr\">Sounds good.</div><br><div class=\"gmail_quote gmail_quote_container\">\
                    <div class=\"gmail_attr\">On Mon, Bob wrote:</div><blockquote>Ship?</blockquote></div>";
        assert_eq!(folded_html(html), Some("<div dir=\"ltr\">Sounds good.</div><br>"));
    }

    #[test]
    fn an_apple_mail_cite_is_folded() {
        let html = "<p>Yes.</p><blockquote type=cite><p>Ship?</p></blockquote>";
        assert_eq!(folded_html(html), Some("<p>Yes.</p>"));
    }

    #[test]
    fn an_outlook_reply_header_is_folded() {
        let html = "<p>Done.</p><hr><div id='divRplyFwdMsg'><b>From:</b> Bob</div><p>Ship?</p>";
        assert_eq!(folded_html(html), Some("<p>Done.</p><hr>"));
    }

    #[test]
    fn a_marker_inside_an_attribute_value_or_a_comment_is_not_a_quote() {
        let html = "<p title='<div class=gmail_quote>'>Hi</p><!-- <blockquote type=cite> --><p>Bye</p>";
        assert_eq!(folded_html(html), None);
    }

    #[test]
    fn an_html_body_that_is_all_quote_is_not_folded() {
        assert_eq!(folded_html("<div class=\"gmail_quote\">Ship?</div>"), None);
    }

    #[test]
    fn a_plain_blockquote_is_not_a_reply_quote() {
        assert_eq!(
            folded_html("<p>As they say:</p><blockquote>Ship it.</blockquote>"),
            None
        );
    }
}
