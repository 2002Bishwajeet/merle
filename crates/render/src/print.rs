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
use mail_mime::{SanitizedHtml, escape_html, html_pieces};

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
/// HTML longer than this is laid out about as many bytes at a time, where its layout can be cut.
const HTML_PIECE: usize = 64 << 10;
/// White between two messages on a page, in logical pixels.
const BETWEEN: f32 = 40.;
/// What must fit under a message's header for it to start on a page with room left, in logical
/// pixels: a few lines.
const UNDER_HEADER: f32 = 96.;
/// The highest table cell or button that isn't cut between two pages, in logical pixels: a row of a
/// table, not one that lays out a newsletter.
const WHOLE_BOX: f32 = 200.;
/// How far apart two edges may be and still count as one, in logical pixels.
const NEAR: f32 = 0.05;
/// Logical pixels left out at the foot of a page that ends within a message: a box moved to the next
/// page starts on that row, which would show as a hairline.
const HAIRLINE: f32 = 0.5;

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
    pub header: Vec<(String, String)>,
    pub body: PrintedBody,
    /// The names of its attachments.
    pub attachments: Vec<String>,
}

/// What a printed page says of itself, in the language of the app.
#[derive(Debug, Clone, Copy)]
pub struct Words<'w> {
    /// Over the names of a message's attachments.
    pub attachments: &'w str,
    /// Where a message too long to print is cut.
    pub cut: &'w str,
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
    words: Words<'_>,
    messages: impl Iterator<Item = Printout> + Send,
) -> Result<Vec<u8>, Error> {
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name("mail-print".into())
            .stack_size(RENDER_STACK_BYTES)
            .spawn_scoped(scope, || write_pdf(title, sheet, words, messages))
            .map_err(|error| Error(error.to_string()))?
            .join()
            .unwrap_or_else(|panic| Err(Error(panic_message(panic.as_ref()))))
    })
}

