//! Messages as the pages of a PDF, for the printer or a file. Each message is laid out as the
//! reader does, but on white at the paper's width and never with its remote content, and is cut
//! into pages between its lines. One message is laid out and one page painted at a time.

use std::collections::{HashMap, VecDeque};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use blitz_dom::node::{ListItemLayoutPosition, TextLayout};
use blitz_dom::{BaseDocument, Node, NodeId};
use blitz_html::HtmlDocument;
use blitz_paint::paint_scene;
use blitz_traits::net::AbortController;
use krilla::geom::{Path, PathBuilder, Rect as PdfRect, Transform};
use krilla::metadata::Metadata;
use krilla::page::PageSettings;
use krilla::paint::FillRule;
use krilla::surface::Surface;
use mail_mime::SanitizedHtml;

use crate::document::text_blocks;
use crate::pdf::{Fonts, PdfPainter, Runs, line_span};
use crate::{
    Bytes, Content, Error, Paper, RENDER_STACK_BYTES, Remote, Session, document, extent, lay_out,
    panic_message, pixels, to_markdown,
};

/// White around the text, in points: 15 mm, which every printer can leave.
const MARGIN: f32 = 42.5;
/// Points per logical pixel, 96 to the inch.
const POINTS_PER_PIXEL: f32 = 0.75;
/// Plain text is laid out this many bytes at a time, so a long one takes no more memory than a
/// short one.
const TEXT_PIECE: usize = 32 << 10;
/// What must fit under a message's header for it to start on a page with room left, in logical
/// pixels: a few lines.
const UNDER_HEADER: f32 = 96.;
/// The highest table cell or button that isn't cut between two pages, in logical pixels: a row of a
/// table, not one that lays out a newsletter.
const WHOLE_BOX: f32 = 200.;
/// How far apart two edges may be and still count as one, in logical pixels.
const NEAR: f32 = 0.05;
/// Logical pixels left out at the foot of a page that ends within a message.
const HAIRLINE: f32 = 0.5;
const TRUNCATED_NOTE: &str = "This message is too long to print in full. It is cut off here.";

/// A sheet of paper, in points.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sheet {
    pub width: f32,
    pub height: f32,
}

impl Sheet {
    pub const A4: Sheet = Sheet {
        width: 595.28,
        height: 841.89,
    };
    pub const LETTER: Sheet = Sheet {
        width: 612.,
        height: 792.,
    };

    /// What fits across it, in logical pixels.
    fn content_width(self) -> f32 {
        ((self.width - MARGIN * 2.) / POINTS_PER_PIXEL).floor()
    }

    /// What fits down it, in points.
    fn content_height(self) -> f32 {
        self.height - MARGIN * 2.
    }
}

/// A message as it is printed: its subject and header lines, its body, then what is attached.
#[derive(Debug, Clone)]
pub struct Printout {
    pub subject: String,
    /// The header lines under the subject, each a name and what it says.
    pub header: Vec<(&'static str, String)>,
    pub body: PrintedBody,
    /// The names of its attachments.
    pub attachments: Vec<String>,
}

#[derive(Debug, Clone)]
pub enum PrintedBody {
    Html {
        html: Arc<SanitizedHtml>,
        /// What its `attachment:N` URLs show, as for [`crate::open`].
        images: Vec<Option<Bytes>>,
    },
    Text(String),
}

/// `messages`, one after another, as a PDF named `title` on pages of `sheet`. Its text can be
/// selected and searched, and remote pictures are never asked for. Blocking: call it off the UI
/// thread.
pub fn print(
    title: &str,
    sheet: Sheet,
    messages: impl Iterator<Item = Printout> + Send,
) -> Result<Vec<u8>, Error> {
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name("mail-print".into())
            .stack_size(RENDER_STACK_BYTES)
            .spawn_scoped(scope, || write_pdf(title, sheet, messages))
            .map_err(|error| Error(error.to_string()))?
            .join()
            .unwrap_or_else(|panic| Err(Error(panic_message(panic.as_ref()))))
    })
}

