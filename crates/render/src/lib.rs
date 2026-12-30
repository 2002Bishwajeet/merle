//! HTML email shown without a webview (ADR-0004). Blitz lays out sanitised HTML with Stylo,
//! Taffy and Parley on the message's own thread, which keeps the [`Document`] while the message
//! is open. vello_cpu paints the tiles of it the reader has on screen, and the reader's text
//! selection, copy and find go to it. [`to_markdown`] is the fallback for when that fails or
//! is turned off.
//!
//! The approach follows Aviary's reader (Apache-2.0, see `THIRD_PARTY_NOTICES.md`).

mod document;
mod markdown;
mod net;
mod pdf;
mod print;

use std::any::Any;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

use anyrender::{AntiAliasing, PaintScene as _, render_to_buffer};
use anyrender_vello_cpu::VelloCpuImageRenderer;
use blitz_dom::util::Color;
use blitz_dom::{DocumentConfig, FontContext, UserAgentStylesheet, local_name};
use blitz_html::HtmlDocument;
use blitz_paint::paint_scene;
use blitz_traits::net::AbortSignal;
pub use blitz_traits::net::Bytes;
use blitz_traits::shell::{ColorScheme, Viewport};
use mail_mime::SanitizedHtml;
use parley::fontique::{Blob, Collection, CollectionOptions, SourceCache};
use peniko::Fill;
use peniko::kurbo::Rect as KurboRect;

pub use document::{Document, Found, open, open_on};
pub use markdown::to_markdown;
pub use net::{NotUnsubscribed, unsubscribe_one_click};
pub use print::{PrintedBody, Printout, Sheet, Words, print};

/// Physical pixel rows per tile. The reader holds the tiles on screen and one either side, so
/// at scale 2 a full-height reader 720 logical pixels wide holds at most ten tiles, 14 MiB of
/// pixels, however long the message is.
pub const TILE_ROWS: u32 = 256;
/// Physical pixel rows a page may have: only its tiles on screen are painted, but a hostile
/// message could lay out absurdly tall. Longer pages are cut off.
const MAX_PAGE_ROWS: u32 = 1 << 18;
/// Height of the viewport CSS `vh` units and `height: 100%` resolve against.
const VIEWPORT_HEIGHT: f32 = 800.;
/// How long remote resources may take, all together, before the page is laid out without them.
const REMOTE_TIMEOUT: Duration = Duration::from_secs(10);
/// Email is written for a white page.
const PAPER: Color = Color::WHITE;
/// What marks a message that colours itself: inline colours and backgrounds, the presentational
/// attributes for them, and stylesheets, which may set them.
const OWN_COLOURS: &str =
    r#"[style*="color" i], [style*="background" i], [bgcolor], [background], [color], link"#;
/// Blitz recurses per element level. The sanitiser caps nesting, but at that cap a debug
/// build overflows a 2 MiB thread stack, so documents live on their own thread. Untouched
/// pages of the stack are never committed, so this costs address space, not memory.
const RENDER_STACK_BYTES: usize = 64 << 20;
/// Defaults for email on top of the browser's, from Aviary's `MAIL_UA_CSS`: the sanitiser drops
/// `<body>` and its style, the reader pane has its own margin, and 600 px newsletters must fit
/// a narrower pane. Blitz lays tables out as grids, where a cell's minimum width would be its
/// content's, so a 600 px table inside a padded cell would never shrink. Browsers centre
/// `<table align="center">` (HTML Standard, Rendering, Tables); Blitz has no margins for it.
/// Nothing scrolls sideways, so preformatted lines wrap and words longer than a line break.
const MAIL_CSS: &str = "body { margin: 0; font-family: sans-serif; overflow-wrap: break-word; } \
    pre { white-space: pre-wrap; } \
    table { max-width: 100%; } td, th { min-width: 0; } \
    table[align=\"center\" i] { margin-left: auto; margin-right: auto; }";
/// What a printed page leaves out: a PDF has no blurs or masks, and a shadow would be a second copy of
/// the text it is cast by.
const PRINT_CSS: &str = "* { text-shadow: none !important; box-shadow: none !important; \
    filter: none !important; backdrop-filter: none !important; mask-image: none !important; }";
