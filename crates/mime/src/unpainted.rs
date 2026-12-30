//! What of an HTML body Blitz and html2text don't draw: a table's caption, what stands in for an
//! image that isn't there, and the images nobody can see.

use std::borrow::Cow;

use crate::sanitize::{hides_content, tag_len, tag_name};
use crate::written::{attribute, unescape};

const CAPTION: &str = "<caption";

/// Ends the style a table's captions take from it: what hides the table hides them, but its box is
/// not drawn a second time.
const NO_BOX: &str = ";border:0;background:none;box-shadow:none;margin:0;padding:0;width:auto";

/// An element [`lift_captions`] is inside of: a table, one of its captions, or the body itself.
#[derive(Default)]
struct Open {
    captions: String,
    content: String,
    is_caption: bool,
}

/// `html` as ammonia writes it, with each caption as a block above its table, where a browser draws
/// it, in the table's own `style`, so what hid the table hides the caption.
pub(crate) fn lift_captions(html: &str) -> Cow<'_, str> {
    if !html
        .as_bytes()
        .windows(CAPTION.len())
        .any(|bytes| bytes.eq_ignore_ascii_case(CAPTION.as_bytes()))
    {
        return Cow::Borrowed(html);
    }
    let mut body = Open::default();
    let mut open: Vec<Open> = Vec::new();
    let mut rest = html;
    while let Some(start) = rest.find('<') {
        let (tag, after) = rest[start..].split_at(tag_len(&rest[start..]));
        open.last_mut()
            .unwrap_or(&mut body)
            .content
            .push_str(&rest[..start]);
        rest = after;
        let closes = tag.starts_with("</");
        let name = tag_name(tag.trim_start_matches(['<', '/']));
        let is_caption = name.eq_ignore_ascii_case("caption");
        let in_caption = open.last().is_some_and(|open| open.is_caption);
        if (is_caption || name.eq_ignore_ascii_case("table") && closes) && in_caption {
            close(&mut open, &mut body);
        }
        if is_caption {
            if !closes && !open.is_empty() {
                open.push(Open {
                    content: format!("<div{}", &tag[CAPTION.len()..]),
                    is_caption: true,
                    ..Open::default()
                });
            }
        } else if name.eq_ignore_ascii_case("table") && !closes {
            open.push(Open {
                content: tag.to_owned(),
                ..Open::default()
            });
        } else {
            open.last_mut().unwrap_or(&mut body).content.push_str(tag);
            if name.eq_ignore_ascii_case("table") {
                close(&mut open, &mut body);
            }
        }
    }
    open.last_mut().unwrap_or(&mut body).content.push_str(rest);
    while !open.is_empty() {
        close(&mut open, &mut body);
    }
    Cow::Owned(body.content)
}

/// Ends the innermost of `open`: a caption goes to its table, a table with its captions above it
/// into what holds it.
fn close(open: &mut Vec<Open>, body: &mut Open) {
    let Some(closed) = open.pop() else {
        return;
    };
    let parent = open.last_mut().unwrap_or(body);
    if closed.is_caption {
        parent.captions.push_str(&closed.content);
        parent.captions.push_str("</div>");
    } else {
        let table = &closed.content[..tag_len(&closed.content)];
        match attribute(table, "style").filter(|_| !closed.captions.is_empty()) {
            Some(style) => {
                parent
                    .content
                    .extend(["<div style=\"", style, NO_BOX, "\">", &closed.captions, "</div>"]);
            }
            None => parent.content.push_str(&closed.captions),
        }
        parent.content.push_str(&closed.content);
    }
}

/// `html` as ammonia writes it, with the `alt` text of each image left without a `src` in the
/// image's place, as a browser shows it: in the image's own `style`, so what hid it hides the text.
pub(crate) fn show_missing_images(html: &str) -> String {
    replace_images(html, |tag, out| {
        match attribute(tag, "alt").filter(|_| attribute(tag, "src").is_none()) {
            Some(alt) if !alt.trim().is_empty() => match attribute(tag, "style") {
                Some(style) => out.extend(["<span style=\"", style, "\">", alt, "</span>"]),
                None => out.push_str(alt),
            },
            _ => out.push_str(tag),
        }
    })
}