fn write_pdf(
    title: &str,
    sheet: Sheet,
    messages: impl Iterator<Item = Printout>,
) -> Result<Vec<u8>, Error> {
    let mut parts = messages.enumerate().flat_map(|(at, message)| {
        sources(message, at == 0).flat_map(move |source| source.lay_out(sheet.content_width()))
    });
    let settings = PageSettings::from_wh(sheet.width, sheet.height)
        .ok_or_else(|| Error(format!("no page is {} by {} points", sheet.width, sheet.height)))?;
    let mut pdf = krilla::Document::new();
    pdf.set_metadata(Metadata::new().title(title.to_owned()));
    let mut fonts = Fonts::default();
    let mut part = parts.next();
    while part.is_some() {
        let mut page = pdf.start_page_with(settings.clone());
        let mut surface = page.surface();
        let mut used = 0.;
        while let Some(shown) = &mut part {
            match shown.paint(&mut surface, &mut fonts, sheet.content_height(), used) {
                Painted::Whole(height) => {
                    used += height;
                    part = parts.next();
                }
                Painted::Part => break,
            }
        }
    }
    pdf.finish().map_err(|error| Error(error.to_string()))
}

/// Something to print that is laid out by itself.
struct Source {
    body: PrintedBody,
    /// Printed on a new page unless this much fits under it, in logical pixels.
    under: f32,
}

/// What `message` prints, in order: its header, its body and its attachments.
fn sources(message: Printout, first: bool) -> impl Iterator<Item = Source> {
    let markup = |html: String| PrintedBody::Html {
        html: Arc::new(SanitizedHtml {
            html,
            ..SanitizedHtml::default()
        }),
        images: Vec::new(),
    };
    let header = Source {
        body: markup(header_html(&message, first)),
        under: UNDER_HEADER,
    };
    let attachments = (!message.attachments.is_empty()).then(|| Source {
        body: markup(attachments_html(&message.attachments)),
        under: 1.,
    });
    let body: Box<dyn Iterator<Item = Source>> = match message.body {
        PrintedBody::Text(text) => {
            Box::new(text_pieces(text).map(|text| Source { body: PrintedBody::Text(text), under: 0. }))
        }
        body @ PrintedBody::Html { .. } => Box::new(std::iter::once(Source { body, under: 0. })),
    };
    std::iter::once(header).chain(body).chain(attachments)
}

fn header_html(message: &Printout, first: bool) -> String {
    let lines: String = message
        .header
        .iter()
        .map(|(name, value)| {
            format!(
                "<tr><td style=\"color:#555;padding:0 14px 3px 0;vertical-align:top;width:48px\">{name}</td>\
                 <td style=\"padding:0 0 3px\">{}</td></tr>",
                escaped(value)
            )
        })
        .collect();
    format!(
        "<div style=\"color:#000;padding:{above}px 0 18px\">\
         <div style=\"font-size:21px;font-weight:700;line-height:1.3;padding-bottom:10px\">{subject}</div>\
         <table style=\"border-collapse:collapse;font-size:13px;line-height:1.45;width:100%\">{lines}</table>\
         <div style=\"border-top:1px solid #999;margin-top:10px\"></div></div>",
        above = if first { 0 } else { 40 },
        subject = escaped(&message.subject),
    )
}

fn attachments_html(names: &[String]) -> String {
    let names: String = names
        .iter()
        .map(|name| format!("<div>{}</div>", escaped(name)))
        .collect();
    format!(
        "<div style=\"color:#000;font-size:13px;line-height:1.5;padding-top:18px\">\
         <div style=\"border-top:1px solid #999;padding-top:8px;color:#555\">Attachments</div>{names}</div>"
    )
}

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// `text` in pieces of about [`TEXT_PIECE`] bytes that end where a line does, if it has lines.
fn text_pieces(text: String) -> impl Iterator<Item = String> {
    let mut at = 0;
    std::iter::from_fn(move || {
        let rest = text.get(at..).filter(|rest| !rest.is_empty())?;
        let most = rest.floor_char_boundary(TEXT_PIECE);
        let end = match rest[..most].rfind('\n') {
            Some(line) if most < rest.len() => line + 1,
            _ => most,
        };
        at += end;
        let piece = &rest[..end];
        Some(piece.strip_suffix('\n').unwrap_or(piece).to_owned())
    })
}