static MAIL_SHEET: LazyLock<UserAgentStylesheet> = LazyLock::new(|| UserAgentStylesheet::parse(MAIL_CSS));
static PRINT_SHEET: LazyLock<UserAgentStylesheet> = LazyLock::new(|| UserAgentStylesheet::parse(PRINT_CSS));
/// Blitz scans the system fonts for every document unless given fonts; clones of one
/// collection share the scan. Unshared, so web fonts a message loads stay in its own clone.
/// Registers Blitz's bullet font as its own default does.
static FONTS: LazyLock<Mutex<FontContext>> = LazyLock::new(|| {
    let mut fonts = FontContext {
        collection: Collection::new(CollectionOptions {
            shared: false,
            system_fonts: true,
        }),
        source_cache: SourceCache::new_shared(),
    };
    fonts
        .collection
        .register_fonts(Blob::new(Arc::new(blitz_dom::BULLET_FONT) as _), None);
    Mutex::new(fonts)
});

/// Whether remote images, stylesheets and fonts are fetched (SPEC §3.3: blocked by default).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Remote {
    Blocked,
    Allowed,
}

/// What a page is painted on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Paper {
    /// White, as email is written for.
    #[default]
    White,
    /// A dark theme's background and text colour, as sRGB bytes. A message that sets colours
    /// of its own keeps them on white instead, as its sender laid it out.
    Dark { background: [u8; 3], text: [u8; 3] },
    /// A sheet of white paper: without the effects of [`PRINT_CSS`].
    Sheet,
}

/// A laid-out message body; its pixels come a [`Tile`] at a time from its [`Document`].
#[derive(Debug, Clone, PartialEq)]
pub struct Page {
    /// Logical pixels.
    pub width: f32,
    /// Logical pixels.
    pub height: f32,
    /// Physical pixels per logical one.
    pub scale: f32,
    /// The message runs on past the bottom: the page hit its cap on rows.
    pub truncated: bool,
    /// Part of the message is wider than the page, which cuts it off at the side.
    pub clipped: bool,
    /// Links to web pages and mail addresses, in document order.
    pub links: Vec<Link>,
    /// Remote resources that did not load.
    pub failed_remote: FailedRemote,
    /// What it was asked to be painted on.
    pub paper: Paper,
    /// The message sets colours, so it is painted on white whatever the paper.
    pub own_colours: bool,
}

impl Page {
    /// How many tiles cover the page.
    pub fn tiles(&self) -> u32 {
        self.height_px().div_ceil(TILE_ROWS)
    }

    fn height_px(&self) -> u32 {
        pixels((self.height * self.scale).ceil()).clamp(1, MAX_PAGE_ROWS)
    }
}

/// Remote resources a page could not load, by why.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FailedRemote {
    /// The network failed: often the user is offline.
    pub unreachable: usize,
    /// The fetch timed out, or was still unfinished when the page stopped waiting.
    pub timed_out: usize,
    /// The image host answered with an error status that asking again won't change.
    pub refused: usize,
    /// The image host answered 429 or 5xx.
    pub unavailable: usize,
    /// Over the message's caps on requests or bytes, which [`Session::raised`] lifts.
    pub over_limit: usize,
    /// Over the caps on one resource or on decoded image size; nothing lifts those.
    pub too_large: usize,
}

impl FailedRemote {
    pub fn total(&self) -> usize {
        self.retryable() + self.refused + self.over_limit + self.too_large
    }

    /// The failures that fetching again may mend.
    pub fn retryable(&self) -> usize {
        self.unreachable + self.timed_out + self.unavailable
    }
}

/// [`TILE_ROWS`] rows of the page, fewer at its bottom, in physical pixels: opaque RGBA,
/// 4 bytes per pixel.
#[derive(Clone, PartialEq, Eq)]
pub struct Tile {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl std::fmt::Debug for Tile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Tile({}x{})", self.width, self.height)
    }
}

/// A link and the boxes it covers: one per line for a link that wraps.
#[derive(Debug, Clone, PartialEq)]
pub struct Link {
    pub href: String,
    /// The link's text, whitespace collapsed; empty for an image link without one.
    pub text: String,
    pub rects: Vec<Rect>,
}

/// Logical pixels from the top left of the page.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// The renders of one message. [Cancelling](Self::cancel) it stops them while they wait on the
/// network. While remote content is allowed they share what they fetch, so laying the message
/// out again at another width fetches nothing new, and its cap on requests and bytes holds
/// across them.
#[derive(Clone, Default)]
pub struct Session {
    cancelled: Arc<AtomicBool>,
    fetched: Arc<net::Fetched>,
    /// Times its renders styled and laid out their page.
    #[cfg(test)]
    layouts: Arc<std::sync::atomic::AtomicUsize>,
}

