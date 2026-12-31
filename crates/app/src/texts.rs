//! The texts Merle shows, in the language in use. `locales/<tag>.json` has a language's texts by key;
//! `locales/en.json` has them all, and stands in for what another language lacks. A count has a text for
//! each plural form of the language: `.one`, `.few`, `.many`, `.other`.

use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt::Display;
use std::sync::{LazyLock, Once, PoisonError, RwLock, RwLockReadGuard};

use gpui_kit::SharedString;
use icu_locale_core::Locale;
use icu_plurals::{PluralCategory, PluralRules, PluralRulesOptions};
use rust_i18n::Backend;

/// The text of a key, with its placeholders filled in from the names and values after it.
macro_rules! text {
    ($key:literal) => {
        $crate::texts::text($key)
    };
    ($key:literal, $($name:ident = $value:expr),+ $(,)?) => {
        $crate::texts::filled($key, &[$((stringify!($name), &$value)),+])
    };
}

/// The text of a key in the form its count takes, which fills in `%{count}` unless a value of that name does.
macro_rules! plural {
    ($key:literal, $count:expr $(, $name:ident = $value:expr)* $(,)?) => {{
        let count: usize = $count;
        $crate::texts::filled(
            &$crate::texts::form($key, count),
            &[$((stringify!($name), &$value),)* ("count", &$crate::format::number(count))],
        )
    }};
}

/// What [`text!`] calls: a function, since what `t!` becomes adds up over hundreds of texts.
pub(crate) fn text(key: &str) -> SharedString {
    rust_i18n::t!(key).into()
}

/// [`text`] of a key put together in the code, if there is such a text.
pub(crate) fn known(key: &str) -> Option<SharedString> {
    InUse.translate("", key).map(|text| text.into_owned().into())
}

/// [`text`] with `values` in the place of the placeholders of their names.
pub(crate) fn filled(key: &str, values: &[(&str, &dyn Display)]) -> SharedString {
    let names: Vec<_> = values.iter().map(|&(name, _)| name).collect();
    let values: Vec<_> = values.iter().map(|(_, value)| value.to_string()).collect();
    rust_i18n::replace_patterns(&rust_i18n::t!(key), &names, &values).into()
}

/// A language Merle has texts in.
pub(crate) struct Language {
    /// Its BCP 47 tag, as in "pt-BR".
    pub(crate) tag: &'static str,
    /// What it calls itself.
    pub(crate) name: &'static str,
    /// Whether nobody who speaks it has read its texts yet.
    pub(crate) beta: bool,
    texts: Texts,
}

#[derive(Clone, Copy)]
enum Texts {
    /// A catalogue: a JSON object of keys and texts, without escapes, so that it is read in place.
    Catalogue(&'static str),
    /// [`lengthened`] English.
    #[cfg(any(test, feature = "driver"))]
    Lengthened,
}

const ENGLISH_TEXTS: &str = include_str!("../locales/en.json");

const ENGLISH: Language = Language {
    tag: "en",
    name: "English",
    beta: false,
    texts: Texts::Catalogue(ENGLISH_TEXTS),
};

/// Every language Settings offers. To add one, see docs/TRANSLATING.md.
pub(crate) const LANGUAGES: &[Language] = &[
    ENGLISH,
    Language {
        tag: "da",
        name: "Dansk",
        beta: true,
        texts: Texts::Catalogue(include_str!("../locales/da.json")),
    },
    Language {
        tag: "de",
        name: "Deutsch",
        beta: true,
        texts: Texts::Catalogue(include_str!("../locales/de.json")),
    },
    Language {
        tag: "es",
        name: "Español",
        beta: true,
        texts: Texts::Catalogue(include_str!("../locales/es.json")),
    },
    Language {
        tag: "fr",
        name: "Français",
        beta: true,
        texts: Texts::Catalogue(include_str!("../locales/fr.json")),
    },
    Language {
        tag: "pt-BR",
        name: "Português (Brasil)",
        beta: true,
        texts: Texts::Catalogue(include_str!("../locales/pt-BR.json")),
    },
    Language {
        tag: "hi",
        name: "हिन्दी",
        beta: true,
        texts: Texts::Catalogue(include_str!("../locales/hi.json")),
    },
    #[cfg(any(test, feature = "driver"))]
    TEST_LANGUAGE,
];

/// The made-up language that shows which texts don't come from the catalogue, and which have no room to
/// grow: accented English a third longer, in brackets.
#[cfg(any(test, feature = "driver"))]
pub(crate) const TEST_LANGUAGE: Language = Language {
    tag: "en-XA",
    name: "[Ţéšţ ļåñĝüåĝé]",
    beta: false,
    texts: Texts::Lengthened,
};

/// The texts held in memory: those of the language in use, and the English ones it lacks.
struct Held {
    tag: &'static str,
    texts: HashMap<&'static str, Cow<'static, str>>,
    english: HashMap<&'static str, &'static str>,
    /// Whose plural rules its counts follow.
    locale: Locale,
}

static HELD: LazyLock<RwLock<Held>> = LazyLock::new(|| RwLock::new(Held::new(systems())));

fn held() -> RwLockReadGuard<'static, Held> {
    HELD.read().unwrap_or_else(PoisonError::into_inner)
}

