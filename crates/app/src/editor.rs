//! The text of a message being written, which shows its formatting as it is typed (docs/DESIGN.md, "Compose"). GPUI
//! Kit's text fields draw all their text in one style, so this one draws its own: [`layout`] shapes and places the
//! lines, [`element`] draws them and takes the mouse. What is written is a [`Document`]; this adds the selection,
//! the clipboard, undo and the input method.

mod a11y;
mod copied_html;
mod element;
mod history;
mod layout;

use std::collections::{HashMap, HashSet};
use std::io::Cursor;
use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use engine::InlineImage;
use engine::document::{Block, Document, IMAGE, LINE_BREAK, Style};
use gpui_kit::accesskit::ActionData;
use gpui_kit::base::actions::{SelectDown, SelectLeft, SelectRight, SelectUp};
use gpui_kit::base::input::InputContextMenuCapabilities;
use gpui_kit::component::input::{
    Backspace, Copy, Cut, Delete, DeleteToBeginningOfLine, DeleteToEndOfLine, DeleteToNextWordEnd,
    DeleteToPreviousWordStart, Enter, IndentInline, InputEvent, MoveDown, MoveEnd, MoveHome, MoveLeft,
    MovePageDown, MovePageUp, MoveRight, MoveToEnd, MoveToNextWord, MoveToPreviousWord, MoveToStart, MoveUp,
    Paste, Redo, SelectAll, SelectToEnd, SelectToEndOfLine, SelectToNextWordEnd, SelectToPreviousWordStart,
    SelectToStart, SelectToStartOfLine, ShowCharacterPalette, Undo,
};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Theme};
use gpui_kit::{
    AccessibleAction, App, AppContext as _, Bounds, ClipboardItem, Context, EntityInputHandler, EventEmitter,
    FocusHandle, Focusable, InteractiveElement, IntoElement, MouseButton, MouseDownEvent, ParentElement as _,
    Pixels, Point, Render, RenderImage, Role, ScrollHandle, SharedString, Size,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, TestSupportExt as _, UTF16Selection,
    Window, div, point, prelude::FluentBuilder as _, px,
};
use mail_mime::{document_to_html, document_to_text, html_to_document};
use unicode_segmentation::UnicodeSegmentation as _;

use self::a11y::TextRuns;
use self::copied_html::{HTML, copied_html};
use self::element::EditorElement;
use self::history::{History, State};
use self::layout::{Layout, Look, Overlays};
use crate::attachments::render_image;
use crate::theme::{self, StyledText as _, TextRole};
use crate::thumbnail::thumbnail;

/// The longest side a picture is decoded to: enough for the tallest one shown on a screen of twice the pixels.
const PICTURE_SIDE: u32 = 960;

/// An image of the draft, as the text shows it.
enum Picture {
    Loading,
    Ready(Arc<RenderImage>),
    /// It can't be shown here; the message still carries it.
    Broken,
}

/// How large a picture is at one device pixel per pixel, or the room kept for one that isn't there.
fn natural_size(picture: Option<&Picture>) -> Size<Pixels> {
    match picture {
        Some(Picture::Ready(image)) => image
            .size(0)
            .map(|side| px(f32::from(u16::try_from(side.0).unwrap_or(u16::MAX)))),
        _ => theme::unknown_image_size(),
    }
}

/// The last edit, which the next one like it goes on from: undo takes them back together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Typed { to: usize },
    Deleted { at: usize },
    Composed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unit {
    Character,
    Word,
    Line,
}

/// A selection being made with the mouse, by the `unit` it started with.
struct Dragging {
    from: Range<usize>,
    unit: Unit,
}

/// Whether the caret is in the shown half of its blinking.
#[derive(Default)]
struct Blink {
    shown: bool,
    blinking: Option<Task<()>>,
}

pub(crate) struct Editor {
    document: Document,
    /// The text is plain: nothing in it is formatted.
    plain: bool,
    selection: Range<usize>,
    /// The caret is at the start of the selection.
    reversed: bool,
    /// What the next text typed is, once Bold or Italic was turned on or off with nothing selected.
    typing: Option<Vec<Style>>,
    /// The text an input method is composing.
    composed: Option<Range<usize>>,
    /// How far right Up and Down keep the caret.
    column: Option<Pixels>,
    history: History,
    step: Option<Step>,
    links: Vec<Range<usize>>,
    misspelt: Vec<Range<usize>>,
    pictures: HashMap<String, Picture>,
    layout: Option<Layout>,
    /// Something the layout is made of changed since.
    stale: bool,
    text_origin: Point<Pixels>,
    drawn_caret: Option<Bounds<Pixels>>,
    scroll: ScrollHandle,
    /// The caret moved, so the next layout scrolls to it.
    caret_moved: bool,
    dragging: Option<Dragging>,
    blink: Blink,
    placeholder: SharedString,
    focus_handle: FocusHandle,
    _subscriptions: [Subscription; 3],
}

impl EventEmitter<InputEvent> for Editor {}

impl Focusable for Editor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

/// `text` as it can stand in a document.
fn clean(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n").replace(IMAGE, "")
}

fn to_utf16(text: &str, offset: usize) -> usize {
    text[..offset].encode_utf16().count()
}

/// The byte `offset` UTF-16 units into `text`.
fn from_utf16(text: &str, offset: usize) -> usize {
    let mut units = 0;
    for (at, character) in text.char_indices() {
        if units >= offset {
            return at;
        }
        units += character.len_utf16();
    }
    text.len()
}

fn range_from_utf16(text: &str, range: &Range<usize>) -> Range<usize> {
    let start = from_utf16(text, range.start);
    start..from_utf16(text, range.end).max(start)
}

fn range_to_utf16(text: &str, range: &Range<usize>) -> Range<usize> {
    to_utf16(text, range.start)..to_utf16(text, range.end)
}

impl Editor {
    pub fn new(
        document: Document,
        plain: bool,
        placeholder: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle().tab_stop(true);
        let subscriptions = [
            cx.on_focus(&focus_handle, window, |this, _, cx| {
                this.wake_caret(cx);
                cx.emit(InputEvent::Focus);
            }),
            cx.on_blur(&focus_handle, window, |this, _, cx| {
                this.blink = Blink::default();
                this.step = None;
                this.composed = None;
                this.stale = true;
                cx.emit(InputEvent::Blur);
                cx.notify();
            }),
            cx.on_release(|this, cx| {
                for (_, picture) in this.pictures.drain() {
                    if let Picture::Ready(image) = picture {
                        cx.drop_image(image, None);
                    }
                }
            }),
        ];
        let mut editor = Self {
            document,
            plain,
            selection: 0..0,
            reversed: false,
            typing: None,
            composed: None,
            column: None,
            history: History::default(),
            step: None,
            links: Vec::new(),
            misspelt: Vec::new(),
            pictures: HashMap::new(),
            layout: None,
            stale: true,
            text_origin: Point::default(),
            drawn_caret: None,
            scroll: ScrollHandle::new(),
            caret_moved: false,
            dragging: None,
            blink: Blink::default(),
            placeholder: placeholder.into(),
            focus_handle,
            _subscriptions: subscriptions,
        };
        editor.find_links();
        editor
    }

