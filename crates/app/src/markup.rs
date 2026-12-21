//! The formatting a rich draft's toolbar and shortcuts apply (#56), as Markdown marks around the
//! selection or before its lines, which sending turns into HTML.

use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Bold,
    Italic,
    Link,
    Bullets,
    Numbers,
}

/// A change to a draft's text: `range` becomes `with`, then `selection` is selected. Ranges are
/// byte offsets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edit {
    pub range: Range<usize>,
    pub with: String,
    pub selection: Range<usize>,
}

const BOLD: &str = "**";
const ITALIC: &str = "*";

/// What `format` does to `selection` in `text`. Bold and italic wrap the selection, without the
/// spaces at its ends, in marks, or take them off when they are already there. A link wraps it
/// as the link's text and selects the address to type. The lists mark each line the selection
/// touches, or unmark them when every one is already marked.
pub fn apply(text: &str, selection: Range<usize>, format: Format) -> Edit {
    match format {
        Format::Bold => wrap(text, selection, BOLD),
        Format::Italic => wrap(text, selection, ITALIC),
        Format::Link => link(text, selection),
        Format::Bullets => list(text, selection, |_| "- ".to_owned()),
        Format::Numbers => list(text, selection, |index| format!("{}. ", index + 1)),
    }
}

fn wrap(text: &str, selection: Range<usize>, mark: &str) -> Edit {
    let selected = &text[selection.clone()];
    let start = selection.start + selected.len() - selected.trim_start().len();
    let end = (selection.start + selected.trim_end().len()).max(start);
    if text[start..end].contains('\n') {
        return wrap_lines(text, start..end, mark);
    }
    let start = past_marker(text, start);
    let end = end.max(start);
    let marks = mark.len();
    let (before, after) = (stars(text[..start].chars().rev()), stars(text[end..].chars()));
    if marked(mark, before, after) {
        return Edit {
            range: start - marks..end + marks,
            with: text[start..end].to_owned(),
            selection: start - marks..end - marks,
        };
    }
    Edit {
        range: start..end,
        with: format!("{mark}{}{mark}", &text[start..end]),
        selection: start + marks..end + marks,
    }
}

/// Wraps each line of `range` apart, after its list marker, since emphasis can't span a blank
/// line or list items; or unwraps them all when every one is wrapped already.
fn wrap_lines(text: &str, range: Range<usize>, mark: &str) -> Edit {
    let lines: Vec<(&str, &str, &str)> = text[range.clone()].split('\n').map(line_parts).collect();
    let unmark = lines
        .iter()
        .all(|(_, words, _)| words.is_empty() || inside(words, mark).is_some());
    let with = lines
        .iter()
        .map(|&(lead, words, trail)| match (words.is_empty(), unmark) {
            (true, _) => format!("{lead}{trail}"),
            (false, true) => format!("{lead}{}{trail}", inside(words, mark).unwrap_or(words)),
            (false, false) => format!("{lead}{mark}{words}{mark}{trail}"),
        })
        .collect::<Vec<_>>()
        .join("\n");
    let selection = range.start..range.start + with.len();
    Edit {
        range,
        with,
        selection,
    }
}

/// `at`, or the end of its line's list marker when `at` is before it: marks put before the
/// marker would make the item a paragraph.
fn past_marker(text: &str, at: usize) -> usize {
    let line_start = text[..at].rfind('\n').map_or(0, |newline| newline + 1);
    let line_end = text[at..].find('\n').map_or(text.len(), |newline| at + newline);
    let (lead, _, _) = line_parts(&text[line_start..line_end]);
    at.max(line_start + lead.len())
}

/// `line` split into its indent and list marker, its words, and the spaces after them.
fn line_parts(line: &str) -> (&str, &str, &str) {
    let indent = line.len() - line.trim_start().len();
    let lead = indent + list_marker(&line[indent..]).map_or(0, str::len);
    let words = line[lead..].trim_end();
    (&line[..lead], words, &line[lead + words.len()..])
}

/// What `words` wrap in `mark`, if they are wrapped in it.
fn inside<'a>(words: &'a str, mark: &str) -> Option<&'a str> {
    let marks = mark.len();
    let (before, after) = (stars(words.chars()), stars(words.chars().rev()));
    (before < words.len() && marked(mark, before, after)).then(|| &words[marks..words.len() - marks])
}

/// Whether runs of `before` and `after` asterisks around some words make them bold (`**`, two
/// of each run) or italic (`*`, one): `***` is both.
fn marked(mark: &str, before: usize, after: usize) -> bool {
    if mark == BOLD {
        before >= 2 && after >= 2
    } else {
        before % 2 == 1 && after % 2 == 1
    }
}

fn stars(chars: impl Iterator<Item = char>) -> usize {
    chars.take_while(|&c| c == '*').count()
}

const ADDRESS: &str = "https://";

fn link(text: &str, selection: Range<usize>) -> Edit {
    let start = past_marker(text, selection.start);
    let selection = start..selection.end.max(start);
    let label = &text[selection.clone()];
    let with = format!("[{label}]({ADDRESS})");
    let address = selection.start + label.len() + "[](".len();
    Edit {
        range: selection,
        with,
        selection: address..address + ADDRESS.len(),
    }
}

