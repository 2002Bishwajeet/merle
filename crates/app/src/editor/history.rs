//! What undo and redo go back to. A step keeps the stretch of the text it changed rather than the whole text again,
//! which a long message would hold once for every word typed.

use std::ops::Range;

use engine::document::{Block, Document, Mark};

/// How many edits undo goes back.
const DEPTH: usize = 100;

/// What an editor holds at one time.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct State {
    pub document: Document,
    pub selection: Range<usize>,
    pub plain: bool,
}

/// A [`State`], told from the text of the one beside it.
#[derive(Debug)]
struct Step {
    /// The bytes of that text that stand in place of `text`.
    changed: Range<usize>,
    text: String,
    blocks: Vec<Block>,
    marks: Vec<Mark>,
    selection: Range<usize>,
    plain: bool,
}

/// How many bytes `a` and `b` start with alike.
fn alike<'a>(a: impl Iterator<Item = &'a u8>, b: impl Iterator<Item = &'a u8>) -> usize {
    a.zip(b).take_while(|(a, b)| a == b).count()
}

impl Step {
    /// `state`, told from `beside`.
    fn new(state: State, beside: &Document) -> Self {
        let (text, beside) = (state.document.as_str(), beside.as_str());
        let start = text.floor_char_boundary(alike(text.as_bytes().iter(), beside.as_bytes().iter()));
        let (rest, rest_beside) = (&text[start..], &beside[start..]);
        let same = alike(rest.as_bytes().iter().rev(), rest_beside.as_bytes().iter().rev());
        let end = rest.ceil_char_boundary(rest.len() - same);
        Self {
            changed: start..beside.len() - (rest.len() - end),
            text: rest[..end].to_owned(),
            blocks: state.document.blocks().to_vec(),
            marks: state.document.marks().to_vec(),
            selection: state.selection,
            plain: state.plain,
        }
    }

    fn state(self, beside: &Document) -> State {
        let mut text = beside.as_str().to_owned();
        text.replace_range(self.changed, &self.text);
        State {
            document: Document::from_parts(text, self.blocks, self.marks),
            selection: self.selection,
            plain: self.plain,
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct History {
    /// What the last edit started from. It is whole until the next one starts, since what an edit changes grows as it
    /// goes on.
    before: Option<State>,
    undo: Vec<Step>,
    redo: Vec<Step>,
}

impl History {
    /// An edit is made of `now`, which undo goes back to.
    pub fn edit(&mut self, now: State) {
        self.redo.clear();
        if let Some(before) = self.before.take() {
            if self.undo.len() + 1 == DEPTH {
                self.undo.remove(0);
            }
            self.undo.push(Step::new(before, &now.document));
        }
        self.before = Some(now);
    }

    /// The last edit goes on.
    pub fn go_on(&mut self) {
        self.redo.clear();
    }

    /// What `now` was before the last edit.
    pub fn undo(&mut self, now: State) -> Option<State> {
        let kept = self.before.take();
        let before = kept.or_else(|| Some(self.undo.pop()?.state(&now.document)))?;
        self.redo.push(Step::new(now, &before.document));
        Some(before)
    }

    /// What `now` was before the last undo.
    pub fn redo(&mut self, now: State) -> Option<State> {
        let after = self.redo.pop()?.state(&now.document);
        self.undo.push(Step::new(now, &after.document));
        Some(after)
    }
}

#[cfg(test)]
mod tests {
    use engine::document::Style;

    use super::*;

    fn state(document: Document) -> State {
        let end = document.as_str().len();
        State {
            document,
            selection: end..end,
            plain: false,
        }
    }

    /// Goes back from the last of `states` to the first and forth again.
    fn there_and_back(states: &[State]) {
        let mut history = History::default();
        for state in &states[..states.len() - 1] {
            history.edit(state.clone());
        }
        let mut now = states[states.len() - 1].clone();
        for expected in states.iter().rev().skip(1) {
            now = history.undo(now).expect("an edit to take back");
            assert_eq!(now, *expected);
        }
        assert_eq!(history.undo(now.clone()), None);
        for expected in &states[1..] {
            now = history.redo(now).expect("an edit to make again");
            assert_eq!(now, *expected);
        }
        assert_eq!(history.redo(now), None);
    }

    #[test]
    fn undo_and_redo_go_through_every_state() {
        // Beside the change, the bytes of é, è and ê are partly the same.
        let texts = ["", "é", "è", "aè", "aèê", "aê", "aa", "aaa", "a", "b\n«a»", ""];
        there_and_back(&texts.map(|text| state(text.into())));

        let mut bold = Document::from("one\ntwo");
        bold.toggle_style(&(0..3), Style::Bold);
        let mut list = bold.clone();
        list.toggle_block(&(0..7), Block::Bullet);
        let mut shorter = list.clone();
        shorter.replace(1..5, &Document::default());
        there_and_back(&["one\ntwo".into(), bold, list, shorter].map(state));
    }

    #[test]
    fn a_step_keeps_only_what_it_changed_of_a_long_text() {
        let long = "A line of a long message.\n".repeat(1000);
        let mut history = History::default();
        let mut now = state(long.into());
        for word in 0..2 * DEPTH {
            history.edit(now.clone());
            now.document = format!("{} {word}", now.document.as_str()).into();
        }
        let held: usize = history.undo.iter().map(|step| step.text.len()).sum();
        assert_eq!((history.undo.len(), held), (DEPTH - 1, 0));
        let back = std::iter::from_fn(|| {
            now = history.undo(now.clone())?;
            Some(())
        });
        assert_eq!(back.count(), DEPTH);
        assert!(now.document.as_str().ends_with(&format!(" {}", DEPTH - 1)));
    }
}