    pub fn set_placeholder(&mut self, placeholder: SharedString, cx: &mut Context<Self>) {
        self.placeholder = placeholder;
        cx.notify();
    }

    pub fn document(&self) -> &Document {
        &self.document
    }

    /// The text without its formatting, whose bytes the ranges here count.
    pub fn value(&self) -> SharedString {
        self.document.as_str().to_owned().into()
    }

    pub fn is_plain(&self) -> bool {
        self.plain
    }

    /// Switches between plain text and formatting, which undo takes back. What was formatted reads in plain text as
    /// it would go out.
    pub fn set_plain(&mut self, plain: bool, cx: &mut Context<Self>) {
        if plain == self.plain {
            return;
        }
        self.remember(false);
        self.plain = plain;
        if plain {
            self.document = clean(&document_to_text(&self.document)).into();
        }
        let end = self.document.as_str().len();
        self.selection = end..end;
        self.edited(cx);
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_handle.focus(window, cx);
    }

    pub fn selected_range(&self) -> Range<usize> {
        self.selection.clone()
    }

    /// Where the caret is.
    pub fn cursor(&self) -> usize {
        if self.reversed {
            self.selection.start
        } else {
            self.selection.end
        }
    }

    pub fn scroll_offset(&self) -> Point<Pixels> {
        self.scroll.offset()
    }

    pub fn set_scroll_offset(&self, offset: Point<Pixels>, cx: &mut Context<Self>) {
        self.scroll.set_offset(offset);
        cx.notify();
    }

    #[cfg(test)]
    pub fn misspelt(&self) -> &[Range<usize>] {
        &self.misspelt
    }

    pub fn set_misspelt(&mut self, misspelt: Vec<Range<usize>>, cx: &mut Context<Self>) {
        if self.misspelt != misspelt {
            self.misspelt = misspelt;
            self.stale = true;
            cx.notify();
        }
    }

    /// Which items its menu offers.
    pub fn context_menu_capabilities(&self) -> InputContextMenuCapabilities {
        InputContextMenuCapabilities::new().selection(!self.selection.is_empty())
    }

    /// The offset nearest to `position` in the window.
    pub fn offset_at(&self, position: Point<Pixels>) -> usize {
        let layout = self.layout.as_ref();
        let offset = layout.map_or(0, |layout| layout.offset_at(position - self.text_origin));
        // The text may have changed since it was laid out.
        self.document.as_str().floor_char_boundary(offset)
    }

    /// Where the caret is drawn in the window.
    pub fn caret_bounds(&self) -> Option<Bounds<Pixels>> {
        self.bounds_at(self.cursor())
    }

    pub fn bounds_at(&self, offset: usize) -> Option<Bounds<Pixels>> {
        let caret = self.layout.as_ref()?.caret(offset)?;
        Some(Bounds::new(self.text_origin + caret.origin, caret.size))
    }