impl Source {
    /// It laid out `width` logical pixels wide, and after it a note when it is cut off. HTML that Blitz
    /// can't lay out is printed as simplified text, as the reader then shows it.
    fn lay_out(self, width: f32) -> VecDeque<Part> {
        let under = self.under;
        let content = match self.body {
            PrintedBody::Html { html, images } => Content {
                html: Arc::unwrap_or_clone(html),
                images,
                remote: Remote::Blocked,
            },
            PrintedBody::Text(text) => {
                return VecDeque::from([Part::new(text_document(&text, width), width, under)]);
            }
        };
        let laid_out = catch_unwind(AssertUnwindSafe(|| {
            let fetches = AbortController::default();
            lay_out(&content, width, 1., Paper::Sheet, &Session::default(), &fetches.signal)
        }));
        match laid_out {
            Ok(Some((page, doc, _))) => {
                let mut part = Part::new(doc, width, under);
                part.flow.height = page.height;
                let note = page
                    .truncated
                    .then(|| Part::new(text_document(TRUNCATED_NOTE, width), width, 0.));
                std::iter::once(part).chain(note).collect()
            }
            Ok(None) => VecDeque::new(),
            Err(_) => text_pieces(to_markdown(&content.html.html))
                .map(|text| Part::new(text_document(&text, width), width, under))
                .collect(),
        }
    }
}

fn text_document(text: &str, width: f32) -> HtmlDocument {
    let html = format!(
        "<div style=\"color:#000;white-space:pre-wrap;font-size:14px;line-height:1.45\">{}</div>",
        escaped(text)
    );
    document(&html, pixels(width), 1., Paper::Sheet, None).0
}

/// Rows of a document that no page break may go through, in logical pixels from its top.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Span {
    pub(crate) top: f32,
    pub(crate) bottom: f32,
}

impl Span {
    /// The rows of both and of what is between them.
    pub(crate) fn with(self, other: Span) -> Span {
        Span {
            top: self.top.min(other.top),
            bottom: self.bottom.max(other.bottom),
        }
    }

    fn height(self) -> f32 {
        self.bottom - self.top
    }

    fn straddles(self, row: f32) -> bool {
        self.top < row - NEAR && self.bottom > row + NEAR
    }
}

/// The rows of a document one page shows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Slice {
    pub(crate) start: f32,
    pub(crate) end: f32,
    /// Lines that end above here are on the pages before it.
    printed: f32,
    /// The most rows a page has. A line taller than that is cut after all.
    page: f32,
}

impl Slice {
    /// Whether any of `line` is on these rows.
    pub(crate) fn shows(&self, line: Span) -> bool {
        line.top < self.end + NEAR && line.bottom > self.start - NEAR
    }

    /// Whether `line` is printed on this page. Each line that fits a page is printed on one page
    /// only, though the rows of two pages may overlap.
    pub(crate) fn prints(&self, line: Span) -> bool {
        match line.height() > self.page {
            true => self.shows(line),
            false => line.bottom > self.printed + NEAR && line.bottom <= self.end + NEAR,
        }
    }
}

/// What a document has to keep whole, and where its last ink is.
#[derive(Debug, Default)]
struct Flow {
    lines: Vec<Span>,
    /// Pictures, cells and buttons.
    boxes: Vec<Span>,
    height: f32,
}

impl Flow {
    /// Where the last page ends: at the last ink, or where the document is cut off above it.
    fn ink_end(&self) -> f32 {
        let spans = self.lines.iter().chain(&self.boxes);
        spans
            .map(|span| span.bottom)
            .fold(0., f32::max)
            .min(self.height)
    }

