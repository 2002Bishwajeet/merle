//! Where each line of the text is drawn: shaped, wrapped to the width, and placed under the one before it.

use std::collections::HashMap;
use std::iter::Peekable;
use std::ops::Range;

use engine::document::{Block, Document, LINE_BREAK, Style};
use gpui_kit::{
    Bounds, Font, FontStyle, FontWeight, Hsla, Pixels, Point, SharedString, Size, TextRun, UnderlineStyle,
    Window, WrappedLine, point, size,
};

use super::Picture;
use crate::theme;

/// How the text is drawn.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Look {
    pub font: Font,
    pub size: Pixels,
    pub line_height: Pixels,
    pub text: Hsla,
    /// Of quoted lines, and of the marks before list items.
    pub muted: Hsla,
    pub link: Hsla,
    pub misspelt: UnderlineStyle,
}

/// What is drawn over the text besides its marks, by the bytes it covers.
#[derive(Debug, Default)]
pub(super) struct Overlays<'a> {
    pub links: &'a [Range<usize>],
    pub misspelt: &'a [Range<usize>],
    /// The text an input method is still composing.
    pub composed: Option<&'a Range<usize>>,
}

/// What a [`Line`] was laid out from: the same again needs no shaping.
#[derive(Debug, PartialEq)]
struct Source {
    text: String,
    runs: Vec<TextRun>,
    /// Where the images are, and the room they take.
    images: Vec<(usize, Size<Pixels>)>,
}

/// Text or an image, on rows of its own within its line.
#[derive(Debug)]
pub(super) enum Piece {
    Text(WrappedLine),
    Image { content_id: String, size: Size<Pixels> },
}

#[derive(Debug)]
pub(super) struct Placed {
    /// Its bytes in the line.
    pub range: Range<usize>,
    /// How far under the top of the line it starts.
    pub top: Pixels,
    pub height: Pixels,
    pub piece: Piece,
}

#[derive(Debug)]
pub(super) struct Line {
    pub range: Range<usize>,
    pub block: Block,
    pub number: usize,
    pub top: Pixels,
    pub height: Pixels,
    pub pieces: Vec<Placed>,
    source: Source,
}

impl Line {
    pub fn indent(&self) -> Pixels {
        indent(self.block)
    }

    /// Its text in the stretches that look the same, and the runs those are drawn with, for tests.
    #[cfg(test)]
    pub fn stretches(&self) -> impl Iterator<Item = (&str, &TextRun)> {
        let mut at = 0;
        self.source.runs.iter().map(move |run| {
            let start = at;
            at += run.len;
            (&self.source.text[start..at], run)
        })
    }
}

#[derive(Debug)]
pub(super) struct Layout {
    pub width: Pixels,
    pub look: Look,
    pub lines: Vec<Line>,
}

fn indent(block: Block) -> Pixels {
    match block {
        Block::Paragraph => Pixels::ZERO,
        Block::Bullet | Block::Number => theme::list_indent(),
        Block::Quote => theme::quote_indent(),
    }
}

/// `natural` scaled down to what an image in the text may take of `width`.
fn shown(natural: Size<Pixels>, width: Pixels) -> Size<Pixels> {
    let room = size(width, theme::inline_image_height());
    let scale = (room.width / natural.width)
        .min(room.height / natural.height)
        .min(1.);
    size(natural.width * scale, natural.height * scale)
}

/// Where the rows of `line` start, in its text.
fn row_starts(line: &WrappedLine) -> impl Iterator<Item = usize> {
    let starts = line.wrap_boundaries().iter().map(|wrap| {
        let glyph = &line.unwrapped_layout.runs[wrap.run_ix].glyphs[wrap.glyph_ix];
        glyph.index
    });
    std::iter::once(0).chain(starts)
}

/// The row of `line` that `offset` is on, and that row's bytes.
fn row_of(line: &WrappedLine, offset: usize) -> (usize, Range<usize>) {
    let mut row = (0, 0..line.len());
    for (index, start) in row_starts(line).enumerate().skip(1) {
        if start > offset {
            row.1.end = start;
            break;
        }
        row = (index, start..line.len());
    }
    row
}

fn rows_high(rows: usize, line_height: Pixels) -> Pixels {
    line_height * f32::from(u16::try_from(rows).unwrap_or(u16::MAX))
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind<'a> {
    Marked(&'a Style),
    Linked,
    Misspelt,
    Composed,
}

/// The bytes that something is drawn over.
#[derive(Debug)]
struct Cover<'a> {
    range: Range<usize>,
    kind: Kind<'a>,
}

