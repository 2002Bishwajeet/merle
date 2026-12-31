//! A written [`Document`] as the parts of a message, and read back from the Markdown of older drafts and from pasted
//! HTML.
// Which elements are blocks and which are transparent follows Aviary's importer (`src/blocks/html.rs`, Apache-2.0).
// See THIRD_PARTY_NOTICES.md.

use std::cell::RefCell;
use std::ops::Range;

use engine::Document;
use engine::document::{Block, IMAGE, LINE_BREAK, Line, Mark, Style};
use html5ever::Attribute;
use html5ever::tendril::StrTendril;
use html5ever::tokenizer::states::RawKind;
use html5ever::tokenizer::{
    BufferQueue, Tag, TagKind, Token, TokenSink, TokenSinkResult, Tokenizer, TokenizerOpts,
};
use markdown::mdast::{List, Node};

use crate::MAX_HTML_BYTES;
use crate::rich::{escape_html, linkable, parse, strict_blocks};

/// How deep pasted elements nest before the ones within are read as text.
const MAX_DEPTH: usize = 256;

/// The `text/html` body for `document`.
pub fn document_to_html(document: &Document) -> String {
    let links = links(document);
    let mut html = String::new();
    let mut lines: Vec<Line> = document.lines().collect();
    while lines
        .last()
        .is_some_and(|line| line.range.is_empty() && line.block == Block::Paragraph)
    {
        lines.pop();
    }
    for group in lines.chunk_by(|a, b| a.block == b.block) {
        let (open, close) = match group[0].block {
            Block::Paragraph | Block::Quote => {
                let quote = group[0].block == Block::Quote;
                html.push_str(if quote { "<blockquote>\n" } else { "" });
                paragraphs_html(document, group, &links, &mut html);
                html.push_str(if quote { "</blockquote>\n" } else { "" });
                continue;
            }
            Block::Bullet => ("<ul>\n".to_owned(), "</ul>\n"),
            Block::Number if group[0].number > 1 => {
                (format!("<ol start=\"{}\">\n", group[0].number), "</ol>\n")
            }
            Block::Number => ("<ol>\n".to_owned(), "</ol>\n"),
        };
        html.push_str(&open);
        for line in group {
            html.push_str("<li>");
            inline_html(document, line.range.clone(), &links, &mut html);
            html.push_str("</li>\n");
        }
        html.push_str(close);
    }
    html
}

/// `lines` as paragraphs, which an empty line parts. Those a margin doesn't stand for are kept as line breaks.
fn paragraphs_html(document: &Document, lines: &[Line], links: &[(Range<usize>, String)], out: &mut String) {
    let mut runs = lines
        .chunk_by(|a, b| a.range.is_empty() == b.range.is_empty())
        .peekable();
    let mut open = false;
    while let Some(run) = runs.next() {
        if !open {
            out.push_str("<p>");
        }
        if !run[0].range.is_empty() {
            for (index, line) in run.iter().enumerate() {
                out.push_str(if index > 0 { "<br>\n" } else { "" });
                inline_html(document, line.range.clone(), links, out);
            }
            open = true;
        } else if open {
            let parted = usize::from(runs.peek().is_some());
            let kept = run.len() - parted;
            if kept > 0 {
                out.push_str(&"<br>\n".repeat(kept + 1));
            }
            open = false;
        } else {
            out.push_str(&"<br>\n".repeat(run.len()));
            open = runs.peek().is_some();
        }
        if !open || runs.peek().is_none() {
            out.push_str("</p>\n");
            open = false;
        }
    }
}

