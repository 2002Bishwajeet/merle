use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};

use ammonia::{Builder, Url, UrlRelative};
use html5ever::tendril::StrTendril;
use html5ever::tokenizer::{BufferQueue, Tokenizer, TokenizerOpts};
use html5ever::tree_builder::{
    Attribute, ElementFlags, NodeOrText, QuirksMode, TreeBuilder, TreeBuilderOpts, TreeSink,
};
use html5ever::{QualName, TokenizerResult, local_name, ns};

use crate::Attachment;
use crate::colour::{drop_unreadable, read_source};
use crate::unpainted::{drop_tracking_pixels, lift_captions, show_missing_images};

/// HTML that is safe to render (ADR-0004): no scripts, forms, frames, event handlers or
/// `<style>` blocks, and nothing that loads from the network. Tracking pixels are gone, captions
/// stand above their tables, and an image the message doesn't hold is its `alt` text.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SanitizedHtml {
    /// Remote URLs are replaced by `remote:N`, an index into `remote_resources`, and `cid:`
    /// URLs by `attachment:N`, an index into the attachments passed to [`sanitize_html`].
    pub html: String,
    /// Blocked remote URLs (images, CSS `url()`, stylesheets), for "load remote content". Empty
    /// when `html` points at none; otherwise it may still hold a dropped tracking pixel's.
    pub remote_resources: Vec<String>,
    /// The attachments an `attachment:N` URL points at, by index, ascending: the message's
    /// inline images.
    pub inline: Vec<usize>,
}

/// The Markdown converter, html2text and Blitz recurse per level, so a hostile body could overflow the stack.
const MAX_DEPTH: usize = 256;
/// Bytes of HTML the nesting check reads at a time.
const DEPTH_PIECE: usize = 4 * 1024;
/// Open elements [`flatten`] searches for the one an end tag closes.
const FLAT_WINDOW: usize = 32;

/// Longest HTML body converted to text or Markdown, which would otherwise take seconds.
pub const MAX_HTML_BYTES: usize = 2 << 20;

/// Bytes of tree html5ever may build from a body of any size, plus those it may build for each of
/// the body's bytes. A formatting element left open is opened again, attributes and all, in every
/// block after it, so a few hundred of them would turn a hostile megabyte into gigabytes.
const TREE_BYTES: usize = 256 << 10;
const TREE_BYTES_PER_BYTE: usize = 8;
/// What an element counts besides its attributes: what the shortest tag, `<b>`, brings, so
/// the elements a body writes out itself never use up what it may build.
const ELEMENT_BYTES: usize = 3 * TREE_BYTES_PER_BYTE;

/// Levels a cut body keeps: [`flatten`] does not count the elements html5ever implies, such as
/// `<tbody>`, so this leaves room for them under [`MAX_DEPTH`].
const FLAT_DEPTH: usize = MAX_DEPTH / 2;

/// Elements whose content ammonia removes, or writes out unescaped or in another namespace if
/// it keeps them, so the agent path never does.
const NEVER_KEPT: &[&str] = &[
    "iframe",
    "math",
    "noembed",
    "noframes",
    "noscript",
    "plaintext",
    "script",
    "style",
    "svg",
    "template",
    "title",
    "xmp",
];

pub(crate) const VOID_ELEMENTS: &[&str] = &[
    "area", "base", "basefont", "bgsound", "br", "col", "embed", "frame", "hr", "img", "input", "keygen",
    "link", "meta", "param", "source", "track", "wbr",
];

/// Sanitises an HTML body. `attachments` are the message's, to resolve `cid:` images.
pub fn sanitize_html(html: &str, attachments: &[Attachment]) -> SanitizedHtml {
    sanitize(html, attachments, false)
}

/// [`sanitize_html`], but a `style` that hides its element by `visibility`, `opacity` or a zero
/// `font-size` also gets `display:none`, which the text converter honours, and text nobody can
/// read against its background is gone.
fn sanitize(html: &str, attachments: &[Attachment], hide_invisible: bool) -> SanitizedHtml {
    let resolver = Arc::new(Resolver {
        hide_invisible,
        content_ids: attachments.iter().map(|a| a.content_id.clone()).collect(),
        remote: Mutex::default(),
        inline: Mutex::default(),
    });
    let filter = Arc::clone(&resolver);
    let source = hide_invisible.then(|| read_source(html));
    let shallow_input = shallow(html);
    let mut builder = builder();
    if let Some(source) = &source {
        // Unwrapped, an element takes its background with it, and white text on it would go.
        let painted = source.painted.iter().map(String::as_str);
        builder.add_tags(painted.filter(|name| !NEVER_KEPT.contains(name)));
        builder.add_url_schemes(&["data"]);
    }
    let html = builder
        .url_relative(UrlRelative::PassThrough)
        .attribute_filter(move |element, attribute, value| filter.attribute(element, attribute, value))
        .clean(shallow_input.as_deref().unwrap_or(html))
        .to_string();
    let html = cut_deep_nesting(&html);
    let mut html = drop_tracking_pixels(&html);
    if let Some(source) = &source {
        // Before captions leave their tables, and with them the colours the tables give them.
        html = Cow::Owned(drop_unreadable(&html, source.page));
    }
    let html = show_missing_images(&lift_captions(&html));
    let mut remote: Vec<_> = std::mem::take(&mut *resolver.remote()).into_iter().collect();
    if !["\"remote:", "(remote:"].iter().any(|used| html.contains(used)) {
        remote.clear();
    }
    remote.sort_unstable_by_key(|&(_, index)| index);
    let remote_resources = remote.into_iter().map(|(url, _)| url).collect();
    let inline = std::mem::take(&mut *lock(&resolver.inline)).into_iter().collect();
    SanitizedHtml {
        html,
        remote_resources,
        inline,
    }
}

/// What received HTML may keep, shown or sent on: no scripts, styles, titles or frames, and no
/// event handlers.
pub(crate) fn builder<'a>() -> Builder<'a> {
    let mut builder = Builder::default();
    builder
        .add_tags(&["font", "link", "tfoot", "caption"])
        .add_clean_content_tags(&["title", "iframe"])
        .add_generic_attributes(&[
            "style",
            "align",
            "valign",
            "bgcolor",
            "background",
            "width",
            "height",
            "border",
            "cellpadding",
            "cellspacing",
            "dir",
            "color",
            "face",
            "size",
        ])
        .add_tag_attributes("link", &["href", "rel", "media", "type"])
        .add_url_schemes(&["cid"])
        .url_relative(UrlRelative::Deny);
    builder
}