    /// The rows from `start` that `room` rows of a page of `page` rows take, with every line that
    /// doesn't fit left for the next page, and the row the next page starts at. `None` when they
    /// would better start on a new page.
    ///
    /// Lines that stand side by side can end at different rows, so the next page starts at the top of the
    /// highest line left, which may be above where this one ends.
    fn slice(&self, start: f32, printed: f32, room: f32, page: f32) -> Option<(Slice, f32)> {
        let fresh = room >= page - NEAR;
        let full = start + room;
        let slice = |end| Slice {
            start,
            end,
            printed,
            page,
        };
        if full >= self.height - NEAR {
            return Some((slice(self.height.max(start)), self.height));
        }
        let mut end = full;
        while let Some(cut) = self
            .boxes
            .iter()
            .filter(|span| span.straddles(end) && span.height() <= page)
            .min_by(|a, b| a.top.total_cmp(&b.top))
        {
            end = cut.top;
        }
        let next = |end| {
            self.lines
                .iter()
                .filter(|line| line.straddles(end) && line.height() <= page)
                .map(|line| line.top)
                .fold(end, f32::min)
        };
        if next(end) <= start + NEAR {
            if !fresh {
                return None;
            }
            end = full;
        }
        let next = next(end);
        let printed_past_next = self
            .lines
            .iter()
            .any(|line| slice(end).prints(*line) && line.bottom > next + NEAR);
        if !printed_past_next {
            end = next;
        }
        Some((slice(end), next))
    }
}

/// A laid-out document being printed.
struct Part {
    doc: HtmlDocument,
    /// The elements with text, where each starts it, and the rows it takes.
    texts: Vec<(NodeId, (f32, f32), Span)>,
    /// The list items with a marker beside them, and where each starts it.
    markers: Vec<(NodeId, (f32, f32))>,
    flow: Flow,
    /// Its width with everything that sticks out at its side, in logical pixels.
    width: f32,
    /// What it is shrunk by to fit the paper.
    fit: f32,
    under: f32,
    /// The row the next page starts at.
    at: f32,
    /// The row up to which every line has been printed.
    printed: f32,
    pictures: HashMap<(u64, u32, u32), krilla::image::Image>,
}

enum Painted {
    /// All that was left of it, this many points high.
    Whole(f32),
    /// It goes on, or starts, on the next page.
    Part,
}

impl Part {
    fn new(doc: HtmlDocument, width: f32, under: f32) -> Part {
        let extent = extent(&doc, 1.);
        let mut flow = Flow {
            boxes: boxes(&doc),
            height: extent.height,
            ..Flow::default()
        };
        let mut texts = Vec::new();
        for (node, text) in text_blocks(&doc) {
            let origin = text_origin(node, text);
            let first = flow.lines.len();
            let lines = text.layout.lines();
            flow.lines
                .extend(lines.filter_map(|line| line_span(&line, origin.1)));
            let rows = flow.lines[first..].iter().copied().reduce(Span::with);
            texts.extend(rows.map(|rows| (node.id, origin, rows)));
        }
        let wide = extent.right.max(width);
        Part {
            markers: markers(&doc),
            doc,
            texts,
            flow,
            width: wide,
            fit: width / wide,
            under,
            at: 0.,
            printed: f32::NEG_INFINITY,
            pictures: HashMap::new(),
        }
    }

    /// Paints what fits under the `used` points of a page `page` points high.
    fn paint(&mut self, surface: &mut Surface<'_>, fonts: &mut Fonts, page: f32, used: f32) -> Painted {
        let points = POINTS_PER_PIXEL * self.fit;
        let (page, room) = (page / points, (page - used) / points);
        let wanted = match self.under > 0. {
            true => (self.flow.height + self.under).min(page),
            false => 1.,
        };
        if used > 0. && self.at == 0. && room < wanted {
            return Painted::Part;
        }
        let Some((slice, next)) = self.flow.slice(self.at, self.printed, room, page) else {
            return Painted::Part;
        };
        let height = slice.end - slice.start;
        let whole = next >= self.flow.ink_end() - NEAR;
        // A box moved to the next page starts on the row this one ends at, which would show as a hairline.
        let clip = height - if whole { 0. } else { HAIRLINE };
        if let Some(rows) = rectangle(self.width, clip) {
            surface.push_transform(&Transform::from_row(
                points,
                0.,
                0.,
                points,
                MARGIN,
                MARGIN + used,
            ));
            surface.push_clip_path(&rows, &FillRule::NonZero);
            self.paint_slice(surface, fonts, &slice, points);
            surface.pop();
            surface.pop();
        }
        if whole {
            return Painted::Whole(height * points);
        }
        self.at = next;
        self.printed = slice.end;
        Painted::Part
    }

