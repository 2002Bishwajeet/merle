//! Checks the spelling of a message while it is written (#827), with the system's checker or its
//! dictionaries. It takes texts and gives back where their misspelt words are, so it doesn't depend on the
//! fields they are written in. Nothing leaves the computer.

#[cfg(debug_assertions)]
mod check;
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
use gpui_kit::{AppContext as _, Context, Entity, FutureExt as _, SharedString, Task};
use unicode_script::Script;

#[cfg(target_os = "linux")]
use linux as system;
#[cfg(target_os = "macos")]
use macos as system;
#[cfg(windows)]
use windows as system;

use crate::mail::Mail;
use crate::{memory, texts};
use system::Dictionary;
use words::{changed_lines, line_of, lines, script_of, words, written};

#[cfg(debug_assertions)]
pub use check::check_system_spelling;
#[cfg(all(test, target_os = "linux"))]
pub(crate) use linux::tests::DICTIONARIES;

/// How many corrections a word is offered at most.
const SUGGESTIONS: usize = 5;
/// A change is checked this long after it, together with those that follow it meanwhile.
pub(crate) const PAUSE: Duration = Duration::from_millis(150);
/// How long the system may take to check a line. It does so in a process of its own on macOS, which can fail to
/// answer.
const ANSWER: Duration = Duration::from_secs(5);

/// Whether each word of the texts is misspelt. Where the system chooses a language for each line, a word can
/// be right in one and wrong in another, so each line's words are kept apart.
#[derive(Debug, Default, PartialEq, Eq)]
struct Verdicts {
    by_line: bool,
    words: HashMap<Box<str>, HashMap<Box<str>, bool>>,
}

impl Verdicts {
    /// For the words a dictionary in `script` checks: `None` when the system chooses the language.
    fn new(script: Option<Script>) -> Self {
        Self {
            by_line: script.is_none(),
            words: HashMap::new(),
        }
    }

    fn of(&self, line: &str, word: &str) -> Option<bool> {
        let line = if self.by_line { line } else { "" };
        self.words.get(line)?.get(word).copied()
    }

    fn insert(&mut self, line: &str, word: &str, wrong: bool) {
        let line = if self.by_line { line } else { "" };
        let words = self.words.entry(line.into()).or_default();
        words.insert(word.into(), wrong);
    }
}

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
        let language = primary(wanted);
        let home = match language {
            "en" => "en_US".to_owned(),
            _ => format!("{language}_{language}"),
        };
        [wanted, &home, language]
            .into_iter()
            .find_map(|wanted| self.installed.iter().find(|installed| is_same(installed, wanted)))
            .or_else(|| {
                self.installed
                    .iter()
                    .find(|installed| primary(installed) == language)
            })
            .map(String::as_str)
    }

    /// What Settings offers, each with its name: the system's language too when its dictionary is missing.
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

    /// What a message can be checked in now: nothing when no dictionary is installed.
    pub(crate) fn usable(&self) -> Vec<(SpellCheck, SharedString)> {
        let mut choices = self.choices();
        choices.retain(|(choice, _)| self.missing(choice).is_none());
        if choices.iter().all(|(choice, _)| *choice == SpellCheck::Off) {
            choices.clear();
        }
        choices
    }

    /// What a message set to `choice` is checked in: nothing when that dictionary is missing.
    pub(crate) fn in_effect(&self, choice: &SpellCheck) -> SpellCheck {
        if self.missing(choice).is_some() {
            SpellCheck::Off
        } else {
            choice.clone()
        }
    }

    pub(crate) fn name_of(&self, choice: &SpellCheck) -> SharedString {
        let named = self.short_name_of(choice);
        match (choice, &self.system) {
            (SpellCheck::System, Some(_)) => text!("spelling.system_in", language = named),
            _ => named,
        }
    }

    /// The language of `choice`, without saying that it is the system's.
    pub(crate) fn short_name_of(&self, choice: &SpellCheck) -> SharedString {
        match (choice, &self.system) {
            (SpellCheck::Off, _) => text!("spelling.off"),
            (SpellCheck::Language(language), _) => name(language),
            (SpellCheck::System, None) => text!("spelling.system"),
            (SpellCheck::System, Some(language)) => name(self.nearest(language).unwrap_or(language)),
        }
    }

    /// Which dictionary `choice` lacks and how to get it, if it does; nothing before they are loaded.
    pub(crate) fn missing(&self, choice: &SpellCheck) -> Option<SharedString> {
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
        Some(system::missing(wanted, &name(lacking)))
    }
}