/// All that is drawn over `document`, by where it starts.
fn covers<'a>(document: &'a Document, overlays: &Overlays<'a>) -> Vec<Cover<'a>> {
    let marks = document.marks().iter().map(|mark| Cover {
        range: mark.start..mark.end,
        kind: Kind::Marked(&mark.style),
    });
    let each = |ranges: &'a [Range<usize>], kind| {
        ranges.iter().map(move |range| Cover {
            range: range.clone(),
            kind,
        })
    };
    let mut covers: Vec<_> = marks
        .chain(each(overlays.links, Kind::Linked))
        .chain(each(overlays.misspelt, Kind::Misspelt))
        .chain(each(
            overlays.composed.map_or(&[], std::slice::from_ref),
            Kind::Composed,
        ))
        .collect();
    covers.sort_by_key(|cover| cover.range.start);
    covers
}

/// Finds the covers of one part of the text after another without looking at all of them for each.
struct Walk<'a, I: Iterator<Item = &'a Cover<'a>>> {
    ahead: Peekable<I>,
    over: Vec<&'a Cover<'a>>,
}

impl<'a, I: Iterator<Item = &'a Cover<'a>>> Walk<'a, I> {
    /// Over `covers`, by where they start.
    fn new(covers: impl IntoIterator<IntoIter = I>) -> Self {
        Self {
            ahead: covers.into_iter().peekable(),
            over: Vec::new(),
        }
    }

    /// The covers that reach into `part`, which starts no earlier than the last one ended.
    fn to(&mut self, part: &Range<usize>) -> &[&'a Cover<'a>] {
        while let Some(cover) = self.ahead.next_if(|cover| cover.range.start < part.end) {
            self.over.push(cover);
        }
        self.over.retain(|cover| cover.range.end > part.start);
        &self.over
    }
}

/// The runs of the bytes `part` with `over` drawn over them, one for each stretch that looks the same.
fn runs<'a>(part: &Range<usize>, block: Block, over: &[&'a Cover<'a>], look: &Look) -> Vec<TextRun> {
    let mut cuts: Vec<usize> = over
        .iter()
        .flat_map(|cover| [cover.range.start, cover.range.end])
        .map(|cut| cut.clamp(part.start, part.end))
        .chain([part.start, part.end])
        .collect();
    cuts.sort_unstable();
    cuts.dedup();
    let straight = |color| UnderlineStyle {
        thickness: theme::hairline(),
        color: Some(color),
        wavy: false,
    };
    let color = match block {
        Block::Quote => look.muted,
        Block::Paragraph | Block::Bullet | Block::Number => look.text,
    };
    let mut walk = Walk::new(over.iter().copied());
    cuts.windows(2)
        .map(|cut| {
            let over = walk.to(&(cut[0]..cut[1]));
            let has = |kind: Kind<'_>| over.iter().any(|cover| cover.kind == kind);
            let linked = has(Kind::Linked);
            let color = if linked { look.link } else { color };
            let mut font = look.font.clone();
            if has(Kind::Marked(&Style::Bold)) {
                font.weight = FontWeight::SEMIBOLD;
            }
            if has(Kind::Marked(&Style::Italic)) {
                font.style = FontStyle::Italic;
            }
            let underline = if has(Kind::Composed) {
                Some(straight(color))
            } else if has(Kind::Misspelt) {
                Some(look.misspelt)
            } else {
                linked.then(|| straight(color))
            };
            TextRun {
                len: cut[1] - cut[0],
                font,
                color,
                background_color: None,
                underline,
                strikethrough: None,
            }
        })
        .collect()
}

/// What `runs` are of the bytes `part` of theirs.
fn runs_within(runs: &[TextRun], part: &Range<usize>) -> Vec<TextRun> {
    let mut end = 0;
    let within = runs.iter().filter_map(|run| {
        let start = end;
        end += run.len;
        let len = end.min(part.end).saturating_sub(start.max(part.start));
        (len > 0).then(|| TextRun { len, ..run.clone() })
    });
    within.collect()
}