    /// Shows `images`, the ones the draft has, where its text says. Each is decoded once, off the UI thread.
    pub fn show_images(&mut self, images: &[InlineImage], cx: &mut Context<Self>) {
        let shown: HashSet<&str> = self.document.images().collect();
        for image in images {
            let id = image.content_id.clone();
            if !shown.contains(id.as_str()) || self.pictures.contains_key(&id) {
                continue;
            }
            self.pictures.insert(id.clone(), Picture::Loading);
            let data = image.data.clone();
            let decoding =
                cx.background_spawn(
                    async move { thumbnail(Cursor::new(data), PICTURE_SIDE).map(render_image) },
                );
            cx.spawn(async move |this, cx| {
                let picture = decoding.await.map_or(Picture::Broken, Picture::Ready);
                this.update(cx, |this, cx| {
                    this.pictures.insert(id, picture);
                    this.stale = true;
                    // The picture pushes the caret after it out of view.
                    this.caret_moved = true;
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
    }

    /// Keeps what undo goes back to, unless this edit goes on from the last.
    fn remember(&mut self, goes_on: bool) {
        self.step = None;
        if goes_on {
            self.history.go_on();
        } else {
            self.history.edit(self.state());
        }
    }

    fn state(&self) -> State {
        State {
            document: self.document.clone(),
            selection: self.selection.clone(),
            plain: self.plain,
        }
    }

    fn restore(&mut self, state: Option<State>, cx: &mut Context<Self>) {
        if let Some(state) = state {
            self.document = state.document;
            self.selection = state.selection;
            self.plain = state.plain;
            self.step = None;
            self.composed = None;
            self.edited(cx);
        }
    }

    fn undo(&mut self, _: &Undo, _: &mut Window, cx: &mut Context<Self>) {
        let before = self.history.undo(self.state());
        self.restore(before, cx);
    }

    fn redo(&mut self, _: &Redo, _: &mut Window, cx: &mut Context<Self>) {
        let after = self.history.redo(self.state());
        self.restore(after, cx);
    }

    fn find_links(&mut self) {
        self.links = if self.plain {
            Vec::new()
        } else {
            let links = mail_mime::links(&self.document);
            links.into_iter().map(|(range, _)| range).collect()
        };
    }

    /// Takes in a change of the document. The words known to be misspelt are where they were before it: whoever set
    /// them hears of the change and sets them again, before the move of the caret has them look at the text.
    fn edited(&mut self, cx: &mut Context<Self>) {
        self.find_links();
        self.misspelt.clear();
        self.stale = true;
        self.reversed = false;
        cx.emit(InputEvent::Change);
        self.moved(cx);
    }

    /// Takes in a move of the caret.
    fn moved(&mut self, cx: &mut Context<Self>) {
        self.typing = None;
        self.column = None;
        self.caret_moved = true;
        self.wake_caret(cx);
        cx.notify();
    }

    pub fn move_to_end(&mut self, cx: &mut Context<Self>) {
        self.move_to(self.document.as_str().len(), cx);
    }

    /// Selects from `anchor` to `head`, where the caret goes.
    fn select(&mut self, anchor: usize, head: usize, cx: &mut Context<Self>) {
        let text = self.document.as_str();
        let (anchor, head) = (text.floor_char_boundary(anchor), text.floor_char_boundary(head));
        self.selection = anchor.min(head)..anchor.max(head);
        self.reversed = head < anchor;
        self.step = None;
        self.stale |= self.composed.take().is_some();
        self.moved(cx);
    }

    fn anchor(&self) -> usize {
        if self.reversed {
            self.selection.end
        } else {
            self.selection.start
        }
    }

    fn move_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        self.select(offset, offset, cx);
    }

    fn select_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        self.select(self.anchor(), offset, cx);
    }

    /// Shows the caret, and has it blink as the theme says until nothing happened for a while.
    fn wake_caret(&mut self, cx: &mut Context<Self>) {
        self.blink.shown = true;
        let blinks = Theme::global(cx).cursor_blink;
        let Some(interval) = blinks.interval() else {
            self.blink.blinking = None;
            return;
        };
        let until = blinks.idle_timeout().unwrap_or(Duration::MAX);
        self.blink.blinking = Some(cx.spawn(async move |this, cx| {
            let mut passed = Duration::ZERO;
            loop {
                cx.background_executor().timer(interval).await;
                passed += interval;
                let blinking = this.update(cx, |this, cx| {
                    let blinking = passed < until && !Theme::global(cx).cursor_blink.is_steady();
                    this.blink.shown = !blinking || !this.blink.shown;
                    cx.notify();
                    blinking
                });
                if !blinking.unwrap_or(false) {
                    break;
                }
            }
        }));
    }

    /// Puts `with` in place of `range`, with the caret after it.
    fn put(&mut self, range: Range<usize>, with: &Document, cx: &mut Context<Self>) {
        let caret = range.start + with.as_str().len();
        self.document.replace(range, with);
        self.selection = caret..caret;
        self.composed = None;
        self.edited(cx);
    }

    /// Puts `with` in place of what is selected.
    pub fn insert(&mut self, with: &Document, cx: &mut Context<Self>) {
        self.remember(false);
        self.put(self.selection.clone(), with, cx);
    }

    /// Puts `with` in place of the text at `range`, formatted as that is.
    pub fn correct(&mut self, range: Range<usize>, with: &str, cx: &mut Context<Self>) {
        self.remember(false);
        let with = self.written(with, &range);
        self.put(range, &with, cx);
    }

    /// `text` as it is typed in place of `range`: like the text there, or as Bold and Italic were set since.
    fn written(&self, text: &str, range: &Range<usize>) -> Document {
        let text = clean(text);
        if self.plain {
            return text.into();
        }
        let styles = self.typing.clone().unwrap_or_else(|| {
            let at = if range.is_empty() {
                range.start
            } else {
                self.next(range.start)
            };
            self.document.styles_at(at)
        });
        Document::styled(&text, &styles)
    }

    /// The bytes an input method's text goes in place of: the `range` it names in UTF-16 units, or else what it is
    /// composing, or what is selected.
    fn input_range(&self, range: Option<Range<usize>>) -> Range<usize> {
        range
            .map(|range| range_from_utf16(self.document.as_str(), &range))
            .or_else(|| self.composed.clone())
            .unwrap_or_else(|| self.selection.clone())
    }

    fn type_text(&mut self, range: Range<usize>, text: &str, cx: &mut Context<Self>) {
        let before = self.document.as_str()[..range.start].chars().next_back();
        let starts_word = before.is_some_and(char::is_whitespace) && !text.starts_with(char::is_whitespace);
        let goes_on = match self.step {
            Some(Step::Typed { to }) => range == (to..to) && !starts_word && self.typing.is_none(),
            Some(Step::Composed) => true,
            _ => false,
        };
        self.remember(goes_on);
        let with = self.written(text, &range);
        self.put(range, &with, cx);
        self.step = Some(Step::Typed {
            to: self.selection.end,
        });
    }

    fn delete(&mut self, range: Range<usize>, cx: &mut Context<Self>) {
        if range.is_empty() {
            return;
        }
        let at = self.selection.start;
        let goes_on = self.selection.is_empty() && self.step == Some(Step::Deleted { at });
        self.remember(goes_on);
        let at = range.start;
        self.put(range, &Document::default(), cx);
        self.step = Some(Step::Deleted { at });
    }

    /// Deletes what is selected, or else from the caret to `to`.
    fn delete_to(&mut self, to: usize, cx: &mut Context<Self>) {
        let caret = self.cursor();
        let range = if self.selection.is_empty() {
            caret.min(to)..caret.max(to)
        } else {
            self.selection.clone()
        };
        self.delete(range, cx);
    }

    /// Makes what is selected `style`, or takes it off. With nothing selected, what is typed next is.
    pub fn toggle_style(&mut self, style: Style, cx: &mut Context<Self>) {
        if self.plain {
            return;
        }
        if !self.selection.is_empty() {
            self.reformat(|document, selection| document.toggle_style(selection, style), cx);
            return;
        }
        let at = self.selection.start;
        let mut typing = self.typing.take().unwrap_or_else(|| self.document.styles_at(at));
        if typing.contains(&style) {
            typing.retain(|other| *other != style);
        } else {
            typing.push(style);
        }
        self.typing = Some(typing);
        cx.notify();
    }

    /// Makes the lines the selection touches `block`, or paragraphs again when they all are.
    pub fn toggle_block(&mut self, block: Block, cx: &mut Context<Self>) {
        if !self.plain {
            self.reformat(|document, selection| document.toggle_block(selection, block), cx);
        }
    }

    /// Changes the formatting of what is selected, which stays selected.
    fn reformat(&mut self, change: impl FnOnce(&mut Document, &Range<usize>), cx: &mut Context<Self>) {
        self.remember(false);
        change(&mut self.document, &self.selection);
        let selection = (self.selection.clone(), self.reversed);
        self.edited(cx);
        (self.selection, self.reversed) = selection;
    }

    /// The link to edit: the one at the caret, or else what is selected, and its address.
    pub fn link(&self) -> (Range<usize>, String) {
        match self.document.link_at(self.cursor()) {
            Some((range, address)) => (range, address.to_owned()),
            None => (self.selection.clone(), String::new()),
        }
    }

    /// Has `range` read `text` as a link to `address`, or as no link without one.
    pub fn set_link(&mut self, range: Range<usize>, text: &str, address: &str, cx: &mut Context<Self>) {
        self.remember(false);
        let mut linked = range.clone();
        if self.document.as_str().get(range.clone()) != Some(text) {
            let with = Document::styled(&clean(text), &self.document.styles_at(range.end));
            linked.end = range.start + with.as_str().len();
            self.document.replace(range, &with);
        }
        let address = Some(address.to_owned()).filter(|address| !address.is_empty());
        self.document.set_link(&linked, address);
        self.selection = linked.end..linked.end;
        self.edited(cx);
    }

    fn enter(&mut self, action: &Enter, _: &mut Window, cx: &mut Context<Self>) {
        if action.secondary {
            cx.propagate();
            return;
        }
        self.remember(false);
        if action.shift && !self.plain {
            let with = self.written(&LINE_BREAK.to_string(), &self.selection);
            self.put(self.selection.clone(), &with, cx);
            return;
        }
        let typing = self.typing.take();
        let mut styles = typing.unwrap_or_else(|| self.document.styles_at(self.selection.start));
        let caret = self.document.enter(self.selection.clone());
        self.selection = caret..caret;
        self.edited(cx);
        styles.retain(|style| matches!(style, Style::Bold | Style::Italic));
        if !styles.is_empty() {
            self.typing = Some(styles);
        }
    }

    fn backspace(&mut self, _: &Backspace, _: &mut Window, cx: &mut Context<Self>) {
        let caret = self.cursor();
        let at_start = self.document.line_around(caret).start == caret;
        if self.selection.is_empty()
            && at_start
            && self.document.block_over(&(caret..caret)) != Some(Block::Paragraph)
        {
            self.remember(false);
            self.document.set_block(&(caret..caret), Block::Paragraph);
            self.edited(cx);
            return;
        }
        self.delete_to(self.previous(caret), cx);
    }

    fn previous(&self, offset: usize) -> usize {
        let mut before = self.document.as_str()[..offset].grapheme_indices(true);
        before.next_back().map_or(0, |(at, _)| at)
    }

    fn next(&self, offset: usize) -> usize {
        let after = self.document.as_str()[offset..].graphemes(true).next();
        offset + after.map_or(0, str::len)
    }

    fn previous_word(&self, offset: usize) -> usize {
        let words = self.document.as_str()[..offset].split_word_bound_indices();
        words
            .rev()
            .find(|(_, word)| !word.trim().is_empty())
            .map_or(0, |(at, _)| at)
    }

    fn next_word(&self, offset: usize) -> usize {
        let text = &self.document.as_str()[offset..];
        text.split_word_bound_indices()
            .find(|(_, word)| !word.trim().is_empty())
            .map_or(offset + text.len(), |(at, word)| offset + at + word.len())
    }

    /// The bytes of the `unit` at `offset`.
    fn around(&self, offset: usize, unit: Unit) -> Range<usize> {
        let line = self.document.line_around(offset);
        match unit {
            Unit::Character => offset..offset,
            Unit::Line => line,
            Unit::Word => {
                let text = &self.document.as_str()[line.clone()];
                let words = text
                    .split_word_bound_indices()
                    .map(|(at, word)| line.start + at..line.start + at + word.len());
                words
                    .take_while(|word| word.start <= offset)
                    .last()
                    .unwrap_or(line)
            }
        }
    }

    /// The offset `rows` rows of text, or a page, under the caret, or over it with `up`.
    fn vertically(&mut self, up: bool, page: bool) -> usize {
        let caret = self.cursor();
        let Some(layout) = &self.layout else {
            return caret;
        };
        let Some(at) = layout.caret(caret) else {
            return caret;
        };
        let x = *self.column.get_or_insert(at.left());
        let by = if page {
            (self.scroll.bounds().size.height - layout.look.line_height).max(theme::hairline())
        } else {
            theme::hairline()
        };
        let y = if up { at.top() - by } else { at.bottom() + by };
        if y < Pixels::ZERO {
            0
        } else if y > layout.height() {
            self.document.as_str().len()
        } else {
            layout.offset_at(point(x, y))
        }
    }

    fn move_vertically(&mut self, up: bool, page: bool, extend: bool, cx: &mut Context<Self>) {
        let to = self.vertically(up, page);
        let column = self.column;
        if extend {
            self.select_to(to, cx);
        } else {
            self.move_to(to, cx);
        }
        self.column = column;
    }

    fn row(&self) -> Range<usize> {
        let caret = self.cursor();
        let layout = self.layout.as_ref();
        layout.map_or_else(|| self.document.line_around(caret), |layout| layout.row(caret))
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let offset = self.offset_at(event.position);
        self.focus(window, cx);
        if event.button != MouseButton::Left {
            if event.button == MouseButton::Right && !self.selection.contains(&offset) {
                self.move_to(offset, cx);
            }
            return;
        }
        if event.modifiers.shift {
            self.select_to(offset, cx);
            return;
        }
        let unit = match event.click_count {
            0 | 1 => Unit::Character,
            2 => Unit::Word,
            _ => Unit::Line,
        };
        let from = self.around(offset, unit);
        self.select(from.start, from.end, cx);
        self.dragging = Some(Dragging { from, unit });
    }

    fn dragged_to(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(Dragging { from, unit }) = &self.dragging else {
            return;
        };
        let (from, to) = (from.clone(), self.around(self.offset_at(position), *unit));
        if to.start < from.start {
            self.select(from.end, to.start, cx);
        } else {
            self.select(from.start, to.end.max(from.end), cx);
        }
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if self.selection.is_empty() {
            return;
        }
        let copied = self.document.slice(self.selection.clone());
        cx.write_to_clipboard(if copied.is_formatted() {
            let html = format!("{HTML}{}", document_to_html(&copied));
            ClipboardItem::new_string_with_metadata(document_to_text(&copied), html)
        } else {
            ClipboardItem::new_string(copied.as_str().replace(LINE_BREAK, "\n"))
        });
    }

    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        self.copy(&Copy, window, cx);
        self.step = None;
        self.delete(self.selection.clone(), cx);
    }

    fn paste_action(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(item) = cx.read_from_clipboard() {
            self.paste_item(&item, cx);
        }
    }

    /// Puts what was copied in place of what is selected: formatted when it was, which plain text leaves out.
    fn paste_item(&mut self, item: &ClipboardItem, cx: &mut Context<Self>) {
        let html = if self.plain { None } else { copied_html(item) };
        let mut pasted = match html.as_deref().map(html_to_document) {
            Some(document) if !document.is_empty() => document,
            _ => clean(&item.text().unwrap_or_default()).into(),
        };
        // An image of another message isn't in this draft.
        pasted.retain_images(|content_id| self.pictures.contains_key(content_id));
        if !pasted.is_empty() {
            self.insert(&pasted, cx);
        }
    }

    /// Lays the text out over `width`, unless it is already, and gives its height.
    fn lay_out(&mut self, width: Pixels, look: &Look, window: &Window) -> Pixels {
        let before = self.layout.take();
        let layout = match before {
            Some(layout) if !self.stale && layout.width == width && layout.look == *look => layout,
            before => {
                let overlays = Overlays {
                    links: &self.links,
                    misspelt: &self.misspelt,
                    composed: self.composed.as_ref(),
                };
                let look = look.clone();
                Layout::new(
                    &self.document,
                    &overlays,
                    &self.pictures,
                    look,
                    width,
                    before,
                    window,
                )
            }
        };
        self.stale = false;
        self.layout.insert(layout).height()
    }

    /// Scrolls to the caret after it moved. `content` is how high the text is with the room around it, `around`.
    fn keep_caret_in_view(&mut self, around: Pixels, content: Pixels) {
        let view = self.scroll.bounds().size.height;
        if !self.caret_moved || view <= Pixels::ZERO {
            return;
        }
        self.caret_moved = false;
        let caret = self
            .layout
            .as_ref()
            .and_then(|layout| layout.caret(self.cursor()));
        let Some(caret) = caret else {
            return;
        };
        let offset = self.scroll.offset();
        let top = -offset.y;
        let lowest = caret.bottom() + around - view;
        let top = top
            .max(lowest)
            .min(caret.top())
            .min((content - view).max(Pixels::ZERO));
        self.scroll.set_offset(point(offset.x, -top.max(Pixels::ZERO)));
    }

    fn a11y_set_value(&mut self, value: &str, cx: &mut Context<Self>) {
        self.remember(false);
        let all = 0..self.document.as_str().len();
        self.put(all, &clean(value).into(), cx);
    }
}

impl EntityInputHandler for Editor {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let text = self.document.as_str();
        let range = range_from_utf16(text, &range);
        adjusted.replace(range_to_utf16(text, &range));
        Some(text[range].to_owned())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: range_to_utf16(self.document.as_str(), &self.selection),
            reversed: self.reversed,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        let composed = self.composed.as_ref()?;
        Some(range_to_utf16(self.document.as_str(), composed))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.composed = None;
        self.stale = true;
        cx.notify();
    }

    fn paste(&mut self, item: ClipboardItem, _: &mut Window, cx: &mut Context<Self>) {
        self.paste_item(&item, cx);
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = self.input_range(range);
        if !(text.is_empty() && range.is_empty()) {
            self.type_text(range, text, cx);
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = self.input_range(range);
        self.remember(self.step == Some(Step::Composed));
        let with = self.written(text, &range);
        let written = with.as_str().to_owned();
        let start = range.start;
        self.put(range, &with, cx);
        self.step = Some(Step::Composed);
        self.composed = (!written.is_empty()).then(|| start..start + written.len());
        if let Some(selected) = selected {
            let selected = range_from_utf16(&written, &selected);
            self.selection = start + selected.start..start + selected.end;
        }
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let range = range_from_utf16(self.document.as_str(), &range);
        let (start, end) = (self.bounds_at(range.start)?, self.bounds_at(range.end)?);
        if start.top() == end.top() {
            Some(start.union(&end))
        } else {
            Some(start)
        }
    }

    fn character_index_for_point(
        &mut self,
        at: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        Some(to_utf16(self.document.as_str(), self.offset_at(at)))
    }

    fn set_selected_text_range(&mut self, range: Range<usize>, _: &mut Window, cx: &mut Context<Self>) {
        let range = range_from_utf16(self.document.as_str(), &range);
        self.select(range.start, range.end, cx);
    }

    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        let text = self.document.as_str();
        Some(to_utf16(text, text.len()))
    }
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let runs = window
            .is_a11y_active()
            .then(|| TextRuns::new(self.document.as_str(), &self.selection, self.reversed));
        let this = cx.entity();
        let text = div()
            .id("compose-text")
            .test_support()
            .key_context("Input")
            .track_focus(&self.focus_handle)
            .role(Role::MultilineTextInput)
            .aria_label(text!("compose.text"))
            .aria_placeholder(self.placeholder.clone())
            .aria_value(self.value())
            .when_some(runs, |text, runs| {
                text.a11y_synthetic_children(move |builder| runs.push(builder))
            })
            .on_a11y_action(AccessibleAction::Focus, {
                let this = this.clone();
                move |_, window, cx| this.update(cx, |this, cx| this.focus(window, cx))
            })
            .on_a11y_action(AccessibleAction::SetValue, move |value, _, cx| {
                if let Some(ActionData::Value(value)) = value {
                    this.update(cx, |this, cx| this.a11y_set_value(value, cx));
                }
            })
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .text_role(TextRole::List)
            .text_color(cx.theme().foreground)
            .child(EditorElement {
                editor: cx.entity(),
                placeholder: self.placeholder.clone(),
            });
        let text = on_edits(on_selects(on_moves(text, cx), cx), cx);
        div().size_full().child(text).vertical_scrollbar(&self.scroll)
    }
}