fn inline_html(document: &Document, range: Range<usize>, links: &[(Range<usize>, String)], out: &mut String) {
    let within = |at: &usize| range.contains(at);
    let marks = document
        .marks()
        .iter()
        .filter(|mark| mark.start < range.end && mark.end > range.start);
    let marks: Vec<&Mark> = marks.collect();
    let links: Vec<_> = links
        .iter()
        .filter(|(link, _)| link.start < range.end && link.end > range.start)
        .collect();
    let mut cuts: Vec<usize> = marks
        .iter()
        .flat_map(|mark| [mark.start, mark.end])
        .chain(links.iter().flat_map(|(link, _)| [link.start, link.end]))
        .filter(within)
        .chain([range.start, range.end])
        .collect();
    cuts.sort_unstable();
    cuts.dedup();

    let mut open: Vec<(&str, String)> = Vec::new();
    let mut spaced = true;
    for cut in cuts.windows(2) {
        let at = cut[0];
        let mut wanted: Vec<(&str, String)> = Vec::new();
        if let Some((_, address)) = links.iter().find(|(link, _)| link.contains(&at)) {
            wanted.push(("a", format!("<a href=\"{}\">", escape_html(address))));
        }
        let mut image = None;
        for mark in marks.iter().filter(|mark| (mark.start..mark.end).contains(&at)) {
            match &mark.style {
                Style::Bold => wanted.push(("strong", "<strong>".to_owned())),
                Style::Italic => wanted.push(("em", "<em>".to_owned())),
                Style::Link(_) => {}
                Style::Image { content_id, name } => image = Some((content_id, name)),
            }
        }
        let same = open.iter().zip(&wanted).take_while(|(a, b)| a == b).count();
        for (tag, _) in open.drain(same..).rev() {
            out.push_str(&format!("</{tag}>"));
        }
        for (tag, start) in wanted.into_iter().skip(same) {
            out.push_str(&start);
            open.push((tag, start));
        }
        match image {
            Some((content_id, name)) => {
                out.push_str(&format!(
                    "<img src=\"cid:{}\" alt=\"{}\">",
                    escape_html(content_id),
                    escape_html(name)
                ));
                spaced = false;
            }
            None => text_html(&document.as_str()[cut[0]..cut[1]], &mut spaced, out),
        }
    }
    for (tag, _) in open.iter().rev() {
        out.push_str(&format!("</{tag}>"));
    }
}

/// `text` as HTML that shows every space in it. `spaced` is whether what comes before it ends in one or in nothing.
fn text_html(text: &str, spaced: &mut bool, out: &mut String) {
    let mut plain = String::with_capacity(text.len());
    for c in text.chars() {
        if c == LINE_BREAK {
            out.push_str(&escape_html(&std::mem::take(&mut plain)));
            out.push_str("<br>\n");
        } else if c == ' ' && *spaced {
            plain.push('\u{a0}');
        } else {
            plain.push(c);
        }
        *spaced = c == LINE_BREAK || (c == ' ' && !*spaced);
    }
    out.push_str(&escape_html(&plain));
}

/// The `text/plain` body for `document`: its lines, list items by their marker, links followed by their address.
pub fn document_to_text(document: &Document) -> String {
    let mut out = String::new();
    for line in document.lines() {
        if line.range.start > 0 {
            out.push('\n');
        }
        let (marker, indent) = match line.block {
            Block::Paragraph => (String::new(), String::new()),
            Block::Bullet => ("- ".to_owned(), "  ".to_owned()),
            Block::Number => {
                let marker = format!("{}. ", line.number);
                let indent = " ".repeat(marker.len());
                (marker, indent)
            }
            Block::Quote => ("> ".to_owned(), "> ".to_owned()),
        };
        let text = line_text(document, &line.range).replace(LINE_BREAK, &format!("\n{indent}"));
        out.push_str(if text.is_empty() {
            marker.trim_end()
        } else {
            &marker
        });
        out.push_str(&text);
    }
    out.truncate(out.trim_end_matches('\n').len());
    out
}

fn line_text(document: &Document, line: &Range<usize>) -> String {
    let text = document.as_str();
    let mut out = String::new();
    let mut at = line.start;
    let mut marks: Vec<&Mark> = document
        .marks()
        .iter()
        .filter(|mark| line.start < mark.end && mark.end <= line.end)
        .collect();
    // The address of a link comes after an image it ends in.
    marks.sort_by_key(|mark| (mark.end, matches!(mark.style, Style::Link(_))));
    for mark in marks {
        match &mark.style {
            Style::Bold | Style::Italic => {}
            Style::Link(address) => {
                out.push_str(&text[at..mark.end]);
                at = mark.end;
                let shown = &text[mark.start..mark.end];
                if shown != address && Some(shown) != address.strip_prefix("mailto:") {
                    out.push_str(&format!(" <{address}>"));
                }
            }
            Style::Image { name, .. } => {
                out.push_str(&text[at..mark.start]);
                at = mark.end;
                match name.is_empty() {
                    true => out.push_str("[image]"),
                    false => out.push_str(&format!("[image: {name}]")),
                }
            }
        }
    }
    out.push_str(&text[at..line.end]);
    out
}

/// The links of `document` and their addresses, in order: those it has, and the web addresses its text spells out.
pub fn links(document: &Document) -> Vec<(Range<usize>, String)> {
    let linked = document.marks().iter().filter_map(|mark| match &mark.style {
        Style::Link(address) => Some((mark.start..mark.end, address.clone())),
        _ => None,
    });
    let mut links: Vec<_> = linked.collect();
    let known = links.len();
    let text = document.as_str();
    let mut start = 0;
    for word in text.split_inclusive(|c: char| c.is_whitespace() || matches!(c, IMAGE | '<' | '>' | '"')) {
        let end = start + word.len();
        if let Some((spelt, address)) = spelt_address(word) {
            let range = start + spelt.start..start + spelt.end;
            let taken = |(link, _): &(Range<usize>, String)| link.start < range.end && range.start < link.end;
            if !links[..known].iter().any(taken) {
                links.push((range, address));
            }
        }
        start = end;
    }
    links.sort_by_key(|(range, _)| range.start);
    links
}