/// ammonia's output, which is well formed, with elements nested deeper than [`MAX_DEPTH`] dropped
/// and their text kept.
pub(crate) fn cut_deep_nesting(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut kept = Vec::new();
    let mut rest = html;
    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        let (tag, after) = rest[start..].split_at(tag_len(&rest[start..]));
        rest = after;
        let name = tag_name(tag.trim_start_matches(['<', '/']));
        if tag.starts_with("</") {
            if kept.pop().unwrap_or(true) {
                out.push_str(tag);
            }
        } else if VOID_ELEMENTS.iter().any(|void| name.eq_ignore_ascii_case(void)) {
            out.push_str(tag);
        } else {
            let keep = kept.len() < MAX_DEPTH;
            kept.push(keep);
            if keep {
                out.push_str(tag);
            }
        }
    }
    out.push_str(rest);
    out
}

/// `html` cut to [`FLAT_DEPTH`], or `None` if html5ever nests it no deeper than [`MAX_DEPTH`] and
/// builds no tree out of proportion to it ([`TREE_BYTES`]). html5ever is quadratic in nesting
/// depth, so a hostile body would take minutes; a body the cut doesn't help keeps only its text.
pub(crate) fn shallow(html: &str) -> Option<String> {
    if !may_nest_too_deep(html) {
        return None;
    }
    let flat = flatten(html, FLAT_DEPTH);
    Some(if may_nest_too_deep(&flat) {
        flatten(html, 0)
    } else {
        flat
    })
}

fn may_nest_too_deep(html: &str) -> bool {
    too_deep_after(html).is_some()
}

/// The bytes read by the time html5ever nested `html` deeper than [`MAX_DEPTH`] or built more than
/// its size allows, or `None` if it never does. Fed a piece at a time, so hostile nesting is
/// caught within its first piece or two.
fn too_deep_after(html: &str) -> Option<usize> {
    let tokenizer = Tokenizer::new(
        TreeBuilder::new(Depth::new(html.len()), TreeBuilderOpts::default()),
        TokenizerOpts::default(),
    );
    let too_deep = || tokenizer.sink.sink.too_deep.get();
    let input = BufferQueue::default();
    let mut rest = html;
    while !rest.is_empty() && !too_deep() {
        let (piece, after) = rest.split_at(rest.floor_char_boundary(DEPTH_PIECE));
        input.push_back(StrTendril::from_slice(piece));
        while let TokenizerResult::Script(_) = tokenizer.feed(&input) {}
        rest = after;
    }
    tokenizer.end();
    too_deep().then_some(html.len() - rest.len())
}

/// A tree sink that keeps only each node's parent, to measure how deep html5ever nests a body and
/// how much it builds from it.
struct Depth {
    document: Rc<Node>,
    /// The parent of each slot. A node's slot holds its children.
    parents: RefCell<Vec<Option<usize>>>,
    /// Bytes of tree html5ever may still build.
    left: Cell<usize>,
    /// Nested deeper than [`MAX_DEPTH`], or nothing `left`.
    too_deep: Cell<bool>,
}

struct Node {
    name: QualName,
    slot: Cell<usize>,
    template_contents: Option<Rc<Node>>,
}

impl Node {
    fn new(name: QualName, slot: usize) -> Rc<Self> {
        Rc::new(Self {
            name,
            slot: Cell::new(slot),
            template_contents: None,
        })
    }
}

impl Depth {
    fn new(html_len: usize) -> Self {
        Self {
            document: Node::new(QualName::new(None, ns!(), local_name!("")), 0),
            parents: RefCell::new(vec![None]),
            left: Cell::new(TREE_BYTES.saturating_add(html_len.saturating_mul(TREE_BYTES_PER_BYTE))),
            too_deep: Cell::new(false),
        }
    }

    fn slot(&self, parent: Option<usize>) -> usize {
        let mut parents = self.parents.borrow_mut();
        parents.push(parent);
        parents.len() - 1
    }

    fn parent(&self, node: &Rc<Node>) -> Option<usize> {
        self.parents.borrow()[node.slot.get()]
    }

    fn place(&self, child: NodeOrText<Rc<Node>>, parent: Option<usize>) {
        let NodeOrText::AppendNode(child) = child else {
            return;
        };
        if self.too_deep.get() {
            return;
        }
        let mut parents = self.parents.borrow_mut();
        parents[child.slot.get()] = parent;
        let mut depth = 0;
        let mut slot = parent;
        while let Some(above) = slot
            && depth <= MAX_DEPTH
        {
            depth += 1;
            slot = parents[above];
        }
        if depth > MAX_DEPTH {
            self.too_deep.set(true);
        }
    }
}

impl TreeSink for Depth {
    type Handle = Rc<Node>;
    type Output = ();
    type ElemName<'a> = &'a QualName;

    fn finish(self) {}