/// `text` with the keys that move the caret.
fn on_moves<T: InteractiveElement>(text: T, cx: &mut Context<Editor>) -> T {
    text.on_action(cx.listener(|this, _: &MoveLeft, _, cx| {
        let to = if this.selection.is_empty() {
            this.previous(this.cursor())
        } else {
            this.selection.start
        };
        this.move_to(to, cx);
    }))
    .on_action(cx.listener(|this, _: &MoveRight, _, cx| {
        let to = if this.selection.is_empty() {
            this.next(this.cursor())
        } else {
            this.selection.end
        };
        this.move_to(to, cx);
    }))
    .on_action(cx.listener(|this, _: &MoveUp, _, cx| this.move_vertically(true, false, false, cx)))
    .on_action(cx.listener(|this, _: &MoveDown, _, cx| this.move_vertically(false, false, false, cx)))
    .on_action(cx.listener(|this, _: &MovePageUp, _, cx| this.move_vertically(true, true, false, cx)))
    .on_action(cx.listener(|this, _: &MovePageDown, _, cx| this.move_vertically(false, true, false, cx)))
    .on_action(cx.listener(|this, _: &MoveHome, _, cx| this.move_to(this.row().start, cx)))
    .on_action(cx.listener(|this, _: &MoveEnd, _, cx| this.move_to(this.row().end, cx)))
    .on_action(cx.listener(|this, _: &MoveToStart, _, cx| this.move_to(0, cx)))
    .on_action(cx.listener(|this, _: &MoveToEnd, _, cx| this.move_to_end(cx)))
    .on_action(cx.listener(|this, _: &MoveToPreviousWord, _, cx| {
        this.move_to(this.previous_word(this.cursor()), cx);
    }))
    .on_action(cx.listener(|this, _: &MoveToNextWord, _, cx| {
        this.move_to(this.next_word(this.cursor()), cx);
    }))
}