/// Where `word` spells out a web address, and the address it links to.
fn spelt_address(word: &str) -> Option<(Range<usize>, String)> {
    let start = word.len() - word.trim_start_matches(['(', '[', '{', '\'']).len();
    let rest = &word[start..];
    let scheme = ["https://", "http://", "www."].into_iter().find(|scheme| {
        rest.get(..scheme.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(scheme))
    })?;
    let mut spelt = rest.trim_end();
    loop {
        let shorter = spelt.trim_end_matches(['.', ',', ';', ':', '!', '?', '\'', '*', '_', ']', '}']);
        // A bracket closes the address only when it opened in it.
        spelt = match shorter.strip_suffix(')') {
            Some(before) if shorter.matches('(').count() < shorter.matches(')').count() => before,
            _ if shorter.len() == spelt.len() => break,
            _ => shorter,
        };
    }
    let host = spelt.get(scheme.len()..)?;
    if !host.starts_with(char::is_alphanumeric) || (scheme == "www." && !host.contains('.')) {
        return None;
    }
    let address = match scheme {
        "www." => format!("http://{spelt}"),
        _ => spelt.to_owned(),
    };
    Some((start..start + spelt.len(), address))
}

/// A document as it is written line by line.
#[derive(Default)]
struct Writer {
    text: String,
    blocks: Vec<Block>,
    marks: Vec<Mark>,
}

impl Writer {
    /// Starts a line that is `block`.
    fn line(&mut self, block: Block) {
        if !self.blocks.is_empty() {
            self.text.push('\n');
        }
        self.blocks.push(block);
    }

    fn push(&mut self, text: &str, styles: &[Style]) {
        let start = self.text.len();
        self.text.push_str(text);
        self.marks.extend(styles.iter().map(|style| Mark {
            start,
            end: self.text.len(),
            style: style.clone(),
        }));
    }

    fn image(&mut self, content_id: &str, name: &str, styles: &[Style]) {
        let image = Style::Image {
            content_id: content_id.to_owned(),
            name: name.to_owned(),
        };
        self.push(&IMAGE.to_string(), &[styles, &[image]].concat());
    }

    /// The number a numbered item started now shows.
    fn next_number(&self) -> usize {
        let list = self.blocks.iter().rev();
        let list = list.take_while(|block| matches!(block, Block::Bullet | Block::Number));
        list.filter(|block| **block == Block::Number).count() + 1
    }

    fn finish(self) -> Document {
        Document::from_parts(self.text, self.blocks, self.marks)
    }
}

/// The document a Markdown draft describes, as drafts were written before they kept their formatting apart. What a
/// document can't hold stays as text: a heading is a bold line, code its lines, and an item within an item one of its
/// own.
pub fn markdown_to_document(markdown: &str) -> Document {
    let mut writer = Writer::default();
    let (mut before, mut written) = (0, 0);
    for piece in strict_blocks(markdown) {
        for node in parse(piece) {
            let first = node.position().map_or(1, |at| at.start.line);
            for _ in written + 1..before + first {
                writer.line(Block::Paragraph);
            }
            markdown_block(&node, Block::Paragraph, &mut writer);
            written = before + last_line(&node);
        }
        before += piece.matches('\n').count();
    }
    writer.finish()
}

/// The line `node` ends on. A list's own position goes on over the empty lines after it.
fn last_line(node: &Node) -> usize {
    match (node, node.children().and_then(|children| children.last())) {
        (Node::List(_) | Node::ListItem(_) | Node::Blockquote(_), Some(child)) => last_line(child),
        _ => node.position().map_or(1, |at| at.end.line),
    }
}

fn markdown_block(node: &Node, block: Block, out: &mut Writer) {
    match node {
        Node::Paragraph(paragraph) => {
            out.line(block);
            markdown_inline(&paragraph.children, block, &[], out);
        }
        Node::Heading(heading) => {
            out.line(block);
            markdown_inline(&heading.children, block, &[Style::Bold], out);
        }
        Node::Blockquote(quote) => {
            let mut written = None;
            for child in &quote.children {
                let first = child.position().map_or(1, |at| at.start.line);
                for _ in written.unwrap_or(first) + 1..first {
                    out.line(Block::Quote);
                }
                markdown_block(child, Block::Quote, out);
                written = Some(last_line(child));
            }
        }
        Node::List(list) => markdown_list(list, block, out),
        Node::Code(code) => {
            for line in code.value.split('\n') {
                out.line(block);
                out.push(line, &[]);
            }
        }
        Node::ThematicBreak(_) => {
            out.line(block);
            out.push("---", &[]);
        }
        other => {
            out.line(block);
            markdown_inline(std::slice::from_ref(other), block, &[], out);
        }
    }
}