impl Session {
    /// A session whose caps on the message's requests and bytes are higher, for the user who
    /// asked for all of it. The cap on decoded images stays.
    pub fn raised() -> Self {
        Self {
            fetched: Arc::new(net::Fetched::raised()),
            ..Self::default()
        }
    }

    /// A session for fetching again what failed in this one and may now load. It keeps what
    /// this one fetched, so each retry gets further, and its caps.
    pub fn retrying(&self) -> Self {
        Self {
            fetched: Arc::new(self.fetched.retrying()),
            ..Self::default()
        }
    }

    /// A session with [`raised`](Self::raised) caps that keeps what this one fetched, so only
    /// what did not load is asked for.
    pub fn raising(&self) -> Self {
        Self {
            fetched: Arc::new(self.fetched.raising()),
            ..Self::default()
        }
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        self.fetched.signal.notify();
    }

    fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    fn count_layout(&self) {
        #[cfg(test)]
        self.layouts.fetch_add(1, Ordering::SeqCst);
    }
}

/// Blitz could not render the message: it panicked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(pub String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the HTML renderer failed: {}", self.0)
    }
}

impl std::error::Error for Error {}

/// What a render lays out and may load: `images` are what its `attachment:N` URLs load, by N,
/// `None` for one the message doesn't hold.
struct Content {
    html: SanitizedHtml,
    images: Vec<Option<Bytes>>,
    remote: Remote,
}

/// Lays `content` out `width` logical pixels wide at `scale` for `paper`, after its images and
/// its remote content, when that is allowed, arrive, or `None` once `session` is cancelled.
/// Gives the colour its tiles are painted on with it.
fn lay_out(
    content: &Content,
    width: f32,
    scale: f32,
    paper: Paper,
    session: &Session,
    fetches: &AbortSignal,
) -> Option<(Page, HtmlDocument, Color)> {
    let width_px = pixels((width * scale).ceil().max(1.));
    let loads = content.remote == Remote::Allowed || content.images.iter().any(Option::is_some);
    let net = loads.then(|| {
        Arc::new(net::RemoteNet::new(
            content,
            Arc::clone(&session.fetched),
            fetches.clone(),
        ))
    });
    let (mut doc, fill) = {
        let _styles = net.as_deref().map(net::RemoteNet::styles);
        document(&content.html.html, width_px, scale, paper, net.clone())
    };
    session.count_layout();
    if let Some(net) = &net {
        let lay_out_again = |doc: &mut HtmlDocument| {
            let _styles = net.styles();
            doc.resolve_at_time_origin();
            session.count_layout();
        };
        let started = Instant::now();
        let mut laid_out = 0;
        while (net.in_flight() > 0 || net.finished() != laid_out || doc.has_pending_critical_resources())
            && started.elapsed() < REMOTE_TIMEOUT
        {
            let left = REMOTE_TIMEOUT.saturating_sub(started.elapsed());
            net.wait(laid_out, left, || session.cancelled());
            if session.cancelled() {
                return None;
            }
            laid_out = net.finished();
            lay_out_again(&mut doc);
        }
        lay_out_again(&mut doc);
    }
    if session.cancelled() {
        return None;
    }

    let extent = extent(&doc, scale);
    let page = Page {
        width,
        height: extent.height.min(MAX_PAGE_ROWS as f32 / scale),
        scale,
        truncated: (extent.height * scale).ceil() > MAX_PAGE_ROWS as f32,
        clipped: extent.left < -1. || extent.right > width + 1.,
        links: links(&doc),
        failed_remote: net.as_ref().map_or_default(|net| net.failed()),
        paper,
        own_colours: colours_its_own(&doc),
    };
    Some((page, doc, fill))
}

/// How far the content of a laid-out document reaches, in logical pixels.
struct Extent {
    left: f32,
    right: f32,
    height: f32,
}

fn extent(doc: &HtmlDocument, scale: f32) -> Extent {
    let root = doc.root_element();
    let boxes = root.scrollable_overflow();
    let [left, right, bottom] = [boxes.x0, boxes.x1, boxes.y1].map(|edge| edge as f32 / scale);
    Extent {
        left,
        right: right.max(document::text_right(doc)),
        // Newsletters often set `html, body { height: 100% }`, which keeps the root one viewport
        // tall while the content runs on below; the overflow has the real extent.
        height: root.final_layout().size.height.max(bottom).max(1.),
    }
}

