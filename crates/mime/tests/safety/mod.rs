//! What HTML out of the sanitiser must never hold, read with html5ever's tokeniser. Shared with
//! the fuzz target `sanitize`.

use std::cell::RefCell;

use html5ever::Attribute;
use html5ever::tendril::StrTendril;
use html5ever::tokenizer::{
    BufferQueue, Tag, TagKind, Token, TokenSink, TokenSinkResult, Tokenizer, TokenizerOpts,
};

/// Elements that run, frame, fetch or submit something, or whose content a browser doesn't read
/// as plain HTML, which would hide it from the tokeniser.
const FORBIDDEN: &[&str] = &[
    "base",
    "embed",
    "form",
    "frame",
    "frameset",
    "iframe",
    "math",
    "meta",
    "noembed",
    "noframes",
    "noscript",
    "object",
    "plaintext",
    "script",
    "style",
    "svg",
    "template",
    "textarea",
    "title",
    "xmp",
];

/// Attributes whose value is fetched as soon as the element is shown.
const FETCHED: &[&str] = &["src", "srcset", "background", "poster", "data"];

/// Attributes whose value is a URL fetched or followed.
const URLS: &[&str] = &["href", "xlink:href", "action", "formaction", "cite"];

/// The first tag of `html` that is or holds a script, an event handler or a URL a renderer would
/// fetch: one that is neither a `remote:N` or `attachment:N` placeholder nor empty.
pub fn violation(html: &str) -> Option<String> {
    let tokenizer = Tokenizer::new(Finder::default(), TokenizerOpts::default());
    let input = BufferQueue::default();
    input.push_back(StrTendril::from_slice(html));
    let _ = tokenizer.feed(&input);
    tokenizer.end();
    tokenizer.sink.found.take()
}

#[derive(Default)]
struct Finder {
    found: RefCell<Option<String>>,
}

impl TokenSink for Finder {
    type Handle = ();

    fn process_token(&self, token: Token, _: u64) -> TokenSinkResult<()> {
        if let Token::TagToken(tag) = token
            && tag.kind == TagKind::StartTag
            && is_unsafe(&tag)
        {
            self.found.borrow_mut().get_or_insert_with(|| format!("{tag:?}"));
        }
        TokenSinkResult::Continue
    }
}

fn is_unsafe(tag: &Tag) -> bool {
    FORBIDDEN.contains(&&*tag.name)
        || tag.attrs.iter().any(|Attribute { name, value }| {
            let name = &*name.local;
            name.starts_with("on")
                || (URLS.contains(&name) && runs(value))
                || (name == "href" && &*tag.name == "link" && !placeholder(value))
                || (FETCHED.contains(&name) && !placeholder(value))
                || (name == "style" && fetches(value))
        })
}

/// Whether following the link `url` runs or shows what it holds. Browsers skip white space and
/// control characters in a scheme.
fn runs(url: &str) -> bool {
    let url: String = url
        .chars()
        .filter(|c| !c.is_whitespace() && !c.is_control())
        .collect::<String>()
        .to_ascii_lowercase();
    ["javascript:", "vbscript:", "data:"]
        .iter()
        .any(|scheme| url.starts_with(scheme))
}

fn placeholder(url: &str) -> bool {
    let url = url.trim();
    url.is_empty()
        || ["remote:", "attachment:"].iter().any(|prefix| {
            url.strip_prefix(prefix)
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        })
}

/// Whether the CSS declarations `css` load a URL, or may with an escape the scan can't read.
fn fetches(css: &str) -> bool {
    let css = css.to_ascii_lowercase();
    css.contains('\\')
        || css.contains("image-set")
        || css.split("url(").skip(1).any(|rest| {
            let url = rest.split(')').next().unwrap_or(rest);
            !placeholder(url.trim_matches(['"', '\'']))
        })
}
