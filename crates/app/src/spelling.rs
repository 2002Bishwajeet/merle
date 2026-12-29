//! Checks the spelling of a message while it is written (#827), with the system's checker or its
//! dictionaries. It takes texts and gives back where their misspelt words are, so it doesn't depend on the
//! fields they are written in. Nothing leaves the computer.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;
mod words;

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use engine::SpellCheck;
use gpui_kit::{AppContext as _, Context, Entity, SharedString, Task};
use unicode_script::Script;

#[cfg(target_os = "linux")]
use linux as system;
#[cfg(target_os = "macos")]
use macos as system;
#[cfg(windows)]
use windows as system;

use crate::mail::Mail;
use crate::memory;
use system::Dictionary;
use words::{lines, script_of, words};

#[cfg(all(test, target_os = "linux"))]
pub(crate) use linux::tests::DICTIONARIES;

/// How many corrections a word is offered at most.
const SUGGESTIONS: usize = 5;
/// A change is checked this long after it, together with those that follow it meanwhile.
pub(crate) const PAUSE: Duration = Duration::from_millis(150);

/// Whether each word of the texts is misspelt.
type Verdicts = HashMap<Box<str>, bool>;

/// The languages the system can check, by its codes for them, and the one it is set to. That is `None`
/// where the system chooses one for each text.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Languages {
    installed: Vec<String>,
    system: Option<String>,
}

impl Languages {
    /// Reads them from the system: call it off the UI thread.
    pub(crate) async fn load() -> Self {
        let mut installed = system::languages().await;
        installed.sort_by_cached_key(|language| name(language));
        Self {
            installed,
            system: system::system_language(),
        }
    }

    /// The language to check in for `choice`, with `None` the one the system chooses; `None` when spelling
    /// isn't checked or its dictionary is missing.
    fn checked_in(&self, choice: &SpellCheck) -> Option<Option<&str>> {
        match (choice, &self.system) {
            (SpellCheck::Off, _) => None,
            (SpellCheck::System, None) => Some(None),
            (SpellCheck::System, Some(language)) => self.nearest(language).map(Some),
            (SpellCheck::Language(language), _) => {
                let installed = self.installed.iter().find(|installed| *installed == language);
                installed.map(|language| Some(language.as_str()))
            }
        }
    }

    /// The installed language `wanted`, else the same one of another region, first where it is at home.
    fn nearest(&self, wanted: &str) -> Option<&str> {
        let same = |a: &str, b: &str| a.replace('-', "_").eq_ignore_ascii_case(&b.replace('-', "_"));
        let language = primary(wanted);
        let home = match language {
            "en" => "en_US".to_owned(),
            _ => format!("{language}_{language}"),
        };
        [wanted, &home, language]
            .into_iter()
            .find_map(|wanted| self.installed.iter().find(|installed| same(installed, wanted)))
            .or_else(|| {
                self.installed
                    .iter()
                    .find(|installed| primary(installed) == language)
            })
            .map(String::as_str)
    }

    /// What spelling can be checked in, each with its name.
    pub(crate) fn choices(&self) -> Vec<(SpellCheck, SharedString)> {
        let installed = self.installed.iter().cloned().map(SpellCheck::Language);
        [SpellCheck::System]
            .into_iter()
            .chain(installed)
            .chain([SpellCheck::Off])
            .map(|choice| {
                let name = self.name_of(&choice);
                (choice, name)
            })
            .collect()
    }

    pub(crate) fn name_of(&self, choice: &SpellCheck) -> SharedString {
        let named = self.short_name_of(choice);
        match (choice, &self.system) {
            (SpellCheck::System, Some(_)) => format!("System \u{b7} {named}").into(),
            _ => named,
        }
    }

    /// The language of `choice`, without saying that it is the system's.
    pub(crate) fn short_name_of(&self, choice: &SpellCheck) -> SharedString {
        match (choice, &self.system) {
            (SpellCheck::Off, _) => "Off".into(),
            (SpellCheck::Language(language), _) => name(language).into(),
            (SpellCheck::System, None) => "System".into(),
            (SpellCheck::System, Some(language)) => name(self.nearest(language).unwrap_or(language)).into(),
        }
    }

    /// Which dictionary `choice` lacks and how to get it, if it does; nothing before they are loaded.
    pub(crate) fn missing(&self, choice: &SpellCheck) -> Option<String> {
        if *self == Self::default() {
            return None;
        }
        let (wanted, lacking) = match choice {
            SpellCheck::Off => return None,
            SpellCheck::System => {
                let language = self.system.as_deref()?;
                (language, primary(language))
            }
            SpellCheck::Language(language) => (language.as_str(), language.as_str()),
        };
        if self.checked_in(choice).is_some() {
            return None;
        }
        Some(format!(
            "Spelling isn't checked: this computer has no {} dictionary. {}, or choose another language.",
            name(lacking),
            system::how_to_install(wanted)
        ))
    }
}