/// `text` with the keys that select.
fn on_selects<T: InteractiveElement>(text: T, cx: &mut Context<Editor>) -> T {
    text.on_action(cx.listener(|this, _: &SelectAll, _, cx| this.select(0, this.document.as_str().len(), cx)))
        .on_action(
            cx.listener(|this, _: &SelectLeft, _, cx| this.select_to(this.previous(this.cursor()), cx)),
        )
        .on_action(cx.listener(|this, _: &SelectRight, _, cx| this.select_to(this.next(this.cursor()), cx)))
        .on_action(cx.listener(|this, _: &SelectUp, _, cx| this.move_vertically(true, false, true, cx)))
        .on_action(cx.listener(|this, _: &SelectDown, _, cx| this.move_vertically(false, false, true, cx)))
        .on_action(cx.listener(|this, _: &SelectToStart, _, cx| this.select_to(0, cx)))
        .on_action(cx.listener(|this, _: &SelectToEnd, _, cx| {
            this.select_to(this.document.as_str().len(), cx);
        }))
        .on_action(cx.listener(|this, _: &SelectToStartOfLine, _, cx| this.select_to(this.row().start, cx)))
        .on_action(cx.listener(|this, _: &SelectToEndOfLine, _, cx| this.select_to(this.row().end, cx)))
        .on_action(cx.listener(|this, _: &SelectToPreviousWordStart, _, cx| {
            this.select_to(this.previous_word(this.cursor()), cx);
        }))
        .on_action(cx.listener(|this, _: &SelectToNextWordEnd, _, cx| {
            this.select_to(this.next_word(this.cursor()), cx);
        }))
}