/// `html` as ammonia writes it, with each image's tag written anew by `replace`.
pub(crate) fn replace_images(html: &str, mut replace: impl FnMut(&str, &mut String)) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(start) = rest.find("<img") {
        let (tag, after) = rest[start..].split_at(tag_len(&rest[start..]));
        out.push_str(&rest[..start]);
        replace(tag, &mut out);
        rest = after;
    }
    out.push_str(rest);
    out
}

/// `html` as [`sanitize_html`](crate::sanitize_html) writes it, with the source of each image `attachment:N` replaced
/// by what `source` gives for N. An image it gives nothing for is left as it is. `source` is asked once for each time
/// an image is shown, and what it gives has to be free of quotes and markup.
pub fn with_image_sources<'s>(html: &str, mut source: impl FnMut(usize) -> Option<&'s str>) -> String {
    replace_images(html, |tag, out| {
        let index = attribute(tag, "src").and_then(|src| src.strip_prefix("attachment:"));
        let given = index.and_then(|index| source(index.parse().ok()?).map(|given| (index, given)));
        let split = given.and_then(|(index, given)| {
            let (before, after) = tag.split_once(&format!("src=\"attachment:{index}\""))?;
            Some([before, "src=\"", given, "\"", after])
        });
        match split {
            Some(parts) => out.extend(parts),
            None => out.push_str(tag),
        }
    })
}

/// `html` as [`sanitize_html`](crate::sanitize_html) writes it, with each `remote:N` it points at replaced by `urls[N]`:
/// for a web view, which loads what it is shown, once the reader asked for remote content. Only `http` and `https`
/// URLs are put back, without what could end the attribute or the `url()` they are in.
pub fn with_remote_sources(html: &str, urls: &[String]) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        let (mut tag, after) = rest[start..].split_at(tag_len(&rest[start..]));
        rest = after;
        while let Some(at) = tag.find("remote:") {
            let (before, found) = tag.split_at(at);
            let number = &found["remote:".len()..];
            let digits = number.len() - number.trim_start_matches(|c: char| c.is_ascii_digit()).len();
            let points = before.ends_with(['"', '(']);
            let url = number[..digits].parse::<usize>().ok().and_then(|n| urls.get(n));
            out.push_str(before);
            match url.filter(|url| points && is_web(url)) {
                // Written without a scheme it takes the page's, and a message has none.
                Some(url) if url.starts_with("//") => out.extend(["https:", &quoted(url)]),
                Some(url) => out.push_str(&quoted(url)),
                None => out.push_str(&found[..found.len() - number.len() + digits]),
            }
            tag = &number[digits..];
        }
        out.push_str(tag);
    }
    out.push_str(rest);
    out
}

/// `html` as [`sanitize_html`](crate::sanitize_html) writes it, without the declarations measured by the height of the
/// window: for a web view as tall as its page, which would grow with every one of them, without end.
pub fn without_window_heights(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        let (tag, after) = rest[start..].split_at(tag_len(&rest[start..]));
        rest = after;
        match attribute(tag, "style").filter(|style| by_window_height(style)) {
            Some(style) => {
                let mut kept = declarations(style);
                kept.retain(|declaration| !by_window_height(declaration));
                let written = |style: &str| format!(" style=\"{style}\"");
                out.push_str(&tag.replacen(&written(style), &written(&kept.join(";")), 1));
            }
            None => out.push_str(tag),
        }
    }
    out.push_str(rest);
    out
}

/// The declarations of `style`, still escaped as an attribute: the `;` that ends an `&quot;` is not between two.
fn declarations(style: &str) -> Vec<&str> {
    let mut found = Vec::new();
    let mut start = 0;
    for (at, _) in style.match_indices(';') {
        let entity = style[start..at].rsplit_once('&').map(|(_, name)| name);
        if entity.is_some_and(|name| name.chars().all(|c| c.is_ascii_alphanumeric() || c == '#')) {
            continue;
        }
        found.push(&style[start..at]);
        start = at + 1;
    }
    found.push(&style[start..]);
    found
}