/// Whether two codes are for the same language and region, however they are written.
fn is_same(a: &str, b: &str) -> bool {
    a.replace('-', "_").eq_ignore_ascii_case(&b.replace('-', "_"))
}

/// The language in `code`, without its region.
fn primary(code: &str) -> &str {
    code.split(['_', '-']).next().unwrap_or(code)
}

/// What people call the language with `code`, and its region.
fn name(code: &str) -> SharedString {
    let mut parts = code.split(['_', '-']);
    let language = parts.next().unwrap_or(code);
    let language =
        texts::known(&format!("spelling.language.{language}")).unwrap_or_else(|| language.to_owned().into());
    let region = parts.collect::<Vec<_>>().join(" ");
    if region.is_empty() {
        language
    } else {
        text!("spelling.region", language = language, region = region)
    }
}

/// A dictionary, and the script it has words in unless the system chooses the language.
type Open = (Dictionary, Option<Script>);

/// A text, and where its words known to be misspelt are, in bytes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Marked {
    text: SharedString,
    misspelt: Vec<Range<usize>>,
}

impl Marked {
    /// Puts `text` in place of the one there is, and looks for words `is_wrong` only in the lines that
    /// differ. It takes a line and a word of it; where it can't tell yet, a word keeps the mark it had there.
    fn update(
        &mut self,
        text: SharedString,
        script: Option<Script>,
        is_wrong: impl Fn(&str, &str) -> Option<bool>,
    ) {
        if text == self.text {
            return;
        }
        let (old, new) = changed_lines(written(&self.text), written(&text));
        let first = self.misspelt.partition_point(|word| word.start < old.start);
        let after = self.misspelt.partition_point(|word| word.start < old.end);
        let marked: HashSet<_> = self.misspelt[first..after]
            .iter()
            .map(|word| &self.text[word.clone()])
            .collect();
        for word in &mut self.misspelt[after..] {
            *word = word.start - old.end + new.end..word.end - old.end + new.end;
        }
        let found = lines(&text[new.clone()]).flat_map(|(line_start, line)| {
            let start = new.start + line_start;
            words(line, script)
                .filter(|word| is_wrong(line, word.text).unwrap_or_else(|| marked.contains(word.text)))
                .map(move |word| start + word.range.start..start + word.range.end)
        });
        self.misspelt.splice(first..after, found);
        self.text = text;
    }
}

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
    marked: [Marked; 2],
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
            marked: Default::default(),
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
        for marked in &mut self.marked {
            marked.misspelt.clear();
        }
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
                this.check_soon(cx);
                cx.notify();
            })
            .ok();
        });
        cx.notify();
    }

    /// Takes `texts` for the message's subject and text, and checks what is new in them.
    pub(crate) fn check(&mut self, texts: [SharedString; 2], cx: &mut Context<Self>) {
        let mut changed = false;
        for (marked, text) in self.marked.iter_mut().zip(texts) {
            changed |= marked.text != text;
            if let Some((_, script)) = self.open {
                let is_wrong = |line: &str, word: &str| is_wrong(line, word, &self.verdicts, &self.right);
                marked.update(text, script, is_wrong);
            } else {
                marked.text = text;
            }
        }
        if changed {
            self.check_soon(cx);
        }
    }

    /// Checks the texts off the UI thread, and soon rather than now.
    fn check_soon(&mut self, cx: &mut Context<Self>) {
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
                let checked = check.await;
                let shown = this.update(cx, |this, cx| this.show(checked, cx));
                if shown.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn start_check(&mut self, cx: &mut Context<Self>) -> Option<Task<Checked>> {
        let open = self.open.clone().filter(|_| std::mem::take(&mut self.changed));
        let Some((dictionary, script)) = open else {
            self.checking = false;
            return None;
        };
        let (load, texts, before) = (
            self.loads,
            self.marked.each_ref().map(|marked| marked.text.clone()),
            self.verdicts.clone(),
        );
        let timers = cx.background_executor().clone();
        Some(cx.background_spawn(async move {
            let (mut verdicts, unjudged) = judged(&texts, &before, script);
            for line in unjudged {
                let answer = dictionary.misspelt(line).with_timeout(ANSWER, &timers).await;
                let Ok(misspelt) = answer else {
                    log::warn!("the system's spell checker doesn't answer");
                    break;
                };
                for word in words(line, script) {
                    let wrong = misspelt
                        .iter()
                        .any(|wrong| wrong.start < word.range.end && word.range.start < wrong.end);
                    verdicts.insert(line, word.text, wrong);
                }
            }
            let marked = texts.map(|text| {
                let mut marked = Marked::default();
                marked.update(text, script, |line, word| verdicts.of(line, word));
                marked
            });
            Checked {
                load,
                verdicts,
                marked,
            }
        }))
    }

    /// Marks what a check found, in the texts as they are by now.
    fn show(&mut self, checked: Checked, cx: &mut Context<Self>) {
        let Some((_, script)) = self.open.as_ref().filter(|_| self.loads == checked.load) else {
            return;
        };
        self.verdicts = Arc::new(checked.verdicts);
        for (shown, mut marked) in self.marked.iter_mut().zip(checked.marked) {
            let text = &marked.text;
            marked
                .misspelt
                .retain(|word| !is_right(&text[word.clone()], &self.right));
            let is_wrong = |line: &str, word: &str| is_wrong(line, word, &self.verdicts, &self.right);
            marked.update(shown.text.clone(), *script, is_wrong);
            if *shown != marked {
                *shown = marked;
                cx.notify();
            }
        }
    }

    /// Where the words known to be misspelt are, in bytes, in the message's subject and in its text. A word
    /// not checked yet isn't among them.
    pub(crate) fn misspelt(&self) -> [&[Range<usize>]; 2] {
        self.marked.each_ref().map(|marked| marked.misspelt.as_slice())
    }

    /// The misspelt word at the byte `offset` of the message's text, or of its subject when `text` is 0.
    pub(crate) fn misspelt_at(&self, text: usize, offset: usize) -> Option<(Range<usize>, SharedString)> {
        let Marked { text, misspelt } = &self.marked[text];
        let range = misspelt
            .iter()
            .find(|range| range.start <= offset && offset <= range.end)?;
        Some((range.clone(), text[range.clone()].to_owned().into()))
    }

    /// What the word at `range` of the same may have been meant to be, best first.
    pub(crate) fn suggestions(
        &self,
        text: usize,
        range: Range<usize>,
        cx: &Context<Self>,
    ) -> Task<Vec<String>> {
        let Some((dictionary, _)) = self.open.clone() else {
            return Task::ready(Vec::new());
        };
        let text = self.marked[text].text.clone();
        cx.background_spawn(async move {
            let (line, word) = line_of(&text, &range);
            dictionary.suggestions(line, word).await
        })
    }

    /// Takes `word` for right in this message.
    pub(crate) fn ignore(&mut self, word: &str, cx: &mut Context<Self>) {
        self.right.insert(word.to_owned());
        for Marked { text, misspelt } in &mut self.marked {
            misspelt.retain(|word| !is_right(&text[word.clone()], &self.right));
        }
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

/// What a check found.
struct Checked {
    /// The dictionary it was made with, as [`Spelling::loads`] counts them.
    load: u32,
    verdicts: Verdicts,
    marked: [Marked; 2],
}

fn is_right(word: &str, right: &HashSet<String>) -> bool {
    right.contains(word) || right.contains(&word.to_lowercase())
}

fn is_wrong(line: &str, word: &str, verdicts: &Verdicts, right: &HashSet<String>) -> Option<bool> {
    Some(verdicts.of(line, word)? && !is_right(word, right))
}

/// What `before` says of the words of `texts`, and the lines that hold a word it says nothing of.
fn judged<'a>(
    texts: &'a [SharedString],
    before: &Verdicts,
    script: Option<Script>,
) -> (Verdicts, Vec<&'a str>) {
    let mut verdicts = Verdicts::new(script);
    let mut unjudged = Vec::new();
    for (_, line) in texts.iter().flat_map(|text| lines(text)) {
        let mut new = false;
        for word in words(line, script) {
            match before.of(line, word.text) {
                Some(wrong) => verdicts.insert(line, word.text, wrong),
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
    fn a_message_is_offered_only_the_dictionaries_that_are_installed() {
        let offered = |installed: &[&str], system: &str| {
            let languages = languages(installed, system);
            let usable = languages.usable().into_iter().map(|(choice, _)| choice);
            (
                usable.collect::<Vec<_>>(),
                languages.in_effect(&SpellCheck::System),
            )
        };
        let english = SpellCheck::Language("en_US".into());
        assert_eq!(
            offered(&["en_US"], "en_GB"),
            (
                vec![SpellCheck::System, english.clone(), SpellCheck::Off],
                SpellCheck::System
            )
        );
        assert_eq!(
            offered(&["en_US"], "fr_CA"),
            (vec![english, SpellCheck::Off], SpellCheck::Off)
        );
        assert_eq!(offered(&[], "fr_CA"), (Vec::new(), SpellCheck::Off));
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

    fn verdicts(script: Option<Script>, words: &[(&str, &str, bool)]) -> Verdicts {
        let mut verdicts = Verdicts::new(script);
        for (line, word, wrong) in words {
            verdicts.insert(line, word, *wrong);
        }
        verdicts
    }

    #[test]
    fn only_lines_with_a_new_word_are_checked() {
        let script = Some(Script::Latin);
        let before = verdicts(
            script,
            &[
                ("one", "one", false),
                ("tow", "tow", true),
                ("gone", "gone", false),
            ],
        );
        let texts = ["one".into(), "tow one\none three\n> four\none".into()];
        let (kept, unjudged) = judged(&texts, &before, script);
        assert_eq!(unjudged, ["one three"]);
        assert_eq!(
            kept,
            verdicts(script, &[("one", "one", false), ("tow", "tow", true)])
        );
    }

    #[test]
    fn a_word_is_judged_in_each_line_where_the_system_chooses_the_language() {
        let (english, german) = ("The gift", "Ein gift");
        let judged_words = [
            (english, "The", false),
            (english, "gift", false),
            (german, "Ein", false),
            (german, "gift", true),
        ];
        let before = verdicts(None, &judged_words);
        let mut marked = Marked::default();
        marked.update("Ein gift\nThe gift".into(), None, |line, word| {
            before.of(line, word)
        });
        assert_eq!(marked.misspelt, [Range { start: 4, end: 8 }]);

        let texts = [english.into(), "The gift\nEin gift\nThe gift box".into()];
        let (kept, unjudged) = judged(&texts, &before, None);
        assert_eq!(unjudged, ["The gift box"]);
        assert_eq!(kept, before);
    }

    #[test]
    fn a_word_keeps_its_mark_while_the_line_around_it_is_not_checked_again() {
        let mut marked = Marked {
            text: "Ein gift\nA gift".into(),
            misspelt: std::iter::once(4..8).collect(),
        };
        marked.update("Ein gift hier\nA gift".into(), None, |_, _| None);
        assert_eq!(marked.misspelt, [Range { start: 4, end: 8 }]);
        marked.update("Ein gift hier\nA gift box".into(), None, |_, _| None);
        assert_eq!(marked.misspelt, [Range { start: 4, end: 8 }]);
    }

    #[test]
    fn an_edit_is_marked_by_looking_only_at_the_lines_it_changed() {
        let script = Some(Script::Latin);
        let marked = |mut marked: Marked, text: &str| {
            let looked_at = std::cell::RefCell::new(Vec::new());
            marked.update(text.to_owned().into(), script, |_, word| {
                looked_at.borrow_mut().push(word.to_owned());
                Some(word.starts_with("wr"))
            });
            (marked, looked_at.into_inner().join(" "))
        };
        for (old, new, looked_at) in [
            ("one wrng\nto\nwrd é", "one wrng\ntwo\nwrd é", "two"),
            ("one\ntwo\nwrd", "one\ntwo\nwrd wrng", "wrd wrng"),
            ("wrd\nwrng\n", "wrd wrng\n", "wrd wrng"),
            ("wrd wrng\none", "wrd\nwrng\none", "wrd wrng"),
            ("wrd\nwrd\none", "wrd\none", "one"),
            ("wrd é\none", "wrd è\none", "wrd"),
            ("wrd\r\n> wrng", "wrd\r\nwrng", "wrng"),
            ("wrd\n--\nwrng", "wrd\n-- \nwrng", ""),
            ("wrd\n-- \nwrng\nwrd", "wrd\n--\nwrng\nwrd", "wrng wrd"),
            ("one\n-- \nwrd", "two\n-- \nwrng", "two"),
            ("wrd\nwrng", "", ""),
        ] {
            let (all, _) = marked(Marked::default(), new);
            let (edited, looked) = marked(marked(Marked::default(), old).0, new);
            assert_eq!((edited, looked.as_str()), (all, looked_at), "{old:?} to {new:?}");
        }
    }
}