    fn paint_slice(&mut self, surface: &mut Surface<'_>, fonts: &mut Fonts, slice: &Slice, points: f32) {
        let mut runs = Runs::default();
        for (node, origin, _) in self.texts.iter().filter(|(_, _, rows)| slice.shows(*rows)) {
            if let Some(text) = text_layout(&self.doc, *node) {
                runs.add(&text.layout, &text.text, *origin, slice);
            }
        }
        for (node, origin) in &self.markers {
            runs.add_marker(&self.doc, *node, *origin, slice);
        }
        self.doc.set_viewport_scroll(blitz_dom::Point {
            x: 0.,
            y: f64::from(slice.start),
        });
        let mut painter = PdfPainter {
            surface,
            fonts,
            pictures: &mut self.pictures,
            runs: &runs,
            slice,
            scale: f64::from(points),
            layers: Vec::new(),
        };
        let (width, height) = (self.width.ceil(), (slice.end - slice.start).ceil());
        paint_scene(
            &mut painter,
            &mut self.doc,
            1.,
            pixels(width),
            pixels(height),
            0,
            0,
        );
    }
}

fn rectangle(width: f32, height: f32) -> Option<Path> {
    let mut path = PathBuilder::new();
    path.push_rect(PdfRect::from_xywh(0., 0., width, height)?);
    path.finish()
}

fn text_layout(doc: &BaseDocument, node: NodeId) -> Option<&TextLayout> {
    doc.get_node(node)?.element_data()?.inline_layout_data.as_deref()
}

/// Where `node` starts `text`, in logical pixels on the page.
fn text_origin(node: &Node, text: &TextLayout) -> (f32, f32) {
    let content = node.final_layout();
    let origin = node.absolute_position(
        content.border.left + content.padding.left + text.content_box_subpixel_offset.x,
        content.border.top + content.padding.top + text.content_box_subpixel_offset.y + text.block_offset,
    );
    (origin.x, origin.y)
}

/// The list items of `doc` whose marker stands beside their text, on a line with its first.
fn markers(doc: &HtmlDocument) -> Vec<(NodeId, (f32, f32))> {
    let baseline = |layout: &parley::Layout<_>| Some(layout.lines().next()?.metrics().baseline);
    doc.query_selector_all("li")
        .unwrap_or_default()
        .into_iter()
        .filter_map(|id| {
            let node = doc.get_node(id)?;
            let item = node.element_data()?.list_item_data.as_deref()?;
            let ListItemLayoutPosition::Outside(marker) = &item.position else {
                return None;
            };
            let origin = match text_layout(doc, id) {
                Some(text) => {
                    let (x, y) = text_origin(node, text);
                    let first = baseline(&text.layout).zip(baseline(marker));
                    (x, y + first.map_or(0., |(text, marker)| text - marker))
                }
                None => {
                    let content = node.final_layout();
                    let origin = node.absolute_position(
                        content.border.left + content.padding.left,
                        content.border.top + content.padding.top,
                    );
                    (origin.x, origin.y)
                }
            };
            Some((id, origin))
        })
        .collect()
}

/// The rows of what a page break leaves whole where it can: the pictures of `doc`, and the cells and
/// buttons no higher than [`WHOLE_BOX`].
fn boxes(doc: &HtmlDocument) -> Vec<Span> {
    doc.query_selector_all("img, td, th, a")
        .unwrap_or_default()
        .into_iter()
        .filter_map(|id| {
            let node = doc.get_node(id)?;
            let picture = node.element_data()?.raster_image_data().is_some();
            let height = node.final_layout().size.height;
            // Blitz paints a box from the whole pixel it starts on.
            let top = node.absolute_position(0., 0.).y.floor();
            (height > 0. && (picture || height <= WHOLE_BOX)).then_some(Span {
                top,
                bottom: top + height,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cut_off_document_ends_where_it_is_cut() {
        let line = |top: f32| Span {
            top,
            bottom: top + 20.,
        };
        let flow = Flow {
            lines: vec![line(0.), line(500.)],
            boxes: Vec::new(),
            height: 100.,
        };
        let (_, next) = flow.slice(0., f32::NEG_INFINITY, 200., 200.).unwrap();
        assert!(
            next >= flow.ink_end() - NEAR,
            "the page after the last one would never end"
        );
    }
}
