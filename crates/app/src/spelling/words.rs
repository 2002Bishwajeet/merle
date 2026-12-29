//! The words of a message to check, and where they are in its text.

use std::ops::Range;

use unicode_script::{Script, UnicodeScript as _};
use unicode_segmentation::UnicodeSegmentation as _;

/// A word all in capitals up to this long is taken for an abbreviation.
const ABBREVIATION: usize = 6;

/// Scripts without spaces between words. Only a dictionary could find those, so none of them is checked.
const UNSPACED: [Script; 4] = [Script::Khmer, Script::Lao, Script::Myanmar, Script::Thai];

/// A word of a text, at `range` in bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Word<'a> {
    pub range: Range<usize>,
    pub text: &'a str,
}

fn without_end(line: &str) -> &str {
    line.trim_end_matches(['\n', '\r'])
}

/// `text` down to its signature.
pub(super) fn written(text: &str) -> &str {
    let lines = text.split_inclusive('\n');
    let end = lines
        .take_while(|line| without_end(line) != "-- ")
        .map(str::len)
        .sum();
    &text[..end]
}

/// The lines of `text` the user wrote, each with where it starts: not those they quote, nor the
/// signature.
pub(super) fn lines(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut end = 0;
    written(text)
        .split_inclusive('\n')
        .map(move |line| {
            let start = end;
            end += line.len();
            (start, without_end(line))
        })
        .filter(|(_, line)| !line.trim_start().starts_with('>'))
}

/// Where the lines are that differ between `old` and `new`, in bytes of each.
pub(super) fn changed_lines(old: &str, new: &str) -> (Range<usize>, Range<usize>) {
    let same_start = old.bytes().zip(new.bytes()).take_while(|(a, b)| a == b).count();
    let (before, old_rest) = old.as_bytes().split_at(same_start);
    let new_rest = &new.as_bytes()[same_start..];
    let from_end = old_rest.iter().rev().zip(new_rest.iter().rev());
    let same_end = from_end.take_while(|(a, b)| a == b).count();
    let after = &old_rest[old_rest.len() - same_end..];
    let start = before
        .iter()
        .rposition(|&byte| byte == b'\n')
        .map_or(0, |at| at + 1);
    let same_lines = after
        .iter()
        .position(|&byte| byte == b'\n')
        .map_or(0, |at| same_end - at - 1);
    (start..old.len() - same_lines, start..new.len() - same_lines)
}

/// The line of `text` the word at `range` is on, and where in it the word is.
pub(super) fn line_of<'a>(text: &'a str, range: &Range<usize>) -> (&'a str, Range<usize>) {
    let start = text[..range.start].rfind('\n').map_or(0, |at| at + 1);
    let line = text[start..].split('\n').next().unwrap_or_default();
    (without_end(line), range.start - start..range.end - start)
}

/// The words of `line` to check against a dictionary in `script`, or in any when it is `None`.
// The tokens left out are adapted from Aviary's `src/ui/spellcheck.rs` (`should_skip_token`,
// Apache-2.0), see THIRD_PARTY_NOTICES.md.
pub(super) fn words(line: &str, script: Option<Script>) -> impl Iterator<Item = Word<'_>> {
    chunks(line)
        .filter(|chunk| !is_address(&line[chunk.clone()]))
        .flat_map(move |chunk| {
            line[chunk.clone()]
                .unicode_word_indices()
                .flat_map(move |(at, word)| {
                    let start = chunk.start + at;
                    word.split('_').map(move |part| {
                        let at = start + part.as_ptr().addr() - word.as_ptr().addr();
                        Word {
                            range: at..at + part.len(),
                            text: part,
                        }
                    })
                })
        })
        .filter(move |word| is_checked(word.text, script))
}