/// `text` with the keys that change it.
fn on_edits<T: InteractiveElement>(text: T, cx: &mut Context<Editor>) -> T {
    text.on_action(cx.listener(Editor::enter))
        .on_action(cx.listener(Editor::backspace))
        .on_action(cx.listener(Editor::undo))
        .on_action(cx.listener(Editor::redo))
        .on_action(cx.listener(Editor::copy))
        .on_action(cx.listener(Editor::cut))
        .on_action(cx.listener(Editor::paste_action))
        .on_action(cx.listener(|this, _: &Delete, _, cx| this.delete_to(this.next(this.cursor()), cx)))
        .on_action(cx.listener(|this, _: &DeleteToBeginningOfLine, _, cx| {
            this.delete_to(this.row().start, cx);
        }))
        .on_action(cx.listener(|this, _: &DeleteToEndOfLine, _, cx| this.delete_to(this.row().end, cx)))
        .on_action(cx.listener(|this, _: &DeleteToPreviousWordStart, _, cx| {
            this.delete_to(this.previous_word(this.cursor()), cx);
        }))
        .on_action(cx.listener(|this, _: &DeleteToNextWordEnd, _, cx| {
            this.delete_to(this.next_word(this.cursor()), cx);
        }))
        .on_action(cx.listener(|this, _: &IndentInline, _, cx| {
            this.type_text(this.selection.clone(), "\t", cx);
        }))
        .on_action(cx.listener(|_, _: &ShowCharacterPalette, window, _| window.show_character_palette()))
}

/// A stretch of the text as it is drawn, for tests: no marker of the formatting shows, so the text is all of it.
#[cfg(test)]
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Drawn {
    Text {
        text: String,
        bold: bool,
        italic: bool,
        link: bool,
    },
    Image {
        decoded: bool,
        size: Size<Pixels>,
    },
    /// The mark of a list item.
    Mark(String),
}

#[cfg(test)]
impl Editor {
    pub fn drawn(&self) -> Vec<Drawn> {
        let layout = self.layout.as_ref().expect("a frame was drawn");
        let mut drawn = Vec::new();
        for line in &layout.lines {
            match line.block {
                Block::Bullet => drawn.push(Drawn::Mark("\u{2022}".to_owned())),
                Block::Number => drawn.push(Drawn::Mark(format!("{}.", line.number))),
                Block::Paragraph | Block::Quote => {}
            }
            for (text, run) in line.stretches() {
                if text.starts_with(IMAGE) {
                    drawn.extend(self.drawn_images(line));
                    continue;
                }
                drawn.push(Drawn::Text {
                    text: text.to_owned(),
                    bold: run.font.weight > gpui_kit::FontWeight::NORMAL,
                    italic: run.font.style == gpui_kit::FontStyle::Italic,
                    link: run.color == layout.look.link && run.underline.is_some_and(|line| !line.wavy),
                });
            }
        }
        drawn
    }

    fn drawn_images(&self, line: &layout::Line) -> Vec<Drawn> {
        let images = line.pieces.iter().filter_map(|placed| match &placed.piece {
            layout::Piece::Image { content_id, size } => Some(Drawn::Image {
                decoded: matches!(self.pictures.get(content_id), Some(Picture::Ready(_))),
                size: *size,
            }),
            layout::Piece::Text(_) => None,
        });
        images.collect()
    }
}

