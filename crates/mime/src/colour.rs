//! Text a sender set in the colour of its own background, which an agent would read and a person
//! can't. Only inline colours count. A signal (ADR-0008), never a boundary.

use std::cell::RefCell;
use std::collections::BTreeSet;

use html5ever::Attribute;
use html5ever::tendril::StrTendril;
use html5ever::tokenizer::states::RawKind;
use html5ever::tokenizer::{
    BufferQueue, Tag, TagKind, Token, TokenSink, TokenSinkResult, Tokenizer, TokenizerOpts,
};

use crate::sanitize::{VOID_ELEMENTS, tag_len, tag_name};
use crate::written::{attribute, unescape};

/// Text whose contrast with its background is below this ratio can't be read.
const READABLE: f64 = 1.1;

/// The CSS named colours.
const NAMED: &str = "\
    black:000000 silver:c0c0c0 gray:808080 white:ffffff maroon:800000 red:ff0000 purple:800080 \
    fuchsia:ff00ff green:008000 lime:00ff00 olive:808000 yellow:ffff00 navy:000080 blue:0000ff teal:008080 \
    aqua:00ffff aliceblue:f0f8ff antiquewhite:faebd7 aquamarine:7fffd4 azure:f0ffff beige:f5f5dc \
    bisque:ffe4c4 blanchedalmond:ffebcd blueviolet:8a2be2 brown:a52a2a burlywood:deb887 cadetblue:5f9ea0 \
    chartreuse:7fff00 chocolate:d2691e coral:ff7f50 cornflowerblue:6495ed cornsilk:fff8dc crimson:dc143c \
    cyan:00ffff darkblue:00008b darkcyan:008b8b darkgoldenrod:b8860b darkgray:a9a9a9 darkgreen:006400 \
    darkgrey:a9a9a9 darkkhaki:bdb76b darkmagenta:8b008b darkolivegreen:556b2f darkorange:ff8c00 \
    darkorchid:9932cc darkred:8b0000 darksalmon:e9967a darkseagreen:8fbc8f darkslateblue:483d8b \
    darkslategray:2f4f4f darkslategrey:2f4f4f darkturquoise:00ced1 darkviolet:9400d3 deeppink:ff1493 \
    deepskyblue:00bfff dimgray:696969 dimgrey:696969 dodgerblue:1e90ff firebrick:b22222 floralwhite:fffaf0 \
    forestgreen:228b22 gainsboro:dcdcdc ghostwhite:f8f8ff gold:ffd700 goldenrod:daa520 greenyellow:adff2f \
    grey:808080 honeydew:f0fff0 hotpink:ff69b4 indianred:cd5c5c indigo:4b0082 ivory:fffff0 khaki:f0e68c \
    lavender:e6e6fa lavenderblush:fff0f5 lawngreen:7cfc00 lemonchiffon:fffacd lightblue:add8e6 \
    lightcoral:f08080 lightcyan:e0ffff lightgoldenrodyellow:fafad2 lightgray:d3d3d3 lightgreen:90ee90 \
    lightgrey:d3d3d3 lightpink:ffb6c1 lightsalmon:ffa07a lightseagreen:20b2aa lightskyblue:87cefa \
    lightslategray:778899 lightslategrey:778899 lightsteelblue:b0c4de lightyellow:ffffe0 limegreen:32cd32 \
    linen:faf0e6 magenta:ff00ff mediumaquamarine:66cdaa mediumblue:0000cd mediumorchid:ba55d3 \
    mediumpurple:9370db mediumseagreen:3cb371 mediumslateblue:7b68ee mediumspringgreen:00fa9a \
    mediumturquoise:48d1cc mediumvioletred:c71585 midnightblue:191970 mintcream:f5fffa mistyrose:ffe4e1 \
    moccasin:ffe4b5 navajowhite:ffdead oldlace:fdf5e6 olivedrab:6b8e23 orange:ffa500 orangered:ff4500 \
    orchid:da70d6 palegoldenrod:eee8aa palegreen:98fb98 paleturquoise:afeeee palevioletred:db7093 \
    papayawhip:ffefd5 peachpuff:ffdab9 peru:cd853f pink:ffc0cb plum:dda0dd powderblue:b0e0e6 \
    rebeccapurple:663399 rosybrown:bc8f8f royalblue:4169e1 saddlebrown:8b4513 salmon:fa8072 \
    sandybrown:f4a460 seagreen:2e8b57 seashell:fff5ee sienna:a0522d skyblue:87ceeb slateblue:6a5acd \
    slategray:708090 slategrey:708090 snow:fffafa springgreen:00ff7f steelblue:4682b4 tan:d2b48c \
    thistle:d8bfd8 tomato:ff6347 turquoise:40e0d0 violet:ee82ee wheat:f5deb3 whitesmoke:f5f5f5 \
    yellowgreen:9acd32";