/// Whether `css` has a length like `100vh`, `50.5dvh`, `1vmin` or `100cqh`, which is the window's outside a container.
fn by_window_height(css: &str) -> bool {
    let css = css.to_ascii_lowercase();
    let is_length = |at: usize| {
        let number = css[..at].trim_end_matches(['s', 'l', 'd']);
        number.ends_with(|c: char| c.is_ascii_digit() || c == '.')
    };
    ["vh", "vb", "vmin", "vmax", "cqh", "cqb", "cqmin", "cqmax"]
        .iter()
        .any(|unit| css.match_indices(unit).any(|(at, _)| is_length(at)))
}

fn is_web(url: &str) -> bool {
    if url.starts_with("//") {
        return true;
    }
    let scheme = url.split_once("://").map(|(scheme, _)| scheme);
    scheme.is_some_and(|scheme| scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http"))
}

/// `url` for an attribute, and for an unquoted `url()` in one.
fn quoted(url: &str) -> String {
    let mut out = String::with_capacity(url.len());
    for c in url.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '"' | '\'' | '(' | ')' | '<' | '>' | '\\' | ';' => {
                out.push_str(&format!("%{:02X}", u32::from(c)));
            }
            c if c.is_whitespace() || c.is_control() => out.push_str("%20"),
            c => out.push(c),
        }
    }
    out
}

/// The widest and tallest an image is still taken for a tracking pixel, in pixels.
const PIXEL: f64 = 2.;

/// `html` as ammonia writes it, without the remote images nobody can see: loading one shows the
/// reader nothing, and tells the sender the message was opened.
pub(crate) fn drop_tracking_pixels(html: &str) -> Cow<'_, str> {
    let mut out = String::new();
    let mut kept = 0;
    for (start, _) in html.match_indices("<img ") {
        let tag = &html[start..start + tag_len(&html[start..])];
        let remote = attribute(tag, "src").is_some_and(|src| src.starts_with("remote:"));
        if remote && unseen(tag) {
            out.push_str(&html[kept..start]);
            kept = start + tag.len();
        }
    }
    if kept == 0 {
        return Cow::Borrowed(html);
    }
    out.push_str(&html[kept..]);
    Cow::Owned(out)
}

/// Whether the image `tag` says it is hidden, or no larger than [`PIXEL`] on the sides it gives.
fn unseen(tag: &str) -> bool {
    let style = attribute(tag, "style").unwrap_or_default();
    let declarations = || {
        style
            .split(';')
            .filter_map(|declaration| declaration.split_once(':'))
            .map(|(name, value)| (name.trim(), value))
    };
    let hidden = declarations()
        .filter(|(name, _)| !name.eq_ignore_ascii_case("font-size"))
        .any(|(name, value)| hides_content(&format!("{name}:{value}")));
    let tiny = |side: &str| {
        let styled = declarations().find(|(name, _)| name.eq_ignore_ascii_case(side));
        let length = styled.map(|(_, value)| value).or_else(|| attribute(tag, side))?;
        let length = length.split('!').next().unwrap_or_default().trim();
        let length = length.trim_end_matches(|c: char| c.is_ascii_alphabetic());
        Some(length.parse::<f64>().is_ok_and(|length| length <= PIXEL))
    };
    let sides = [tiny("width"), tiny("height")];
    hidden || sides.contains(&Some(true)) && !sides.contains(&Some(false))
}

/// The `alt` text of every image of `html` as [`sanitize_agent_html`](crate::sanitize_agent_html)
/// writes it: a mail program reads it out, and shows it when it doesn't show the image.
pub fn image_texts(html: &str) -> Vec<String> {
    image_attributes(html, "alt")
        .filter(|alt| !alt.trim().is_empty())
        .collect()
}