impl Layout {
    /// Lays `document` out over `width`, taking the lines that didn't change from `before`.
    pub fn new(
        document: &Document,
        overlays: &Overlays<'_>,
        pictures: &HashMap<String, Picture>,
        look: Look,
        width: Pixels,
        before: Option<Layout>,
        window: &Window,
    ) -> Self {
        let text = document.as_str();
        let mut before = before
            .filter(|before| before.width == width && before.look == look)
            .map_or_else(Vec::new, |before| before.lines);
        let covers = covers(document, overlays);
        let mut walk = Walk::new(&covers);
        let mut lines: Vec<Line> = document
            .lines()
            .map(|line| {
                let written = &text[line.range.clone()];
                let room = width - indent(line.block);
                let mut images = Vec::new();
                let mut pieces = Vec::new();
                let over = walk.to(&line.range);
                for cover in over {
                    if let Kind::Marked(Style::Image { content_id, .. }) = cover.kind {
                        let range = cover.range.start - line.range.start..cover.range.end - line.range.start;
                        let size = shown(super::natural_size(pictures.get(content_id)), room);
                        images.push((range.start, size));
                        pieces.push(Placed {
                            range,
                            top: Pixels::ZERO,
                            height: Pixels::ZERO,
                            piece: Piece::Image {
                                content_id: content_id.clone(),
                                size,
                            },
                        });
                    }
                }
                Line {
                    block: line.block,
                    number: line.number,
                    top: Pixels::ZERO,
                    height: Pixels::ZERO,
                    source: Source {
                        text: written.to_owned(),
                        runs: runs(&line.range, line.block, over, &look),
                        images,
                    },
                    range: line.range,
                    pieces,
                }
            })
            .collect();

        let same = |(line, old): &(&Line, &Line)| line.source == old.source && line.block == old.block;
        let kept_first = lines.iter().zip(&before).take_while(same).count();
        let rest = lines.len().min(before.len()) - kept_first;
        let kept_last = lines
            .iter()
            .rev()
            .zip(before.iter().rev())
            .take(rest)
            .take_while(same)
            .count();
        let changed = kept_first..lines.len() - kept_last;
        let moved_by = before.len().abs_diff(lines.len());
        let grew = lines.len() >= before.len();
        let mut top = Pixels::ZERO;
        for (index, line) in lines.iter_mut().enumerate() {
            line.top = top;
            if changed.contains(&index) {
                let shaped = shape(
                    &line.source,
                    std::mem::take(&mut line.pieces),
                    width - indent(line.block),
                    &look,
                    window,
                );
                (line.pieces, line.height) = shaped;
            } else {
                let old = match (index < kept_first, grew) {
                    (true, _) => index,
                    (false, true) => index - moved_by,
                    (false, false) => index + moved_by,
                };
                let old = &mut before[old];
                let ids = std::mem::take(&mut line.pieces);
                line.pieces = std::mem::take(&mut old.pieces);
                line.height = old.height;
                rename_images(&mut line.pieces, ids);
            }
            top += line.height;
        }
        Self { width, look, lines }
    }

    pub fn height(&self) -> Pixels {
        self.lines
            .last()
            .map_or(self.look.line_height, |line| line.top + line.height)
    }

    /// The line `offset` is on.
    fn line(&self, offset: usize) -> Option<&Line> {
        self.lines
            .get(self.lines.partition_point(|line| line.range.end < offset))
    }

    /// The line and the piece of it that `offset` is in, or at the end of.
    fn placed(&self, offset: usize) -> Option<(&Line, &Placed)> {
        let line = self.line(offset)?;
        let within = offset.saturating_sub(line.range.start);
        let placed = line.pieces.iter().find(|placed| within <= placed.range.end)?;
        Some((line, placed))
    }

    /// Where the caret stands at `offset`: a line high, or as high as the image beside it.
    pub fn caret(&self, offset: usize) -> Option<Bounds<Pixels>> {
        let (line, placed) = self.placed(offset)?;
        let within = offset - line.range.start;
        let (x, y, height) = match &placed.piece {
            Piece::Text(text) => {
                let within = within.saturating_sub(placed.range.start);
                let (row, bytes) = row_of(text, within);
                let layout = &text.unwrapped_layout;
                let x = layout.x_for_index(within) - layout.x_for_index(bytes.start);
                (x, rows_high(row, self.look.line_height), self.look.line_height)
            }
            Piece::Image { size, .. } if within > placed.range.start => {
                (size.width, Pixels::ZERO, placed.height)
            }
            Piece::Image { .. } => (Pixels::ZERO, Pixels::ZERO, placed.height),
        };
        let origin = point(line.indent() + x, line.top + placed.top + y);
        Some(Bounds::new(origin, size(Pixels::ZERO, height)))
    }

    /// The offset nearest to `at`.
    pub fn offset_at(&self, at: Point<Pixels>) -> usize {
        let line = self.lines.iter().find(|line| at.y < line.top + line.height);
        let Some(line) = line.or_else(|| self.lines.last()) else {
            return 0;
        };
        let y = at.y - line.top;
        let placed = line.pieces.iter().find(|placed| y < placed.top + placed.height);
        let Some(placed) = placed.or_else(|| line.pieces.last()) else {
            return line.range.start;
        };
        let x = at.x - line.indent();
        let start = line.range.start + placed.range.start;
        match &placed.piece {
            Piece::Image { size, .. } if x > size.width / 2. => line.range.start + placed.range.end,
            Piece::Image { .. } => start,
            Piece::Text(text) => {
                let mut rows = row_starts(text).enumerate();
                let y = y - placed.top;
                let below = |(row, _): &(usize, usize)| y < rows_high(row + 1, self.look.line_height);
                let row = rows.find(below).or_else(|| row_starts(text).enumerate().last());
                let (_, bytes) = row_of(text, row.map_or(0, |(_, start)| start));
                let layout = &text.unwrapped_layout;
                let found = layout.closest_index_for_x(x + layout.x_for_index(bytes.start));
                // The end of a row that wraps is the start of the next one.
                let last = if bytes.end < text.len() {
                    text.text[bytes.clone()]
                        .char_indices()
                        .next_back()
                        .map_or(bytes.start, |(at, _)| bytes.start + at)
                } else {
                    bytes.end
                };
                start + found.clamp(bytes.start, last)
            }
        }
    }