fn read(catalogue: &'static str) -> HashMap<&'static str, &'static str> {
    serde_json::from_str(catalogue).unwrap_or_else(|error| {
        log::error!("can't read a catalogue of texts: {error}");
        HashMap::new()
    })
}

impl Held {
    fn new(language: &Language) -> Self {
        let borrowed = |(key, text)| (key, Cow::Borrowed(text));
        let texts: HashMap<_, _> = match language.texts {
            Texts::Catalogue(catalogue) => read(catalogue).into_iter().map(borrowed).collect(),
            #[cfg(any(test, feature = "driver"))]
            Texts::Lengthened => {
                let long = |(key, text)| (key, Cow::Owned(lengthened(text)));
                read(ENGLISH_TEXTS).into_iter().map(long).collect()
            }
        };
        let english = match language.tag == ENGLISH.tag {
            true => HashMap::new(),
            false => read(ENGLISH_TEXTS)
                .into_iter()
                .filter(|(key, _)| !texts.contains_key(key))
                .collect(),
        };
        Self {
            tag: language.tag,
            texts,
            english,
            locale: language.tag.parse().unwrap_or(Locale::UNKNOWN),
        }
    }

    fn form(&self, count: usize) -> &'static str {
        let rules = PluralRules::try_new((&self.locale).into(), PluralRulesOptions::default());
        name_of(rules.map_or(PluralCategory::Other, |rules| rules.category_for(count)))
    }
}

/// What the keys of a count's forms end in.
fn name_of(form: PluralCategory) -> &'static str {
    match form {
        PluralCategory::Zero => "zero",
        PluralCategory::One => "one",
        PluralCategory::Two => "two",
        PluralCategory::Few => "few",
        PluralCategory::Many => "many",
        PluralCategory::Other => "other",
    }
}

/// Where `rust_i18n::t!` finds Merle's texts. It holds one language at a time, whichever it is asked for.
pub(crate) struct InUse;

impl Backend for InUse {
    fn available_locales(&self) -> Vec<Cow<'_, str>> {
        vec![held().tag.into()]
    }

    fn translate(&self, _: &str, key: &str) -> Option<Cow<'_, str>> {
        let held = held();
        let english = || held.english.get(key).map(|text| Cow::Borrowed(*text));
        held.texts.get(key).cloned().or_else(english)
    }

    fn messages_for_locale(&self, _: &str) -> Option<Vec<(Cow<'_, str>, Cow<'_, str>)>> {
        None
    }
}

/// GPUI Kit's own texts, under `component.` in the catalogues: it has them in a few languages only.
struct LibraryTexts;

impl Backend for LibraryTexts {
    fn available_locales(&self) -> Vec<Cow<'_, str>> {
        Vec::new()
    }

    fn translate(&self, _: &str, key: &str) -> Option<Cow<'_, str>> {
        held().texts.get(key).cloned()
    }

    fn messages_for_locale(&self, _: &str) -> Option<Vec<(Cow<'_, str>, Cow<'_, str>)>> {
        None
    }
}

/// Shows Merle and GPUI Kit's own texts in the language with the tag `chosen`, or, for `None` and a
/// language Merle doesn't have, in the system's. Says whether that is another than before.
pub(crate) fn speak(chosen: Option<&str>) -> bool {
    let language = chosen
        .and_then(|tag| LANGUAGES.iter().find(|language| language.tag == tag))
        .unwrap_or_else(systems);
    switch_to(language)
}