fn markdown_list(list: &List, block: Block, out: &mut Writer) {
    let first = list.start.map_or(1, |start| usize::try_from(start).unwrap_or(1));
    // A list numbered as no list in a document is, and one in a quote, keep their markers as text.
    let as_text = block == Block::Quote || (list.ordered && out.next_number() != first);
    let items = list.children.iter().filter_map(|item| match item {
        Node::ListItem(item) => Some(item),
        _ => None,
    });
    for (number, item) in (first..).zip(items) {
        let block = match list.ordered {
            _ if as_text => block,
            true => Block::Number,
            false => Block::Bullet,
        };
        if as_text {
            line_break(block, out);
            let marker = if list.ordered {
                format!("{number}. ")
            } else {
                "- ".to_owned()
            };
            out.push(&marker, &[]);
        } else {
            out.line(block);
        }
        for (index, child) in item.children.iter().enumerate() {
            match child {
                Node::Paragraph(paragraph) => {
                    if index > 0 {
                        line_break(block, out);
                    }
                    markdown_inline(&paragraph.children, block, &[], out);
                }
                other => markdown_block(other, block, out),
            }
        }
    }
}

/// The next line of `block`: within it, when it is a list item.
fn line_break(block: Block, out: &mut Writer) {
    match block {
        Block::Paragraph | Block::Quote => out.line(block),
        Block::Bullet | Block::Number => out.push(&LINE_BREAK.to_string(), &[]),
    }
}

fn markdown_inline(nodes: &[Node], block: Block, styles: &[Style], out: &mut Writer) {
    let with = |style: Style| [styles, &[style]].concat();
    let text = |text: &str, styles: &[Style], out: &mut Writer| {
        for (index, line) in text.split('\n').enumerate() {
            if index > 0 {
                line_break(block, out);
            }
            out.push(line, styles);
        }
    };
    for node in nodes {
        match node {
            Node::Text(node) => text(&node.value, styles, out),
            Node::InlineCode(code) => text(&code.value, styles, out),
            Node::Html(html) => text(&html.value, styles, out),
            Node::Emphasis(node) => markdown_inline(&node.children, block, &with(Style::Italic), out),
            Node::Strong(node) => markdown_inline(&node.children, block, &with(Style::Bold), out),
            Node::Break(_) => line_break(block, out),
            Node::Link(link) if linkable(&link.url) => {
                let spelt = |scheme: &str| {
                    let rest = link.url.strip_prefix(scheme);
                    matches!(link.children.as_slice(), [Node::Text(text)] if rest == Some(&text.value))
                };
                match ["", "http://", "mailto:"].into_iter().any(spelt) {
                    true => markdown_inline(&link.children, block, styles, out),
                    false => {
                        markdown_inline(&link.children, block, &with(Style::Link(link.url.clone())), out);
                    }
                }
            }
            Node::Image(image) => match image.url.strip_prefix("cid:") {
                Some(content_id) => out.image(content_id, &image.alt, styles),
                None if linkable(&image.url) && !image.alt.is_empty() => {
                    text(&image.alt, &with(Style::Link(image.url.clone())), out);
                }
                None => text(&image.alt, styles, out),
            },
            other => {
                if let Some(children) = other.children() {
                    markdown_inline(children, block, styles, out);
                }
            }
        }
    }
}

/// The document pasted `html` shows: its lines, lists, quotes, bold, italic, links, and the images it shows by `cid:`
/// link. Everything else about how it looks is left out, and nothing in it runs or loads.
pub fn html_to_document(html: &str) -> Document {
    let html = &html[..html.floor_char_boundary(MAX_HTML_BYTES)];
    let tokenizer = Tokenizer::new(Page::default(), TokenizerOpts::default());
    let input = BufferQueue::default();
    input.push_back(StrTendril::from_slice(html));
    while let html5ever::TokenizerResult::Script(_) = tokenizer.feed(&input) {}
    tokenizer.end();
    tokenizer.sink.0.take().writer.finish()
}

#[derive(Default)]
struct Page(RefCell<Reader>);

impl TokenSink for Page {
    type Handle = ();