    fn parse_error(&self, _: Cow<'static, str>) {}

    fn get_document(&self) -> Rc<Node> {
        Rc::clone(&self.document)
    }

    fn elem_name<'a>(&'a self, target: &'a Rc<Node>) -> &'a QualName {
        &target.name
    }

    fn create_element(&self, name: QualName, attributes: Vec<Attribute>, _: ElementFlags) -> Rc<Node> {
        let attribute_bytes: usize = attributes
            .iter()
            .map(|attribute| size_of::<Attribute>() + attribute.name.local.len() + attribute.value.len())
            .sum();
        match self.left.get().checked_sub(ELEMENT_BYTES + attribute_bytes) {
            Some(left) => self.left.set(left),
            None => self.too_deep.set(true),
        }
        let slot = self.slot(None);
        let template_contents = (name.ns == ns!(html) && name.local == local_name!("template"))
            .then(|| Node::new(QualName::new(None, ns!(), local_name!("")), self.slot(Some(slot))));
        Rc::new(Node {
            name,
            slot: Cell::new(slot),
            template_contents,
        })
    }

    fn create_comment(&self, _: StrTendril) -> Rc<Node> {
        Node::new(QualName::new(None, ns!(), local_name!("")), self.slot(None))
    }

    fn create_pi(&self, _: StrTendril, _: StrTendril) -> Rc<Node> {
        self.create_comment(StrTendril::new())
    }

    fn append(&self, parent: &Rc<Node>, child: NodeOrText<Rc<Node>>) {
        self.place(child, Some(parent.slot.get()));
    }

    fn append_based_on_parent_node(
        &self,
        element: &Rc<Node>,
        prev_element: &Rc<Node>,
        child: NodeOrText<Rc<Node>>,
    ) {
        if self.parent(element).is_some() {
            self.append_before_sibling(element, child);
        } else {
            self.append(prev_element, child);
        }
    }

    fn append_doctype_to_document(&self, _: StrTendril, _: StrTendril, _: StrTendril) {}

    fn get_template_contents(&self, target: &Rc<Node>) -> Rc<Node> {
        Rc::clone(target.template_contents.as_ref().unwrap_or(target))
    }

    fn same_node(&self, x: &Rc<Node>, y: &Rc<Node>) -> bool {
        Rc::ptr_eq(x, y)
    }

    fn set_quirks_mode(&self, _: QuirksMode) {}

    fn append_before_sibling(&self, sibling: &Rc<Node>, new_node: NodeOrText<Rc<Node>>) {
        self.place(new_node, self.parent(sibling));
    }

    fn add_attrs_if_missing(&self, _: &Rc<Node>, _: Vec<Attribute>) {}

    fn remove_from_parent(&self, target: &Rc<Node>) {
        self.parents.borrow_mut()[target.slot.get()] = None;
    }

    /// Hands `node`'s slot, children and all, to `new_parent`, and gives `node` a fresh one.
    fn reparent_children(&self, node: &Rc<Node>, new_parent: &Rc<Node>) {
        let mut parents = self.parents.borrow_mut();
        let children = node.slot.get();
        let parent = parents[children];
        parents[children] = parents[new_parent.slot.get()];
        new_parent.slot.set(children);
        parents.push(parent);
        node.slot.set(parents.len() - 1);
    }
}

/// `html` with only the elements that open fewer than `keep` levels deep, by a rough model of
/// html5ever's stack, and the text of the rest. Comments and doctypes go, and so does the text of
/// a dropped `<style>`, `<script>` or `<title>`.
fn flatten(html: &str, keep: usize) -> String {
    let [svg, math] = ["svg", "math"].map(name_key);
    let mut out = String::with_capacity(html.len());
    let mut open = Vec::new();
    let mut lower = String::new();
    let mut rest = html;
    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        rest = &rest[start..];
        let end_tag = rest[1..].starts_with('/');
        let name_at = 1 + usize::from(end_tag);
        if !rest[name_at..].starts_with(|c: char| c.is_ascii_alphabetic()) {
            let len = if rest[1..].starts_with("!--") {
                rest.find("-->").map_or(rest.len(), |end| end + 3)
            } else if rest[1..].starts_with(['!', '?', '/']) {
                rest.find('>').map_or(rest.len(), |end| end + 1)
            } else {
                out.push_str("&lt;");
                1
            };
            rest = &rest[len..];
            continue;
        }
        let (tag, after) = rest.split_at(tag_len(rest));
        rest = after;
        lower.clear();
        lower.push_str(tag_name(&tag[name_at..]));
        lower.make_ascii_lowercase();
        let key = name_key(&lower);
        let window = open.len().saturating_sub(FLAT_WINDOW);
        if end_tag {
            if let Some(index) = open[window..].iter().rposition(|&open| open == key) {
                open.truncate(window + index);
                if window + index < keep {
                    out.push_str(tag);
                }
            }
            continue;
        }
        let self_closing = tag.ends_with("/>");
        let raw = raw_text(&lower);
        let foreign =
            (self_closing || raw.is_some()) && open[window..].iter().any(|&open| open == svg || open == math);
        let index = if VOID_ELEMENTS.contains(&lower.as_str()) || (self_closing && foreign) {
            None
        } else {
            if let Some((closes, stops)) = implied_end(&lower) {
                let (closes, stops) = (closes.map(name_key), stops.map(name_key));
                let found = open[window..]
                    .iter()
                    .rposition(|open| closes.contains(open) || stops.contains(open))
                    .map(|index| window + index);
                if let Some(index) = found.filter(|&index| closes.contains(&open[index])) {
                    open.truncate(index);
                }
            }
            open.push(key);
            Some(open.len() - 1)
        };
        let kept = keep > 0 && index.is_none_or(|index| index < keep);
        if kept {
            out.push_str(tag);
        }
        let Some(escape_if_dropped) = raw.filter(|_| !foreign) else {
            continue;
        };
        let len = if lower == "plaintext" {
            rest.len()
        } else {
            raw_text_len(rest, &lower)
        };
        let (text, after) = rest.split_at(len);
        if kept {
            out.push_str(text);
        } else if escape_if_dropped {
            out.push_str(&text.replace('<', "&lt;"));
        }
        rest = after;
    }
    out.push_str(rest);
    out
}

/// A lowercase tag name as a number, so the model's stack compares cheaply.
fn name_key(name: &str) -> u64 {
    name.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3)
    })
}

/// The elements a start tag `name` closes, and those a search for them stops at.
fn implied_end(name: &str) -> Option<([&'static str; 2], [&'static str; 4])> {
    Some(match name {
        "td" | "th" => (["td", "th"], ["table", "", "", ""]),
        "tr" => (["tr", ""], ["table", "", "", ""]),
        "li" => (["li", ""], ["ul", "ol", "", ""]),
        "dd" | "dt" => (["dd", "dt"], ["dl", "", "", ""]),
        "p" => (["p", ""], ["table", "td", "th", "button"]),
        "option" => (["option", ""], ["select", "", "", ""]),
        _ => return None,
    })
}

/// For an element whose content html5ever reads as text up to its end tag: whether that text
/// shows when the element is dropped.
fn raw_text(name: &str) -> Option<bool> {
    match name {
        "style" | "script" | "title" | "xmp" | "iframe" | "noembed" | "noframes" | "noscript" => Some(false),
        "textarea" | "plaintext" => Some(true),
        _ => None,
    }
}

/// Bytes of `html` before the end tag of raw-text element `name`.
fn raw_text_len(html: &str, name: &str) -> usize {
    let mut from = 0;
    while let Some(found) = html[from..].find("</") {
        let at = from + found + 2;
        if html
            .get(at..at + name.len())
            .is_some_and(|tag| tag.eq_ignore_ascii_case(name))
            && (html.len() == at + name.len()
                || html[at + name.len()..].starts_with(['\t', '\n', '\x0c', '\r', ' ', '/', '>']))
        {
            return at - 2;
        }
        from = at;
    }
    html.len()
}

pub(crate) fn tag_name(tag: &str) -> &str {
    tag.split(['\t', '\n', '\x0c', '\r', ' ', '/', '>'])
        .next()
        .unwrap_or_default()
}

/// Bytes of the tag `html` starts with, `>` included. Quotes count only around attribute values.
pub(crate) fn tag_len(html: &str) -> usize {
    let bytes = html.as_bytes();
    let mut i = 1;
    while i < bytes.len() {
        match bytes[i] {
            b'>' => return i + 1,
            b'=' => {
                i += 1;
                while bytes.get(i).is_some_and(|b| b" \t\n\r\x0c".contains(b)) {
                    i += 1;
                }
                if let Some(&quote @ (b'"' | b'\'')) = bytes.get(i) {
                    i = html[i + 1..]
                        .find(char::from(quote))
                        .map_or(bytes.len(), |end| i + end + 2);
                }
            }
            _ => i += 1,
        }
    }
    bytes.len()
}