/// The language in `code`, without its region.
fn primary(code: &str) -> &str {
    code.split(['_', '-']).next().unwrap_or(code)
}

/// What people call the language with `code`, and its region.
fn name(code: &str) -> String {
    let mut parts = code.split(['_', '-']);
    let language = parts.next().unwrap_or(code);
    let known = NAMES.iter().find(|(known, _)| *known == language);
    let language = known.map_or(language, |(_, name)| *name);
    let region = parts.collect::<Vec<_>>().join(" ");
    if region.is_empty() {
        language.to_owned()
    } else {
        format!("{language} ({region})")
    }
}

const NAMES: &[(&str, &str)] = &[
    ("af", "Afrikaans"),
    ("an", "Aragonese"),
    ("ar", "Arabic"),
    ("as", "Assamese"),
    ("be", "Belarusian"),
    ("bg", "Bulgarian"),
    ("bn", "Bengali"),
    ("br", "Breton"),
    ("bs", "Bosnian"),
    ("ca", "Catalan"),
    ("cs", "Czech"),
    ("cy", "Welsh"),
    ("da", "Danish"),
    ("de", "German"),
    ("el", "Greek"),
    ("en", "English"),
    ("eo", "Esperanto"),
    ("es", "Spanish"),
    ("et", "Estonian"),
    ("eu", "Basque"),
    ("fa", "Persian"),
    ("fi", "Finnish"),
    ("fo", "Faroese"),
    ("fr", "French"),
    ("ga", "Irish"),
    ("gd", "Scottish Gaelic"),
    ("gl", "Galician"),
    ("gu", "Gujarati"),
    ("he", "Hebrew"),
    ("hi", "Hindi"),
    ("hr", "Croatian"),
    ("hu", "Hungarian"),
    ("hy", "Armenian"),
    ("id", "Indonesian"),
    ("is", "Icelandic"),
    ("it", "Italian"),
    ("ka", "Georgian"),
    ("kk", "Kazakh"),
    ("kn", "Kannada"),
    ("ko", "Korean"),
    ("lb", "Luxembourgish"),
    ("lt", "Lithuanian"),
    ("lv", "Latvian"),
    ("mk", "Macedonian"),
    ("ml", "Malayalam"),
    ("mr", "Marathi"),
    ("ms", "Malay"),
    ("nb", "Norwegian Bokmål"),
    ("ne", "Nepali"),
    ("nl", "Dutch"),
    ("nn", "Norwegian Nynorsk"),
    ("no", "Norwegian"),
    ("pa", "Punjabi"),
    ("pl", "Polish"),
    ("pt", "Portuguese"),
    ("ro", "Romanian"),
    ("ru", "Russian"),
    ("si", "Sinhala"),
    ("sk", "Slovak"),
    ("sl", "Slovenian"),
    ("sq", "Albanian"),
    ("sr", "Serbian"),
    ("sv", "Swedish"),
    ("sw", "Swahili"),
    ("ta", "Tamil"),
    ("te", "Telugu"),
    ("th", "Thai"),
    ("tr", "Turkish"),
    ("uk", "Ukrainian"),
    ("ur", "Urdu"),
    ("vi", "Vietnamese"),
];

/// A dictionary, and the script it has words in unless the system chooses the language.
type Open = (Dictionary, Option<Script>);

/// The spelling of one message. The dictionary is held from when it is made until it goes.
pub(crate) struct Spelling {
    mail: Entity<Mail>,
    languages: Languages,
    /// What Settings says, and what the user chose for this message instead.
    setting: SpellCheck,
    chosen: Option<SpellCheck>,
    open: Option<Open>,
    /// How many times a dictionary was opened: verdicts of one before the last say nothing.
    loads: u32,
    _loading: Task<()>,
    /// The message's subject and text as they were last given to be checked.
    texts: [SharedString; 2],
    /// They changed since the last check started.
    changed: bool,
    checking: bool,
    verdicts: Arc<Verdicts>,
    /// Right whatever the dictionary says: the words the user added, and those to ignore here.
    right: HashSet<String>,
}