    fn process_token(&self, token: Token, _: u64) -> TokenSinkResult<()> {
        let mut reader = self.0.borrow_mut();
        match token {
            Token::CharacterTokens(text) => reader.text(&text),
            Token::TagToken(Tag {
                kind: TagKind::EndTag,
                name,
                ..
            }) => reader.close(&name),
            Token::TagToken(Tag { name, attrs, .. }) => {
                reader.open(&name, &attrs);
                // Without a tree builder the tokenizer has to be told what holds no tags.
                match &*name {
                    "style" | "xmp" | "iframe" | "noembed" | "noframes" => {
                        return TokenSinkResult::RawData(RawKind::Rawtext);
                    }
                    "script" => return TokenSinkResult::RawData(RawKind::ScriptData),
                    "title" | "textarea" => return TokenSinkResult::RawData(RawKind::Rcdata),
                    _ => {}
                }
            }
            _ => {}
        }
        TokenSinkResult::Continue
    }
}

/// An element that is open where the reader is.
struct Element {
    name: String,
    bold: Option<bool>,
    italic: Option<bool>,
    link: Option<String>,
    /// It keeps a distance from a paragraph after it.
    apart: bool,
    /// Which list item it is, counted through the page.
    item: Option<usize>,
}

#[derive(Default)]
struct Reader {
    writer: Writer,
    open: Vec<Element>,
    /// The lines to end before the next words.
    breaks: usize,
    /// A space before the next words on the line, and the styles it has.
    space: Option<Vec<Style>>,
    /// The last block was a paragraph, which keeps a distance from another.
    parted: bool,
    items: usize,
    /// The list item the line being written is.
    item: Option<usize>,
}

impl Reader {
    fn open(&mut self, name: &str, attributes: &[Attribute]) {
        let attribute = |wanted: &str| {
            let mut attributes = attributes.iter();
            attributes
                .find(|attribute| &*attribute.name.local == wanted)
                .map(|attribute| &*attribute.value)
        };
        match name {
            "br" => {
                self.start_words();
                self.breaks = 1;
                return;
            }
            "img" => {
                let content_id = attribute("src").and_then(|src| src.strip_prefix("cid:"));
                if let Some(content_id) = content_id.filter(|_| !self.hidden()) {
                    self.start_words();
                    let name = attribute("alt").unwrap_or_default();
                    let styles = self.styles();
                    self.writer.image(content_id, name, &styles);
                }
                return;
            }
            "hr" => {
                self.end_line();
                return;
            }
            _ if crate::sanitize::VOID_ELEMENTS.contains(&name) => return,
            _ => {}
        }
        let style = attribute("style").unwrap_or_default();
        let heading = matches!(name, "h1" | "h2" | "h3" | "h4" | "h5" | "h6");
        // Word gives each line a paragraph of its own.
        let word = attribute("class").is_some_and(|class| class.starts_with("Mso"));
        let apart = (heading || name == "p") && !word;
        if is_block(name) {
            self.end_line();
            if apart && std::mem::take(&mut self.parted) {
                self.breaks = 2;
            }
            self.parted = false;
        }
        if self.open.len() >= MAX_DEPTH {
            return;
        }
        let item = (name == "li").then(|| {
            self.items += 1;
            self.items
        });
        let link = attribute("href").filter(|address| name == "a" && linkable(address));
        self.open.push(Element {
            name: name.to_owned(),
            bold: weight(style).or((heading || matches!(name, "b" | "strong" | "th")).then_some(true)),
            italic: slant(style).or(matches!(name, "i" | "em").then_some(true)),
            link: link.map(|address| address.trim().to_owned()),
            apart,
            item,
        });
    }

    fn close(&mut self, name: &str) {
        let Some(at) = self.open.iter().rposition(|element| element.name == name) else {
            return;
        };
        let apart = self.open[at].apart;
        self.open.truncate(at);
        if is_block(name) {
            self.end_line();
            self.parted = apart;
        } else if matches!(name, "td" | "th") {
            self.space = Some(Vec::new());
        }
    }

    fn end_line(&mut self) {
        self.space = None;
        if !self.writer.blocks.is_empty() {
            self.breaks = self.breaks.max(1);
        }
    }

    /// Ends the lines there are to end, and starts one when there is none.
    fn start_words(&mut self) {
        let list = self
            .open
            .iter()
            .rposition(|element| matches!(element.name.as_str(), "ul" | "ol"));
        let item = self.open.iter().rev().find_map(|element| element.item);
        let block = match list.map(|at| self.open[at].name.as_str()) {
            Some("ol") if item.is_some() => Block::Number,
            Some(_) if item.is_some() => Block::Bullet,
            _ if self.open.iter().any(|element| element.name == "blockquote") => Block::Quote,
            _ => Block::Paragraph,
        };
        let breaks = std::mem::take(&mut self.breaks);
        if self.writer.blocks.is_empty() {
            self.writer.line(block);
        } else if breaks > 0 && item.is_some() && item == self.item {
            self.writer.push(&LINE_BREAK.to_string(), &[]);
        } else {
            for _ in 0..breaks {
                self.writer.line(block);
            }
        }
        if let Some(space) = self.space.take().filter(|_| breaks == 0) {
            self.writer.push(" ", &space);
        }
        self.item = item;
        self.parted = false;
    }