/// `html` parsed and styled for `paper`, with the colour under it.
fn document(
    html: &str,
    width_px: u32,
    scale: f32,
    paper: Paper,
    net: Option<Arc<net::RemoteNet>>,
) -> (HtmlDocument, Color) {
    let viewport = |scheme| Viewport::new(width_px, pixels(VIEWPORT_HEIGHT * scale), scale, scheme);
    let mut doc = HtmlDocument::from_html(
        html,
        DocumentConfig {
            viewport: Some(viewport(ColorScheme::Light)),
            net_provider: net.map(|net| net as _),
            font_ctx: Some(FONTS.lock().unwrap_or_else(PoisonError::into_inner).clone()),
            ua_stylesheets: vec![UserAgentStylesheet::default_sheet(), MAIL_SHEET.clone()],
            ..Default::default()
        },
    );
    let fill = match paper {
        Paper::Dark { background, text } if !colours_its_own(&doc) => {
            let [r, g, b] = text;
            doc.set_viewport(viewport(ColorScheme::Dark));
            doc.add_user_agent_stylesheet(UserAgentStylesheet::parse(&format!(
                "html, a[href] {{ color: rgb({r} {g} {b}); }}"
            )));
            let [r, g, b] = background;
            Color::from_rgb8(r, g, b)
        }
        Paper::Sheet => {
            doc.add_user_agent_stylesheet(PRINT_SHEET.clone());
            PAPER
        }
        Paper::White | Paper::Dark { .. } => PAPER,
    };
    doc.resolve_at_time_origin();
    (doc, fill)
}

fn colours_its_own(doc: &HtmlDocument) -> bool {
    doc.query_selector(OWN_COLOURS).ok().flatten().is_some()
}

/// `value` as whole pixels, nothing below zero.
#[allow(clippy::cast_sign_loss)] // guard: clamped to at least zero, and a float cast saturates
fn pixels(value: f32) -> u32 {
    value.max(0.) as u32
}

/// Paints tile `index` of `page` on `fill`, or nothing past its last tile.
fn paint_tile(doc: &mut HtmlDocument, page: &Page, fill: Color, index: u32) -> Option<Tile> {
    let width = pixels((page.width * page.scale).ceil().max(1.));
    let top = index.checked_mul(TILE_ROWS)?;
    let rows = TILE_ROWS.min(page.height_px().checked_sub(top).filter(|&rows| rows > 0)?);
    let scale = page.scale;
    doc.set_viewport_scroll(blitz_dom::Point {
        x: 0.,
        y: f64::from(top) / f64::from(scale),
    });
    let rgba = render_to_buffer::<VelloCpuImageRenderer, _>(
        |scene| {
            scene.fill(
                Fill::NonZero,
                Default::default(),
                fill,
                None,
                &KurboRect::new(0., 0., f64::from(width), f64::from(rows)),
                AntiAliasing::Enabled,
            );
            paint_scene(scene, doc, f64::from(scale), width, rows, 0, 0);
        },
        width,
        rows,
    );
    doc.set_viewport_scroll(blitz_dom::Point::ZERO);
    Some(Tile {
        width,
        height: rows,
        rgba,
    })
}

/// Whether a link in a message may be opened: http, https and mailto go to the system's
/// browser and mail composer, anything else (`ssh:`, `tel:`, `magnet:`, …) stays text (ADR-0004).
pub fn opens_externally(href: &str) -> bool {
    href.split_once(':').is_some_and(|(scheme, _)| {
        ["http", "https", "mailto"]
            .iter()
            .any(|allowed| scheme.eq_ignore_ascii_case(allowed))
    })
}

fn links(doc: &HtmlDocument) -> Vec<Link> {
    let Ok(anchors) = doc.query_selector_all("a[href]") else {
        return Vec::new();
    };
    anchors
        .into_iter()
        .filter_map(|id| {
            let node = doc.get_node(id)?;
            let href = node.attr(local_name!("href"))?;
            if !opens_externally(href) {
                return None;
            }
            let rects: Vec<_> = doc
                .node_client_rects(id)
                .into_iter()
                .filter(|rect| rect.width > 0. && rect.height > 0.)
                .map(|rect| Rect {
                    x: rect.x as f32,
                    y: rect.y as f32,
                    width: rect.width as f32,
                    height: rect.height as f32,
                })
                .collect();
            (!rects.is_empty()).then(|| Link {
                href: href.to_owned(),
                text: node
                    .text_content()
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" "),
                rects,
            })
        })
        .collect()
}

