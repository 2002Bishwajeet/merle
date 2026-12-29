//! The system's own spell checker, which keeps the user's own words and may tell languages apart by itself.
//! It is asked on the main thread, as AppKit wants, and checks in a process of its own.

use std::ops::Range;
use std::ptr::NonNull;

use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::AnyThread as _;
use objc2::rc::Retained;
use objc2_app_kit::{NSSpellChecker, NSTextCheckingOrthographyKey};
use objc2_foundation::{
    NSArray, NSDictionary, NSInteger, NSOrthography, NSRange, NSString, NSTextCheckingResult,
    NSTextCheckingType,
};

use gpui_kit::SharedString;

use super::SUGGESTIONS;
use super::words::{from_utf16, to_utf16};

pub(super) const KEEPS_WORDS: bool = true;

/// What the system calls a language it can't tell.
const UNKNOWN: &str = "und";

/// Asks the spell checker something on the main thread.
async fn ask<T: Send + 'static>(question: impl FnOnce(&NSSpellChecker) -> T + Send + 'static) -> Option<T> {
    let (answers, answer) = async_channel::bounded(1);
    DispatchQueue::main().exec_async(move || {
        let _ = answers.try_send(question(&NSSpellChecker::sharedSpellChecker()));
    });
    answer.recv().await.ok()
}

fn strings(array: &NSArray<NSString>) -> Vec<String> {
    array.iter().map(|string| string.to_string()).collect()
}

pub(super) async fn languages() -> Vec<String> {
    ask(|checker| strings(&checker.availableLanguages()))
        .await
        .unwrap_or_default()
}

/// The checker follows the system's language itself, which can be a different one for each text.
pub(super) fn system_language() -> Option<String> {
    None
}

pub(super) fn missing(_: &str, name: &str) -> SharedString {
    text!("spelling.missing_macos", language = name)
}

#[derive(Clone)]
pub(super) struct Dictionary {
    language: Option<String>,
}

impl Dictionary {
    /// Checks in `language`, or with `None` in the system's.
    pub(super) async fn open(language: Option<&str>) -> Option<Self> {
        if let Some(language) = language
            && !languages().await.iter().any(|known| known == language)
        {
            return None;
        }
        Some(Self {
            language: language.map(str::to_owned),
        })
    }

    /// Where the misspelt words of `line` are, in bytes.
    pub(super) async fn misspelt(&self, line: &str) -> Vec<Range<usize>> {
        let (answers, answer) = async_channel::bounded(1);
        let (text, language) = (line.to_owned(), self.language.clone());
        DispatchQueue::main().exec_async(move || request(&text, language, answers));
        let found = answer.recv().await.unwrap_or_default();
        found
            .into_iter()
            .map(|range| from_utf16(line, range.location, range.length))
            .collect()
    }

    /// Corrections for the word at `word` of `line`, in the language the line is in when none is set.
    pub(super) async fn suggestions(&self, line: &str, word: Range<usize>) -> Vec<String> {
        let (start, length) = to_utf16(line, word);
        let (line, language) = (line.to_owned(), self.language.clone());
        let found = ask(move |checker| {
            let (line, word) = (NSString::from_str(&line), NSRange::new(start, length));
            let language = set_language(checker, language)
                .map(|language| NSString::from_str(&language))
                .or_else(|| identified_language(checker, &line, word));
            let guesses = checker.guessesForWordRange_inString_language_inSpellDocumentWithTag(
                word,
                &line,
                language.as_deref(),
                0,
            );
            guesses.map(|guesses| strings(&guesses))
        });
        let mut found = found.await.flatten().unwrap_or_default();
        found.truncate(SUGGESTIONS);
        found
    }

    /// Adds `word` to the user's own words, for every program.
    pub(super) async fn learn(&self, word: &str) {
        let word = word.to_owned();
        ask(move |checker| checker.learnWord(&NSString::from_str(&word))).await;
    }

    #[cfg(debug_assertions)]
    pub(super) async fn forget(&self, word: &str) {
        let word = word.to_owned();
        ask(move |checker| checker.unlearnWord(&NSString::from_str(&word))).await;
    }
}

/// `language`, else the one the user set the checker to, unless that is to tell each text's by itself.
fn set_language(checker: &NSSpellChecker, language: Option<String>) -> Option<String> {
    language.or_else(|| (!checker.automaticallyIdentifiesLanguages()).then(|| checker.language().to_string()))
}

/// The language the checker takes the word at `word` of `line` to be in, if it can tell.
fn identified_language(
    checker: &NSSpellChecker,
    line: &NSString,
    word: NSRange,
) -> Option<Retained<NSString>> {
    let mut orthography = None;
    #[allow(unsafe_code)]
    // SAFETY: the range is all of `line`, there are no options, and no count of words is asked for.
    unsafe {
        checker.checkString_range_types_options_inSpellDocumentWithTag_orthography_wordCount(
            line,
            NSRange::new(0, line.length()),
            NSTextCheckingType::Orthography.0,
            None,
            0,
            Some(&mut orthography),
            std::ptr::null_mut(),
        );
    }
    checker
        .languageForWordRange_inString_orthography(word, line, orthography.as_deref())
        .filter(|language| language.to_string() != UNKNOWN)
}

/// Has the system check `text` and send where its misspelt words are to `answers`.
fn request(text: &str, language: Option<String>, answers: async_channel::Sender<Vec<NSRange>>) {
    let checker = NSSpellChecker::sharedSpellChecker();
    let language = set_language(&checker, language);
    let mut kinds = NSTextCheckingType::Spelling;
    let options = if let Some(language) = language {
        let language = NSString::from_str(&language.replace('_', "-"));
        let orthography = NSOrthography::defaultOrthographyForLanguage(&language);
        #[allow(unsafe_code)]
        // SAFETY: a constant string AppKit sets before any program code runs.
        let key = unsafe { NSTextCheckingOrthographyKey };
        Some(NSDictionary::from_slices(&[key], &[orthography.as_ref()]))
    } else {
        kinds |= NSTextCheckingType::Orthography;
        None
    };
    let done = RcBlock::new(
        move |_: NSInteger,
              found: NonNull<NSArray<NSTextCheckingResult>>,
              _: NonNull<NSOrthography>,
              _: NSInteger| {
            #[allow(unsafe_code)]
            // SAFETY: the array the system hands to its completion handler lives until that returns.
            let found = unsafe { found.as_ref() };
            let misspelt = found
                .iter()
                .filter(|result| result.resultType() == NSTextCheckingType::Spelling)
                .map(|result| result.range())
                .collect();
            let _ = answers.try_send(misspelt);
        },
    );
    let text = NSString::from_str(text);
    #[allow(unsafe_code)]
    // SAFETY: the range is all of `text`, the option's value is of the type its key asks for, and the
    // handler only sends on a channel, from whichever thread it is called on.
    unsafe {
        checker.requestCheckingOfString_range_types_options_inSpellDocumentWithTag_completionHandler(
            &text,
            NSRange::new(0, text.length()),
            kinds.0,
            options.as_deref(),
            0,
            Some(&done),
        );
    }
}