    fn hidden(&self) -> bool {
        const HIDDEN: [&str; 6] = ["head", "title", "style", "script", "template", "noscript"];
        self.open
            .iter()
            .any(|element| HIDDEN.contains(&element.name.as_str()))
    }

    /// What the open elements make of what is in them.
    fn styles(&self) -> Vec<Style> {
        let last = |of: fn(&Element) -> Option<bool>| self.open.iter().rev().find_map(of) == Some(true);
        let mut styles = Vec::new();
        if last(|element| element.bold) {
            styles.push(Style::Bold);
        }
        if last(|element| element.italic) {
            styles.push(Style::Italic);
        }
        let link = self.open.iter().rev().find_map(|element| element.link.clone());
        styles.extend(link.map(Style::Link));
        styles
    }

    fn text(&mut self, text: &str) {
        if self.hidden() {
            return;
        }
        let styles = self.styles();
        let exact = self.open.iter().any(|element| element.name == "pre");
        for word in text.split_inclusive(|c: char| c.is_ascii_whitespace()) {
            let (word, space) = match word.char_indices().next_back() {
                Some((at, c)) if c.is_ascii_whitespace() => (&word[..at], Some(c)),
                _ => (word, None),
            };
            let word: String = word
                .chars()
                .filter(|&c| !c.is_control() && c != IMAGE)
                .map(|c| if c == '\u{a0}' { ' ' } else { c })
                .collect();
            if !word.is_empty() {
                self.start_words();
                self.writer.push(&word, &styles);
            }
            match space {
                Some('\n') if exact => {
                    self.start_words();
                    self.breaks = 1;
                }
                Some(_) if exact => {
                    self.start_words();
                    self.writer.push(" ", &styles);
                }
                Some(_) if self.breaks == 0 && !self.writer.blocks.is_empty() => {
                    self.space.get_or_insert_with(|| styles.clone());
                }
                _ => {}
            }
        }
    }
}

fn is_block(name: &str) -> bool {
    const BLOCKS: &[&str] = &[
        "address",
        "article",
        "aside",
        "blockquote",
        "body",
        "center",
        "dd",
        "div",
        "dl",
        "dt",
        "fieldset",
        "figcaption",
        "figure",
        "footer",
        "form",
        "h1",
        "h2",
        "h3",
        "h4",
        "h5",
        "h6",
        "header",
        "hr",
        "html",
        "li",
        "main",
        "nav",
        "ol",
        "p",
        "pre",
        "section",
        "table",
        "tr",
        "ul",
    ];
    BLOCKS.contains(&name)
}

/// What `style` declares `property` to be, in lower case.
fn declared(style: &str, property: &str) -> Option<String> {
    let mut declarations = style
        .split(';')
        .filter_map(|declaration| declaration.split_once(':'));
    declarations
        .find(|(name, _)| name.trim().eq_ignore_ascii_case(property))
        .map(|(_, value)| value.trim().to_ascii_lowercase())
}

/// Whether `style` makes its text bold, or not bold.
fn weight(style: &str) -> Option<bool> {
    let weight = declared(style, "font-weight")?;
    Some(weight.starts_with("bold") || weight.parse::<u16>().is_ok_and(|weight| weight >= 600))
}