impl Spelling {
    pub(crate) fn new(mail: Entity<Mail>, cx: &mut Context<Self>) -> Self {
        let own = mail.read(cx).store().own_words().unwrap_or_else(|error| {
            log::warn!("can't read the words added to the dictionary: {error}");
            Vec::new()
        });
        cx.observe(&mail, |this, mail, cx| {
            let setting = &mail.read(cx).settings().spell_check;
            if *setting != this.setting {
                this.setting = setting.clone();
                if this.chosen.is_none() {
                    this.load(cx);
                }
            }
        })
        .detach();
        cx.on_release(|this, cx| {
            if this.open.take().is_some() {
                cx.background_spawn(async { memory::give_back() }).detach();
            }
        })
        .detach();
        let mut spelling = Self {
            setting: mail.read(cx).settings().spell_check.clone(),
            mail,
            languages: Languages::default(),
            chosen: None,
            open: None,
            loads: 0,
            _loading: Task::ready(()),
            texts: Default::default(),
            changed: false,
            checking: false,
            verdicts: Arc::default(),
            right: own.into_iter().collect(),
        };
        spelling.load(cx);
        spelling
    }

    #[cfg(all(test, target_os = "linux"))]
    pub(crate) fn is_open(&self) -> bool {
        self.open.is_some()
    }

    /// What this message is checked in.
    pub(crate) fn choice(&self) -> &SpellCheck {
        self.chosen.as_ref().unwrap_or(&self.setting)
    }

    /// Checks this message as `choice` says, whatever Settings does.
    pub(crate) fn choose(&mut self, choice: SpellCheck, cx: &mut Context<Self>) {
        self.chosen = Some(choice);
        self.load(cx);
    }

    pub(crate) fn languages(&self) -> &Languages {
        &self.languages
    }

    /// Opens the dictionary for the language chosen in place of the one there is.
    fn load(&mut self, cx: &mut Context<Self>) {
        self.open = None;
        self.loads += 1;
        self.verdicts = Arc::default();
        let choice = self.choice().clone();
        self._loading = cx.spawn(async move |this, cx| {
            let loading = cx.background_spawn(async move {
                let languages = Languages::load().await;
                let open = match languages.checked_in(&choice) {
                    Some(language) => Dictionary::open(language)
                        .await
                        .map(|dictionary| (dictionary, language.map(script_of))),
                    None => None,
                };
                (languages, open)
            });
            let loaded = loading.await;
            this.update(cx, |this, cx| {
                (this.languages, this.open) = loaded;
                let texts = std::mem::take(&mut this.texts);
                this.check(texts, cx);
                cx.notify();
            })
            .ok();
        });
        cx.notify();
    }