#[cfg(test)]
mod tests {
    use engine::document::Mark;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AnyWindowHandle, Entity, TestAppContext, WindowOptions};

    use super::*;
    use crate::keys::{SELECT_ALL, command};

    /// An editor of `document` with the focus, in a window of its own.
    async fn opened(
        document: impl Into<Document>,
        cx: &mut TestAppContext,
    ) -> (AnyWindowHandle, Entity<Editor>) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::theme::init(cx);
        });
        let document = document.into();
        let opening = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| Editor::new(document, false, "Write", window, cx))
            })
        });
        let (window, editor) = opening.await.expect("open a window");
        cx.update_window(window, |_, window, cx| {
            window.activate_window();
            editor.update(cx, |editor, cx| editor.focus(window, cx));
        })
        .unwrap();
        frame(window, cx);
        (window, editor)
    }

    fn frame(window: AnyWindowHandle, cx: &mut TestAppContext) {
        cx.update_window(window, |_, window, cx| window.render_frame(cx))
            .unwrap();
        cx.run_until_parked();
    }

    fn write(window: AnyWindowHandle, text: &str, cx: &mut TestAppContext) {
        cx.update_window(window, |_, window, cx| window.input(text, cx))
            .unwrap();
        frame(window, cx);
    }

    fn press(window: AnyWindowHandle, keys: &[&str], cx: &mut TestAppContext) {
        for key in keys {
            cx.update_window(window, |_, window, cx| window.press(key, cx))
                .unwrap();
            frame(window, cx);
        }
    }

    fn drawn(window: AnyWindowHandle, editor: &Entity<Editor>, cx: &mut TestAppContext) -> Vec<Drawn> {
        frame(window, cx);
        cx.update(|cx| editor.read(cx).drawn())
    }

    fn text(text: &str) -> Drawn {
        Drawn::Text {
            text: text.to_owned(),
            bold: false,
            italic: false,
            link: false,
        }
    }

    fn bold(text: &str) -> Drawn {
        Drawn::Text {
            text: text.to_owned(),
            bold: true,
            italic: false,
            link: false,
        }
    }

    fn html(editor: &Entity<Editor>, cx: &mut TestAppContext) -> String {
        cx.update(|cx| document_to_html(editor.read(cx).document()))
    }

    #[gpui_kit::test]
    async fn bold_makes_the_selected_word_bold_without_a_marker(cx: &mut TestAppContext) {
        let (window, editor) = opened("", cx).await;
        write(window, "hello", cx);
        press(window, &[SELECT_ALL], cx);
        cx.update(|cx| editor.update(cx, |editor, cx| editor.toggle_style(Style::Bold, cx)));
        assert_eq!(drawn(window, &editor, cx), [bold("hello")]);
        assert_eq!(html(&editor, cx), "<p><strong>hello</strong></p>\n");

        // With nothing selected, it is what is typed next.
        press(window, &["end"], cx);
        cx.update(|cx| editor.update(cx, |editor, cx| editor.toggle_style(Style::Bold, cx)));
        write(window, " there", cx);
        write(window, " Ada", cx);
        assert_eq!(drawn(window, &editor, cx), [bold("hello"), text(" there Ada")]);
    }

    #[gpui_kit::test]
    async fn enter_continues_a_list_and_enter_again_leaves_it(cx: &mut TestAppContext) {
        let (window, editor) = opened("", cx).await;
        cx.update(|cx| editor.update(cx, |editor, cx| editor.toggle_block(Block::Number, cx)));
        write(window, "milk", cx);
        press(window, &["enter"], cx);
        write(window, "eggs", cx);
        let mark = |mark: &str| Drawn::Mark(mark.to_owned());
        assert_eq!(
            drawn(window, &editor, cx),
            [mark("1."), text("milk"), mark("2."), text("eggs")]
        );
        press(window, &["enter", "enter"], cx);
        write(window, "Ada", cx);
        assert_eq!(
            drawn(window, &editor, cx),
            [mark("1."), text("milk"), mark("2."), text("eggs"), text("Ada")]
        );

        // Shift and Enter stay in the item, and Backspace at its start takes it out of the list.
        press(window, &["up", "end", "shift-enter"], cx);
        write(window, "brown", cx);
        assert_eq!(
            html(&editor, cx),
            "<ol>\n<li>milk</li>\n<li>eggs<br>\nbrown</li>\n</ol>\n<p>Ada</p>\n"
        );
        press(window, &["home", "up", "up", "home", "backspace"], cx);
        assert!(html(&editor, cx).starts_with("<p>milk</p>\n<ol>\n<li>eggs"));

        // What is typed after either is bold when what was typed before it is.
        for (enter, expected) in [
            ("enter", "<p><strong>one</strong><br>\n<strong>two</strong></p>\n"),
            ("shift-enter", "<p><strong>one<br>\ntwo</strong></p>\n"),
        ] {
            press(window, &[SELECT_ALL, "backspace"], cx);
            cx.update(|cx| editor.update(cx, |editor, cx| editor.toggle_style(Style::Bold, cx)));
            write(window, "one", cx);
            press(window, &[enter], cx);
            write(window, "two", cx);
            assert_eq!(html(&editor, cx), expected);
        }
    }

    #[gpui_kit::test]
    async fn pasted_html_keeps_its_formatting_and_pasted_text_stays_plain(cx: &mut TestAppContext) {
        let (window, editor) = opened("", cx).await;
        let paste = |item: ClipboardItem, cx: &mut TestAppContext| {
            cx.update(|cx| cx.write_to_clipboard(item));
            press(window, &[command!("v")], cx);
        };
        let copied = "text/html,<p>See <b>this</b></p><ul><li>one</li></ul><img src=\"cid:elsewhere@x\">";
        paste(
            ClipboardItem::new_string_with_metadata("See this".into(), copied.into()),
            cx,
        );
        assert_eq!(
            html(&editor, cx),
            "<p>See <strong>this</strong></p>\n<ul>\n<li>one</li>\n</ul>\n"
        );
        press(window, &[SELECT_ALL, "backspace"], cx);
        paste(ClipboardItem::new_string("**not bold**\r\n- no list".into()), cx);
        assert_eq!(
            drawn(window, &editor, cx),
            [text("**not bold**"), text("- no list")]
        );
        assert!(!cx.update(|cx| editor.read(cx).document().is_formatted()));

        // What is copied here is pasted as it was, and into plain text without its formatting.
        press(window, &[SELECT_ALL], cx);
        cx.update(|cx| editor.update(cx, |editor, cx| editor.toggle_style(Style::Bold, cx)));
        press(window, &[command!("c"), "end", "enter", command!("v")], cx);
        assert_eq!(
            drawn(window, &editor, cx)[2..],
            [bold("**not bold**"), bold("- no list")]
        );
        cx.update(|cx| editor.update(cx, |editor, cx| editor.set_plain(true, cx)));
        press(window, &[SELECT_ALL, command!("v")], cx);
        let plain = cx.update(|cx| editor.read(cx).document().clone());
        assert_eq!(plain, "**not bold**\n- no list".into());
    }

    #[gpui_kit::test]
    async fn undo_brings_back_the_text_and_its_formatting(cx: &mut TestAppContext) {
        let (undo, redo) = (command!("z"), if crate::MACOS { "cmd-shift-z" } else { "ctrl-y" });
        let (window, editor) = opened("", cx).await;
        for letter in ["h", "i", " ", "A", "d", "a"] {
            write(window, letter, cx);
        }
        press(window, &[SELECT_ALL], cx);
        cx.update(|cx| editor.update(cx, |editor, cx| editor.toggle_style(Style::Bold, cx)));
        press(window, &["backspace"], cx);
        assert_eq!(html(&editor, cx), "");
        let mut seen = Vec::new();
        for _ in 0..4 {
            press(window, &[undo], cx);
            seen.push(html(&editor, cx));
        }
        let expected = [
            "<p><strong>hi Ada</strong></p>\n",
            "<p>hi Ada</p>\n",
            "<p>hi </p>\n",
            "",
        ];
        assert_eq!(seen, expected);
        press(window, &[redo, redo, redo], cx);
        assert_eq!(html(&editor, cx), expected[0]);
    }

    #[gpui_kit::test]
    async fn an_input_method_composes_in_the_text(cx: &mut TestAppContext) {
        let (window, editor) = opened("Hé ", cx).await;
        press(window, &["end"], cx);
        cx.update_window(window, |_, window, cx| {
            editor.update(cx, |editor, cx| {
                for composed in ["k", "ka", "か"] {
                    editor.replace_and_mark_text_in_range(None, composed, None, window, cx);
                }
                assert_eq!(editor.marked_text_range(window, cx), Some(3..4));
                editor.replace_text_in_range(None, "かな", window, cx);
                assert_eq!(editor.marked_text_range(window, cx), None);
                let caret = editor.selected_text_range(false, window, cx).unwrap().range;
                assert_eq!(caret, 5..5);
            });
        })
        .unwrap();
        assert_eq!(drawn(window, &editor, cx), [text("Hé かな")]);
        press(window, &[command!("z")], cx);
        assert_eq!(drawn(window, &editor, cx), [text("Hé ")]);
    }

    #[gpui_kit::test]
    async fn marks_are_drawn_on_every_line_they_reach(cx: &mut TestAppContext) {
        let marks = [
            (0, 13, Style::Bold),
            (2, 5, Style::Italic),
            (8, 11, Style::Italic),
        ];
        let marks = marks.map(|(start, end, style)| Mark { start, end, style });
        let written = "one two\nthree\nfour https://a.example".to_owned();
        let document = Document::from_parts(written, Vec::new(), marks.into());
        let (window, editor) = opened(document, cx).await;
        let run = |text: &str, bold, italic, link| Drawn::Text {
            text: text.to_owned(),
            bold,
            italic,
            link,
        };
        assert_eq!(
            drawn(window, &editor, cx),
            [
                run("on", true, false, false),
                run("e t", true, true, false),
                run("wo", true, false, false),
                run("thr", true, true, false),
                run("ee", true, false, false),
                run("four ", false, false, false),
                run("https://a.example", false, false, true),
            ]
        );
    }

    #[gpui_kit::test]
    async fn the_text_is_laid_out_again_only_when_it_looks_different(cx: &mut TestAppContext) {
        let (window, editor) = opened("Hé ", cx).await;
        cx.update_window(window, |_, window, cx| {
            editor.update(cx, |editor, cx| {
                editor.select(0, 1, cx);
                assert!(!editor.stale);
                editor.replace_and_mark_text_in_range(None, "か", None, window, cx);
            });
        })
        .unwrap();
        frame(window, cx);
        cx.update(|cx| {
            editor.update(cx, |editor, cx| {
                assert!(!editor.stale);
                editor.move_to_end(cx);
                assert!(editor.stale, "what was composed is underlined no more");
            });
        });
    }

    #[gpui_kit::test]
    async fn the_mouse_can_move_over_text_that_was_shortened_since_it_was_drawn(cx: &mut TestAppContext) {
        let (window, editor) = opened("one two three", cx).await;
        cx.update_window(window, |_, window, cx| {
            editor.update(cx, |editor, cx| {
                let end = editor.bounds_at(editor.value().len()).unwrap().center();
                let start = editor.bounds_at(0).unwrap().center();
                let press = MouseDownEvent {
                    button: MouseButton::Left,
                    position: start,
                    click_count: 1,
                    ..MouseDownEvent::default()
                };
                editor.mouse_down(&press, window, cx);
                editor.dragged_to(end, cx);
                assert_eq!(editor.selected_range(), 0..13);
                // Three bytes each, so the end of the old text is within one of them.
                editor.replace_text_in_range(None, "かなかなか", window, cx);
                editor.dragged_to(end, cx);
                assert_eq!(editor.selected_range(), 0..12);
                editor.replace_text_in_range(None, "", window, cx);
                editor.dragged_to(end, cx);
                assert_eq!(editor.selected_range(), 0..3);
                editor.mouse_down(
                    &MouseDownEvent {
                        position: end,
                        click_count: 2,
                        ..press
                    },
                    window,
                    cx,
                );
            });
        })
        .unwrap();
    }

    #[gpui_kit::test]
    async fn the_mouse_selects_words_and_lines_and_the_arrows_follow_the_rows(cx: &mut TestAppContext) {
        let long = "word ".repeat(60);
        let (window, editor) = opened(format!("one two\n{long}\nlast"), cx).await;
        let selected = |cx: &mut TestAppContext| {
            cx.update(|cx| {
                let editor = editor.read(cx);
                editor.value()[editor.selected_range()].to_owned()
            })
        };
        let click = |count: usize, at: usize, cx: &mut TestAppContext| {
            cx.update_window(window, |_, window, cx| {
                editor.update(cx, |editor, cx| {
                    let position =
                        editor.bounds_at(at).unwrap().center() + point(theme::hairline(), Pixels::ZERO);
                    let event = MouseDownEvent {
                        button: MouseButton::Left,
                        position,
                        click_count: count,
                        ..MouseDownEvent::default()
                    };
                    editor.mouse_down(&event, window, cx);
                });
            })
            .unwrap();
            frame(window, cx);
        };
        click(2, 5, cx);
        assert_eq!(selected(cx), "two");
        click(3, 5, cx);
        assert_eq!(selected(cx), "one two");
        cx.update(|cx| {
            editor.update(cx, |editor, cx| {
                let end = editor.bounds_at(editor.value().len()).unwrap().center();
                editor.dragged_to(end, cx);
            });
        });
        assert_eq!(selected(cx), format!("one two\n{long}\nlast"));

        // Down goes through every row of the wrapped line, and End to the end of a row.
        click(1, 2, cx);
        let cursor = |cx: &mut TestAppContext| cx.update(|cx| editor.read(cx).cursor());
        press(window, &["down", "end"], cx);
        let row_end = cursor(cx);
        assert!(row_end > 8 && row_end < 8 + long.len(), "{row_end}");
        press(window, &["home"], cx);
        assert_eq!(cursor(cx), 8);
        press(window, &["down", "home"], cx);
        assert_eq!(cursor(cx), row_end + 1);
        press(window, &["up", "up"], cx);
        assert_eq!(cursor(cx), 0);
    }
}