/// What spaces set apart in `line`, and a Markdown link's text apart from where it leads.
fn chunks(line: &str) -> impl Iterator<Item = Range<usize>> {
    let mut start = 0;
    let mut ends = line
        .char_indices()
        .filter(|&(at, char)| char.is_whitespace() || line[at..].starts_with("]("))
        .map(|(at, _)| at)
        .chain([line.len()]);
    std::iter::from_fn(move || {
        let end = ends.next()?;
        Some(std::mem::replace(&mut start, end)..end)
    })
}

/// Whether `chunk` holds an email address, a link or a name with a dot in it, such as a site's or a file's.
fn is_address(chunk: &str) -> bool {
    let dotted = || {
        chunk.match_indices('.').any(|(at, _)| {
            chunk[..at].ends_with(char::is_alphanumeric) && chunk[at + 1..].starts_with(char::is_alphanumeric)
        })
    };
    chunk.contains('@') || chunk.contains("://") || chunk.contains("cid:") || dotted()
}

fn is_checked(word: &str, script: Option<Script>) -> bool {
    let mut letters = word.chars().filter(|char| char.is_alphabetic());
    let several = letters.clone().nth(1).is_some();
    let abbreviation = word.chars().count() <= ABBREVIATION && letters.clone().all(char::is_uppercase);
    several
        && !abbreviation
        && !word.contains(char::is_numeric)
        && !letters.clone().any(|char| UNSPACED.contains(&char.script()))
        && script.is_none_or(|script| {
            letters.all(|char| {
                matches!(char.script(), Script::Common | Script::Inherited) || char.script() == script
            })
        })
}

/// Where in `text`, in bytes, what a system counts in UTF-16 units as `length` from `start` is.
#[cfg(any(windows, target_os = "macos", test))]
pub(super) fn from_utf16(text: &str, start: usize, length: usize) -> Range<usize> {
    let at = |wanted: usize| {
        let mut units = 0;
        let mut chars = text.char_indices();
        let found = chars.find(|(_, char)| {
            let there = units >= wanted;
            units += char.len_utf16();
            there
        });
        found.map_or(text.len(), |(at, _)| at)
    };
    at(start)..at(start.saturating_add(length))
}

/// Where `range` of `text` starts and how long it is, as a system counts it in UTF-16 units.
#[cfg(any(target_os = "macos", test))]
pub(super) fn to_utf16(text: &str, range: Range<usize>) -> (usize, usize) {
    let units = |text: &str| text.encode_utf16().count();
    (units(&text[..range.start]), units(&text[range]))
}