    /// Checks `texts`, off the UI thread and soon rather than now.
    pub(crate) fn check(&mut self, texts: [SharedString; 2], cx: &mut Context<Self>) {
        self.texts = texts;
        self.changed = true;
        if self.checking || self.open.is_none() {
            return;
        }
        self.checking = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(PAUSE).await;
                let Ok(Some(check)) = this.update(cx, Self::start_check) else {
                    break;
                };
                let (load, verdicts) = check.await;
                let shown = this.update(cx, |this, cx| {
                    if this.loads == load && *this.verdicts != verdicts {
                        this.verdicts = Arc::new(verdicts);
                        cx.notify();
                    }
                });
                if shown.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn start_check(&mut self, cx: &mut Context<Self>) -> Option<Task<(u32, Verdicts)>> {
        let open = self.open.clone().filter(|_| std::mem::take(&mut self.changed));
        let Some((dictionary, script)) = open else {
            self.checking = false;
            return None;
        };
        let (load, texts, before) = (self.loads, self.texts.clone(), self.verdicts.clone());
        Some(cx.background_spawn(async move {
            let (mut verdicts, unjudged) = judged(&texts, &before, script);
            for line in unjudged {
                let misspelt = dictionary.misspelt(line).await;
                for word in words(line, script) {
                    let wrong = misspelt
                        .iter()
                        .any(|wrong| wrong.start < word.range.end && word.range.start < wrong.end);
                    verdicts.insert(word.text.into(), wrong);
                }
            }
            (load, verdicts)
        }))
    }

    /// Where the words of `text` known to be misspelt are, in bytes. A word not checked yet isn't among
    /// them.
    pub(crate) fn misspelt(&self, text: &str) -> Vec<Range<usize>> {
        let Some((_, script)) = self.open else {
            return Vec::new();
        };
        lines(text)
            .flat_map(|(start, line)| {
                words(line, script)
                    .filter(|word| self.verdicts.get(word.text) == Some(&true) && !self.is_right(word.text))
                    .map(move |word| start + word.range.start..start + word.range.end)
            })
            .collect()
    }

    /// The misspelt word of `text` at the byte `offset`.
    pub(crate) fn misspelt_at(&self, text: &str, offset: usize) -> Option<Range<usize>> {
        let mut misspelt = self.misspelt(text).into_iter();
        misspelt.find(|range| range.start <= offset && offset <= range.end)
    }

    fn is_right(&self, word: &str) -> bool {
        self.right.contains(word) || self.right.contains(&word.to_lowercase())
    }

    /// What `word` may have been meant to be, best first.
    pub(crate) fn suggestions(&self, word: SharedString, cx: &Context<Self>) -> Task<Vec<String>> {
        let Some((dictionary, _)) = self.open.clone() else {
            return Task::ready(Vec::new());
        };
        cx.background_spawn(async move { dictionary.suggestions(&word).await })
    }

    /// Takes `word` for right in this message.
    pub(crate) fn ignore(&mut self, word: &str, cx: &mut Context<Self>) {
        self.right.insert(word.to_owned());
        cx.notify();
    }

    /// Takes `word` for right in every message.
    pub(crate) fn learn(&mut self, word: SharedString, cx: &mut Context<Self>) {
        self.ignore(&word, cx);
        if system::KEEPS_WORDS {
            if let Some((dictionary, _)) = self.open.clone() {
                cx.background_spawn(async move { dictionary.learn(&word).await })
                    .detach();
            }
            return;
        }
        self.mail.update(cx, |mail, cx| mail.add_own_word(&word, cx));
    }
}

/// What `before` says of the words of `texts`, and the lines that hold a word it says nothing of.
fn judged<'a>(
    texts: &'a [SharedString],
    before: &Verdicts,
    script: Option<Script>,
) -> (Verdicts, Vec<&'a str>) {
    let mut verdicts = Verdicts::default();
    let mut unjudged = Vec::new();
    for (_, line) in texts.iter().flat_map(|text| lines(text)) {
        let mut new = false;
        for word in words(line, script) {
            match before.get(word.text) {
                Some(&wrong) => {
                    verdicts.insert(word.text.into(), wrong);
                }
                None => new = true,
            }
        }
        if new {
            unjudged.push(line);
        }
    }
    (verdicts, unjudged)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn languages(installed: &[&str], system: &str) -> Languages {
        Languages {
            installed: installed.iter().map(|&code| code.to_owned()).collect(),
            system: Some(system.to_owned()),
        }
    }

    #[test]
    fn the_dictionary_nearest_the_systems_language_is_taken() {
        let installed = ["de_AT", "de_DE", "en_AU", "en_GB", "en_US", "eo", "pt_BR"];
        for (system, taken) in [
            ("en_GB", Some("en_GB")),
            ("en-GB", Some("en_GB")),
            ("en_IN", Some("en_US")),
            ("de_CH", Some("de_DE")),
            ("eo_XX", Some("eo")),
            ("pt_PT", Some("pt_BR")),
            ("fr_FR", None),
        ] {
            let checked = languages(&installed, system);
            assert_eq!(
                checked.checked_in(&SpellCheck::System),
                taken.map(Some),
                "{system}"
            );
        }
    }

    #[test]
    fn a_missing_dictionary_is_named_and_one_that_is_there_or_not_wanted_is_not() {
        let checked = languages(&["en_GB"], "fr_CA");
        let missing = checked.missing(&SpellCheck::System).unwrap();
        assert!(missing.contains("no French dictionary"), "{missing}");
        let gone = checked.missing(&SpellCheck::Language("pt_BR".into())).unwrap();
        assert!(gone.contains("no Portuguese (BR) dictionary"), "{gone}");
        for choice in [SpellCheck::Off, SpellCheck::Language("en_GB".into())] {
            assert_eq!(checked.missing(&choice), None);
        }
        let unloaded = Languages::default();
        assert_eq!(unloaded.missing(&SpellCheck::Language("pt_BR".into())), None);
    }

    #[test]
    fn languages_have_their_names() {
        let named = languages(&["en_US", "xx_YY"], "en_IN").choices();
        let named: Vec<_> = named.iter().map(|(_, name)| name.as_ref()).collect();
        assert_eq!(
            named,
            ["System \u{b7} English (US)", "English (US)", "xx (YY)", "Off"]
        );
    }

    #[test]
    fn only_lines_with_a_new_word_are_checked() {
        let script = Some(Script::Latin);
        let before = Verdicts::from([
            ("one".into(), false),
            ("tow".into(), true),
            ("gone".into(), false),
        ]);
        let texts = ["one".into(), "tow one\none three\n> four\none".into()];
        let (verdicts, unjudged) = judged(&texts, &before, script);
        assert_eq!(unjudged, ["one three"]);
        assert_eq!(
            verdicts,
            Verdicts::from([("one".into(), false), ("tow".into(), true)])
        );
    }
}