/// The Content-ID each image of `html` names, `html` as [`image_texts`] takes it.
pub fn image_content_ids(html: &str) -> Vec<String> {
    image_attributes(html, "src")
        .map(|src| src.trim().get("cid:".len()..).unwrap_or_default().to_owned())
        .collect()
}

fn image_attributes<'h>(html: &'h str, name: &'h str) -> impl Iterator<Item = String> + 'h {
    html.match_indices("<img ")
        .filter_map(move |(start, _)| attribute(&html[start..start + tag_len(&html[start..])], name))
        .map(unescape)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{sanitize_agent_html, sanitize_html, written_text};

    #[test]
    fn remote_content_is_put_back_only_as_web_addresses_that_stay_where_they_are() {
        let urls = [
            "https://a.example/x?a=1&b=2",
            "ftp://b.example/y",
            "https://c.example/z');color:red\"x",
        ];
        let urls = urls.map(str::to_owned);
        let html = "<img src=\"remote:0\"><img src=\"remote:1\"><img src=\"remote:9\">\
                    <p style=\"background:url(remote:2)\">see \"remote:0\"</p>";
        assert_eq!(
            with_remote_sources(html, &urls),
            "<img src=\"https://a.example/x?a=1&amp;b=2\"><img src=\"remote:1\"><img src=\"remote:9\">\
             <p style=\"background:url(https://c.example/z%27%29%3Bcolor:red%22x)\">see \"remote:0\"</p>"
        );
    }

    #[test]
    fn an_image_address_without_a_scheme_gets_the_secure_one() {
        let safe = sanitize_html("<p style=\"background:url(//cdn.example/a.png)\">a</p>", &[]);
        let loaded = with_remote_sources(&safe.html, &safe.remote_resources);
        assert!(loaded.contains("url(https://cdn.example/a.png)"), "{loaded}");
    }

    #[test]
    fn nothing_is_measured_by_the_height_of_the_window() {
        let html = "<div title=\"height:100vh style=\" style=\"color:red;min-height:100VH;height:calc(50.5dvh - 2px)\">\
                    100vh</div><p style=\"height:9px;width:50vw\">vh</p>";
        assert_eq!(
            without_window_heights(html),
            "<div title=\"height:100vh style=\" style=\"color:red\">100vh</div>\
             <p style=\"height:9px;width:50vw\">vh</p>"
        );
        let quoted = "<p style=\"font:700 8vh/1 &quot;Arial&quot;;color:#fff;height:100cqh;background:url(a?b&amp;c)\">x</p>";
        assert_eq!(
            without_window_heights(quoted),
            "<p style=\"color:#fff;background:url(a?b&amp;c)\">x</p>"
        );
    }

    #[test]
    fn a_caption_is_shown_above_its_table() {
        let html = "<p>Hi</p><table><caption style=\"text-align:right\">Q3 <b>totals</b></caption>\
                    <tbody><tr><td>42</td></tr></tbody></table><p>Bye</p>";
        assert_eq!(
            sanitize_html(html, &[]).html,
            "<p>Hi</p><div style=\"text-align:right\">Q3 <b>totals</b></div>\
             <table><tbody><tr><td>42</td></tr></tbody></table><p>Bye</p>"
        );
    }

    #[test]
    fn a_caption_keeps_the_style_of_its_table_but_not_its_box() {
        let html = "<table style=\"visibility:hidden;border:1px solid\"><caption>a</caption><caption>b</caption></table>";
        assert_eq!(
            sanitize_html(html, &[]).html,
            format!(
                "<div style=\"visibility:hidden;border:1px solid{NO_BOX}\"><div>a</div><div>b</div></div>\
                 <table style=\"visibility:hidden;border:1px solid\"></table>"
            )
        );
    }

    #[test]
    fn every_caption_goes_to_its_own_table_wherever_it_stands() {
        let html = "<table><tr><td>a<table><caption>inner</caption><tr><td>b</td></tr></table></td></tr>\
                    <caption>late</caption><caption>second</caption></table>";
        assert_eq!(
            lift_captions(html),
            "<div>late</div><div>second</div><table><tr><td>a\
             <div>inner</div><table><tr><td>b</td></tr></table></td></tr></table>"
        );
    }

    #[test]
    fn a_table_inside_a_caption_stays_in_it() {
        assert_eq!(
            lift_captions(
                "<table><caption>x<table><caption>y</caption></table></caption><tr><td>z</td></tr></table>"
            ),
            "<div>x<div>y</div><table></table></div><table><tr><td>z</td></tr></table>"
        );
    }

    #[test]
    fn captions_left_open_or_without_a_table_lose_no_text() {
        let texts = [
            "<caption>a</caption>b",
            "<TABLE><CAPTION>a</TABLE>b",
            "<table><caption>a<caption>b",
        ]
        .map(|html| lift_captions(html).into_owned());
        assert_eq!(
            texts,
            [
                "ab",
                "<div>a</div><TABLE></TABLE>b",
                "<div>a</div><div>b</div><table>"
            ]
        );
    }

    #[test]
    fn the_plain_text_part_has_the_caption_and_the_image_text() {
        let html = sanitize_agent_html(
            "<table><caption>Q3 totals</caption><tr><td>42</td></tr></table><img src=\"cid:x\" alt=\"chart\">",
        );
        assert_eq!(
            written_text(&html).split_whitespace().collect::<Vec<_>>(),
            ["Q3", "totals", "42", "[chart]"]
        );
    }

    #[test]
    fn an_image_the_message_does_not_hold_shows_its_text() {
        let html = "<p>See <img src=\"cid:none@x\" alt=\"a &lt;b&gt; &quot;chart&quot;\"><img src=\"cid:none@x\"></p>";
        assert_eq!(
            sanitize_html(html, &[]).html,
            "<p>See a &lt;b&gt; &quot;chart&quot;<img></p>"
        );
    }

    #[test]
    fn the_text_of_a_missing_image_keeps_the_style_of_the_image() {
        let html = "<img style=\"display:none\" alt=\"secret\" src=\"cid:none@x\">\
                    <img alt=\"red\" style=\"color:red;font-family:&quot;A&quot;\">";
        assert_eq!(
            sanitize_html(html, &[]).html,
            "<span style=\"display:none\">secret</span>\
             <span style=\"color:red;font-family:&quot;A&quot;\">red</span>"
        );
    }

    #[test]
    fn image_content_ids_are_read_as_written() {
        let html = sanitize_agent_html(
            "<img alt='x' src=' CID:a&amp;b '><img src='https://example.org/x.png'><img src='cid:'>",
        );
        assert_eq!(image_content_ids(&html), ["a&b", ""]);
    }

    #[test]
    fn image_texts_are_read_as_written() {
        let html = sanitize_agent_html(
            "<img alt='Tom &amp; \"Ada\" > all' src=cid:a><img src=cid:b><img src=cid:c alt=' '><p>alt=\"no\"</p>",
        );
        assert_eq!(image_texts(&html), ["Tom & \"Ada\" > all"]);
    }

    #[test]
    fn only_the_images_themselves_get_their_sources() {
        let html = "<p>src=\"attachment:0\"</p><img alt=\"src=\" src=\"attachment:0\"><img src=\"attachment:1\">\
                    <img src=\"remote:0\"><img src=\"attachment:0\">";
        let mut asked = Vec::new();
        let filled = with_image_sources(html, |index| {
            asked.push(index);
            (index == 0).then_some("data:,a")
        });
        assert_eq!(
            filled,
            "<p>src=\"attachment:0\"</p><img alt=\"src=\" src=\"data:,a\"><img src=\"attachment:1\">\
             <img src=\"remote:0\"><img src=\"data:,a\">"
        );
        assert_eq!(asked, [0, 1, 0]);
    }

    #[test]
    fn many_captions_are_lifted_in_one_pass() {
        let captions = "<caption>c</caption>".repeat(100_000);
        let lifted = lift_captions(&format!("<table>{captions}</table>")).into_owned();
        assert_eq!(
            lifted,
            format!("{}<table></table>", "<div>c</div>".repeat(100_000))
        );
    }
}
