//! A laid-out message on its own thread. Blitz's `HtmlDocument` is not `Send`, so it lives on
//! the thread that built it, and the reader's requests reach it over a channel. Dropping the
//! [`Document`] ends the thread and frees the document. Adapted from Aviary's document actor
//! (Apache-2.0, see `THIRD_PARTY_NOTICES.md`).

use std::ops::Range;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::{self, Sender};

use blitz_dom::node::TextLayout;
use blitz_dom::util::Color;
use blitz_dom::{BaseDocument, Node, NodeId};
use blitz_html::HtmlDocument;
use blitz_traits::net::AbortController;
use mail_mime::SanitizedHtml;
use parley::{Affinity, Cursor};

use crate::{
    Bytes, Content, Error, Page, Paper, RENDER_STACK_BYTES, Rect, Remote, Session, Tile, lay_out, paint_tile,
    panic_message,
};

/// Rows above and below a selection's end points that its highlight may reach: a line or two.
const SELECTION_MARGIN: f32 = 48.;

/// A message laid out and kept for painting its tiles, selecting and finding its text.
pub struct Document {
    commands: Sender<Command>,
}

/// A match [`Document::find`] selected: which of how many, and where.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Found {
    pub index: usize,
    pub total: usize,
    pub rect: Rect,
}

enum Command {
    Paint(u32, Sender<Option<Tile>>),
    Press(f32, f32, Sender<Option<Range<f32>>>),
    Drag(f32, f32, Sender<Option<Range<f32>>>),
    SelectedText(Sender<Option<String>>),
    Find(String, usize, Sender<(Option<Found>, Option<Range<f32>>)>),
}

/// Lays out and keeps `html` `width` logical pixels wide at `scale` physical pixels per logical
/// one, or `None` once `session` is cancelled. `images` are what its `attachment:N` URLs load,
/// by N, `None` for one the message doesn't hold. With [`Remote::Allowed`] it first waits on the
/// network. It is painted on white. Blocking: call it off the UI thread.
pub fn open(
    html: &SanitizedHtml,
    images: &[Option<Bytes>],
    width: f32,
    scale: f32,
    remote: Remote,
    session: &Session,
) -> Result<Option<(Page, Document)>, Error> {
    open_on(html, images, width, scale, remote, Paper::White, session)
}

/// [`open`], painted on `paper`.
pub fn open_on(
    html: &SanitizedHtml,
    images: &[Option<Bytes>],
    width: f32,
    scale: f32,
    remote: Remote,
    paper: Paper,
    session: &Session,
) -> Result<Option<(Page, Document)>, Error> {
    let (opened, laid_out) = mpsc::channel();
    let (commands, received) = mpsc::channel();
    let content = Content {
        html: html.clone(),
        images: images.to_vec(),
        remote,
    };
    let session = session.clone();
    std::thread::Builder::new()
        .name("mail-render".into())
        .stack_size(RENDER_STACK_BYTES)
        .spawn(move || {
            let fetches = AbortController::default();
            let result = catch_unwind(AssertUnwindSafe(|| {
                lay_out(&content, width, scale, paper, &session, &fetches.signal)
            }));
            fetches.abort();
            drop(content);
            let mut live = match result {
                Ok(Some((page, doc, fill))) => {
                    if opened.send(Ok(Some(page.clone()))).is_err() {
                        return;
                    }
                    Live {
                        doc,
                        page,
                        fill,
                        anchor: 0.,
                        selection: None,
                    }
                }
                Ok(None) => {
                    let _ = opened.send(Ok(None));
                    return;
                }
                Err(panic) => {
                    let _ = opened.send(Err(Error(panic_message(panic.as_ref()))));
                    return;
                }
            };
            while let Ok(command) = received.recv() {
                if catch_unwind(AssertUnwindSafe(|| live.run(command))).is_err() {
                    break;
                }
            }
        })
        .map_err(|error| Error(error.to_string()))?;
    let page = laid_out.recv().map_err(|_| stopped())??;
    Ok(page.map(|page| (page, Document { commands })))
}

fn stopped() -> Error {
    Error("the renderer stopped".to_owned())
}

/// Each call waits for the document's thread: make them off the UI thread.
impl Document {
    fn ask<T>(&self, command: impl FnOnce(Sender<T>) -> Command) -> Result<T, Error> {
        let (reply, answer) = mpsc::channel();
        self.commands.send(command(reply)).map_err(|_| stopped())?;
        answer.recv().map_err(|_| stopped())
    }

    /// Tile `index` of the page, or `None` past its last.
    pub fn paint(&self, index: u32) -> Result<Option<Tile>, Error> {
        self.ask(|reply| Command::Paint(index, reply))
    }

    /// Starts a text selection at `x`, `y` (logical pixels on the page), or clears the selection
    /// where there is no text. Gives the rows whose tiles must be painted again.
    pub fn press(&self, x: f32, y: f32) -> Result<Option<Range<f32>>, Error> {
        self.ask(|reply| Command::Press(x, y, reply))
    }

    /// Extends the selection [`Self::press`] started to `x`, `y`.
    pub fn drag(&self, x: f32, y: f32) -> Result<Option<Range<f32>>, Error> {
        self.ask(|reply| Command::Drag(x, y, reply))
    }

    pub fn selected_text(&self) -> Result<Option<String>, Error> {
        self.ask(Command::SelectedText)
    }

    /// Selects match `index` (wrapping around) of `query`, ignoring ASCII case, and gives it
    /// with the rows whose tiles must be painted again. No match clears the selection.
    pub fn find(&self, query: &str, index: usize) -> Result<(Option<Found>, Option<Range<f32>>), Error> {
        self.ask(|reply| Command::Find(query.to_owned(), index, reply))
    }
}