/// Plain text of an HTML body, for previews, search and the fallback reader.
pub fn html_to_text(html: &str) -> String {
    shallow_text(&html[..html.floor_char_boundary(MAX_HTML_BYTES)])
}

fn shallow_text(html: &str) -> String {
    to_text(shallow(html).as_deref().unwrap_or(html))
}

/// Plain text of HTML that [`sanitize_agent_html`](crate::sanitize_agent_html) wrote, captions
/// included. [`html_to_text`] leaves them out: a sender's `<style>` block may hide their table.
/// Never cut short, as the owner may approve the HTML from this text: the caller bounds `html`.
pub fn written_text(html: &str) -> String {
    shallow_text(&lift_captions(html))
}

/// Plain text of `html`, hiding what CSS hides. On the sanitised path there are no `<style>`
/// blocks, so only `style` attributes apply; on the `html_to_text` path raw `<style>` blocks apply too.
fn to_text(html: &str) -> String {
    let text = html2text::config::plain_no_decorate()
        .use_doc_css()
        .raw_mode(true)
        .allow_width_overflow()
        .string_from_read(html.as_bytes(), 80)
        .unwrap_or_default();
    text.lines()
        .map(|line| format!("{}\n", line.trim_end()))
        .collect()
}

/// The text a human sees in an HTML body, for agents: the sanitised HTML without what its inline
/// styles hide, by size, opacity, visibility or the colour of its background. Surface reduction,
/// not a boundary: CSS from `<style>` blocks is not applied.
pub(crate) fn visible_text(html: &str, attachments: &[Attachment]) -> String {
    let html = &html[..html.floor_char_boundary(MAX_HTML_BYTES)];
    to_text(&sanitize(html, attachments, true).html)
}

pub(crate) fn hides_content(style: &str) -> bool {
    style.split(';').any(|declaration| {
        let Some((name, value)) = declaration.split_once(':') else {
            return false;
        };
        let value = value.to_ascii_lowercase();
        let value = value.split("!important").next().unwrap_or_default().trim();
        match name.trim().to_ascii_lowercase().as_str() {
            "display" => value == "none",
            "visibility" => matches!(value, "hidden" | "collapse"),
            "opacity" | "font-size" => {
                let number = value.trim_end_matches(|c: char| c.is_ascii_alphabetic() || c == '%');
                number.parse::<f64>().is_ok_and(|n| n == 0.0)
            }
            _ => false,
        }
    })
}

struct Resolver {
    hide_invisible: bool,
    content_ids: Vec<Option<String>>,
    remote: Mutex<HashMap<String, usize>>,
    inline: Mutex<BTreeSet<usize>>,
}

