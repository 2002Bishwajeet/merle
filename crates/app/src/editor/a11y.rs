//! The text as screen readers read it: AccessKit offers a field's text, caret and selection only through text runs.
//! GPUI Kit's own runs (`gpui-base` `a11y_text.rs`) are private to its fields.

use std::ops::Range;

use engine::document::LINE_BREAK;
use gpui_kit::A11ySubtreeBuilder;
use gpui_kit::accesskit::{Node, NodeId, Role, TextDirection, TextPosition, TextSelection};
use unicode_segmentation::UnicodeSegmentation as _;

/// The most characters of a run, whose words are found by a one-byte index.
const RUN_CHARACTERS: usize = 200;

struct Run {
    text: String,
    lengths: Vec<u8>,
    words: Vec<u8>,
    /// Where it starts in the whole text.
    start: usize,
    /// The next run is on the same line.
    goes_on: bool,
}

pub(super) struct TextRuns {
    runs: Vec<Run>,
    anchor: usize,
    focus: usize,
}

impl TextRuns {
    pub fn new(text: &str, selection: &Range<usize>, reversed: bool) -> Self {
        let mut runs = Vec::new();
        let mut start = 0;
        for line in text.split_inclusive('\n') {
            let characters: Vec<&str> = line.graphemes(true).collect();
            let mut after_space = true;
            let count = characters.len().div_ceil(RUN_CHARACTERS);
            for (index, part) in characters.chunks(RUN_CHARACTERS).enumerate() {
                let mut run = Run {
                    text: part.concat().replace(LINE_BREAK, "\n"),
                    lengths: Vec::with_capacity(part.len()),
                    words: Vec::new(),
                    start,
                    goes_on: index + 1 < count,
                };
                for (at, character) in part.iter().enumerate() {
                    run.lengths.push(u8::try_from(character.len()).unwrap_or(u8::MAX));
                    let space = character.chars().all(char::is_whitespace);
                    if after_space && !space {
                        run.words.extend(u8::try_from(at));
                    }
                    after_space = space;
                }
                start += part.len();
                runs.push(run);
            }
        }
        if text.is_empty() || text.ends_with('\n') {
            runs.push(Run {
                text: String::new(),
                lengths: Vec::new(),
                words: Vec::new(),
                start,
                goes_on: false,
            });
        }
        let character = |offset: usize| text[..offset].graphemes(true).count();
        let (start, end) = (character(selection.start), character(selection.end));
        let (anchor, focus) = if reversed { (end, start) } else { (start, end) };
        Self { runs, anchor, focus }
    }

    fn position(&self, ids: &[NodeId], character: usize) -> TextPosition {
        let index = self
            .runs
            .partition_point(|run| run.start <= character)
            .saturating_sub(1);
        TextPosition {
            node: ids[index],
            character_index: character - self.runs[index].start,
        }
    }

    pub fn push(&self, builder: &mut A11ySubtreeBuilder<'_>) {
        let ids: Vec<NodeId> = (0..self.runs.len())
            .map(|index| builder.synthetic_node_id(("text-run", index)))
            .collect();
        let mut continues = false;
        for (index, run) in self.runs.iter().enumerate() {
            let mut node = Node::new(Role::TextRun);
            node.set_text_direction(TextDirection::LeftToRight);
            if run.goes_on {
                node.set_next_on_line(ids[index + 1]);
            }
            if continues {
                node.set_previous_on_line(ids[index - 1]);
            }
            continues = run.goes_on;
            node.set_value(run.text.as_str());
            node.set_character_lengths(run.lengths.as_slice());
            node.set_word_starts(run.words.as_slice());
            builder.push_child(ids[index], node);
        }
        let selection = TextSelection {
            anchor: self.position(&ids, self.anchor),
            focus: self.position(&ids, self.focus),
        };
        builder.parent_node().set_text_selection(selection);
    }
}
