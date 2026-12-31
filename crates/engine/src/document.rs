//! What is written in a draft: its text, what each line of it is, and which of it is bold, italic, a link or an
//! image.
// The blocks and marks follow Aviary's block model (`src/blocks/model.rs`, Apache-2.0), kept as ranges of one text
// instead of a text per block. See THIRD_PARTY_NOTICES.md.

use std::ops::Range;

/// A line break within a line, which stays in the same list item. One byte, as `\n` is.
pub const LINE_BREAK: char = '\u{b}';

/// Stands in the text for an image.
pub const IMAGE: char = '\u{fffc}';

/// What a line is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Block {
    #[default]
    Paragraph,
    /// An item of a bulleted list.
    Bullet,
    /// An item of a numbered list, numbered from one where the list starts.
    Number,
    Quote,
}

/// What a part of the text is.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Style {
    Bold,
    Italic,
    /// A link to this address.
    Link(String),
    /// The image of the draft with this Content-ID, over one [`IMAGE`].
    Image {
        content_id: String,
        name: String,
    },
}

/// The bytes of the text a [`Style`] covers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mark {
    pub start: usize,
    pub end: usize,
    pub style: Style,
}

/// A line of a [`Document`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    /// Its bytes, without the line break after it.
    pub range: Range<usize>,
    pub block: Block,
    /// Its number, when it is a [`Block::Number`]: bullets among the numbered items don't start a new list.
    pub number: usize,
}

/// A text with its formatting. Offsets into it are bytes and lie between characters.
///
/// Lines at the end that are paragraphs have no entry in `blocks`, marks of the same style never touch, and links
/// don't overlap, so two documents that read the same are equal.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Document {
    text: String,
    blocks: Vec<Block>,
    marks: Vec<Mark>,
}

impl From<String> for Document {
    fn from(text: String) -> Self {
        Document {
            text,
            ..Document::default()
        }
    }
}

impl From<&str> for Document {
    fn from(text: &str) -> Self {
        text.to_owned().into()
    }
}

impl Document {
    /// `text` with `blocks`, one per line, and `marks`. What doesn't fit the text is left out.
    pub fn from_parts(text: String, blocks: Vec<Block>, marks: Vec<Mark>) -> Self {
        let mut document = Document { text, blocks, marks };
        document.settle();
        document
    }

    /// `text`, all of it in `styles`.
    pub fn styled(text: &str, styles: &[Style]) -> Self {
        let marks = styles.iter().map(|style| Mark {
            start: 0,
            end: text.len(),
            style: style.clone(),
        });
        Document::from_parts(text.to_owned(), Vec::new(), marks.collect())
    }

    /// An image of the draft, on a line of its own.
    pub fn image(content_id: &str, name: &str) -> Self {
        let style = Style::Image {
            content_id: content_id.to_owned(),
            name: name.to_owned(),
        };
        Document::styled(&IMAGE.to_string(), &[style])
    }