impl Resolver {
    fn attribute<'v>(&self, element: &str, attribute: &str, value: &'v str) -> Option<Cow<'v, str>> {
        let loads_resource = matches!(
            (element, attribute),
            ("img", "src") | ("link", "href") | (_, "background")
        );
        // ammonia drops these addresses everywhere or nowhere, and a background picture has to stay known.
        let dropped = || Url::parse(value).map_or(true, |url| url.scheme() == "data");
        if matches!(attribute, "href" | "src" | "cite") && dropped() {
            return None;
        }
        if attribute == "style" {
            let rewritten = rewrite_css_urls(value, |url| self.resolve(url));
            if !self.hide_invisible {
                return rewritten.map(Cow::Owned);
            }
            let css = match rewritten {
                Some(css) if !value.contains("/*") && !hides_content(value) => css
                    .split(';')
                    .filter(|declaration| declaration.contains(':'))
                    .collect::<Vec<_>>()
                    .join(";"),
                _ => "display:none".to_owned(),
            };
            Some(Cow::Owned(css))
        } else if loads_resource {
            let resolved = self.resolve(value);
            // Text over a background image is kept, so the image has to stay known.
            if self.hide_invisible && attribute == "background" {
                return Some(Cow::Owned(resolved.unwrap_or_default()));
            }
            resolved.map(Cow::Owned)
        } else {
            Some(Cow::Borrowed(value))
        }
    }

    /// The placeholder for a resource URL, or `None` to drop it.
    fn resolve(&self, url: &str) -> Option<String> {
        let url = url.trim();
        let lower = url.to_ascii_lowercase();
        if lower.starts_with("cid:") {
            let cid = &url["cid:".len()..];
            let index = self
                .content_ids
                .iter()
                .position(|id| id.as_deref() == Some(cid))?;
            lock(&self.inline).insert(index);
            return Some(format!("attachment:{index}"));
        }
        if !["http://", "https://", "//"].iter().any(|p| lower.starts_with(p)) {
            return None;
        }
        let mut remote = self.remote();
        let next = remote.len();
        let index = *remote.entry(url.to_owned()).or_insert(next);
        Some(format!("remote:{index}"))
    }

    fn remote(&self) -> std::sync::MutexGuard<'_, HashMap<String, usize>> {
        lock(&self.remote)
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Replaces every `url(...)` in a CSS declaration list with `url(<resolve(url)>)`. Returns `None`,
/// dropping the whole attribute, for CSS this scanner cannot see through: escapes (`\75 rl(`)
/// and `image-set()`, which takes bare strings as URLs.
fn rewrite_css_urls(css: &str, resolve: impl Fn(&str) -> Option<String>) -> Option<String> {
    let lower = css.to_ascii_lowercase();
    if css.contains('\\') || lower.contains("image-set") {
        return None;
    }
    let mut out = String::with_capacity(css.len());
    let mut rest = 0;
    while let Some(found) = lower[rest..].find("url(") {
        let open = rest + found + "url(".len();
        let close = lower[open..].find(')').map_or(css.len(), |i| open + i);
        out.push_str(&css[rest..open]);
        let url = css[open..close].trim().trim_matches(['"', '\'']);
        out.push_str(&resolve(url).unwrap_or_default());
        out.push(')');
        rest = (close + 1).min(css.len());
    }
    out.push_str(&css[rest..]);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clean(html: &str) -> SanitizedHtml {
        sanitize_html(html, &[])
    }

    #[test]
    fn well_formed_nesting_keeps_its_structure() {
        let list =
            clean("<ul><li>Item<table><tr><td><li>sub</li></td><td>B</td></tr></table>after</li></ul>").html;
        assert!(list.ends_with("</table>after</li></ul>"), "{list}");
        let quote = clean("<ul><li>a<blockquote><li>q</li></blockquote>after</li></ul>").html;
        assert!(quote.ends_with("</blockquote>after</li></ul>"), "{quote}");
    }

    #[test]
    fn deep_nesting_is_flattened() {
        let depth = 10_000;
        let body = format!("{}deep text{}", "<div>".repeat(depth), "</div>".repeat(depth));
        let html = clean(&body).html;
        assert!(html.contains("deep text"));
        assert!(html.matches("<div>").count() <= MAX_DEPTH);
    }

    #[test]
    fn hostile_nesting_is_caught_within_its_first_piece() {
        let depth = 100_000;
        let body = format!("{}deep text{}", "<div>".repeat(depth), "</div>".repeat(depth));
        assert_eq!(too_deep_after(&body), Some(DEPTH_PIECE));
    }

    /// HTML that opens `formatting` elements inside a `<div>`, which html5ever opens again in each
    /// of the `paragraphs` after it.
    fn reopening(formatting: &str, paragraphs: usize) -> String {
        format!("<div>{formatting}</div>{}", "<p>x</p>".repeat(paragraphs))
    }

    #[test]
    fn elements_html5ever_opens_again_do_not_multiply_a_body() {
        let many: String = (0..200).map(|i| format!("<b id={i}>")).collect();
        let long = format!("<b title=\"{}\">", "y".repeat(10_000));
        let valueless = "<b align valign bgcolor width height border cellpadding cellspacing dir color face \
            size lang title>"
            .to_owned();
        let dropped: String = (0..2_000).map(|i| format!(" a{i}")).collect();
        for formatting in [many, long, valueless, format!("<b{dropped}>")] {
            let body = reopening(&formatting, 5_000);
            assert!(shallow(&body).is_some(), "{}", &formatting[..20]);
            let html = clean(&body).html;
            assert!(html.contains('x'));
            assert!(
                html.len() < TREE_BYTES + TREE_BYTES_PER_BYTE * body.len(),
                "{}",
                html.len()
            );
        }
        let ordinary = clean(&reopening("<font color=\"red\"><i>", 500)).html;
        assert_eq!(
            ordinary.matches("<font color=\"red\"><i>x</i></font>").count(),
            500
        );
    }

    #[test]
    fn perf_hostile_nesting_is_rejected_before_the_sanitiser_parses_it() {
        let budget = std::time::Duration::from_millis(if cfg!(debug_assertions) { 5_000 } else { 100 });
        for unit in ["<div></span>", "<div>"] {
            let body = format!("{}deep text", unit.repeat((MAX_HTML_BYTES - 16) / unit.len()));
            for convert in [|html: &str| clean(html).html, html_to_text] {
                let start = std::time::Instant::now();
                let out = convert(&body);
                let took = start.elapsed();
                assert!(out.contains("deep text"), "{unit}");
                assert!(took < budget, "{unit}: {took:?}");
            }
        }
    }

    #[test]
    fn deeply_nested_html_converts_to_text() {
        let depth = 10_000;
        let body = format!("{}deep text{}", "<div>".repeat(depth), "</div>".repeat(depth));
        assert_eq!(html_to_text(&body).trim(), "deep text");
    }

    #[test]
    fn written_text_reaches_the_end_of_html_that_lifting_its_captions_makes_too_long() {
        let end = "</caption></table><p>last words</p>";
        let mut html = "<table style=\"text-align:left\"><caption>".to_owned();
        html.push_str(&"word ".repeat((MAX_HTML_BYTES - html.len() - end.len()) / 5));
        html.push_str(end);
        assert!(lift_captions(&html).len() > MAX_HTML_BYTES);
        assert_eq!(written_text(&html).lines().last(), Some("last words"));
    }

    #[test]
    fn hostile_nesting_shapes_convert_to_text() {
        for unit in [
            "<div/>",
            "<div></span>",
            "<div><br></span>",
            "<br\u{b}>",
            "<p\u{a0}>",
            "<div><table></div>",
            "<div a=\"</div>\">",
            "<div a=\">\" </div>",
        ] {
            let body = format!("{}deep text", unit.repeat(10_000));
            assert!(html_to_text(&body).contains("deep text"), "{unit}");
        }
    }

    #[test]
    fn stray_quotes_do_not_hide_deep_nesting() {
        for prefix in ["<!-- \" -->", "<div a=b\">", "<?pi \"?>"] {
            let body = format!("{prefix}{}deep text", "<div>".repeat(10_000));
            assert!(html_to_text(&body).contains("deep text"), "{prefix}");
        }
    }

    #[test]
    fn many_void_tags_keep_their_text() {
        let body = format!("{}<a href=\"https://x.test\">link</a>", "<br>".repeat(300));
        assert!(html_to_text(&body).contains("link"));
    }

    #[test]
    fn a_wide_shallow_body_keeps_the_text_of_the_direct_path() {
        let body = format!("{}<p>tail</p>", "<div><span>x</span></div>".repeat(300));
        assert!(!may_nest_too_deep(&body));
        let direct = html2text::config::plain_no_decorate()
            .raw_mode(true)
            .allow_width_overflow()
            .string_from_read(body.as_bytes(), 80)
            .unwrap();
        let direct: String = direct.lines().map(|l| format!("{}\n", l.trim_end())).collect();
        assert_eq!(html_to_text(&body), direct);
    }

    #[test]
    fn a_long_body_is_cut_at_a_character_boundary() {
        let body = format!("<p>early</p>{}<p>late</p>", "日".repeat(MAX_HTML_BYTES / 3));
        assert!(!body.is_char_boundary(MAX_HTML_BYTES));
        let text = html_to_text(&body);
        assert!(text.contains("early") && !text.contains("late"));
    }

    #[test]
    fn a_sloppy_newsletter_keeps_its_markup() {
        let cell = r#"<!--[if mso]><table><![endif]--><td><font face="Arial">x</td><!-- cell -->"#;
        let body = format!(
            r#"<!DOCTYPE html><title>Weekly title</title><style>p{{color:red}}</style><table><tr>{}</tr></table><a href="https://x.test/">link</a>"#,
            cell.repeat(300)
        );
        assert!(!may_nest_too_deep(&body));
        let html = clean(&body).html;
        assert_eq!(
            (
                html.matches("<td>").count(),
                html.contains(r#"<a href="https://x.test/""#)
            ),
            (300, true)
        );
        assert!(!html_to_text(&body).contains("color:red"));
    }

    #[test]
    fn a_deep_body_keeps_its_links_and_hides_its_style() {
        let body = format!(
            r#"<!DOCTYPE html><style>p{{color:red}}</style><!-- note --><a href="https://x.test/">link</a>{}deep text{}"#,
            "<div>".repeat(300),
            "</div>".repeat(300)
        );
        let html = clean(&body).html;
        assert!(html.contains(r#"<a href="https://x.test/""#), "{html}");
        let text = html_to_text(&body);
        assert!(text.contains("link") && text.contains("deep text"), "{text}");
        assert!(!text.contains("color:red") && !text.contains("note"), "{text}");
    }

    #[test]
    fn a_body_the_cut_cannot_flatten_keeps_only_its_text() {
        let reopened: String = (0..1000).map(|i| format!("<div><b id={i}></div>")).collect();
        let body = format!("<title>Weekly title</title><style>p{{color:red}}</style>{reopened}deep text");
        assert!(may_nest_too_deep(&flatten(&body, FLAT_DEPTH)));
        let text = shallow(&body).unwrap();
        assert_eq!(text, "deep text");
    }

    fn image(content_id: &str) -> Attachment {
        Attachment {
            name: None,
            content_type: "image/png".into(),
            charset: None,
            size: 1,
            content_id: Some(content_id.into()),
            part: vec![1],
            encoding: crate::TransferEncoding::Plain,
            stored: true,
            body: 0..0,
        }
    }

    #[test]
    fn keeps_only_what_can_neither_run_nor_load() {
        for (written, kept) in [
            ("<p>a<script>alert(1)</script></p>", "<p>a</p>"),
            (r#"<p onclick="x()" onmouseover="y()">a</p>"#, "<p>a</p>"),
            (
                r#"<form action="https://evil.example/"><input name="pw">a</form>"#,
                "a",
            ),
            (r#"<iframe src="https://evil.example/">fallback</iframe>b"#, "b"),
            ("<title>T</title><style>p{color:red}</style><p>a</p>", "<p>a</p>"),
            (
                r#"<a href="javascript:alert(1)">a</a>"#,
                r#"<a rel="noopener noreferrer">a</a>"#,
            ),
            (
                r#"<a href="https://example.com/">a</a>"#,
                r#"<a href="https://example.com/" rel="noopener noreferrer">a</a>"#,
            ),
            (
                r#"<div style="background:url(javascript:x)">a</div>"#,
                r#"<div style="background:url()">a</div>"#,
            ),
            (
                r#"<div style="background:\75 rl(https://a.example/x)">a</div>"#,
                "<div>a</div>",
            ),
            (
                r#"<div style="background-image:image-set(&quot;https://t/p.png&quot; 1x)">a</div>"#,
                "<div>a</div>",
            ),
            (
                r#"<div style="background-image:IMAGE-SET('https://t/p.png' 1x)">a</div>"#,
                "<div>a</div>",
            ),
            (
                r#"<img src="data:image/png;base64,AA=="><img src="/x.png">"#,
                "<img><img>",
            ),
        ] {
            assert_eq!(clean(written).html, kept, "{written}");
        }
    }

    #[test]
    fn keeps_layout_attributes_and_inline_styles() {
        let html = r##"<table width="600" bgcolor="#fff"><tr><td style="padding:4px">a</td></tr></table>"##;
        assert_eq!(
            clean(html).html,
            r##"<table width="600" bgcolor="#fff"><tbody><tr><td style="padding:4px">a</td></tr></tbody></table>"##
        );
    }

    #[test]
    fn replaces_remote_image_with_placeholder() {
        let out = clean(r#"<img src="https://t.example/pixel.gif" alt="x">"#);
        assert_eq!(
            (out.html.as_str(), out.remote_resources),
            (
                r#"<img src="remote:0" alt="x">"#,
                vec!["https://t.example/pixel.gif".to_owned()]
            )
        );
    }

    #[test]
    fn a_message_whose_only_remote_images_are_unseen_has_nothing_to_load() {
        let pixels = [
            r#"width="1" height="1""#,
            r#"width="0" height="0""#,
            r#"height="1px""#,
            r#"style="width:1px;height:1px""#,
            r#"style="display: none !important""#,
            r#"width="600" style="visibility:hidden""#,
        ];
        for pixel in pixels {
            let out = clean(&format!(
                r#"<p>Hi</p><img src="https://t.example/open?u=1" {pixel} alt="x">"#
            ));
            assert_eq!(
                (out.html.as_str(), out.remote_resources),
                ("<p>Hi</p>", Vec::new()),
                "{pixel}"
            );
        }
    }

    #[test]
    fn dropping_a_tracking_pixel_leaves_the_other_images() {
        let out = clean(
            r#"<img src="https://t.example/open" width="1" height="1"><img src="https://a.example/logo.png" width="120" height="1"><img src="https://a.example/hr.png" width="100%" height="1"><img src="https://a.example/x.png" style="font-size:0">"#,
        );
        assert_eq!(
            out.html,
            r#"<img src="remote:1" width="120" height="1"><img src="remote:2" width="100%" height="1"><img src="remote:3" style="font-size:0">"#
        );
        assert_eq!(out.remote_resources[1], "https://a.example/logo.png");
    }

    #[test]
    fn collects_each_remote_url_once() {
        let out = clean(
            r#"<img src="http://a.example/1.png"><img src="http://b.example/2.png"><img src="http://a.example/1.png">"#,
        );
        assert_eq!(
            out.html,
            r#"<img src="remote:0"><img src="remote:1"><img src="remote:0">"#
        );
    }

    #[test]
    fn indexes_many_distinct_remote_urls_in_order() {
        let url = |i: usize| format!("https://t.example/p?id={i}");
        let html: String = (0..2_000).map(|i| format!(r#"<img src="{}">"#, url(i))).collect();
        let out = clean(&html);
        assert_eq!(
            (out.remote_resources.len(), &out.remote_resources[1_999]),
            (2_000, &url(1_999))
        );
        assert!(out.html.ends_with(r#"<img src="remote:1999">"#));
    }

    #[test]
    fn replaces_css_urls_in_style_attributes() {
        let out = clean(
            r#"<div style="background: URL( 'https://a.example/bg.png' ) no-repeat; color: red">a</div>"#,
        );
        assert_eq!(
            (out.html.as_str(), out.remote_resources.len()),
            (
                r#"<div style="background: URL(remote:0) no-repeat; color: red">a</div>"#,
                1
            )
        );
    }

    #[test]
    fn replaces_background_attribute() {
        let out = clean(r#"<table background="https://a.example/bg.jpg"><tr><td>a</td></tr></table>"#);
        assert!(out.html.starts_with(r#"<table background="remote:0">"#));
    }

    #[test]
    fn drops_addresses_that_lead_nowhere_outside_their_website() {
        let html = r#"<a href="/x">a</a><a href="//a.example/x">b</a><blockquote cite="x">c</blockquote><img src="x.png"><img src="//a.example/x.png"><table background="a.jpg"></table>"#;
        let sent = builder().clean(html).to_string();
        let shown = clean(html);
        for html in [&sent, &shown.html] {
            assert!(
                !html.contains("x\"") && !html.contains(".png") && !html.contains(".jpg"),
                "{html}"
            );
        }
        assert_eq!(shown.remote_resources, Vec::<String>::new());
        let background = clean(r#"<table background="//a.example/bg.jpg"><tr><td>a</td></tr></table>"#);
        assert_eq!(background.remote_resources, ["//a.example/bg.jpg"]);
        let on_a_picture =
            r#"<table background="data:image/png;base64,AA"><tr><td style="color:white">a</td></tr></table>"#;
        assert_eq!(words(on_a_picture), "a");
        let text = sanitize(r#"<a href="data:text/html,x">a</a>"#, &[], true).html;
        assert!(!text.contains("data:"), "{text}");
    }

    #[test]
    fn replaces_stylesheet_links() {
        let out = clean(r#"<link rel="stylesheet" href="https://a.example/s.css"><p>a</p>"#);
        assert_eq!(
            (out.html.as_str(), out.remote_resources),
            (
                r#"<link rel="stylesheet" href="remote:0"><p>a</p>"#,
                vec!["https://a.example/s.css".to_owned()]
            )
        );
    }

    #[test]
    fn resolves_cid_images_to_attachments() {
        let out = sanitize_html(
            r#"<img src="cid:logo@x"><img src="cid:missing@x">"#,
            &[image("other@x"), image("logo@x")],
        );
        assert_eq!(out.html, r#"<img src="attachment:1"><img>"#);
    }

    #[test]
    fn lists_the_attachments_shown_inline_once_each() {
        let out = sanitize_html(
            r#"<img src="cid:b@x"><p style="background: url(cid:a@x)"></p><img src="cid:b@x">"#,
            &[image("a@x"), image("unused@x"), image("b@x")],
        );
        assert_eq!(out.inline, [0, 2]);
    }

    #[test]
    fn visible_text_drops_what_inline_styles_hide() {
        for style in [
            "display:none",
            "DISPLAY : NONE",
            "visibility:hidden",
            "visibility: collapse",
            "font-size:0",
            "font-size: 0px !important",
            "color:red;font-size:0pt",
            "opacity:0",
            "font-size:0;",
            "visibility:hidden;",
            "opacity:0;",
            ";display:none",
            "x;display:none",
            "color:red;;font-size:0",
        ] {
            let html = format!(
                r#"<p>shown</p><p style="{style}">secret</p><div style="{style}"><b>deep secret</b></div><img style="{style}" alt="secret image" src="cid:none"><table style="{style}"><caption>secret caption</caption><tr><td>secret cell</td></tr></table><table title=" style=" style="{style}"><caption>secret caption</caption></table><img title=" style=" style="{style}" alt="secret image" src="cid:none"><img alt="missing image" src="cid:none">"#
            );
            let text = visible_text(&html, &[]);
            assert!(text.contains("shown"), "{style}: {text:?}");
            assert!(text.contains("missing image"), "{style}: {text:?}");
            assert!(!text.contains("secret"), "{style}: {text:?}");
        }
    }

    #[test]
    fn visible_text_drops_content_whose_style_cannot_be_inspected() {
        for style in [
            r"display:none;font-family:\\",
            r"d\69splay:none",
            "display:none;background:image-set(x)",
            "visibility:/**/hidden",
            "font-size:/**/0",
            "visibility/**/:hidden",
        ] {
            let html = format!(
                r#"<p>shown</p><p style="{style}">secret</p><img style="{style}" alt="secret image" src="cid:none"><table style="{style}"><caption>secret caption</caption><tr><td>secret cell</td></tr></table><table title=" style=" style="{style}"><caption>secret caption</caption></table><img title=" style=" style="{style}" alt="secret image" src="cid:none">"#
            );
            let text = visible_text(&html, &[]);
            assert!(text.contains("shown"), "{style}: {text:?}");
            assert!(!text.contains("secret"), "{style}: {text:?}");
        }
    }

    #[test]
    fn a_caption_its_table_hides_reaches_no_text() {
        let clipped = r#"<table style="max-height:0;overflow:hidden"><caption>secret</caption></table>"#;
        let shown = r#"<table style="color:red"><caption>shown</caption></table>"#;
        assert_eq!(visible_text(&format!("{clipped}{shown}"), &[]).trim(), "shown");
        let styled = r#"<style>.h{display:none}</style><p>shown</p><table class="h"><caption>secret</caption></table>"#;
        assert_eq!(html_to_text(styled).trim(), "shown");
    }

    #[test]
    fn visible_text_keeps_what_styles_leave_visible() {
        let html = r#"<p style="font-size:0.8em">a</p><p style="font-size:12px;visibility:visible">b</p><p style="opacity:0.5">c</p>"#;
        let text = visible_text(html, &[]);
        assert_eq!(text.split_whitespace().collect::<Vec<_>>(), ["a", "b", "c"]);
    }

    fn words(html: &str) -> String {
        visible_text(html, &[])
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    }

    #[test]
    fn visible_text_drops_text_in_the_colour_of_its_background() {
        for html in [
            r#"<p style="color:white">secret</p>"#,
            r#"<p style="color:#fff">secret</p>"#,
            r#"<p style="COLOR: #FFFFFF !important">secret</p>"#,
            r#"<p style="color:rgb(255, 255, 255)">secret</p>"#,
            r#"<p style="color:rgba(255,255,255,1)">secret</p>"#,
            r#"<p style="color:rgb(100% 100% 100% / 50%)">secret</p>"#,
            r#"<p style="color:transparent">secret</p>"#,
            r#"<p style="color:rgba(0,0,0,0)">secret</p>"#,
            r#"<p style="color:black;color:white">secret</p>"#,
            r#"<p style="color:white !important;color:black">secret</p>"#,
            r#"<font color="white">secret</font>"#,
            r##"<font color="#ffffff">secret</font>"##,
            r#"<font color="FFFFFF">secret</font>"#,
            r#"<div style="color:#000;background-color:#000000">secret</div>"#,
            r#"<div style="background:navy"><span style="color:#000080">secret</span></div>"#,
            r#"<table bgcolor="red"><tr><td><p style="color:rgb(255,0,0)">secret</p></td></tr></table>"#,
            r#"<div style="background:rgb(0,128,0)"><font color="green">secret</font></div>"#,
            r#"<body style="background-color:#222"><p style="color:#222">secret</p></body>"#,
            r#"<body bgcolor=black><p style='color:#000'>secret</p></body>"#,
            r#"<div style="color:white"><a href="https://example.org">secret link</a></div>"#,
            r#"<div style="color:white"><table><caption>secret caption</caption><tr><td>secret</td></tr></table></div>"#,
            r#"<table style="color:white"><caption>secret caption</caption></table>"#,
            r#"<div style="color:white"><img alt="secret image" src="cid:none"></div>"#,
            r#"<img style="color:white" alt="secret image">"#,
        ] {
            assert_eq!(words(&format!("<p>shown</p>{html}")), "shown", "{html}");
        }
        // The body's own colour is every element's, unless one sets another.
        let html = r#"<body style="color:white"><p style="color:black">shown</p><p>secret</p></body>"#;
        assert_eq!(words(html), "shown");
    }

    #[test]
    fn visible_text_drops_text_too_faint_to_read() {
        for html in [
            r#"<p style="color:#fefefe">secret</p>"#,
            r#"<p style="color:snow">secret</p>"#,
            r#"<p style="color:rgba(0,0,0,0.02)">secret</p>"#,
            r##"<div bgcolor="#000000"><p style="color:#030303">secret</p></div>"##,
        ] {
            assert_eq!(words(&format!("<p>shown</p>{html}")), "shown", "{html}");
        }
    }

    #[test]
    fn visible_text_keeps_text_a_person_can_read() {
        for html in [
            r##"<table bgcolor="#c2410c"><tr><td style="color:#fff">kept</td></tr></table>"##,
            r#"<div style="background-color:#1c1917"><p style="color:white">kept</p></div>"#,
            r#"<a style="background:#0066cc;color:#ffffff">kept</a>"#,
            r#"<div style="background:url(https://example.org/a.jpg)"><p style="color:white">kept</p></div>"#,
            r#"<div style="background:#fff url('a.jpg') repeat-y"><p style="color:white">kept</p></div>"#,
            r#"<div style="background-image:linear-gradient(red,blue)"><p style="color:white">kept</p></div>"#,
            r#"<div style="background:linear-gradient(red,blue)"><p style="color:transparent">kept</p></div>"#,
            r#"<table background="a.jpg"><tr><td style="color:white">kept</td></tr></table>"#,
            r#"<body background="a.jpg"><p style="color:white">kept</p></body>"#,
            r#"<body style="background:#000"><p style="color:white">kept</p></body>"#,
            r#"<body><body bgcolor="black"><p style="color:white">kept</p>"#,
            r#"<html><html bgcolor="black"><p style="color:white">kept</p>"#,
            r#"<body text="x" bgcolor=000000><p style="color:white">kept</p></body>"#,
            r#"<!-- <body bgcolor="black"> --><body bgcolor="black"><p style="color:white">kept</p></body>"#,
            r#"<div style="background:var(--dark)"><p style="color:white">kept</p></div>"#,
            r#"<div style="background-color:hsl(0,0%,0%)"><p style="color:white">kept</p></div>"#,
            r#"<p style="color:var(--ink)">kept</p>"#,
            r#"<p style="color:white;color:var(--ink)">kept</p>"#,
            r#"<p style="color:ffffff">kept</p>"#,
            r#"<main style="background:#000"><p style="color:white">kept</p></main>"#,
            r#"<address style="background:#000"><p style="color:white">kept</p></address>"#,
            r#"<fieldset style="background-color:#000"><p style="color:white">kept</p></fieldset>"#,
            r#"<menu bgcolor="black"><li style="color:white">kept</li></menu>"#,
            r#"<x-card style="background:#000"><span style="color:white">kept</span></x-card>"#,
            r#"<o:p style="background:#000"><span style="color:white">kept</span></o:p>"#,
            r#"<p style="color:#cccccc">kept</p>"#,
            r#"<p style="color:#9aa5b1;background:#f4f4f4">kept</p>"#,
            r#"<p style="color:rgba(0,0,0,0.3)">kept</p>"#,
            r#"<div style="color:black;background:black"></div><p>kept</p>"#,
            r#"<div style="background:black"><div style="background:transparent;color:white">kept</div></div>"#,
        ] {
            assert_eq!(words(html), "kept", "{html}");
        }
    }

    #[test]
    fn visible_text_keeps_a_white_spacer_between_words() {
        let html = r#"<p>Order<span style="color:#fff">&nbsp;</span>123</p>"#;
        assert_eq!(words(html), "Order 123");
    }

    #[test]
    fn visible_text_ignores_the_style_of_an_element_it_never_keeps() {
        let html = r#"<script style="x">no</script><style style="x">no</style><title style="x">no</title>
            <svg style="background:#000"></svg><xmp style="x"></xmp><p>kept</p>"#;
        assert_eq!(words(html), "kept");
    }

    #[test]
    fn visible_text_keeps_a_readable_child_of_a_hidden_parent() {
        let html = r#"<div style="color:white">secret<p style="color:#333">kept</p>secret<font color="black">too</font>
            <span style="background:black">and</span></div>"#;
        assert_eq!(words(html), "kept too and");
    }

    #[test]
    fn newsletters_lose_no_text_to_the_colour_rule() {
        for raw in [
            &include_bytes!("../tests/corpus/01-newsletter-tables.eml")[..],
            include_bytes!("../tests/corpus/29-newsletter-essay.eml"),
            include_bytes!("../tests/corpus/30-newsletter-receipt.eml"),
            include_bytes!("../tests/corpus/31-newsletter-release-notes.eml"),
            include_bytes!("../tests/corpus/32-newsletter-promo-columns.eml"),
        ] {
            let message = crate::parse(raw);
            let html = message
                .html
                .as_deref()
                .expect("the newsletters have an HTML part");
            // With no colour property left, the rule has nothing to act on.
            let before = visible_text(&html.replace("color", "x-ink"), &message.attachments);
            assert_eq!(visible_text(html, &message.attachments), before);
        }
    }

    #[test]
    fn sanitised_html_keeps_visibility_hidden_for_display() {
        let html = clean(r#"<p style="visibility:hidden">x</p>"#).html;
        assert!(!html.contains("display"), "{html}");
    }

    #[test]
    fn html_to_text_keeps_words_and_drops_markup() {
        let text = html_to_text("<h1>Title</h1><p>Hello <b>world</b></p><script>x()</script>");
        assert_eq!(text, "# Title\n\nHello world\n");
    }

    #[test]
    fn html_to_text_of_table_layout_has_no_borders_or_padding() {
        let text = html_to_text(
            r#"<table width="600"><tr><td>Weekly digest</td></tr><tr><td>Story one</td><td>Story two</td></tr></table>"#,
        );
        assert!(text.trim_start().starts_with("Weekly digest"), "{text:?}");
        assert!(!text.contains(['─', '│', '┬', '┴', '┼']), "{text:?}");
        assert!(text.lines().all(|line| line == line.trim_end()), "{text:?}");
    }
}
