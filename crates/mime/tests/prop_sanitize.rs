//! Properties of [`sanitize_html`]: what it keeps is safe, and cleaning it again changes nothing.

use mail_mime::sanitize_html;
use proptest::prelude::*;

const TAGS: &[&str] = &[
    "a",
    "b",
    "div",
    "p",
    "span",
    "img",
    "table",
    "tr",
    "td",
    "ul",
    "li",
    "blockquote",
    "font",
    "link",
    "script",
    "SCRIPT",
    "style",
    "iframe",
    "svg",
    "math",
    "form",
    "input",
    "object",
    "title",
    "noscript",
    "template",
    "textarea",
];

const ATTRIBUTES: &[&str] = &[
    "href",
    "src",
    "style",
    "background",
    "title",
    "alt",
    "class",
    "id",
    "onclick",
    "ONLOAD",
    "onerror",
    "onmouseover",
    "formaction",
    "xlink:href",
    "srcset",
    "align",
    "color",
];

/// Attribute values. None contains `>` or `"`, so in the output a tag runs from `<` to `>` and a
/// value between two `"`.
const VALUES: &[&str] = &[
    "x",
    "javascript:alert(1)",
    " JaVaScRiPt:alert(1)",
    "java\tscript:alert(1)",
    "&#106;avascript:alert(1)",
    "javascript&colon;alert(1)",
    "vbscript:x",
    "data:text/html;base64,PHNjcmlwdD4=",
    "http://example.com/a.png",
    "https://example.com/a.css",
    "//example.com/x",
    "cid:img1",
    "mailto:a@example.com",
    "color:red",
    "background:url(http://example.com/x)",
    "background:url(javascript:alert(1))",
    "width:expression(alert(1))",
    "\\75 rl(x)",
    "background-image:image-set('https://example.com/p.png' 1x)",
    "background:IMAGE-SET(url(http://example.com/p.png) 2x)",
    "https://example.com/a.png 1x, //example.com/b.png 2x",
    "//example.com/p.png 2x",
    "background:url(//example.com/x)",
    "background:url('https://example.com/x'), url(cid:img1)",
    "",
];

/// Text between tags.
const TEXTS: &[&str] = &[
    "hello",
    "wörld",
    "日本",
    "a < b",
    "1 & 2",
    "&amp;",
    "&lt;script&gt;",
    "\"q\"",
    "\n",
    " ",
    "alert(1)",
];

fn tag() -> impl Strategy<Value = String> {
    let attribute = (prop::sample::select(ATTRIBUTES), prop::sample::select(VALUES))
        .prop_map(|(name, value)| format!(" {name}=\"{value}\""));
    (
        prop::sample::select(TAGS),
        prop::collection::vec(attribute, 0..4),
        any::<bool>(),
    )
        .prop_map(|(name, attributes, closing)| {
            if closing {
                format!("</{name}>")
            } else {
                format!("<{name}{}>", attributes.concat())
            }
        })
}

fn html() -> impl Strategy<Value = String> {
    let piece = prop_oneof![tag(), prop::sample::select(TEXTS).prop_map(str::to_owned)];
    prop::collection::vec(piece, 0..64).prop_map(|pieces| pieces.concat())
}

/// Elements after which the parser can build a tree that serialises to markup it parses another
/// way: those the sanitiser drops that the parser treats as a boundary, which moves their content
/// out of it, and tables, which foster-parent misplaced content (#230).
const UNSTABLE: &[&str] = &["form", "object", "svg", "math", "template", "table"];

/// Attributes whose value is fetched or followed as a URL.
const URL_ATTRIBUTES: &[&str] = &[
    "href",
    "src",
    "background",
    "action",
    "formaction",
    "xlink:href",
    "srcset",
    "cite",
    "poster",
];

/// Whether a tag of ammonia's output, lower-cased and without its `<` and `>`, is a script, has an
/// event handler or a `javascript:` URL.
fn unsafe_tag(tag: &str) -> bool {
    let (name, attributes) = tag.split_once(' ').unwrap_or((tag, ""));
    let pieces: Vec<&str> = attributes.split('"').collect();
    name == "script"
        || pieces.chunks(2).any(|pair| {
            let attribute = pair[0].trim().trim_end_matches('=');
            let value = pair.get(1).copied().unwrap_or_default();
            attribute.starts_with("on")
                || (URL_ATTRIBUTES.contains(&attribute) && value.trim().starts_with("javascript:"))
                || (attribute == "style" && value.contains("url(javascript:"))
        })
}