    /// The text without its formatting: a line per block, with an [`IMAGE`] for each image.
    pub fn as_str(&self) -> &str {
        &self.text
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// What each line is, without the paragraphs at the end.
    pub fn blocks(&self) -> &[Block] {
        &self.blocks
    }

    /// Its marks, by where they start.
    pub fn marks(&self) -> &[Mark] {
        &self.marks
    }

    /// Whether any of it is more than plain text.
    pub fn is_formatted(&self) -> bool {
        !(self.blocks.is_empty() && self.marks.is_empty())
    }

    pub fn lines(&self) -> impl Iterator<Item = Line> {
        let (mut start, mut number) = (0, 0);
        self.text.split('\n').enumerate().map(move |(index, line)| {
            let range = start..start + line.len();
            start = range.end + 1;
            let block = self.block(index);
            match block {
                Block::Number => number += 1,
                Block::Bullet => {}
                Block::Paragraph | Block::Quote => number = 0,
            }
            Line { range, block, number }
        })
    }

    /// What line `index` is.
    fn block(&self, index: usize) -> Block {
        self.blocks.get(index).copied().unwrap_or_default()
    }

    /// The number of the line `offset` is on, from zero.
    fn line_at(&self, offset: usize) -> usize {
        self.text[..offset].matches('\n').count()
    }

    /// The bytes of the line `offset` is on.
    pub fn line_around(&self, offset: usize) -> Range<usize> {
        let start = self.text[..offset].rfind('\n').map_or(0, |at| at + 1);
        let end = self.text[offset..]
            .find('\n')
            .map_or(self.text.len(), |at| offset + at);
        start..end
    }

    /// What the lines `range` touches are, when they all are the same.
    pub fn block_over(&self, range: &Range<usize>) -> Option<Block> {
        let first = self.line_at(range.start);
        let block = self.block(first);
        (first..=self.line_at(range.end))
            .all(|line| self.block(line) == block)
            .then_some(block)
    }

    /// Makes the lines `range` touches `block`.
    pub fn set_block(&mut self, range: &Range<usize>, block: Block) {
        let (first, last) = (self.line_at(range.start), self.line_at(range.end));
        self.blocks
            .resize(self.blocks.len().max(last + 1), Block::Paragraph);
        self.blocks[first..=last].fill(block);
        self.settle();
    }

    /// Makes the lines `range` touches `block`, or paragraphs again when they all are.
    pub fn toggle_block(&mut self, range: &Range<usize>, block: Block) {
        let on = self.block_over(range) != Some(block);
        self.set_block(range, if on { block } else { Block::Paragraph });
    }

    /// Whether `style` covers all of `range`, whatever its line breaks are.
    pub fn has_style(&self, range: &Range<usize>, style: &Style) -> bool {
        let mut at = range.start;
        let mut covered = false;
        loop {
            let text = &self.text[at..range.end];
            at += text.len() - text.trim_start_matches('\n').len();
            if at >= range.end {
                return covered;
            }
            let covers = |mark: &&Mark| mark.style == *style && mark.start <= at && at < mark.end;
            match self.marks.iter().find(covers) {
                Some(mark) => (at, covered) = (mark.end.min(range.end), true),
                None => return false,
            }
        }
    }

    /// Makes all of `range` `style`, or none of it when all of it is.
    pub fn toggle_style(&mut self, range: &Range<usize>, style: Style) {
        if self.has_style(range, &style) {
            self.unmark(range, |other| *other == style);
        } else {
            self.marks.push(Mark {
                start: range.start,
                end: range.end,
                style,
            });
        }
        self.settle();
    }

    /// Makes `range` a link to `address`, or no link without one.
    pub fn set_link(&mut self, range: &Range<usize>, address: Option<String>) {
        self.unmark(range, |style| matches!(style, Style::Link(_)));
        self.marks.extend(address.map(|address| Mark {
            start: range.start,
            end: range.end,
            style: Style::Link(address),
        }));
        self.settle();
    }

    /// The link that `offset` is in or at an end of, and its address.
    pub fn link_at(&self, offset: usize) -> Option<(Range<usize>, &str)> {
        self.marks.iter().find_map(|mark| match &mark.style {
            Style::Link(address) if (mark.start..=mark.end).contains(&offset) => {
                Some((mark.start..mark.end, address.as_str()))
            }
            _ => None,
        })
    }

    /// What is typed at `offset` is: as the character before it, or the one after it at the start of a line, but in a
    /// link only within it.
    pub fn styles_at(&self, offset: usize) -> Vec<Style> {
        let starts_line = self.line_around(offset).start == offset;
        let covers = |mark: &&Mark| match mark.style {
            Style::Bold | Style::Italic if starts_line => mark.start <= offset && offset < mark.end,
            Style::Bold | Style::Italic => mark.start < offset && offset <= mark.end,
            Style::Link(_) => mark.start < offset && offset < mark.end,
            Style::Image { .. } => false,
        };
        let marks = self.marks.iter().filter(covers);
        marks.map(|mark| mark.style.clone()).collect()
    }

    /// The Content-IDs of the images it shows.
    pub fn images(&self) -> impl Iterator<Item = &str> {
        self.marks.iter().filter_map(|mark| match &mark.style {
            Style::Image { content_id, .. } => Some(content_id.as_str()),
            _ => None,
        })
    }

    /// Leaves out the images `keep` refuses by their Content-ID.
    pub fn retain_images(&mut self, keep: impl Fn(&str) -> bool) {
        let is_gone = |mark: &Mark| match &mark.style {
            Style::Image { content_id, .. } => !keep(content_id),
            _ => false,
        };
        let gone = self.marks.iter().filter(|mark| is_gone(mark));
        let mut gone: Vec<usize> = gone.map(|mark| mark.start).collect();
        gone.dedup();
        // In one pass: a page can hold any number of them.
        let width = IMAGE.len_utf8();
        let left = |offset: usize| offset - width * gone.partition_point(|&image| image < offset);
        for mark in &mut self.marks {
            (mark.start, mark.end) = (left(mark.start), left(mark.end));
        }
        let mut text = String::with_capacity(left(self.text.len()));
        let mut at = 0;
        for &image in &gone {
            text.push_str(&self.text[at..image]);
            at = image + width;
        }
        text.push_str(&self.text[at..]);
        self.text = text;
        self.settle();
    }

    /// The part of it in `range`. One of a single line is no list item or quote.
    pub fn slice(&self, range: Range<usize>) -> Document {
        let (first, last) = (self.line_at(range.start), self.line_at(range.end));
        let blocks = match first == last {
            true => Vec::new(),
            false => (first..=last).map(|line| self.block(line)).collect(),
        };
        let marks = self.marks.iter().filter_map(|mark| {
            let (start, end) = (mark.start.max(range.start), mark.end.min(range.end));
            (start < end).then(|| Mark {
                start: start - range.start,
                end: end - range.start,
                style: mark.style.clone(),
            })
        });
        Document::from_parts(self.text[range.clone()].to_owned(), blocks, marks.collect())
    }

    /// Puts `with` in place of `range`. It keeps its own marks and takes none of those around it. Its lines are what
    /// the line it goes into is, unless some are list items or quotes themselves.
    pub fn replace(&mut self, range: Range<usize>, with: &Document) {
        let (first, last) = (self.line_at(range.start), self.line_at(range.end));
        let starts_line = self.line_around(range.start).start == range.start;
        let host = self.block(if starts_line && with.is_empty() {
            last
        } else {
            first
        });
        let blocks: Vec<Block> = with
            .lines()
            .enumerate()
            .map(
                |(index, line)| match with.blocks.is_empty() || (index == 0 && !starts_line) {
                    true => host,
                    false => line.block,
                },
            )
            .collect();
        self.blocks
            .resize(self.blocks.len().max(last + 1), Block::Paragraph);
        self.blocks.splice(first..=last, blocks);

        self.unmark(&range, |_| true);
        // What is left of the marks lies wholly before the new text or after it.
        for mark in self.marks.iter_mut().filter(|mark| mark.end > range.start) {
            mark.start = mark.start - range.len() + with.text.len();
            mark.end = mark.end - range.len() + with.text.len();
        }
        self.marks.extend(with.marks.iter().map(|mark| Mark {
            start: mark.start + range.start,
            end: mark.end + range.start,
            style: mark.style.clone(),
        }));
        self.text.replace_range(range, &with.text);
        self.settle();
    }

    /// Enter pressed over `range`, and where the caret goes: a new line that is what this one is, or out of the list
    /// or quote from an empty line of it.
    pub fn enter(&mut self, range: Range<usize>) -> usize {
        let line = self.line_around(range.start);
        if line.is_empty() && range.is_empty() && self.block_over(&range) != Some(Block::Paragraph) {
            self.set_block(&range, Block::Paragraph);
            return range.start;
        }
        let caret = range.start + 1;
        self.replace(range, &Document::from("\n"));
        caret
    }

    /// Takes the styles `which` picks off `range`, which splits the marks that reach out of it.
    fn unmark(&mut self, range: &Range<usize>, which: impl Fn(&Style) -> bool) {
        let (cut, mut marks): (Vec<Mark>, Vec<Mark>) =
            self.marks.drain(..).partition(|mark| which(&mark.style));
        for mark in cut {
            let before = Mark {
                end: mark.end.min(range.start),
                ..mark.clone()
            };
            let after = Mark {
                start: mark.start.max(range.end),
                ..mark
            };
            marks.extend([before, after].into_iter().filter(|mark| mark.start < mark.end));
        }
        self.marks = marks;
    }

    /// Restores what the type promises of its blocks and marks.
    fn settle(&mut self) {
        self.blocks.truncate(self.text.matches('\n').count() + 1);
        while self.blocks.last() == Some(&Block::Paragraph) {
            self.blocks.pop();
        }
        let text = &self.text;
        self.marks.retain(|mark| {
            mark.start < mark.end
                && text.get(mark.start..mark.end).is_some_and(|marked| {
                    !matches!(mark.style, Style::Image { .. }) || marked.chars().eq([IMAGE])
                })
        });
        self.marks
            .sort_by(|a, b| (&a.style, a.start).cmp(&(&b.style, b.start)));
        self.marks.dedup_by(|next, mark| {
            let joins = mark.style == next.style
                && next.start <= mark.end
                && !matches!(mark.style, Style::Image { .. });
            if joins {
                mark.end = mark.end.max(next.end);
            }
            joins
        });
        self.marks
            .sort_by(|a, b| (a.start, &a.style).cmp(&(b.start, &b.style)));
        let mut linked = 0;
        self.marks.retain_mut(|mark| {
            if matches!(mark.style, Style::Link(_)) {
                mark.start = mark.start.max(linked);
                linked = linked.max(mark.end);
            }
            mark.start < mark.end
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mark(range: Range<usize>, style: Style) -> Mark {
        Mark {
            start: range.start,
            end: range.end,
            style,
        }
    }

    fn list(text: &str, block: Block) -> Document {
        let lines = text.split('\n').count();
        Document::from_parts(text.into(), vec![block; lines], Vec::new())
    }

    #[test]
    fn bold_goes_on_a_word_and_comes_off_a_part_of_it() {
        let mut document = Document::from("say hello now");
        document.toggle_style(&(4..9), Style::Bold);
        assert_eq!(document.marks(), [mark(4..9, Style::Bold)]);
        assert!(document.has_style(&(5..8), &Style::Bold));
        assert!(!document.has_style(&(3..8), &Style::Bold));

        document.toggle_style(&(5..8), Style::Bold);
        assert_eq!(
            document.marks(),
            [mark(4..5, Style::Bold), mark(8..9, Style::Bold)]
        );
        document.toggle_style(&(3..9), Style::Bold);
        assert_eq!(document.marks(), [mark(3..9, Style::Bold)]);
        assert_eq!(document.as_str(), "say hello now");
    }

    #[test]
    fn lines_made_bold_apart_are_bold_together() {
        let mut document = Document::from("one\n\ntwo");
        document.toggle_style(&(0..3), Style::Bold);
        document.toggle_style(&(5..8), Style::Bold);
        assert!(document.has_style(&(0..8), &Style::Bold));
        assert!(!document.has_style(&(3..5), &Style::Italic));
        document.toggle_style(&(0..8), Style::Bold);
        assert_eq!(document, Document::from("one\n\ntwo"));
    }

    #[test]
    fn what_is_typed_takes_the_styles_before_it_and_a_link_only_inside() {
        let link = Style::Link("https://example.org".into());
        let document = Document::from_parts(
            "bold link".into(),
            Vec::new(),
            vec![mark(0..4, Style::Bold), mark(5..9, link.clone())],
        );
        let at = |offset| document.styles_at(offset);
        assert_eq!(at(0), [Style::Bold]);
        assert_eq!(at(4), [Style::Bold]);
        assert_eq!(at(5), []);
        assert_eq!(at(7), [link]);
        assert_eq!(at(9), []);
        assert_eq!(document.link_at(9), Some((5..9, "https://example.org")));
        assert_eq!(document.link_at(4), None);
    }

    #[test]
    fn text_put_in_a_mark_splits_it_unless_it_has_the_same_style() {
        let bold = Document::styled("bold", &[Style::Bold]);
        let mut document = bold.clone();
        document.replace(2..2, &"--".into());
        assert_eq!(
            document.marks(),
            [mark(0..2, Style::Bold), mark(4..6, Style::Bold)]
        );
        let mut document = bold.clone();
        document.replace(2..3, &bold);
        assert_eq!(document, Document::styled("boboldd", &[Style::Bold]));
        let mut document = bold;
        document.replace(4..4, &" and".into());
        assert_eq!(document.marks(), [mark(0..4, Style::Bold)]);
        document.replace(0..0, &"é".into());
        assert_eq!(document.marks(), [mark(2..6, Style::Bold)]);
    }

    #[test]
    fn enter_continues_a_list_and_leaves_it_from_an_empty_item() {
        for block in [Block::Bullet, Block::Number, Block::Quote] {
            let mut document = list("one", block);
            assert_eq!(document.enter(3..3), 4);
            assert_eq!(document, list("one\n", block));
            assert_eq!(document.enter(4..4), 4);
            assert_eq!(document.as_str(), "one\n");
            assert_eq!(document.blocks(), [block]);
            assert_eq!(document.enter(4..4), 5);
            assert_eq!(document.blocks(), [block]);
        }
    }

    #[test]
    fn deleting_a_line_break_joins_two_lines() {
        let mut document = Document::from_parts(
            "text\nitem\n\nafter".into(),
            vec![Block::Paragraph, Block::Bullet],
            Vec::new(),
        );
        document.replace(9..10, &Document::default());
        assert_eq!(document.blocks(), [Block::Paragraph, Block::Bullet]);
        document.replace(4..5, &Document::default());
        assert_eq!(document, Document::from("textitem\nafter"));

        // An empty line above a list goes, and the list stays.
        let mut document =
            Document::from_parts("\nitem".into(), vec![Block::Paragraph, Block::Bullet], Vec::new());
        document.replace(0..1, &Document::default());
        assert_eq!(document, list("item", Block::Bullet));
    }

    #[test]
    fn a_part_put_back_elsewhere_keeps_its_lists_and_marks() {
        let mut document = list("one\ntwo", Block::Bullet);
        document.toggle_style(&(4..7), Style::Bold);
        let copied = document.slice(0..7);
        assert_eq!(copied, document);
        assert_eq!(document.slice(5..7), Document::styled("wo", &[Style::Bold]));

        let mut text = Document::from("to do:\n");
        text.replace(7..7, &copied);
        assert_eq!(text.as_str(), "to do:\none\ntwo");
        assert_eq!(text.blocks(), [Block::Paragraph, Block::Bullet, Block::Bullet]);
        assert_eq!(text.marks(), [mark(11..14, Style::Bold)]);

        // Plain lines pasted into an item are items.
        document.replace(3..3, &"\nmore".into());
        assert_eq!(document.blocks(), [Block::Bullet; 3]);
    }

    #[test]
    fn a_list_button_makes_items_of_the_lines_it_touches_and_text_again() {
        let mut document = Document::from("a\nb\nc");
        document.toggle_block(&(0..3), Block::Bullet);
        assert_eq!(document.blocks(), [Block::Bullet, Block::Bullet]);
        assert_eq!(document.block_over(&(0..3)), Some(Block::Bullet));
        assert_eq!(document.block_over(&(0..5)), None);
        document.toggle_block(&(0..5), Block::Number);
        assert_eq!(document.blocks(), [Block::Number; 3]);
        document.toggle_block(&(0..5), Block::Number);
        assert_eq!(document, Document::from("a\nb\nc"));
    }

    #[test]
    fn a_link_replaces_the_link_under_it() {
        let link = |address: &str| Style::Link(address.into());
        let mut document = Document::from("one two three");
        document.set_link(&(0..13), Some("https://a.example".into()));
        document.set_link(&(4..7), Some("https://b.example".into()));
        assert_eq!(
            document.marks(),
            [
                mark(0..4, link("https://a.example")),
                mark(4..7, link("https://b.example")),
                mark(7..13, link("https://a.example")),
            ]
        );
        document.set_link(&(0..13), None);
        assert!(!document.is_formatted());
    }

    #[test]
    fn an_image_is_one_character_that_goes_with_its_mark() {
        let mut document = Document::from("see \nend");
        document.replace(4..4, &Document::image("map@x", "map.png"));
        assert_eq!(document.as_str(), "see \u{fffc}\nend");
        assert_eq!(document.images().collect::<Vec<_>>(), ["map@x"]);
        document.retain_images(|id| id != "map@x");
        assert_eq!(document, Document::from("see \nend"));

        // What is around those left out keeps its formatting.
        let mut document = Document::styled("a\u{fffc}\n\u{fffc}b\u{fffc}", &[Style::Bold]);
        for (at, id) in [(1, "x"), (5, "map@x"), (9, "x")] {
            document.replace(at..at + 3, &Document::image(id, ""));
        }
        document.set_block(&(5..5), Block::Bullet);
        document.set_link(&(8..12), Some("https://example.org".into()));
        document.retain_images(|id| id == "map@x");
        assert_eq!(document.as_str(), "a\n\u{fffc}b");
        assert_eq!(document.blocks(), [Block::Paragraph, Block::Bullet]);
        let image = Document::image("map@x", "").marks()[0].style.clone();
        assert_eq!(
            document.marks(),
            [
                mark(0..2, Style::Bold),
                mark(2..5, image),
                mark(5..6, Style::Bold),
                mark(5..6, Style::Link("https://example.org".into())),
            ]
        );

        // Two of the same beside each other stay two.
        let image = Document::image("map@x", "map.png");
        let mut twice = image.clone();
        twice.replace(3..3, &image);
        assert_eq!(twice.images().count(), 2);
    }

    #[test]
    fn parts_that_do_not_fit_the_text_are_left_out() {
        let image = Style::Image {
            content_id: "x".into(),
            name: String::new(),
        };
        let document = Document::from_parts(
            "né".into(),
            vec![Block::Paragraph, Block::Bullet],
            vec![
                mark(0..2, Style::Bold),
                mark(1..9, Style::Bold),
                mark(1..1, Style::Italic),
                mark(0..1, image),
            ],
        );
        assert_eq!(document, Document::from("né"));
    }

    #[test]
    fn lines_say_where_they_are_and_numbered_items_count_on_past_bullets() {
        let blocks = vec![
            Block::Number,
            Block::Bullet,
            Block::Number,
            Block::Quote,
            Block::Number,
        ];
        let document = Document::from_parts("a\n\nbc\nd\ne".into(), blocks, Vec::new());
        let lines: Vec<_> = document
            .lines()
            .map(|line| (line.range, line.block, line.number))
            .collect();
        assert_eq!(
            lines,
            [
                (0..1, Block::Number, 1),
                (2..2, Block::Bullet, 1),
                (3..5, Block::Number, 2),
                (6..7, Block::Quote, 0),
                (8..9, Block::Number, 1),
            ]
        );
        assert_eq!(document.line_around(2), 2..2);
        assert_eq!(document.line_around(4), 3..5);
    }
}