fn panic_message(panic: &(dyn Any + Send)) -> String {
    panic
        .downcast_ref::<&str>()
        .map(|message| (*message).to_owned())
        .or_else(|| panic.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "panicked".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `html` laid out, with every tile of it painted.
    pub(crate) fn painted(
        html: &SanitizedHtml,
        width: f32,
        scale: f32,
        remote: Remote,
        session: &Session,
    ) -> (Page, Vec<Tile>) {
        let (page, document) = open(html, &[], width, scale, remote, session)
            .expect("renders")
            .expect("not cancelled");
        let tiles = (0..page.tiles())
            .map(|index| document.paint(index).expect("paints").expect("a tile"))
            .collect();
        (page, tiles)
    }

    fn sanitized(html: &str) -> SanitizedHtml {
        SanitizedHtml {
            html: html.to_owned(),
            ..SanitizedHtml::default()
        }
    }

    fn page(html: &str, width: f32, scale: f32) -> (Page, Vec<Tile>) {
        painted(
            &sanitized(html),
            width,
            scale,
            Remote::Blocked,
            &Session::default(),
        )
    }

    fn document(html: &str, width: f32) -> (Page, Document) {
        open(
            &sanitized(html),
            &[],
            width,
            1.,
            Remote::Blocked,
            &Session::default(),
        )
        .expect("renders")
        .expect("not cancelled")
    }

    /// RGB of the physical pixel at (x, y), counted from the top of the page.
    pub(crate) fn pixel(tiles: &[Tile], x: u32, y: u32) -> [u8; 3] {
        let tile = &tiles[(y / TILE_ROWS) as usize];
        let at = (((y % TILE_ROWS) * tile.width + x) * 4) as usize;
        [tile.rgba[at], tile.rgba[at + 1], tile.rgba[at + 2]]
    }

    const DARK: Paper = Paper::Dark {
        background: [22, 23, 27],
        text: [233, 235, 240],
    };

    fn tiles_on(html: &SanitizedHtml, width: f32, paper: Paper) -> (Document, Vec<Tile>) {
        let (page, document) = open_on(html, &[], width, 1., Remote::Blocked, paper, &Session::default())
            .expect("renders")
            .expect("not cancelled");
        let tiles = (0..page.tiles())
            .map(|index| document.paint(index).expect("paints").expect("a tile"))
            .collect();
        (document, tiles)
    }

    fn newsletter() -> SanitizedHtml {
        let raw = include_bytes!("../../mime/tests/corpus/01-newsletter-tables.eml");
        let message = mail_mime::parse(raw);
        mail_mime::sanitize_html(
            message.html.as_deref().expect("an HTML part"),
            &message.attachments,
        )
    }

    /// The pixels of `rect` (logical pixels at scale 1) of the page.
    fn pixels_in(tiles: &[Tile], rect: Rect) -> impl Iterator<Item = [u8; 3]> + '_ {
        let (x, y) = (pixels(rect.x), pixels(rect.y));
        let (width, height) = (pixels(rect.width.ceil()), pixels(rect.height.ceil()));
        (y..y + height).flat_map(move |y| (x..x + width).map(move |x| pixel(tiles, x, y)))
    }

    /// WCAG 2.2 relative luminance.
    fn luminance(rgb: [u8; 3]) -> f32 {
        let linear = |channel: u8| {
            let channel = f32::from(channel) / 255.;
            if channel <= 0.040_45 {
                channel / 12.92
            } else {
                ((channel + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(rgb[0]) + 0.7152 * linear(rgb[1]) + 0.0722 * linear(rgb[2])
    }

    fn near(a: [u8; 3], b: [u8; 3]) -> bool {
        a.iter().zip(b).all(|(&a, b)| a.abs_diff(b) <= 2)
    }

    #[test]
    fn dark_paper_paints_the_theme_background_and_text() {
        let (_, tiles) = tiles_on(
            &sanitized(
                r#"<p style="margin:0;font-size:40px;line-height:40px">MMMM</p><div style="height:50px"></div>"#,
            ),
            200.,
            DARK,
        );
        let text = (0..40).flat_map(|y| (0..120).map(move |x| (x, y)));
        assert_eq!(
            (
                pixel(&tiles, 150, 70),
                text.into_iter()
                    .any(|(x, y)| near(pixel(&tiles, x, y), [233, 235, 240])),
            ),
            ([22, 23, 27], true)
        );
    }

    #[test]
    fn links_on_dark_paper_take_the_text_colour() {
        let (_, tiles) = tiles_on(
            &sanitized(r#"<a href="https://example.com/" style="font-size:40px;line-height:40px">MMMM</a>"#),
            200.,
            DARK,
        );
        let text = (0..40).flat_map(|y| (0..120).map(move |x| (x, y)));
        assert!(
            text.into_iter()
                .any(|(x, y)| near(pixel(&tiles, x, y), [233, 235, 240]))
        );
    }

    #[test]
    fn messages_that_colour_themselves_are_told_apart() {
        let colours = [
            "<p>Plain</p>",
            r#"<p style="font-size:20px">Sized</p>"#,
            r#"<p style="COLOR: #333">Grey</p>"#,
            r#"<div style="background:#fff">White</div>"#,
            r##"<table bgcolor="#f4f4f4"><tr><td>Ground</td></tr></table>"##,
            r#"<table background="remote:0"><tr><td>Image</td></tr></table>"#,
            r#"<font color="red">Red</font>"#,
            r#"<link rel="stylesheet" href="remote:0"><p>Styled</p>"#,
        ]
        .map(|html| colours_its_own(&super::document(html, 100, 1., Paper::White, None).0));
        assert_eq!(colours, [false, false, true, true, true, true, true, true]);
    }

    #[test]
    fn a_newsletter_with_its_own_colours_is_kept_on_a_light_card_in_dark() {
        let html = newsletter();
        let ((_, light), (_, dark)) = (tiles_on(&html, 640., Paper::White), tiles_on(&html, 640., DARK));
        assert!(light == dark, "the dark reader repainted the newsletter");
    }

    #[test]
    fn newsletter_text_on_the_light_card_reaches_4_5_to_1() {
        let (document, _) = tiles_on(&newsletter(), 640., DARK);
        let (found, _) = document.find("This week in Rust mail clients", 0).unwrap();
        document.find("not in the newsletter", 0).unwrap();
        let tiles: Vec<_> = (0..).map_while(|index| document.paint(index).unwrap()).collect();
        let heading = pixels_in(&tiles, found.expect("the heading").rect).map(luminance);
        let (darkest, lightest) = heading.fold((1f32, 0f32), |(low, high), l| (low.min(l), high.max(l)));
        let contrast = (lightest + 0.05) / (darkest + 0.05);
        assert!(contrast >= 4.5, "{contrast:.2}");
    }

    #[test]
    fn deeply_nested_sanitised_html_renders() {
        let depth = 10_000;
        let body = format!("{}deep{}", "<div>".repeat(depth), "</div>".repeat(depth));
        let html = mail_mime::sanitize_html(&body, &[]);
        let (_, tiles) = painted(&html, 320., 1., Remote::Blocked, &Session::default());
        assert!(!tiles.is_empty());
    }

    #[test]
    fn tiles_are_in_physical_pixels() {
        let (page, tiles) = page(r#"<div style="height:100px"></div>"#, 320., 2.);
        assert_eq!(
            (tiles[0].width, tiles.iter().map(|tile| tile.height).sum::<u32>()),
            (640, pixels((page.height * 2.).ceil()))
        );
    }

    #[test]
    fn the_body_has_no_margin_and_is_white_where_the_message_paints_nothing() {
        let (_, tiles) = page(
            r#"<div style="height:20px;background:#ff0000"></div><div style="height:50px"></div>"#,
            100.,
            1.,
        );
        assert_eq!(
            (pixel(&tiles, 0, 0), pixel(&tiles, 50, 40)),
            ([255, 0, 0], [255, 255, 255])
        );
    }

    #[test]
    fn wide_layout_tables_shrink_to_the_page() {
        let (page, _) = page(
            r#"<table width="600"><tr><td><a href="https://example.com/" style="display:block">x</a></td></tr></table>"#,
            300.,
            1.,
        );
        let link = page.links[0].rects[0];
        assert!(link.x + link.width <= 300., "{link:?}");
    }

    #[test]
    fn wide_tables_nested_in_padded_cells_shrink_to_the_page() {
        let (page, _) = page(
            r#"<table width="100%"><tr><td style="padding:24px 12px">
            <table width="600"><tr><td style="padding:0 32px">
            <a href="https://example.com/" style="display:block">x</a>
            </td></tr></table></td></tr></table>"#,
            300.,
            1.,
        );
        let link = page.links[0].rects[0];
        assert!(link.x + link.width <= 300. - 12. - 32., "{link:?}");
    }

    #[test]
    fn centred_tables_sit_in_the_middle() {
        let (page, _) = page(
            r#"<table align="center" width="100"><tr><td><a href="https://example.com/" style="display:block">x</a></td></tr></table>"#,
            300.,
            1.,
        );
        assert!(page.links[0].rects[0].x > 90., "{:?}", page.links[0].rects[0]);
    }

    #[test]
    fn paints_text() {
        let (_, tiles) = page(
            r#"<p style="margin:0;font-size:40px;color:#000">MMMM</p>"#,
            200.,
            1.,
        );
        let dark = (0..40).flat_map(|y| (0..100).map(move |x| (x, y)));
        assert!(dark.into_iter().any(|(x, y)| pixel(&tiles, x, y)[0] < 100));
    }

    #[test]
    fn tall_pages_are_split_into_tiles() {
        let (page, tiles) = page(r#"<div style="height:600px"></div>"#, 100., 1.);
        let heights: Vec<_> = tiles.iter().map(|tile| tile.height).collect();
        assert_eq!(heights, [256, 256, pixels(page.height.ceil()) - 512]);
    }

    #[test]
    fn a_tile_paints_its_own_rows_and_none_comes_past_the_last() {
        let (page, document) = document(
            r#"<div style="height:3000px"></div><div style="height:100px;background:#0000ff"></div>"#,
            100.,
        );
        let tile = document.paint(3050 / TILE_ROWS).unwrap().unwrap();
        let past = document.paint(page.tiles()).unwrap();
        assert_eq!((pixel(&[tile], 50, 3050 % TILE_ROWS), past), ([0, 0, 255], None));
    }

    #[test]
    fn root_height_100_percent_does_not_cut_the_page() {
        let (page, _) = document(
            r#"<html style="height:100%"><body style="height:100%;margin:0"><div style="height:3000px"></div></body></html>"#,
            100.,
        );
        assert!(page.height >= 3000., "{}", page.height);
    }

    #[test]
    fn huge_pages_are_cut_off_at_the_same_number_of_rows_at_any_scale() {
        let cut = |height: u32, scale: f32| {
            let html = sanitized(&format!(r#"<div style="height:{height}px"></div>"#));
            let (page, _) = open(&html, &[], 300., scale, Remote::Blocked, &Session::default())
                .unwrap()
                .unwrap();
            (page.truncated, page.tiles() * TILE_ROWS)
        };
        assert_eq!(
            (cut(900_000, 1.), cut(900_000, 2.)),
            ((true, MAX_PAGE_ROWS), (true, MAX_PAGE_ROWS))
        );
        assert!(!cut(900, 1.).0, "a short page is whole");
    }

    #[test]
    fn content_wider_than_the_page_is_clipped_not_scrolled() {
        let (page, tiles) = page(
            r#"<div style="width:900px;height:20px;background:#ff0000"></div>"#,
            300.,
            1.,
        );
        assert_eq!(
            (page.width, tiles[0].width, pixel(&tiles, 299, 10)),
            (300., 300, [255, 0, 0])
        );
    }

    #[test]
    fn a_page_says_when_part_of_it_is_cut_off_at_the_side() {
        let long = "word ".repeat(100);
        let cases = [
            ("<p>Short</p>".to_owned(), false),
            (format!("<p>{long}</p>"), false),
            (format!("<p>{}</p>", "x".repeat(300)), false),
            (format!("<p style=\"white-space:nowrap\">{long}</p>"), true),
            (format!("<table><tr><td nowrap>{long}</td></tr></table>"), true),
            (r#"<div style="width:900px;height:20px"></div>"#.to_owned(), true),
        ];
        let clipped = cases
            .each_ref()
            .map(|(html, _)| [1., 2.].map(|scale| page(html, 300., scale).0.clipped));
        assert_eq!(clipped, cases.map(|(_, clipped)| [clipped; 2]));
    }

    #[test]
    fn preformatted_text_wraps_to_the_page() {
        let spaces = " ".repeat(300);
        let word = "x".repeat(300);
        let (page, _) = document(
            &format!(
                r#"<pre>Totals attached.{spaces}<a href="https://example.com/">the rest</a> {word}</pre>"#
            ),
            300.,
        );
        let link = page.links[0].rects[0];
        assert!(!page.clipped && link.x + link.width <= 300., "{link:?}");
    }

    #[test]
    fn collects_links_with_their_text_and_box() {
        let (page, _) = document(
            r#"<body style="margin:0"><p style="margin:0">Go to <a href="https://example.com/a">the  site</a></p></body>"#,
            400.,
        );
        let link = &page.links[0];
        assert_eq!(
            (link.href.as_str(), link.text.as_str(), link.rects.len()),
            ("https://example.com/a", "the site", 1)
        );
        assert!(link.rects[0].x > 0. && link.rects[0].width > 0.);
    }

    #[test]
    fn a_wrapped_link_has_a_box_per_line() {
        let (page, _) = document(
            r#"<p><a href="https://example.com/">one two three four five six seven eight</a></p>"#,
            60.,
        );
        assert!(page.links[0].rects.len() > 1, "{:?}", page.links);
    }

    #[test]
    fn link_boxes_are_in_logical_pixels() {
        let at = |scale| {
            let html = sanitized(
                r#"<body style="margin:0"><div style="height:500px"></div><a href="https://example.com/">x</a></body>"#,
            );
            let (page, _) = open(&html, &[], 200., scale, Remote::Blocked, &Session::default())
                .unwrap()
                .unwrap();
            page.links[0].rects[0].y
        };
        assert_eq!(at(1.), at(2.));
    }

    #[test]
    fn links_to_other_schemes_are_left_out() {
        let (page, _) = document(
            r#"<a href="mailto:a@example.org">a</a><a href="ssh://example.org">b</a><a href="tel:123">c</a>"#,
            200.,
        );
        let hrefs: Vec<_> = page.links.iter().map(|link| link.href.as_str()).collect();
        assert_eq!(hrefs, ["mailto:a@example.org"]);
    }

    #[test]
    fn only_web_and_mail_links_open() {
        let opens: Vec<_> = [
            "https://example.org/",
            "HTTP://example.org/",
            "mailto:a@example.org",
            "ssh://attacker.example",
            "tel:123",
            "magnet:?xt=urn:btih:0",
            "relative/path",
        ]
        .map(opens_externally)
        .into();
        assert_eq!(opens, [true, true, true, false, false, false, false]);
    }

    #[test]
    fn a_cancelled_session_lays_out_nothing() {
        let session = Session::default();
        session.cancel();
        let opened = open(
            &sanitized("<p>Hello</p>"),
            &[],
            100.,
            1.,
            Remote::Blocked,
            &session,
        );
        assert!(matches!(opened, Ok(None)));
    }

    #[test]
    fn pressing_and_dragging_selects_text() {
        let (_, document) = document(
            r#"<p style="margin:0;font-size:20px">Hello there world</p>"#,
            400.,
        );
        document.press(1., 10.).unwrap();
        let changed = document.drag(399., 10.).unwrap();
        assert_eq!(
            (document.selected_text().unwrap().as_deref(), changed.is_some()),
            (Some("Hello there world"), true)
        );
    }

    #[test]
    fn pressing_where_there_is_no_text_clears_the_selection() {
        let (_, document) = document(
            r#"<p style="margin:0;font-size:20px">Hello</p><div style="height:200px"></div>"#,
            400.,
        );
        document.find("Hello", 0).unwrap();
        document.press(10., 150.).unwrap();
        assert_eq!(document.selected_text().unwrap(), None);
    }

    #[test]
    fn find_selects_each_match_in_turn_ignoring_case_and_nothing_when_there_is_none() {
        let (_, document) = document(
            r#"<p style="margin:0">An apple.</p><div style="height:300px"></div><p>Another Apple.</p>"#,
            400.,
        );
        let (first, _) = document.find("APPLE", 0).unwrap();
        let (second, _) = document.find("APPLE", 1).unwrap();
        let (first, second) = (first.unwrap(), second.unwrap());
        assert_eq!(
            (
                (first.index, first.total),
                (second.index, second.total),
                document.selected_text().unwrap().as_deref(),
                second.rect.y > first.rect.y + 250.,
            ),
            ((0, 2), (1, 2), Some("Apple"), true)
        );
        let (wrapped, _) = document.find("APPLE", 2).unwrap();
        assert_eq!(wrapped.map(|found| found.index), Some(0), "after the last");
        let (missing, _) = document.find("pear", 0).unwrap();
        assert_eq!((missing, document.selected_text().unwrap()), (None, None));
    }

    #[test]
    fn a_found_match_is_painted_highlighted() {
        let html = r#"<p style="margin:0;font-size:40px;line-height:40px">MMMM</p>"#;
        let (_, plain) = page(html, 300., 1.);
        let (_, document) = document(html, 300.);
        document.find("MMMM", 0).unwrap();
        let highlighted = document.paint(0).unwrap().unwrap();
        assert_ne!(highlighted.rgba, plain[0].rgba);
    }
}