    /// The start and the end of the row `offset` is on.
    pub fn row(&self, offset: usize) -> Range<usize> {
        let Some(caret) = self.caret(offset) else {
            return offset..offset;
        };
        let y = caret.center().y;
        self.offset_at(point(Pixels::ZERO, y))..self.offset_at(point(Pixels::MAX, y))
    }

    /// What to fill behind the text for `range` to read as selected: to the edge where it goes on.
    pub fn selected(&self, range: &Range<usize>) -> Vec<Bounds<Pixels>> {
        let mut filled = Vec::new();
        for line in &self.lines {
            if line.range.end < range.start || line.range.start >= range.end {
                continue;
            }
            for placed in &line.pieces {
                let start = line.range.start + placed.range.start;
                let end = line.range.start + placed.range.end;
                if end < range.start || start >= range.end {
                    continue;
                }
                let origin = point(line.indent(), line.top + placed.top);
                let edge = self.width - line.indent();
                let text = match &placed.piece {
                    Piece::Text(text) => text,
                    Piece::Image { size: shown, .. } if end > range.start => {
                        filled.push(Bounds::new(origin, size(shown.width, placed.height)));
                        continue;
                    }
                    Piece::Image { .. } => continue,
                };
                let layout = &text.unwrapped_layout;
                let from = range.start.max(start) - start;
                let to = range.end.min(end) - start;
                let ((first, _), (last, _)) = (row_of(text, from), row_of(text, to));
                for (row, row_start) in row_starts(text).enumerate().take(last + 1).skip(first) {
                    let x = |at: usize| layout.x_for_index(at) - layout.x_for_index(row_start);
                    let left = if row == first { x(from) } else { Pixels::ZERO };
                    let goes_on = row < last || range.end > end;
                    let right = if goes_on { edge } else { x(to) };
                    if right > left {
                        filled.push(Bounds::new(
                            origin + point(left, rows_high(row, self.look.line_height)),
                            size(right - left, self.look.line_height),
                        ));
                    }
                }
            }
        }
        filled
    }
}

/// Gives the images of `pieces` the Content-IDs of `ids`: the pieces come from a line that read the same.
fn rename_images(pieces: &mut [Placed], ids: Vec<Placed>) {
    let shown = pieces
        .iter_mut()
        .filter(|placed| matches!(placed.piece, Piece::Image { .. }));
    for (placed, id) in shown.zip(ids) {
        placed.piece = id.piece;
    }
}

/// The pieces of the line `source`, and how high they are together. `images` are those in it.
fn shape(
    source: &Source,
    images: Vec<Placed>,
    width: Pixels,
    look: &Look,
    window: &Window,
) -> (Vec<Placed>, Pixels) {
    let text = &source.text;
    let mut pieces = Vec::new();
    let mut height = Pixels::ZERO;
    let mut place = |range: Range<usize>, tall: Pixels, piece: Piece| {
        pieces.push(Placed {
            range,
            top: height,
            height: tall,
            piece,
        });
        height += tall;
    };
    let place_text = |range: Range<usize>, place: &mut dyn FnMut(Range<usize>, Pixels, Piece)| {
        let shown = SharedString::from(text[range.clone()].replace(LINE_BREAK, "\n"));
        let runs = runs_within(&source.runs, &range);
        let shaped = window
            .text_system()
            .shape_text(shown, look.size, &runs, Some(width), None);
        let mut start = range.start;
        for line in shaped.unwrap_or_default() {
            let end = start + line.len();
            let tall = line.size(look.line_height).height;
            place(start..end, tall, Piece::Text(line));
            start = end + LINE_BREAK.len_utf8();
        }
    };
    let mut at = 0;
    for image in images {
        if image.range.start > at {
            place_text(at..image.range.start, &mut place);
        }
        at = image.range.end;
        if let Piece::Image { size, .. } = &image.piece {
            let tall = size.height + theme::inline_image_margin() * 2.;
            place(image.range, tall, image.piece);
        }
    }
    if at < text.len() || at == 0 {
        place_text(at..text.len(), &mut place);
    }
    (pieces, height)
}