#[derive(Debug, Clone, Copy)]
struct Colour {
    rgb: [f64; 3],
    alpha: f64,
}

impl Colour {
    /// This colour as it looks painted on `under`.
    fn over(self, under: [f64; 3]) -> [f64; 3] {
        std::array::from_fn(|i| self.rgb[i] * self.alpha + under[i] * (1.0 - self.alpha))
    }
}

/// The colour of an element's text.
#[derive(Debug, Clone, Copy)]
enum Ink {
    /// None is set, so what a mail program picks, which is taken to be readable.
    Unset,
    Set(Colour),
    Unknown,
}

/// The colour of an element's text and what is behind it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Paint {
    ink: Ink,
    /// `None` for an image, a gradient or a colour that can't be parsed.
    background: Option<[f64; 3]>,
}

impl Paint {
    const PAGE: Self = Self {
        ink: Ink::Unset,
        background: Some([255.0; 3]),
    };

    fn unreadable(self) -> bool {
        let (Ink::Set(ink), Some(background)) = (self.ink, self.background) else {
            return false;
        };
        let (a, b) = (luminance(ink.over(background)), luminance(background));
        (a.max(b) + 0.05) / (a.min(b) + 0.05) < READABLE
    }

    /// The paint inside a `name` element with these attributes, itself inside `self`.
    fn within(self, name: &str, attribute: impl Fn(&str) -> Option<String>) -> Self {
        let mut ink = None;
        let fill = attribute("bgcolor").map(|value| legacy(&value));
        let mut image = None;
        let mut shorthand_image = attribute("background").is_some();
        if name == "font" {
            ink = attribute("color").map(|value| legacy(&value));
        }
        let style = attribute("style").unwrap_or_default().to_ascii_lowercase();
        // A presentational attribute gives way to any declaration.
        let (mut styled_ink, mut styled_fill) = (None, None);
        for declaration in style.split(';') {
            let Some((property, value)) = declaration.split_once(':') else {
                continue;
            };
            let (value, important) = match value.split_once('!') {
                Some((value, _)) => (value.trim(), true),
                None => (value.trim(), false),
            };
            match property.trim() {
                "color" => Declared::set(&mut styled_ink, css(value), important),
                "background-color" => Declared::set(&mut styled_fill, css(value), important),
                "background-image" => Declared::set(&mut image, is_image(value), important),
                "background" => {
                    let fill = match value {
                        "none" => Parsed::Inherit,
                        value => css(value),
                    };
                    Declared::set(&mut styled_fill, fill, important);
                    shorthand_image |= value.contains("url(") || value.contains("gradient(");
                }
                _ => {}
            }
        }
        let ink = match styled_ink.map(|declared| declared.value).or(ink) {
            Some(Parsed::Colour(colour)) => Ink::Set(colour),
            Some(Parsed::Unknown) => Ink::Unknown,
            Some(Parsed::Inherit) | None => self.ink,
        };
        let background = if shorthand_image || image.is_some_and(|image| image.value) {
            None
        } else {
            match styled_fill.map(|declared| declared.value).or(fill) {
                Some(Parsed::Colour(colour)) if colour.alpha >= 1.0 => Some(colour.rgb),
                Some(Parsed::Colour(colour)) => self.background.map(|under| colour.over(under)),
                Some(Parsed::Unknown) => None,
                Some(Parsed::Inherit) | None => self.background,
            }
        };
        Self { ink, background }
    }
}