/// The script most text in `language` is in, by the code a dictionary has for it.
pub(super) fn script_of(language: &str) -> Script {
    let mut parts = language.split(['_', '-']);
    let primary = parts.next().unwrap_or_default();
    if parts.any(|part| part.eq_ignore_ascii_case("latn") || part.eq_ignore_ascii_case("latin")) {
        return Script::Latin;
    }
    match primary {
        "be" | "bg" | "kk" | "ky" | "mk" | "mn" | "ru" | "sr" | "tg" | "uk" => Script::Cyrillic,
        "el" | "grc" => Script::Greek,
        "ar" | "fa" | "ps" | "ug" | "ur" => Script::Arabic,
        "he" | "yi" => Script::Hebrew,
        "bho" | "hi" | "kok" | "mai" | "mr" | "ne" | "sa" => Script::Devanagari,
        "as" | "bn" => Script::Bengali,
        "gu" => Script::Gujarati,
        "pa" => Script::Gurmukhi,
        "kn" => Script::Kannada,
        "ml" => Script::Malayalam,
        "or" => Script::Oriya,
        "si" => Script::Sinhala,
        "ta" => Script::Tamil,
        "te" => Script::Telugu,
        "hy" => Script::Armenian,
        "ka" => Script::Georgian,
        "am" | "ti" => Script::Ethiopic,
        "km" => Script::Khmer,
        "lo" => Script::Lao,
        "my" => Script::Myanmar,
        "th" => Script::Thai,
        "bo" | "dz" => Script::Tibetan,
        "ko" => Script::Hangul,
        _ => Script::Latin,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The words found in `text`, each checked to be what its range says.
    fn found(text: &str, script: Script) -> Vec<&str> {
        let words = lines(text).flat_map(|(start, line)| {
            words(line, Some(script)).map(move |word| {
                assert_eq!(&line[word.range.clone()], word.text);
                &text[start + word.range.start..start + word.range.end]
            })
        });
        words.collect()
    }

    #[test]
    fn a_word_keeps_its_apostrophe_and_its_accents() {
        for (text, words) in [
            ("I don't, she doesn’t.", &["don't", "she", "doesn’t"][..]),
            ("the 'quoted' dogs' bowl", &["the", "quoted", "dogs", "bowl"]),
            ("Aujourd’hui l'été à Noël", &["Aujourd’hui", "l'été", "Noël"]),
            ("cafe\u{301} Zürich, naïve", &["cafe\u{301}", "Zürich", "naïve"]),
            (
                "a well-known _slanted_ **bold**",
                &["well", "known", "slanted", "bold"],
            ),
            ("NASA sent v2 and OUTRAGEOUS", &["sent", "and", "OUTRAGEOUS"]),
        ] {
            assert_eq!(found(text, Script::Latin), words, "{text}");
        }
    }

    #[test]
    fn words_in_other_scripts_are_found_whole() {
        for (language, text, words) in [
            ("ru_RU", "Привет, мой друг!", &["Привет", "мой", "друг"][..]),
            ("hi_IN", "नमस्ते दुनिया", &["नमस्ते", "दुनिया"]),
            ("he_IL", "שלום עולם", &["שלום", "עולם"]),
            ("el-GR", "Καλημέρα κόσμε", &["Καλημέρα", "κόσμε"]),
            ("en_US", "hello Привет 你好 नमस्ते", &["hello"]),
            ("ru", "Привет hello", &["Привет"]),
            ("sr_Latn_RS", "dobar дан", &["dobar"]),
            ("th_TH", "ภาษาไทยเป็นภาษา hello", &[]),
            ("lo_LA", "ພາສາລາວ", &[]),
            ("km_KH", "ភាសាខ្មែរ", &[]),
            ("my_MM", "မြန်မာဘာသာ", &[]),
        ] {
            assert_eq!(found(text, script_of(language)), words, "{text}");
        }
        assert_eq!(words("ภาษาไทย hello", None).count(), 1);
    }

    #[test]
    fn a_range_a_system_counts_in_utf_16_is_found_in_bytes() {
        let text = "né 😀 wrod дом";
        for (start, length, word) in [
            (0, 2, "né"),
            (3, 2, "😀"),
            (6, 4, "wrod"),
            (11, 3, "дом"),
            (11, 9, "дом"),
        ] {
            let range = from_utf16(text, start, length);
            assert_eq!(&text[range.clone()], word);
            assert_eq!(to_utf16(text, range), (start, word.encode_utf16().count()));
        }
    }

    #[test]
    fn a_word_is_told_with_its_line() {
        let text = "Hello\r\nder Tisch ist grün, wrod\r\nBye";
        for (word, line) in [
            ("Hello", "Hello"),
            ("wrod", "der Tisch ist grün, wrod"),
            ("Bye", "Bye"),
        ] {
            let start = text.find(word).unwrap();
            let (found, range) = line_of(text, &(start..start + word.len()));
            assert_eq!((found, &found[range]), (line, word));
        }
    }

    #[test]
    fn addresses_links_quoted_text_and_the_signature_are_left_out() {
        let text = "Write ada@exampel.example or @adda\n\
                    > quotted text\n\
                    see [the plan](https://exampel.org/plann) at www.exampel.org/plann, exampel.org\n\
                    ![pictture.png](cid:abcd@merle)\n\
                    wait...then go\n\
                    -- \n\
                    Ada Lovelase";
        assert_eq!(
            found(text, Script::Latin),
            ["Write", "or", "see", "the", "plan", "at", "wait", "then", "go"]
        );
    }
}