fn switch_to(language: &Language) -> bool {
    static LIBRARY: Once = Once::new();
    LIBRARY.call_once(|| gpui_kit::component::_rust_i18n_extend(&LibraryTexts, "component"));
    let another = held().tag != language.tag;
    if another {
        *HELD.write().unwrap_or_else(PoisonError::into_inner) = Held::new(language);
    }
    // Merle's own start in the system's language, GPUI Kit's in English.
    gpui_kit::component::set_locale(language.tag);
    another
}

/// The system's language, or English when Merle has no texts in it.
fn systems() -> &'static Language {
    first_of(sys_locale::get_locales(), LANGUAGES).unwrap_or(&ENGLISH)
}

/// The first of the `wanted` languages among `languages`, in whatever country it is spoken.
fn first_of(wanted: impl IntoIterator<Item = String>, languages: &[Language]) -> Option<&Language> {
    let spoken = |tag: &str| tag.split('-').next().map(str::to_ascii_lowercase);
    let real = |language: &&Language| matches!(language.texts, Texts::Catalogue(_));
    wanted.into_iter().find_map(|wanted| {
        // Linux writes them as "de_AT", and "C" for none.
        let wanted = wanted.replace('_', "-");
        let mut real = languages.iter().filter(real);
        real.clone()
            .find(|language| language.tag.eq_ignore_ascii_case(&wanted))
            .or_else(|| real.find(|language| spoken(language.tag) == spoken(&wanted)))
    })
}

/// Whether the language in use is one that nobody who speaks it has read yet.
pub(crate) fn in_beta() -> bool {
    let tag = held().tag;
    LANGUAGES
        .iter()
        .any(|language| language.tag == tag && language.beta)
}

/// Whether Merle shows its English texts, whose lengths the screens are designed for.
pub(crate) fn in_english() -> bool {
    held().tag == ENGLISH.tag
}

/// The key of the form of `key` for `count`. A language that lacks it gets the English one, by the English
/// rule.
pub(crate) fn form(key: &str, count: usize) -> String {
    let held = held();
    let english = if count == 1 { "one" } else { "other" };
    [held.form(count), "other"]
        .map(|form| format!("{key}.{form}"))
        .into_iter()
        .find(|key| held.texts.contains_key(key.as_str()))
        .unwrap_or_else(|| format!("{key}.{english}"))
}

/// Whole sentences one after another, with what the language writes between two.
pub(crate) fn paragraph(sentences: &[SharedString]) -> String {
    sentences.join(&*text!("sentence.gap"))
}

/// `items` as the language lists them: "a, b and c".
pub(crate) fn in_a_row(items: &[impl AsRef<str>]) -> String {
    let Some((last, rest)) = items.split_last() else {
        return String::new();
    };
    let last = last.as_ref();
    let rest = rest
        .iter()
        .map(|item| SharedString::from(item.as_ref().to_owned()));
    listed(rest).map_or_else(
        || last.to_owned(),
        |list| text!("list.last", list = list, item = last).into(),
    )
}

/// `items` one after another: "a, b, c".
pub(crate) fn listed(items: impl IntoIterator<Item = SharedString>) -> Option<SharedString> {
    let items: Vec<_> = items.into_iter().collect();
    (!items.is_empty()).then(|| items.join(&*text!("list.separator")).into())
}

/// One of the numbered texts under `key`, such as the name of a month.
pub(crate) fn numbered(key: &str, number: i8) -> SharedString {
    text(&format!("{key}.{number}"))
}

/// Those of `shown` that read as one of the English texts, with any words in its placeholders, but for the
/// languages' own names, which the menu of languages has in every language.
#[cfg(any(test, feature = "driver"))]
pub(crate) fn english_among(shown: impl IntoIterator<Item = String>) -> Vec<String> {
    let texts = read(ENGLISH_TEXTS);
    let mut shown: Vec<_> = shown
        .into_iter()
        .filter(|shown| LANGUAGES.iter().all(|language| language.name != shown))
        .filter(|shown| texts.values().any(|text| reads_as(shown, text)))
        .collect();
    shown.sort();
    shown.dedup();
    shown
}

/// Whether `shown` is `text` with something in the place of each placeholder. A text of little but
/// placeholders fits any words, so none reads as it.
#[cfg(any(test, feature = "driver"))]
fn reads_as(shown: &str, text: &str) -> bool {
    let mut parts = text.split("%{");
    let start = parts.next().unwrap_or_default();
    let parts: Vec<_> = parts
        .filter_map(|part| part.split_once('}').map(|(_, after)| after))
        .collect();
    let Some((end, between)) = parts.split_last() else {
        return shown == text;
    };
    let letters = |part: &str| part.chars().filter(|letter| letter.is_alphabetic()).count();
    if letters(start) + parts.iter().copied().map(letters).sum::<usize>() < 4 {
        return false;
    }
    let Some(mut rest) = shown.strip_prefix(start).and_then(|rest| rest.strip_suffix(end)) else {
        return false;
    };
    between.iter().all(|part| match rest.split_once(part) {
        Some((_, after)) => {
            rest = after;
            true
        }
        None => false,
    })
}