struct Live {
    doc: HtmlDocument,
    page: Page,
    /// The colour under the page.
    fill: Color,
    /// Where the pointer started the selection.
    anchor: f32,
    /// The rows the selection's highlight may cover.
    selection: Option<Range<f32>>,
}

impl Live {
    fn run(&mut self, command: Command) {
        match command {
            Command::Paint(index, reply) => {
                let _ = reply.send(paint_tile(&mut self.doc, &self.page, self.fill, index));
            }
            Command::Press(x, y, reply) => {
                let selected = match self.doc.find_text_position(x, y) {
                    Some((node, offset)) => {
                        self.doc.set_text_selection(node, offset, node, offset);
                        Some(y..y)
                    }
                    None => {
                        self.doc.clear_text_selection();
                        None
                    }
                };
                self.anchor = y;
                let _ = reply.send(self.select(selected));
            }
            Command::Drag(x, y, reply) => {
                let changed = self
                    .doc
                    .extend_text_selection_to_point(x, y)
                    .then(|| self.select(Some(self.anchor.min(y)..self.anchor.max(y))))
                    .flatten();
                let _ = reply.send(changed);
            }
            Command::SelectedText(reply) => {
                let _ = reply.send(self.doc.get_selected_text());
            }
            Command::Find(query, index, reply) => {
                let matches = matches(&self.doc, &query);
                let found = (!matches.is_empty()).then(|| {
                    let index = index % matches.len();
                    let (node, start, end) = matches[index];
                    self.doc.set_text_selection(node, start, node, end);
                    Found {
                        index,
                        total: matches.len(),
                        rect: text_rect(&self.doc, node, start, end),
                    }
                });
                if found.is_none() {
                    self.doc.clear_text_selection();
                }
                let rows = found.map(|found| found.rect.y..found.rect.y + found.rect.height);
                let _ = reply.send((found, self.select(rows)));
            }
        }
    }

    /// Notes the rows the selection now covers, and gives those whose highlight changed.
    fn select(&mut self, rows: Option<Range<f32>>) -> Option<Range<f32>> {
        let rows = rows.map(|rows| rows.start - SELECTION_MARGIN..rows.end + SELECTION_MARGIN);
        let old = std::mem::replace(&mut self.selection, rows.clone());
        match (old, rows) {
            (Some(old), Some(new)) => Some(old.start.min(new.start)..old.end.max(new.end)),
            (old, new) => old.or(new),
        }
    }
}

/// The elements of `doc` that hold lines of text, with those lines, in document order.
pub(crate) fn text_blocks(doc: &BaseDocument) -> Vec<(&Node, &TextLayout)> {
    let mut blocks = Vec::new();
    let mut stack = vec![doc.root_element().id];
    while let Some(id) = stack.pop() {
        let Some(node) = doc.get_node(id) else {
            continue;
        };
        if let Some(layout) = node
            .element_data()
            .and_then(|element| element.inline_layout_data.as_deref())
        {
            blocks.push((node, layout));
        }
        let layout_children = node.layout_children.borrow();
        let children = layout_children.as_deref().unwrap_or(&node.children);
        stack.extend(children.iter().rev());
    }
    blocks
}

/// The right end of the longest line of `doc`, in logical pixels on the page. Blitz leaves text
/// that runs past its own block out of the overflow it reports.
pub(crate) fn text_right(doc: &BaseDocument) -> f32 {
    text_blocks(doc)
        .into_iter()
        .map(|(node, text)| {
            let content = node.final_layout();
            let left = node.absolute_position(content.border.left + content.padding.left, 0.);
            left.x + text.layout.width() / text.layout.scale()
        })
        .fold(0., f32::max)
}

/// Every match of `query` in the text of `doc`, in document order, as the inline root holding
/// it and its byte range there.
fn matches(doc: &BaseDocument, query: &str) -> Vec<(NodeId, usize, usize)> {
    if query.is_empty() {
        return Vec::new();
    }
    text_blocks(doc)
        .into_iter()
        .flat_map(|(node, layout)| {
            let text = &layout.text;
            text.char_indices()
                .filter(|&(at, _)| {
                    text[at..]
                        .get(..query.len())
                        .is_some_and(|candidate| candidate.eq_ignore_ascii_case(query))
                })
                .map(|(at, _)| (node.id, at, at + query.len()))
        })
        .collect()
}

/// Where the text at `start..end` of inline root `id` starts, in logical pixels on the page.
fn text_rect(doc: &BaseDocument, id: NodeId, start: usize, end: usize) -> Rect {
    let Some((node, layout)) = doc.get_node(id).and_then(|node| {
        let layout = node.element_data()?.inline_layout_data.as_deref()?;
        Some((node, layout))
    }) else {
        return Rect {
            x: 0.,
            y: 0.,
            width: 0.,
            height: 0.,
        };
    };
    let scale = layout.layout.scale();
    let caret =
        |at| Cursor::from_byte_index(&layout.layout, at, Affinity::Downstream).geometry(&layout.layout, 0.);
    let (from, to) = (caret(start), caret(end));
    let content = node.final_layout();
    let origin = node.absolute_position(
        content.border.left + content.padding.left,
        content.border.top + content.padding.top + layout.block_offset,
    );
    Rect {
        x: origin.x + from.x0 as f32 / scale,
        y: origin.y + from.y0 as f32 / scale,
        width: ((to.x0 - from.x0) as f32 / scale).max(1.),
        height: ((from.y1 - from.y0) as f32 / scale).max(1.),
    }
}