/// The value a property was given, and whether as `!important`.
#[derive(Debug, Clone, Copy)]
struct Declared<T> {
    value: T,
    important: bool,
}

impl<T> Declared<T> {
    /// The later declaration wins, unless only the earlier one is `!important`.
    fn set(slot: &mut Option<Self>, value: T, important: bool) {
        if important || !slot.as_ref().is_some_and(|earlier| earlier.important) {
            *slot = Some(Self { value, important });
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Parsed {
    Colour(Colour),
    /// The parent's: `inherit`, or for a background `transparent` by another name.
    Inherit,
    Unknown,
}

fn is_image(value: &str) -> bool {
    !matches!(value, "none" | "initial" | "inherit" | "unset")
}

/// A lowercase CSS colour value.
fn css(value: &str) -> Parsed {
    let colour = match value {
        "inherit" | "unset" | "currentcolor" => return Parsed::Inherit,
        "transparent" => Some(Colour {
            rgb: [0.0; 3],
            alpha: 0.0,
        }),
        value => match value.strip_prefix('#') {
            Some(digits) => hex(digits),
            None => rgb(value).or_else(|| named(value)),
        },
    };
    colour.map_or(Parsed::Unknown, Parsed::Colour)
}

/// A `bgcolor` or `color` attribute, which may leave out the `#`.
fn legacy(value: &str) -> Parsed {
    let value = value.trim().to_ascii_lowercase();
    match hex(&value).filter(|_| value.len() == 6) {
        Some(colour) => Parsed::Colour(colour),
        None => css(&value),
    }
}

fn hex(digits: &str) -> Option<Colour> {
    if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let width = match digits.len() {
        3 | 4 => 1,
        6 | 8 => 2,
        _ => return None,
    };
    let channel = |i: usize| {
        let value = u8::from_str_radix(&digits[i * width..(i + 1) * width], 16).ok()?;
        Some(f64::from(if width == 1 { value * 17 } else { value }))
    };
    let alpha = if digits.len() == 4 * width {
        channel(3)? / 255.0
    } else {
        1.0
    };
    Some(Colour {
        rgb: [channel(0)?, channel(1)?, channel(2)?],
        alpha,
    })
}

/// `rgb()` or `rgba()`, with commas or spaces.
fn rgb(value: &str) -> Option<Colour> {
    let arguments = value
        .strip_prefix("rgba(")
        .or_else(|| value.strip_prefix("rgb("))?
        .strip_suffix(')')?;
    let mut parts = arguments
        .split([',', '/', ' ', '\t', '\n', '\r'])
        .filter(|part| !part.is_empty());
    let number = |part: &str, full: f64| {
        let number = match part.strip_suffix('%') {
            Some(percent) => percent.parse::<f64>().ok()? * full / 100.0,
            None => part.parse::<f64>().ok()?,
        };
        number.is_finite().then(|| number.clamp(0.0, full))
    };
    let mut channel = || number(parts.next()?, 255.0);
    let rgb = [channel()?, channel()?, channel()?];
    let alpha = match parts.next() {
        Some(part) => number(part, 1.0)?,
        None => 1.0,
    };
    parts.next().is_none().then_some(Colour { rgb, alpha })
}

fn named(value: &str) -> Option<Colour> {
    let (_, digits) = NAMED
        .split_ascii_whitespace()
        .filter_map(|pair| pair.split_once(':'))
        .find(|&(name, _)| name == value)?;
    hex(digits)
}

/// WCAG relative luminance.
fn luminance(rgb: [f64; 3]) -> f64 {
    let [r, g, b] = rgb.map(|channel| {
        let channel = channel / 255.0;
        if channel <= 0.04045 {
            channel / 12.92
        } else {
            ((channel + 0.055) / 1.055).powf(2.4)
        }
    });
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// What a message's source says of its colours that ammonia would drop.
pub(crate) struct Source {
    /// What its `<html>` and `<body>` paint.
    pub(crate) page: Paint,
    /// The names of its elements that carry a style or a background.
    pub(crate) painted: BTreeSet<String>,
}

pub(crate) fn read_source(source: &str) -> Source {
    let tokenizer = Tokenizer::new(Page::default(), TokenizerOpts::default());
    let input = BufferQueue::default();
    input.push_back(StrTendril::from_slice(source));
    while let html5ever::TokenizerResult::Script(_) = tokenizer.feed(&input) {}
    tokenizer.end();
    let page = ["html", "body"].into_iter().zip(tokenizer.sink.root.take()).fold(
        Paint::PAGE,
        |paint, (name, attrs)| {
            paint.within(name, |wanted| {
                attrs
                    .iter()
                    .find(|attribute| &*attribute.name.local == wanted)
                    .map(|attribute| attribute.value.to_string())
            })
        },
    );
    Source {
        page,
        painted: tokenizer.sink.painted.take(),
    }
}

#[derive(Default)]
struct Page {
    /// The attributes of `<html>` and `<body>`: a later tag adds only those not yet there.
    root: RefCell<[Vec<Attribute>; 2]>,
    painted: RefCell<BTreeSet<String>>,
}

impl TokenSink for Page {
    type Handle = ();

    fn process_token(&self, token: Token, _: u64) -> TokenSinkResult<()> {
        let Token::TagToken(Tag {
            kind: TagKind::StartTag,
            name,
            attrs,
            ..
        }) = token
        else {
            return TokenSinkResult::Continue;
        };
        if attrs
            .iter()
            .any(|a| matches!(&*a.name.local, "style" | "bgcolor" | "background"))
        {
            self.painted.borrow_mut().insert(name.to_string());
        }
        // Without a tree builder the tokenizer has to be told what holds no tags.
        let root = match &*name {
            "html" => 0,
            "body" => 1,
            "style" | "xmp" | "iframe" | "noembed" | "noframes" => {
                return TokenSinkResult::RawData(RawKind::Rawtext);
            }
            "script" => return TokenSinkResult::RawData(RawKind::ScriptData),
            "title" | "textarea" => return TokenSinkResult::RawData(RawKind::Rcdata),
            _ => return TokenSinkResult::Continue,
        };
        let seen = &mut self.root.borrow_mut()[root];
        for attribute in attrs {
            if seen.iter().all(|earlier| earlier.name != attribute.name) {
                seen.push(attribute);
            }
        }
        TokenSinkResult::Continue
    }
}

/// `html` as ammonia writes it, in a page painted `page`, without the text whose own colour is too
/// close to its background to be read, nor the text of an image that isn't there.
pub(crate) fn drop_unreadable(html: &str, page: Paint) -> String {
    let mut out = String::with_capacity(html.len());
    let mut open: Vec<Paint> = Vec::new();
    let mut rest = html;
    while let Some(start) = rest.find('<') {
        let here = open.last().copied().unwrap_or(page);
        push_text(&mut out, &rest[..start], here);
        let (tag, after) = rest[start..].split_at(tag_len(&rest[start..]));
        rest = after;
        if tag.starts_with("</") {
            open.pop();
        } else {
            let name = tag_name(&tag[1..]);
            let inside = || here.within(name, |wanted| attribute(tag, wanted).map(unescape));
            if !VOID_ELEMENTS.contains(&name) {
                open.push(inside());
            } else if name == "img" && attribute(tag, "src").is_none() && inside().unreadable() {
                continue;
            }
        }
        out.push_str(tag);
    }
    push_text(&mut out, rest, open.last().copied().unwrap_or(page));
    out
}

fn push_text(out: &mut String, text: &str, paint: Paint) {
    // Space between elements keeps words apart whatever its colour.
    if !paint.unreadable() || unescape(text).chars().all(char::is_whitespace) {
        out.push_str(text);
    }
}