fn slant(style: &str) -> Option<bool> {
    let slant = declared(style, "font-style")?;
    Some(slant.starts_with("italic") || slant.starts_with("oblique"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mark(document: &Document, marked: &str, style: Style) -> Mark {
        let start = document.as_str().find(marked).unwrap();
        Mark {
            start,
            end: start + marked.len(),
            style,
        }
    }

    /// Every block and mark in one document.
    fn letter() -> Document {
        let text = "Hi Ada,\nsee the notes.\n\n\none\ntwo\nmore\nfirst\n\nsecond\nquoted\nBye \u{fffc}\n\n";
        let mut document = Document::from(text);
        for (line, block) in [
            ("one", Block::Bullet),
            ("two", Block::Bullet),
            ("more", Block::Bullet),
            ("first", Block::Number),
            ("second", Block::Number),
            ("quoted", Block::Quote),
        ] {
            let at = text.find(line).unwrap();
            document.set_block(&(at..at), block);
        }
        document.toggle_style(&(3..6), Style::Bold);
        document.set_link(&(12..21), Some("https://example.org/n?a=1&b=2".into()));
        document.toggle_style(&(16..21), Style::Italic);
        let image = text.find('\u{fffc}').unwrap();
        document.replace(image..image + 3, &Document::image("map@x", "map.png"));
        document
    }

    #[test]
    fn the_html_part_shows_the_blocks_and_marks_of_the_document() {
        assert_eq!(
            document_to_html(&letter()),
            "<p>Hi <strong>Ada</strong>,<br>\nsee \
             <a href=\"https://example.org/n?a=1&amp;b=2\">the <em>notes</em></a>.<br>\n<br>\n<br>\n</p>\n\
             <ul>\n<li>one</li>\n<li>two</li>\n<li>more</li>\n</ul>\n\
             <ol>\n<li>first</li>\n</ol>\n<p><br>\n</p>\n<ol>\n<li>second</li>\n</ol>\n\
             <blockquote>\n<p>quoted</p>\n</blockquote>\n\
             <p>Bye <img src=\"cid:map@x\" alt=\"map.png\"></p>\n"
        );
    }

    #[test]
    fn the_text_part_is_the_document_without_its_formatting() {
        assert_eq!(
            document_to_text(&letter()),
            "Hi Ada,\nsee the notes <https://example.org/n?a=1&b=2>.\n\n\n- one\n- two\n- more\n1. first\n\n\
             1. second\n> quoted\nBye [image: map.png]"
        );
    }

    #[test]
    fn an_empty_line_parts_two_paragraphs_and_more_of_them_stay() {
        let html = |text: &str| document_to_html(&text.into());
        assert_eq!(html("a\n\nb"), "<p>a</p>\n<p>b</p>\n");
        assert_eq!(html("a\n\n\nb"), "<p>a<br>\n<br>\n</p>\n<p>b</p>\n");
        assert_eq!(html("\na\nb\n\n"), "<p><br>\na<br>\nb</p>\n");
        assert_eq!(html(""), "");
    }

    #[test]
    fn typed_markup_and_spaces_are_shown_as_they_are() {
        assert_eq!(
            document_to_html(&"  <b> &  **x**".into()),
            "<p>\u{a0} &lt;b&gt; &amp; \u{a0}**x**</p>\n"
        );
    }

    #[test]
    fn a_line_break_in_an_item_stays_in_it() {
        let document = Document::from_parts("a\u{b}b".into(), vec![Block::Number], Vec::new());
        assert_eq!(document_to_html(&document), "<ol>\n<li>a<br>\nb</li>\n</ol>\n");
        assert_eq!(document_to_text(&document), "1. a\n   b");
    }

    #[test]
    fn a_web_address_that_is_spelt_out_is_a_link() {
        let text = "See https://example.org/a_(b). Or (www.example.org), http:// or www.x";
        let links = links(&text.into());
        let links: Vec<_> = links
            .iter()
            .map(|(range, address)| (&text[range.clone()], address.as_str()))
            .collect();
        assert_eq!(
            links,
            [
                ("https://example.org/a_(b)", "https://example.org/a_(b)"),
                ("www.example.org", "http://www.example.org"),
            ]
        );
    }

    #[test]
    fn a_markdown_draft_becomes_the_document_it_describes() {
        let read = markdown_to_document(
            "# Plan\nHi **Ada**, *see* [the _notes_](https://example.org/n) or https://example.org.\nThanks\n\n\n\
             - one\n- two\n  more\nBye\n\n1. first\n2. second\n\n> quoted\n> on\n\n![map.png](cid:map@x)\n\n```\na\n b\n```",
        );
        assert_eq!(
            read.as_str(),
            "Plan\nHi Ada, see the notes or https://example.org.\nThanks\n\n\none\ntwo\u{b}more\nBye\n\nfirst\n\
             second\n\nquoted\non\n\n\u{fffc}\n\na\n b"
        );
        let blocks: Vec<_> = read.lines().map(|line| line.block).collect();
        assert_eq!(
            blocks[5..14],
            [
                Block::Bullet,
                Block::Bullet,
                Block::Paragraph,
                Block::Paragraph,
                Block::Number,
                Block::Number,
                Block::Paragraph,
                Block::Quote,
                Block::Quote,
            ]
        );
        let link = Style::Link("https://example.org/n".into());
        let image = Style::Image {
            content_id: "map@x".into(),
            name: "map.png".into(),
        };
        assert_eq!(
            read.marks(),
            [
                mark(&read, "Plan", Style::Bold),
                mark(&read, "Ada", Style::Bold),
                mark(&read, "see", Style::Italic),
                mark(&read, "the notes", link),
                mark(&read, "notes", Style::Italic),
                mark(&read, "\u{fffc}", image),
            ]
        );
    }

    #[test]
    fn a_markdown_list_a_document_would_number_otherwise_keeps_its_numbers_as_text() {
        let read = markdown_to_document("1. one\n\nthen\n\n2. two\n3. three\n\n> - in a quote");
        assert_eq!(read.as_str(), "one\n\nthen\n\n2. two\n3. three\n\n- in a quote");
        assert_eq!(read.blocks()[..2], [Block::Number, Block::Paragraph]);
        // Items around a nested list count on.
        let nested = markdown_to_document("1. one\n   - in it\n2. two");
        assert_eq!(document_to_text(&nested), "1. one\n- in it\n2. two");
        assert!(document_to_html(&nested).contains("<ol start=\"2\">\n<li>two</li>"));
    }

    #[test]
    fn pasted_html_keeps_its_basic_formatting() {
        let pasted = html_to_document(
            "<html><head><title>T</title><style>p {}</style></head><body><!--StartFragment-->\n\
             <p>Hi <b>Ada</b>,<br>\n see <a href=\"https://example.org\">the <i>notes</i></a></p>\n\
             <p style=\"color: red\">and <span style=\"font-weight: 700\">bold</span>\
             <a href=\"javascript:alert(1)\"> no&nbsp; link</a><script>alert(1)</script></p>\
             <ul><li>one</li>\n<li><p>two</p><p>more</p></li></ul><ol><li>first</li></ol>\
             <blockquote>quoted</blockquote><div>a</div><div><br></div><div>b</div>\
             <img src=\"cid:map@x\" alt=\"map.png\"><img src=\"https://example.org/x.png\">\
             <table><tr><td>1</td><td>2</td></tr></table></body></html>",
        );
        assert_eq!(
            pasted.as_str(),
            "Hi Ada,\nsee the notes\n\nand bold no  link\none\ntwo\u{b}more\nfirst\nquoted\na\n\nb\n\u{fffc}\n1 2"
        );
        assert_eq!(
            pasted.blocks()[4..],
            [Block::Bullet, Block::Bullet, Block::Number, Block::Quote]
        );
        let styles: Vec<_> = pasted
            .marks()
            .iter()
            .map(|mark| &pasted.as_str()[mark.start..mark.end])
            .collect();
        assert_eq!(styles, ["Ada", "the notes", "notes", "bold", "\u{fffc}"]);
    }

    #[test]
    fn pasted_word_and_google_paragraphs_are_lines() {
        assert_eq!(
            html_to_document("<p class=MsoNormal>a</p><p class=MsoNormal>b</p>"),
            "a\nb".into()
        );
        assert_eq!(
            html_to_document("<b style=\"font-weight:normal\"><p>a</p><p><em>b</em></p></b>"),
            markdown_to_document("a\n\n*b*")
        );
    }

    #[test]
    fn what_a_document_sends_reads_back_the_same() {
        let letter = letter();
        let text = letter.as_str().trim_end_matches('\n').len();
        assert_eq!(
            html_to_document(&document_to_html(&letter)),
            letter.slice(0..text)
        );
    }

    #[test]
    fn a_linked_image_is_sent_and_pasted_as_a_link() {
        let mut document = Document::from("See ");
        document.replace(4..4, &Document::image("map@x", "map.png"));
        for (start, html, text) in [
            (
                4,
                "<p>See <a href=\"https://example.org\"><img src=\"cid:map@x\" alt=\"map.png\"></a></p>\n",
                "See [image: map.png] <https://example.org>",
            ),
            (
                0,
                "<p><a href=\"https://example.org\">See <img src=\"cid:map@x\" alt=\"map.png\"></a></p>\n",
                "See [image: map.png] <https://example.org>",
            ),
        ] {
            document.set_link(&(start..7), Some("https://example.org".into()));
            assert_eq!(document_to_html(&document), html);
            assert_eq!(document_to_text(&document), text);
            assert_eq!(html_to_document(html), document);
        }
        let markdown = "[See ![map.png](cid:map@x)](https://example.org)";
        assert_eq!(markdown_to_document(markdown), document);
    }

    #[test]
    fn perf_a_page_of_images_of_another_message_is_pasted_in_time() {
        let budget = std::time::Duration::from_millis(if cfg!(debug_assertions) { 10_000 } else { 2_000 });
        let image = "<img src=\"cid:x\">";
        let page = format!("a{}b", image.repeat((MAX_HTML_BYTES - 2) / image.len()));
        let start = std::time::Instant::now();
        let mut pasted = html_to_document(&page);
        pasted.retain_images(|_| false);
        let took = start.elapsed();
        assert_eq!(pasted, "ab".into());
        assert!(took < budget, "{took:?}");
    }

    #[test]
    fn html_that_is_never_closed_or_nests_without_end_is_read() {
        let deep = format!("{}x", "<b>".repeat(100_000));
        assert_eq!(html_to_document(&deep), Document::styled("x", &[Style::Bold]));
        assert_eq!(html_to_document("</b></p>a<br>"), "a".into());
    }
}