fn write_pdf(
    title: &str,
    sheet: Sheet,
    words: Words<'_>,
    messages: impl Iterator<Item = Printout>,
) -> Result<Vec<u8>, Error> {
    let mut parts = messages
        .flat_map(|message| sources(message, words.attachments))
        .flat_map(|source| source.lay_out(sheet.content_width(), words.cut));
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
                Painted::Whole(filled) => {
                    used = filled;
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
    /// White above it, unless it starts a page, in logical pixels.
    above: f32,
    /// Printed on a new page unless this much fits under it, in logical pixels.
    under: f32,
}

/// What `message` prints, in order: its header, its body and its attachments under their `heading`.
fn sources(message: Printout, heading: &str) -> impl Iterator<Item = Source> {
    let markup = |html: String| PrintedBody::Html {
        html: Arc::new(SanitizedHtml {
            html,
            ..SanitizedHtml::default()
        }),
        images: Vec::new(),
    };
    let header = Source {
        body: markup(header_html(&message)),
        above: BETWEEN,
        under: UNDER_HEADER,
    };
    let attachments = (!message.attachments.is_empty()).then(|| Source {
        body: markup(attachments_html(heading, &message.attachments)),
        above: 18.,
        under: 1.,
    });
    let body = |body| Source {
        body,
        above: 0.,
        under: 0.,
    };
    let body: Box<dyn Iterator<Item = Source>> = match message.body {
        PrintedBody::Text(text) => Box::new(text_pieces(text).map(PrintedBody::Text).map(body)),
        PrintedBody::Html { html, images } => {
            let mut html = Arc::unwrap_or_clone(html);
            let whole = std::mem::take(&mut html.html);
            let pieces = html_pieces(whole, HTML_PIECE).map(move |piece| PrintedBody::Html {
                html: Arc::new(SanitizedHtml {
                    html: piece,
                    ..html.clone()
                }),
                images: images.clone(),
            });
            Box::new(pieces.map(body))
        }
    };
    std::iter::once(header).chain(body).chain(attachments)
}

fn header_html(message: &Printout) -> String {
    let lines: String = message
        .header
        .iter()
        .map(|(name, value)| {
            format!(
                "<tr><td style=\"color:#555;padding:0 14px 3px 0;vertical-align:top;width:48px\">{}</td>\
                 <td style=\"padding:0 0 3px\">{}</td></tr>",
                escape_html(name),
                escape_html(value)
            )
        })
        .collect();
    format!(
        "<div style=\"color:#000;padding-bottom:18px\">\
         <div style=\"font-size:21px;font-weight:700;line-height:1.3;padding-bottom:10px\">{subject}</div>\
         <table style=\"border-collapse:collapse;font-size:13px;line-height:1.45;width:100%\">{lines}</table>\
         <div style=\"border-top:1px solid #999;margin-top:10px\"></div></div>",
        subject = escape_html(&message.subject),
    )
}

fn attachments_html(heading: &str, names: &[String]) -> String {
    let names: String = names
        .iter()
        .map(|name| format!("<div>{}</div>", escape_html(name)))
        .collect();
    format!(
        "<div style=\"color:#000;font-size:13px;line-height:1.5\">\
         <div style=\"border-top:1px solid #999;padding-top:8px;color:#555\">{heading}</div>{names}</div>",
        heading = escape_html(heading),
    )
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
    /// It laid out `width` logical pixels wide, and after it the note `cut` when it is cut off. HTML that Blitz
    /// can't lay out is printed as simplified text, as the reader then shows it.
    fn lay_out(self, width: f32, cut: &str) -> VecDeque<Part> {
        let (above, under) = (self.above, self.under);
        let content = match self.body {
            PrintedBody::Html { html, images } => Content {
                html: Arc::unwrap_or_clone(html),
                images,
                remote: Remote::Blocked,
            },
            PrintedBody::Text(text) => {
                return VecDeque::from([Part::text(&text, width, above, under)]);
            }
        };
        let laid_out = catch_unwind(AssertUnwindSafe(|| {
            let fetches = AbortController::default();
            lay_out(
                &content,
                width,
                1.,
                Paper::Sheet,
                &Session::default(),
                &fetches.signal,
            )
        }));
        match laid_out {
            Ok(Some((page, doc, _))) => {
                let mut part = Part::new(doc, width, above, under);
                if page.truncated {
                    part.flow.height = page.height;
                }
                let note = page.truncated.then(|| Part::text(cut, width, 0., 0.));
                std::iter::once(part).chain(note).collect()
            }
            Ok(None) => VecDeque::new(),
            Err(_) => text_pieces(to_markdown(&content.html.html, cut))
                .map(|text| Part::text(&text, width, above, under))
                .collect(),
        }
    }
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
        spans.map(|span| span.bottom).fold(0., f32::max).min(self.height)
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
        let above_cut = |spans: &[Span], row| {
            spans
                .iter()
                .filter(|span| span.straddles(row) && span.height() <= page)
                .map(|span| span.top)
                .fold(row, f32::min)
        };
        let next = |end| above_cut(&self.lines, end);
        let mut end = full;
        loop {
            let moved = next(end);
            let uncut = match above_cut(&self.boxes, moved) {
                top if top < moved => top,
                _ => above_cut(&self.boxes, end),
            };
            if uncut >= end {
                break;
            }
            end = uncut;
        }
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
    above: f32,
    under: f32,
    /// The row the next page starts at.
    at: f32,
    /// The row up to which every line has been printed.
    printed: f32,
    pictures: HashMap<(u64, u32, u32), krilla::image::Image>,
}

enum Painted {
    /// All that was left of it, down to this many points from the top of the page.
    Whole(f32),
    /// It goes on, or starts, on the next page.
    Part,
}

impl Part {
    /// Plain `text`, laid out `width` logical pixels wide.
    fn text(text: &str, width: f32, above: f32, under: f32) -> Part {
        let html = format!(
            "<div style=\"color:#000;white-space:pre-wrap;font-size:14px;line-height:1.45\">{}</div>",
            escape_html(text)
        );
        let (doc, _) = document(&html, pixels(width), 1., Paper::Sheet, None);
        Part::new(doc, width, above, under)
    }

    fn new(doc: HtmlDocument, width: f32, above: f32, under: f32) -> Part {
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
        // Letters may reach below their line box, and so below the document.
        let last_lines = flow.lines.iter().filter(|line| line.top < extent.height);
        flow.height = last_lines.map(|line| line.bottom).fold(extent.height, f32::max);
        let wide = extent.right.max(width);
        Part {
            markers: markers(&doc),
            doc,
            texts,
            flow,
            width: wide,
            fit: width / wide,
            above,
            under,
            at: 0.,
            printed: f32::NEG_INFINITY,
            pictures: HashMap::new(),
        }
    }

    /// Paints what fits under the `used` points of a page `page` points high, and returns how many are
    /// used then.
    fn paint(&mut self, surface: &mut Surface<'_>, fonts: &mut Fonts, page: f32, used: f32) -> Painted {
        let starts = self.at == 0.;
        let used = match starts && used > 0. {
            true => used + self.above * POINTS_PER_PIXEL,
            false => used,
        };
        let points = POINTS_PER_PIXEL * self.fit;
        let (page, room) = (page / points, (page - used) / points);
        let wanted = match self.under > 0. {
            true => (self.flow.height + self.under).min(page),
            false => 1.,
        };
        if used > 0. && starts && room < wanted {
            return Painted::Part;
        }
        let Some((slice, next)) = self.flow.slice(self.at, self.printed, room, page) else {
            return Painted::Part;
        };
        let height = slice.end - slice.start;
        let whole = next >= self.flow.ink_end() - NEAR;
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
            return Painted::Whole(used + height * points);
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
    let offset = text.content_box_subpixel_offset;
    content_origin(node, offset.x, offset.y + text.block_offset)
}

/// The point `x` and `y` into the content box of `node`, in logical pixels on the page.
fn content_origin(node: &Node, x: f32, y: f32) -> (f32, f32) {
    let content = node.final_layout();
    let origin = node.absolute_position(
        content.border.left + content.padding.left + x,
        content.border.top + content.padding.top + y,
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
                None => content_origin(node, 0., 0.),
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
    use std::fmt::Write as _;
    use std::sync::atomic::Ordering;
    use std::time::Duration;

    use lopdf::content::Content as Operations;

    use super::*;
    use crate::net::tests::{GREEN_PNG, image_server};

    const WORDS: Words = Words {
        attachments: "Attachments",
        cut: "The rest is left out.",
    };

    fn html(html: &str, images: Vec<Option<Bytes>>) -> PrintedBody {
        PrintedBody::Html {
            html: Arc::new(mail_mime::sanitize_html(html, &[])),
            images,
        }
    }

    fn message(subject: &str, body: PrintedBody) -> Printout {
        Printout {
            subject: subject.to_owned(),
            header: vec![
                ("From".to_owned(), "Ada Lovelace <ada@example.org>".to_owned()),
                ("To".to_owned(), "Grace Hopper <grace@example.org>".to_owned()),
                ("Date".to_owned(), "Tuesday 8 December 2026, 18:00".to_owned()),
            ],
            body,
            attachments: Vec::new(),
        }
    }

    fn printed(messages: Vec<Printout>) -> lopdf::Document {
        let pdf = print("Test", Sheet::A4, WORDS, messages.into_iter()).unwrap();
        lopdf::Document::load_mem(&pdf).unwrap()
    }

    /// The text of each page, its spaces and line breaks as single spaces.
    fn pages(pdf: &lopdf::Document) -> Vec<String> {
        pdf.get_pages()
            .keys()
            .map(|page| {
                let text = pdf.extract_text(&[*page]).unwrap();
                text.split_whitespace().collect::<Vec<_>>().join(" ")
            })
            .collect()
    }

    fn in_order(text: &str, wanted: &[&str]) -> bool {
        let mut rest = text;
        wanted.iter().all(|wanted| match rest.split_once(wanted) {
            Some((_, after)) => {
                rest = after;
                true
            }
            None => false,
        })
    }

    fn numbered(lines: usize) -> String {
        (0..lines).fold(String::new(), |mut text, line| {
            writeln!(text, "line-{line}.").unwrap();
            text
        })
    }

    #[test]
    fn a_message_prints_its_header_then_its_body_then_its_attachments() {
        let mut lisbon = message("Photos from Lisbon", html("<p>See you on Friday</p>", Vec::new()));
        lisbon.attachments = vec!["plan.csv".to_owned(), "agenda & notes.pdf".to_owned()];
        let pages = pages(&printed(vec![lisbon]));
        let wanted = [
            "Photos from Lisbon",
            "From",
            "Ada Lovelace <ada@example.org>",
            "To",
            "Grace Hopper <grace@example.org>",
            "Date",
            "Tuesday 8 December 2026, 18:00",
            "See you on Friday",
            "Attachments",
            "plan.csv",
            "agenda & notes.pdf",
        ];
        assert!(pages.len() == 1 && in_order(&pages[0], &wanted), "{pages:?}");
    }

    #[test]
    fn a_conversation_prints_in_order() {
        let conversation = ["First", "Second", "Third"].map(|subject| {
            let body = PrintedBody::Text(format!("Body of {subject}"));
            message(subject, body)
        });
        let text = pages(&printed(conversation.into())).concat();
        let wanted = [
            "First",
            "Body of First",
            "Second",
            "Body of Second",
            "Third",
            "Body of Third",
        ];
        assert!(in_order(&text, &wanted), "{text:?}");
    }

    /// The colours `pdf` fills with, as the content of its pages names them.
    fn fills(pdf: &lopdf::Document) -> Vec<Vec<f32>> {
        let mut fills = Vec::new();
        for page in pdf.get_pages().into_values() {
            let content = pdf.get_page_content(page);
            for operation in Operations::decode(&content).unwrap().operations {
                if matches!(operation.operator.as_str(), "g" | "rg" | "sc" | "scn") {
                    let channels = operation.operands.iter();
                    fills.push(channels.filter_map(|channel| channel.as_float().ok()).collect());
                }
            }
        }
        fills
    }

    #[test]
    fn text_is_dark_on_white() {
        let pdf = printed(vec![
            message(
                "Plain",
                PrintedBody::Text("Without a colour of its own".to_owned()),
            ),
            message("Unstyled", html("<p>Nor has this</p>", Vec::new())),
        ]);
        let fills = fills(&pdf);
        let dark = fills.iter().flatten().all(|channel| *channel <= 0.6);
        assert!(!fills.is_empty() && dark, "{fills:?}");
    }

    #[test]
    fn pages_are_the_size_of_the_sheet() {
        let size = |sheet| {
            let text = message("Notes", PrintedBody::Text("Hello".to_owned()));
            let pdf = print("Test", sheet, WORDS, std::iter::once(text)).unwrap();
            let pdf = lopdf::Document::load_mem(&pdf).unwrap();
            let page = pdf.get_dictionary(pdf.get_pages()[&1]).unwrap();
            let media = page.get(b"MediaBox").unwrap().as_array().unwrap();
            [2, 3].map(|side| media[side].as_float().unwrap().round())
        };
        assert_eq!([Sheet::A4, Sheet::LETTER].map(size), [[595., 842.], [612., 792.]]);
    }

    #[test]
    fn wide_mail_is_scaled_to_the_page() {
        let width = Sheet::A4.content_width();
        let wide = Source {
            body: html(
                "<table style=\"width:1400px;min-width:1400px\"><tr><td>Left</td><td align=\"right\">Right</td></tr></table>",
                Vec::new(),
            ),
            above: 0.,
            under: 0.,
        };
        let parts = wide.lay_out(width, WORDS.cut);
        assert!(
            parts[0].width >= 1400. && (parts[0].width * parts[0].fit - width).abs() < 1.,
            "{} wide, shrunk by {}",
            parts[0].width,
            parts[0].fit
        );
    }

    #[test]
    fn every_line_is_printed_once() {
        let body = html(
            &format!("<div>{}</div>", numbered(200).replace('\n', "<br>")),
            Vec::new(),
        );
        let pages = pages(&printed(vec![message("Long", body)]));
        let text = pages.join(" ");
        let wrong: Vec<usize> = (0..200)
            .filter(|line| text.matches(&format!("line-{line}.")).count() != 1)
            .collect();
        assert!(
            pages.len() > 2 && wrong.is_empty(),
            "{} pages, {wrong:?}",
            pages.len()
        );
    }

    #[test]
    fn a_last_line_that_reaches_below_its_box_is_printed() {
        let body = "<div style=\"font-size:14px;line-height:1\">First<br>Last</div>";
        let pages = pages(&printed(vec![message("Tight", html(body, Vec::new()))]));
        assert!(
            pages.len() == 1 && in_order(&pages[0], &["First", "Last"]),
            "{pages:?}"
        );
    }

    fn line(top: f32) -> Span {
        Span {
            top,
            bottom: top + 20.,
        }
    }

    #[test]
    fn lines_that_straddle_the_break_move_on_whole() {
        let flow = Flow {
            lines: (0..20).map(|n| line(n as f32 * 20.)).collect(),
            boxes: Vec::new(),
            height: 400.,
        };
        let (first, next) = flow.slice(0., f32::NEG_INFINITY, 110., 110.).unwrap();
        let (second, _) = flow.slice(next, first.end, 110., 110.).unwrap();
        let on = |slice: &Slice| -> Vec<f32> {
            let printed = flow.lines.iter().filter(|line| slice.prints(**line));
            printed.map(|line| line.top).collect()
        };
        assert_eq!(
            (on(&first), on(&second)),
            (vec![0., 20., 40., 60., 80.], vec![100., 120., 140., 160., 180.])
        );
    }

    #[test]
    fn a_picture_moves_to_the_next_page_whole() {
        let picture = Span {
            top: 90.,
            bottom: 170.,
        };
        let flow = Flow {
            lines: vec![line(0.), line(180.)],
            boxes: vec![picture],
            height: 200.,
        };
        let (first, next) = flow.slice(0., f32::NEG_INFINITY, 100., 100.).unwrap();
        assert_eq!((first.end, next), (picture.top, picture.top));
    }

    #[test]
    fn a_picture_beside_a_line_that_moves_on_goes_with_it() {
        let picture = Span {
            top: 40.,
            bottom: 96.,
        };
        let flow = Flow {
            lines: vec![line(0.), line(20.), line(85.), line(180.)],
            boxes: vec![picture],
            height: 200.,
        };
        let (first, next) = flow.slice(0., f32::NEG_INFINITY, 100., 100.).unwrap();
        assert_eq!((first.end, next), (picture.top, picture.top));
    }

    #[test]
    fn a_cut_off_document_ends_where_it_is_cut() {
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

    #[test]
    fn a_message_too_long_to_print_says_so_where_it_is_cut() {
        let long = PrintedBody::Html {
            html: Arc::new(SanitizedHtml {
                html: "<p>Above</p><div style=\"height: 300000px\"></div><p>Below</p>".to_owned(),
                ..SanitizedHtml::default()
            }),
            images: Vec::new(),
        };
        let text = pages(&printed(vec![message("Long", long)])).join(" ");
        assert!(
            in_order(&text, &["Above", WORDS.cut]) && !text.contains("Below"),
            "{text}"
        );
    }

    #[test]
    fn the_text_of_a_newsletter_can_be_searched() {
        let raw = include_bytes!("../../mime/tests/corpus/29-newsletter-essay.eml");
        let essay = mail_mime::parse(raw).html.unwrap();
        let text = pages(&printed(vec![message("On inboxes", html(&essay, Vec::new()))])).join(" ");
        let wanted = [
            "It shows weight instead of colour for what\u{2019}s unread.",
            "why keyboard shortcuts should be visible",
        ];
        assert!(in_order(&text, &wanted), "{text}");
    }

    #[test]
    fn printing_never_asks_for_remote_pictures() {
        let (url, requests) = image_server(&GREEN_PNG, Duration::ZERO);
        let body = PrintedBody::Html {
            html: Arc::new(SanitizedHtml {
                html: r#"<img src="attachment:0" width="40" height="40"><img src="remote:0" width="40" height="40">"#
                    .to_owned(),
                remote_resources: vec![url],
                inline: vec![0],
            }),
            images: vec![Some(Bytes::from_static(&GREEN_PNG))],
        };
        let pdf = printed(vec![message("Sale", body)]);
        let is_picture = |object: &lopdf::Object| {
            let subtype = object.as_stream().and_then(|stream| stream.dict.get(b"Subtype"));
            subtype
                .and_then(lopdf::Object::as_name)
                .is_ok_and(|name| name == b"Image")
        };
        let pictures = pdf.objects.values().filter(|object| is_picture(object)).count();
        assert_eq!((requests.served.load(Ordering::SeqCst), pictures), (0, 1));
    }

    #[test]
    fn long_html_is_laid_out_a_piece_at_a_time_and_printed_to_its_end() {
        let words = "It has no pretensions to originate anything. ".repeat(2);
        for (before, [open, close], after) in [
            ("<div>", ["<p>", "</p>"], "</div>"),
            ("<table>", ["<tr><td>Row</td><td>", "</td></tr>"], "</table>"),
            ("<font face=\"Arial\"><ol>", ["<li>", "</li>"], "</ol></font>"),
            ("<pre>", ["", "\n"], "</pre>"),
        ] {
            let parts: String = (0..3000)
                .map(|at| format!("{open}part-{at}. {words}{close}"))
                .collect();
            let long = message("Long", html(&format!("{before}{parts}{after}"), Vec::new()));
            let bodies = sources(long.clone(), WORDS.attachments).skip(1);
            let longest = bodies.map(|source| match source.body {
                PrintedBody::Html { html, .. } => html.html.len(),
                PrintedBody::Text(text) => text.len(),
            });
            let longest = longest.max().unwrap();
            assert!(
                longest < HTML_PIECE + 1024,
                "{before}: a piece of {longest} bytes"
            );
            let text = pages(&printed(vec![long])).join(" ");
            let wrong: Vec<usize> = (0..3000)
                .filter(|at| text.matches(&format!("part-{at}.")).count() != 1)
                .collect();
            assert!(wrong.is_empty(), "{before}: {wrong:?}");
        }
    }

    #[test]
    fn long_text_is_laid_out_a_piece_at_a_time() {
        let text = numbered(40_000);
        let pieces: Vec<String> = text_pieces(text.clone()).collect();
        assert!(
            pieces.iter().all(|piece| piece.len() <= TEXT_PIECE),
            "a piece is too long"
        );
        assert_eq!(pieces.join("\n"), text.trim_end());
    }
}
