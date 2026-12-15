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

/// What `format` does to `selection` in `text`. Bold and italic wrap the selection in marks, or
/// take them off when they are already there. A link wraps it as the link's text and selects the
/// address to type. The lists mark each line the selection touches, or unmark them when every
/// one is already marked.
pub fn apply(text: &str, selection: Range<usize>, format: Format) -> Edit {
    match format {
        Format::Bold => wrap(text, selection, "**"),
        Format::Italic => wrap(text, selection, "_"),
        Format::Link => link(text, selection),
        Format::Bullets => list(text, selection, |_| "- ".to_owned()),
        Format::Numbers => list(text, selection, |index| format!("{}. ", index + 1)),
    }
}

fn wrap(text: &str, selection: Range<usize>, mark: &str) -> Edit {
    let (start, end) = (selection.start, selection.end);
    let before = start
        .checked_sub(mark.len())
        .filter(|&at| text.get(at..start) == Some(mark));
    let after = text.get(end..end + mark.len()).filter(|&after| after == mark);
    if let (Some(open), Some(_)) = (before, after) {
        return Edit {
            range: open..end + mark.len(),
            with: text[start..end].to_owned(),
            selection: open..end - mark.len(),
        };
    }
    Edit {
        range: selection.clone(),
        with: format!("{mark}{}{mark}", &text[start..end]),
        selection: start + mark.len()..end + mark.len(),
    }
}

const ADDRESS: &str = "https://";

fn link(text: &str, selection: Range<usize>) -> Edit {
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
    fn bold_again_takes_the_marks_off() {
        assert_eq!(
            applied("see **you** soon", 6..9, Format::Bold),
            ("see you soon".to_owned(), "you".to_owned())
        );
    }

    #[test]
    fn italic_with_nothing_selected_puts_the_caret_between_its_marks() {
        let edit = apply("Hi ", 3..3, Format::Italic);
        assert_eq!((edit.with.as_str(), edit.selection), ("__", 4..4));
    }

    #[test]
    fn italic_inside_bold_adds_its_own_marks() {
        assert_eq!(
            applied("**you**", 2..5, Format::Italic),
            ("**_you_**".to_owned(), "you".to_owned())
        );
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
