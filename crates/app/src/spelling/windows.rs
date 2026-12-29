//! The system's own spell checker, which keeps the user's own words. Its objects are made and used in the
//! multithreaded apartment, which every thread of ours without another one is in.

use std::ops::Range;
use std::sync::Once;

use ::windows::Win32::Globalization::{
    CORRECTIVE_ACTION_DELETE, GetUserDefaultLocaleName, GetUserPreferredUILanguages, ISpellChecker,
    ISpellCheckerFactory, MUI_LANGUAGE_NAME, SpellCheckerFactory,
};
use ::windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoCreateInstance, CoIncrementMTAUsage, CoTaskMemFree, IEnumString,
};
use ::windows::core::{AgileReference, HSTRING, PWSTR, Result};

use super::SUGGESTIONS;
use super::words::from_utf16;

pub(super) const KEEPS_WORDS: bool = true;

/// `LOCALE_NAME_MAX_LENGTH`.
const LOCALE_NAME: usize = 85;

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
    preferred_language().or_else(region_language)
}

/// The first of the languages the user wants programs to be in.
fn preferred_language() -> Option<String> {
    let (mut count, mut length) = (0, 0);
    let ask = |names: Option<PWSTR>, count: &mut u32, length: &mut u32| {
        #[allow(unsafe_code)]
        // SAFETY: the numbers are written during the call only, and `names` has room for `length` units,
        // or is null to be told how many there are.
        unsafe {
            GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, count, names, length)
        }
    };
    ask(None, &mut count, &mut length).ok()?;
    let mut names = vec![0; usize::try_from(length).ok()?];
    ask(Some(PWSTR(names.as_mut_ptr())), &mut count, &mut length).ok()?;
    let first = String::from_utf16(names.split(|&unit| unit == 0).next()?).ok();
    first.filter(|name| !name.is_empty())
}

/// The language of the region whose formats the user chose.
fn region_language() -> Option<String> {
    let mut name = [0; LOCALE_NAME];
    #[allow(unsafe_code)]
    // SAFETY: the buffer goes with its length, and gets a name that ends in a null.
    let length = unsafe { GetUserDefaultLocaleName(&mut name) };
    let length = usize::try_from(length).ok()?.checked_sub(1)?;
    String::from_utf16(&name[..length]).ok()
}

pub(super) fn how_to_install(_: &str) -> String {
    "Add the language in Windows Settings, under Time & language".to_owned()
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
}