fn list(text: &str, selection: Range<usize>, marker: impl Fn(usize) -> String) -> Edit {
    let start = text[..selection.start].rfind('\n').map_or(0, |at| at + 1);
    let end = text[selection.end..]
        .find('\n')
        .map_or(text.len(), |at| selection.end + at);
    let lines: Vec<&str> = text[start..end].split('\n').collect();
    let numbered = marker(0) != "- ";
    let unmark = lines
        .iter()
        .all(|line| list_marker(line).is_some_and(|mark| (mark == "- ") != numbered));
    let with = lines
        .iter()
        .enumerate()
        .map(|(index, line)| {
            let bare = list_marker(line).map_or(*line, |mark| &line[mark.len()..]);
            if unmark {
                bare.to_owned()
            } else {
                format!("{}{bare}", marker(index))
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    let selection = start..start + with.len();
    Edit {
        range: start..end,
        with,
        selection,
    }
}

/// The list marker `line` starts with: `- ` or a number, a dot and a space.
fn list_marker(line: &str) -> Option<&str> {
    if line.starts_with("- ") {
        return Some(&line[..2]);
    }
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    (digits > 0 && line[digits..].starts_with(". ")).then(|| &line[..digits + 2])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn applied(text: &str, selection: Range<usize>, format: Format) -> (String, String) {
        let edit = apply(text, selection, format);
        let mut text = text.to_owned();
        text.replace_range(edit.range, &edit.with);
        let selected = text[edit.selection].to_owned();
        (text, selected)
    }

    #[test]
    fn bold_wraps_the_selection_and_keeps_it_selected() {
        assert_eq!(
            applied("see you soon", 4..7, Format::Bold),
            ("see **you** soon".to_owned(), "you".to_owned())
        );
    }

    #[test]
    fn a_whole_list_item_is_formatted_after_its_marker() {
        assert_eq!(
            [
                applied("- milk", 0..6, Format::Bold).0,
                applied("x\n2. eggs", 2..9, Format::Italic).0,
                applied("- milk", 0..6, Format::Link).0,
            ],
            ["- **milk**", "x\n2. *eggs*", "- [milk](https://)"]
        );
    }

    #[test]
    fn bold_again_takes_the_marks_off() {
        assert_eq!(
            applied("see **you** soon", 6..9, Format::Bold),
            ("see you soon".to_owned(), "you".to_owned())
        );
    }

    #[test]
    fn italic_with_nothing_selected_puts_the_caret_between_its_marks() {
        let edit = apply("Hi ", 3..3, Format::Italic);
        assert_eq!((edit.with.as_str(), edit.selection), ("**", 4..4));
    }

    #[test]
    fn italic_inside_bold_adds_its_own_marks_and_takes_only_them_off() {
        assert_eq!(
            applied("**you**", 2..5, Format::Italic),
            ("***you***".to_owned(), "you".to_owned())
        );
        assert_eq!(applied("***you***", 3..6, Format::Italic).0, "**you**");
        assert_eq!(applied("***you***", 3..6, Format::Bold).0, "*you*");
        assert_eq!(applied("**you**", 2..5, Format::Bold).0, "you");
        let html = mail_mime::markdown_to_html("***you***");
        assert!(html.contains("<em>") && html.contains("<strong>"), "{html}");
    }

    #[test]
    fn italic_inside_a_word_is_emphasis() {
        let (text, _) = applied("forward", 3..7, Format::Italic);
        assert_eq!(text, "for*ward*");
        assert!(
            mail_mime::markdown_to_html(&text).contains("for<em>ward</em>"),
            "{text}"
        );
    }

    #[test]
    fn the_spaces_at_the_ends_of_the_selection_stay_outside_the_marks() {
        let (text, selected) = applied("Agenda for today", 0..7, Format::Bold);
        assert_eq!(
            (text.as_str(), selected.as_str()),
            ("**Agenda** for today", "Agenda")
        );
        assert!(mail_mime::markdown_to_html(&text).contains("<strong>Agenda</strong>"));
        assert_eq!(applied(" ", 0..1, Format::Bold).0, " ****");
    }

    #[test]
    fn a_selection_over_lines_marks_each_line_after_its_list_marker() {
        let text = "- milk\n- eggs\n\nThanks";
        let (bold, selected) = applied(text, 0..text.len(), Format::Bold);
        assert_eq!(bold, "- **milk**\n- **eggs**\n\n**Thanks**");
        assert_eq!(selected, bold);
        let html = mail_mime::markdown_to_html(&bold);
        assert!(
            html.contains("<li><strong>milk</strong></li>")
                && html.contains("<li><strong>eggs</strong></li>")
                && html.contains("<strong>Thanks</strong>")
                && !html.contains("**"),
            "{html}"
        );
        assert_eq!(applied(&bold, 0..bold.len(), Format::Bold).0, text);
    }

    #[test]
    fn a_link_selects_the_address_to_type() {
        assert_eq!(
            applied("read the notes", 9..14, Format::Link),
            ("read the [notes](https://)".to_owned(), "https://".to_owned())
        );
    }

    #[test]
    fn a_list_marks_every_line_the_selection_touches() {
        assert_eq!(
            applied("Items:\nmilk\neggs\nbread", 9..14, Format::Bullets),
            (
                "Items:\n- milk\n- eggs\nbread".to_owned(),
                "- milk\n- eggs".to_owned()
            )
        );
    }

    #[test]
    fn numbers_count_up_and_replace_bullets() {
        assert_eq!(
            applied("- milk\n- eggs", 0..0, Format::Numbers).0,
            "1. milk\n- eggs"
        );
        assert_eq!(
            applied("- milk\n- eggs", 0..13, Format::Numbers).0,
            "1. milk\n2. eggs"
        );
    }

    #[test]
    fn a_list_again_unmarks_its_lines() {
        assert_eq!(
            applied("1. milk\n2. eggs", 3..12, Format::Numbers).0,
            "milk\neggs"
        );
        assert_eq!(applied("- milk", 2..2, Format::Bullets).0, "milk");
    }
}