/// `text` about a third longer, in accented letters and brackets, with its placeholders as they are. What
/// has no letters, as the comma of a number, stays.
#[cfg(any(test, feature = "driver"))]
fn lengthened(text: &str) -> String {
    if !text.contains(char::is_alphabetic) {
        return text.to_owned();
    }
    let mut long = String::from("[");
    let mut rest = text;
    while let Some(start) = rest.find("%{") {
        let end = rest[start..].find('}').map_or(rest.len(), |end| start + end + 1);
        accent(&rest[..start], &mut long);
        long.push_str(&rest[start..end]);
        rest = &rest[end..];
    }
    accent(rest, &mut long);
    long.push(']');
    long
}

#[cfg(any(test, feature = "driver"))]
fn accent(text: &str, long: &mut String) {
    const PLAIN: &str = "AEIOUYCDGKLNRSTZaeiouycdgklnrstz";
    const ACCENTED: &str = "ÅÉÎÖÛÝÇÐĜĶĻÑŔŠŢŽåéîöûýçðĝķļñŕšţž";
    for letter in text.chars() {
        let accented = PLAIN.chars().position(|plain| plain == letter);
        let shown = accented.and_then(|at| ACCENTED.chars().nth(at)).unwrap_or(letter);
        long.push(shown);
        if "aeiou".contains(letter) {
            long.push(shown);
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use super::*;

    /// A few texts in Russian, whose counts have three forms, and none of the rest.
    const RUSSIAN: Language = Language {
        tag: "ru",
        name: "Русский",
        beta: false,
        texts: Texts::Catalogue(include_str!("../tests/locales/ru.json")),
    };

    pub(crate) fn in_russian() {
        switch_to(&RUSSIAN);
    }

    pub(crate) fn in_the_test_language() {
        switch_to(&TEST_LANGUAGE);
    }

    /// Labelled values, with the labels as a test writes them.
    pub(crate) fn as_written<T>(
        labelled: impl IntoIterator<Item = (SharedString, T)>,
    ) -> Vec<(&'static str, T)> {
        labelled
            .into_iter()
            .map(|(label, value)| (&*label.to_string().leak(), value))
            .collect()
    }

    fn catalogue(language: &Language) -> BTreeMap<&'static str, &'static str> {
        let Texts::Catalogue(catalogue) = language.texts else {
            return BTreeMap::new();
        };
        serde_json::from_str(catalogue).expect("a flat object of texts without escapes")
    }

    /// The key without its plural form.
    fn stem(key: &str) -> &str {
        ["zero", "one", "two", "few", "many", "other"]
            .iter()
            .find_map(|form| key.strip_suffix(form)?.strip_suffix('.'))
            .unwrap_or(key)
    }

    /// Whether what shows in the test language has a text inside another, or words outside every text.
    pub(crate) fn is_put_together(shown: &str) -> bool {
        let mut texts = 0;
        shown.chars().any(|letter| {
            match letter {
                '[' => texts += 1,
                ']' => texts -= 1,
                _ => {}
            }
            texts > 1 || texts == 0 && letter.is_alphabetic()
        })
    }

    fn placeholders(text: &str) -> BTreeSet<&str> {
        text.split("%{")
            .skip(1)
            .filter_map(|rest| rest.split('}').next())
            .collect()
    }

    #[test]
    fn each_catalogue_holds_only_english_keys_and_keeps_their_placeholders() {
        let english = catalogue(&ENGLISH);
        // In key order, so of a count's forms the last, `.other`, stays.
        let wanted: BTreeMap<&str, BTreeSet<&str>> = english
            .iter()
            .map(|(key, text)| (stem(key), placeholders(text)))
            .collect();
        assert!(english.len() > 100, "{} English texts", english.len());
        for language in LANGUAGES.iter().chain([&RUSSIAN]) {
            let held = Held::new(language);
            let ones: Vec<_> = (0..=100).filter(|&count| held.form(count) == "one").collect();
            for (key, text) in catalogue(language) {
                assert!(!text.is_empty(), "{} has nothing for {key}", language.tag);
                let mut wanted = wanted.get(stem(key)).cloned();
                let holds = placeholders(text);
                // "Every day" can stand for a count of 1. In French the form is also that of 0, so there only
                // where English has no digits either; Russian has it for 21.
                let says_one = english.get(key).is_some_and(|text| !text.contains("%{count}"));
                let one_is_1 = ones == [1] || ones == [0, 1] && says_one;
                if one_is_1 && key.ends_with(".one") && !holds.contains("count") {
                    wanted = wanted.map(|names| names.into_iter().filter(|&name| name != "count").collect());
                }
                assert_eq!(wanted, Some(holds), "{key} in {}", language.tag);
            }
        }
    }

    #[test]
    fn each_language_has_every_text_in_every_form_of_a_count() {
        let english = catalogue(&ENGLISH);
        for language in LANGUAGES
            .iter()
            .filter(|language| language.tag != TEST_LANGUAGE.tag)
        {
            let locale: Locale = language.tag.parse().unwrap();
            let rules = PluralRules::try_new((&locale).into(), PluralRulesOptions::default()).unwrap();
            let forms: Vec<_> = rules.categories().map(name_of).collect();
            let wanted: BTreeSet<_> = english
                .keys()
                .flat_map(|key| match stem(key) {
                    counted if counted != *key => {
                        forms.iter().map(|form| format!("{counted}.{form}")).collect()
                    }
                    _ => vec![(*key).to_owned()],
                })
                .collect();
            let has: BTreeSet<_> = catalogue(language).into_keys().map(str::to_owned).collect();
            let differ: Vec<_> = wanted.symmetric_difference(&has).collect();
            assert!(
                differ.is_empty(),
                "{} lacks, or has too much: {differ:?}",
                language.tag
            );
        }
    }

    #[test]
    fn a_key_for_another_address_never_reads_as_one_not_in_use() {
        for language in LANGUAGES
            .iter()
            .filter(|language| language.tag != TEST_LANGUAGE.tag)
        {
            let texts = catalogue(language);
            let words = |key| texts[key].split(' ').collect::<BTreeSet<_>>();
            let another_address = words("keys.state.for_other_address");
            for (key, says_so) in [
                ("keys.state.other_address", true),
                ("keys.state.not_in_use", false),
            ] {
                let shares_words = !another_address.is_disjoint(&words(key));
                assert_eq!(shares_words, says_so, "{key} in {}: {}", language.tag, texts[key]);
            }
        }
    }

    #[test]
    fn merle_speaks_six_languages_beside_english() {
        let shown = ["da", "de", "es", "fr", "pt-BR", "hi"].map(|tag| {
            speak(Some(tag));
            (text!("mailbox.inbox").to_string(), library_ok(), in_beta())
        });
        let wanted = [
            ("Indbakke", "OK"),
            ("Posteingang", "OK"),
            ("Bandeja de entrada", "Aceptar"),
            ("Boîte de réception", "OK"),
            ("Caixa de entrada", "OK"),
            ("इनबॉक्स", "ठीक है"),
        ];
        assert_eq!(
            shown,
            wanted.map(|(inbox, ok)| (inbox.to_owned(), ok.to_owned(), true))
        );
        speak(Some("en"));
        assert!(!in_beta());
    }

    #[test]
    fn the_librarys_english_texts_are_its_own() {
        let library = gpui_kit::component::_rust_i18n_backend();
        let ours: Vec<_> = catalogue(&ENGLISH)
            .into_iter()
            .filter_map(|(key, text)| Some((key.strip_prefix("component.")?, text)))
            .collect();
        assert!(!ours.is_empty());
        for (key, text) in ours {
            assert_eq!(library.translate("en", key).as_deref(), Some(text), "{key}");
        }
    }

    /// One of GPUI Kit's own, on the button of its dialogs.
    fn library_ok() -> String {
        gpui_kit::component::_rust_i18n_translate(&rust_i18n::locale(), "Dialog.ok").into_owned()
    }

    #[test]
    fn the_librarys_texts_change_with_ours() {
        let shown = || (text!("dialog.cancel").to_string(), library_ok());
        let english = shown();
        in_russian();
        let russian = shown();
        in_the_test_language();
        assert_eq!(
            [english, russian, shown()],
            [
                ("Cancel".to_owned(), "OK".to_owned()),
                ("Отмена".to_owned(), "ОК".to_owned()),
                ("[Çååñçééļ]".to_owned(), "[ÖĶ]".to_owned()),
            ]
        );
    }

    #[test]
    fn the_system_language_is_the_first_one_merle_has() {
        let languages = [ENGLISH, RUSSIAN, TEST_LANGUAGE];
        let first = |wanted: &[&str]| {
            let wanted = wanted.iter().map(|&tag| tag.to_owned());
            first_of(wanted, &languages).map(|language| language.tag)
        };
        assert_eq!(
            [
                first(&["de_AT", "ru_RU", "en_GB"]),
                first(&["RU"]),
                first(&["en-XA", "ru"]),
                first(&["C"]),
                first(&[]),
            ],
            [Some("ru"), Some("ru"), Some("en"), None, None]
        );
    }

    #[test]
    fn a_text_missing_in_the_language_shows_in_english_never_as_a_key() {
        in_russian();
        assert_eq!(
            [
                text!("dialog.cancel"),
                text!("settings.back"),
                plural!("size.bytes", 5),
                plural!("size.bytes", 1),
            ],
            ["Отмена", "Back to mail", "5 bytes", "1 byte"]
        );
    }

    #[test]
    fn a_count_takes_the_form_its_language_has_for_it() {
        let shown = |count: usize| plural!("messages", count).to_string();
        let english = [1, 2, 5_040].map(shown);
        in_russian();
        assert_eq!(
            (english, [1, 2, 5, 11, 21, 22, 25].map(shown)),
            (
                ["1 message", "2 messages", "5,040 messages"].map(str::to_owned),
                [
                    "1 письмо",
                    "2 письма",
                    "5 писем",
                    "11 писем",
                    "21 письмо",
                    "22 письма",
                    "25 писем"
                ]
                .map(str::to_owned)
            )
        );
    }

    #[test]
    fn the_test_language_is_longer_accented_and_keeps_placeholders() {
        let text = "Up to date, checked %{when}";
        let long = lengthened(text);
        assert_eq!(long, "[Ûp ţöö ðååţéé, çhééçķééð %{when}]");
        assert!(long.chars().count() * 4 >= text.len() * 5);
        assert_eq!(lengthened(","), ",");
    }

    #[test]
    fn a_text_in_another_or_words_beside_one_are_put_together() {
        let shown = ["[Åļļ 5]", "[Öñéé.] [Ţŵöö.]", "[Öñéé [ţŵöö]]", "Sent [ţŵöö]"];
        assert_eq!(shown.map(is_put_together), [false, false, true, true]);
    }

    #[test]
    fn perf_the_twenty_thousand_people_a_message_goes_to_are_listed_within_100_ms() {
        let people: Vec<_> = (0..20_000).map(|at| format!("person{at}@example.org")).collect();
        let started = std::time::Instant::now();
        let list = listed(people.iter().map(Into::into));
        let took = started.elapsed();
        assert_eq!(list.as_deref(), Some(&*people.join(", ")));
        assert!(took.as_millis() < 100, "took {took:?}");
    }

    #[test]
    fn what_reads_as_one_of_our_texts_is_english() {
        let shown = [
            "Archive",
            "Archive of the choir",
            "Move to Receipts",
            "[Åŕçĥîṽé]",
            "Import 1,204 messages",
            "Ada Lovelace: hello",
        ];
        assert_eq!(
            english_among(shown.map(str::to_owned)),
            ["Archive", "Import 1,204 messages", "Move to Receipts"]
        );
    }

    #[test]
    fn only_the_language_in_use_is_held() {
        let english = catalogue(&ENGLISH);
        let held = || {
            let held = held();
            (held.tag, held.texts.len(), held.english.len())
        };
        speak(Some("en"));
        assert_eq!(held(), ("en", english.len(), 0));
        in_russian();
        let own = catalogue(&RUSSIAN);
        let lacks = english.keys().filter(|key| !own.contains_key(*key)).count();
        assert_eq!(held(), ("ru", own.len(), lacks));
        speak(Some("tlh"));
        assert_eq!(held(), ("en", english.len(), 0));
    }

    /// Merle's texts start in the system's language, so asking for it changes none of them.
    #[test]
    fn the_librarys_texts_are_in_the_systems_language_when_none_is_chosen() {
        gpui_kit::component::set_locale("de");
        assert!(!speak(None));
        assert_eq!(&*gpui_kit::component::locale(), held().tag);
    }
}
