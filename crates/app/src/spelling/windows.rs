//! The system's own spell checker, which keeps the user's own words. Its objects are made and used in the
//! multithreaded apartment, which every thread of ours without another one is in.

use std::ops::Range;
use std::sync::Once;

use ::windows::Win32::Globalization::{
    CORRECTIVE_ACTION_DELETE, ISpellChecker, ISpellCheckerFactory, SpellCheckerFactory,
};
use ::windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoCreateInstance, CoIncrementMTAUsage, CoTaskMemFree, IEnumString,
};
use ::windows::core::{AgileReference, HSTRING, PWSTR, Result};
#[cfg(debug_assertions)]
use ::windows::{Win32::Globalization::ISpellChecker2, core::Interface as _};

use gpui_kit::SharedString;

use super::SUGGESTIONS;
use super::words::from_utf16;

pub(super) const KEEPS_WORDS: bool = true;

static APARTMENT: Once = Once::new();

#[allow(unsafe_code)]
fn factory() -> Result<ISpellCheckerFactory> {
    APARTMENT.call_once(|| {
        // SAFETY: it takes nothing and may be called on any thread; the apartment is to last as long as Merle.
        if let Err(error) = unsafe { CoIncrementMTAUsage() } {
            log::warn!("can't use COM on background threads: {error}");
        }
    });
    // SAFETY: the class is an in-process server that implements the interface asked for.
    unsafe { CoCreateInstance(&SpellCheckerFactory, None, CLSCTX_INPROC_SERVER) }
}

/// The strings `list` goes through.
fn strings(list: &IEnumString) -> Vec<String> {
    std::iter::from_fn(|| {
        let mut next = [PWSTR::null()];
        #[allow(unsafe_code)]
        // SAFETY: the list writes at most the one string there is room for, which is ours to free once it
        // is copied.
        unsafe {
            let _ = list.Next(&mut next, None);
            let [string] = next;
            if string.is_null() {
                return None;
            }
            let copy = string.to_string();
            CoTaskMemFree(Some(string.as_ptr().cast_const().cast()));
            Some(copy.unwrap_or_default())
        }
    })
    .collect()
}

pub(super) async fn languages() -> Vec<String> {
    #[allow(unsafe_code)]
    // SAFETY: a call on a live object that takes nothing.
    let listed = factory().and_then(|factory| unsafe { factory.SupportedLanguages() });
    match listed {
        Ok(listed) => strings(&listed),
        Err(error) => {
            log::warn!("can't list the languages the system checks: {error}");
            Vec::new()
        }
    }
}

/// The language Windows shows itself in, which need not be the one of its region's formats.
pub(super) fn system_language() -> Option<String> {
    sys_locale::get_locale()
}

pub(super) fn missing(_: &str, name: &str) -> SharedString {
    text!("spelling.missing_windows", language = name)
}

#[derive(Clone)]
pub(super) struct Dictionary {
    checker: AgileReference<ISpellChecker>,
}

impl Dictionary {
    pub(super) async fn open(language: Option<&str>) -> Option<Self> {
        let language = HSTRING::from(language?);
        #[allow(unsafe_code)]
        // SAFETY: a call on a live object with a string that outlives it.
        let checker = factory().and_then(|factory| unsafe { factory.CreateSpellChecker(&language) });
        match checker.and_then(|checker| AgileReference::new(&checker)) {
            Ok(checker) => Some(Self { checker }),
            Err(error) => {
                log::warn!("can't check spelling in {language}: {error}");
                None
            }
        }
    }

    /// Where the misspelt words of `line` are, in bytes.
    pub(super) async fn misspelt(&self, line: &str) -> Vec<Range<usize>> {
        self.check(line).unwrap_or_else(|error| {
            log::warn!("can't check spelling: {error}");
            Vec::new()
        })
    }

    #[allow(unsafe_code)]
    fn check(&self, line: &str) -> Result<Vec<Range<usize>>> {
        let mut misspelt = Vec::new();
        // SAFETY: calls on live objects; the string outlives the first, and the list writes one error, or
        // none at its end, to `next`.
        unsafe {
            let errors = self.checker.resolve()?.Check(&HSTRING::from(line))?;
            loop {
                let mut next = None;
                let _ = errors.Next(&mut next);
                let Some(error) = next else {
                    return Ok(misspelt);
                };
                // A word written twice is no misspelling.
                if error.CorrectiveAction()? != CORRECTIVE_ACTION_DELETE {
                    let units = |count: u32| usize::try_from(count).unwrap_or(usize::MAX);
                    misspelt.push(from_utf16(
                        line,
                        units(error.StartIndex()?),
                        units(error.Length()?),
                    ));
                }
            }
        }
    }

    /// Corrections for the word at `word` of `line`.
    pub(super) async fn suggestions(&self, line: &str, word: Range<usize>) -> Vec<String> {
        #[allow(unsafe_code)]
        // SAFETY: a call on a live object with a string that outlives it.
        let list = self
            .checker
            .resolve()
            .and_then(|checker| unsafe { checker.Suggest(&HSTRING::from(&line[word])) });
        let mut found = list.map_or_else(|_| Vec::new(), |list| strings(&list));
        found.truncate(SUGGESTIONS);
        found
    }

    /// Adds `word` to the user's own words, for every program.
    pub(super) async fn learn(&self, word: &str) {
        #[allow(unsafe_code)]
        // SAFETY: a call on a live object with a string that outlives it.
        let added = self
            .checker
            .resolve()
            .and_then(|checker| unsafe { checker.Add(&HSTRING::from(word)) });
        if let Err(error) = added {
            log::warn!("can't add a word to the system's dictionary: {error}");
        }
    }

    #[cfg(debug_assertions)]
    pub(super) async fn forget(&self, word: &str) {
        #[allow(unsafe_code)]
        // SAFETY: a call on a live object with a string that outlives it.
        let removed = self
            .checker
            .resolve()
            .and_then(|checker| checker.cast::<ISpellChecker2>())
            .and_then(|checker| unsafe { checker.Remove(&HSTRING::from(word)) });
        if let Err(error) = removed {
            log::warn!("can't remove a word from the system's dictionary: {error}");
        }
    }
}