/// `html` with each tag's attributes in sorted order: ammonia moves the last attribute into the
/// place of one it drops, so a second pass may order the same attributes differently.
fn sorted_attributes(html: &str) -> String {
    let mut pieces = html.split('<');
    let mut out = pieces.next().unwrap_or_default().to_owned();
    for piece in pieces {
        let (tag, text) = piece.split_once('>').unwrap_or((piece, ""));
        let (name, attributes) = tag.split_once(' ').unwrap_or((tag, ""));
        let quoted: Vec<&str> = attributes.split('"').collect();
        let mut pairs: Vec<String> = quoted
            .chunks(2)
            .map(|pair| pair.join("\"").trim().to_owned())
            .collect();
        pairs.sort();
        out.push_str(&format!("<{name} {}>{text}", pairs.join("\"")));
    }
    out
}

proptest! {
    #[test]
    fn prop_sanitize_safe_and_idempotent(html in html()) {
        let clean = sanitize_html(&html, &[]);
        let lower = clean.html.to_ascii_lowercase();
        // Text is escaped, so every `<` opens a tag; `<noscript>` keeps its markup as such text.
        for tag in lower.split('<').skip(1).map(|rest| rest.split('>').next().unwrap_or(rest)) {
            prop_assert!(!unsafe_tag(tag), "{}", clean.html);
        }
        // A resource URL becomes a `remote:` or `attachment:` placeholder that only the first pass
        // can resolve, so cleaning the output again drops it.
        let input = html.to_ascii_lowercase();
        let unstable = UNSTABLE.iter().any(|tag| input.contains(&format!("<{tag}")));
        if !unstable && clean.remote_resources.is_empty() && clean.inline.is_empty() {
            let again = sanitize_html(&clean.html, &[]).html;
            prop_assert_eq!(sorted_attributes(&again), sorted_attributes(&clean.html));
        }
    }
}

/// Whether a tag of ammonia's output, lower-cased and without its `<` and `>`, would fetch a
/// URL that is neither a `remote:N` or `attachment:N` placeholder nor empty: an `img` `src`, a
/// `link` `href`, a `background` or `srcset` attribute, or a CSS `url()` or `image-set()`.
fn fetchable_url(tag: &str) -> bool {
    let placeholder = |url: &str| {
        let url = url.trim();
        url.is_empty()
            || ["remote:", "attachment:"].iter().any(|prefix| {
                url.strip_prefix(prefix)
                    .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            })
    };
    let (name, attributes) = tag.split_once(' ').unwrap_or((tag, ""));
    let pieces: Vec<&str> = attributes.split('"').collect();
    pieces.chunks(2).any(|pair| {
        let attribute = pair[0].trim().trim_end_matches('=');
        let value = pair.get(1).copied().unwrap_or_default();
        match attribute {
            "src" => name == "img" && !placeholder(value),
            "href" => name == "link" && !placeholder(value),
            "background" | "srcset" => !placeholder(value),
            "style" => {
                value.contains("image-set")
                    || value.split("url(").skip(1).any(|rest| {
                        let url = rest.split(')').next().unwrap_or(rest);
                        !placeholder(url.trim_matches(['"', '\'']))
                    })
            }
            _ => false,
        }
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1024))]

    #[test]
    fn prop_sanitize_no_fetchable_url(html in html()) {
        let clean = sanitize_html(&html, &[]);
        for tag in clean.html.to_ascii_lowercase().split('<').skip(1).map(|rest| rest.split('>').next().unwrap_or(rest)) {
            prop_assert!(!fetchable_url(tag), "{}", clean.html);
        }
    }
}

#[test]
fn fetchable_url_spots_unrewritten_urls() {
    for tag in [
        "img src=\"http://a.example/x\"",
        "img src=\"//a.example/x\"",
        "link href=\"https://a.example/x.css\"",
        "td background=\"x\"",
        "img srcset=\"https://a.example/x 1x\"",
        "div style=\"background:url(//a.example/x)\"",
        "div style=\"background-image:image-set('x' 1x)\"",
    ] {
        assert!(fetchable_url(tag), "{tag}");
    }
    for tag in [
        "img src=\"remote:0\"",
        "img src=\"attachment:12\"",
        "img src=\"\"",
        "link href=\"remote:1\"",
        "a href=\"https://a.example/\"",
        "div style=\"background:url(remote:0), url()\"",
        "div style=\"color:red\"",
    ] {
        assert!(!fetchable_url(tag), "{tag}");
    }
}

#[test]
fn unsafe_tag_spots_scripts_handlers_and_javascript_urls() {
    for tag in [
        "script",
        "img src=\"x\" onerror=\"alert(1)\"",
        "a href=\" javascript:alert(1)\"",
        "div style=\"background:url(javascript:alert(1))\"",
    ] {
        assert!(unsafe_tag(tag), "{tag}");
    }
    for tag in [
        "/a",
        "a href=\"remote:0\" title=\"javascript:x\"",
        "p align=\"javascript:x\" title=\"url(javascript:x)\"",
    ] {
        assert!(!unsafe_tag(tag), "{tag}");
    }
}
