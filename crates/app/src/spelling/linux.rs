//! The Hunspell dictionaries installed on the system, checked with spellbook. The user's own words are
//! kept in Merle's store: Hunspell has no place for them that programs share.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

use gpui_kit::SharedString;

use super::words::{script_of, words};
use super::{SUGGESTIONS, is_same, primary};

/// The system keeps no words of the user's, so the store does.
pub(super) const KEEPS_WORDS: bool = false;

/// Where dictionaries are, the first with a language counting: `DICPATH`, as Hunspell has it, then
/// the data directories.
fn directories() -> Vec<PathBuf> {
    #[cfg(test)]
    return tests::DICTIONARIES.get().cloned().into_iter().collect();
    #[cfg(not(test))]
    {
        let paths = |name: &str| std::env::var_os(name).filter(|paths| !paths.is_empty());
        let shared = paths("XDG_DATA_DIRS").unwrap_or_else(|| "/usr/local/share:/usr/share".into());
        let shared: Vec<PathBuf> = dirs::data_dir()
            .into_iter()
            .chain(std::env::split_paths(&shared))
            .flat_map(|data| ["hunspell", "myspell", "myspell/dicts"].map(|name| data.join(name)))
            .collect();
        let own = paths("DICPATH").unwrap_or_default();
        std::env::split_paths(&own).chain(shared).collect()
    }
}

/// Every name a dictionary in `directories` has, and where it is.
fn installed(directories: &[PathBuf]) -> BTreeMap<String, PathBuf> {
    let mut found = BTreeMap::new();
    for directory in directories {
        let Ok(entries) = std::fs::read_dir(directory) else {
            continue;
        };
        for path in entries.filter_map(|entry| Some(entry.ok()?.path())) {
            if path.extension().is_some_and(|kind| kind == "dic")
                && path.with_extension("aff").is_file()
                && let Some(name) = path.file_stem().and_then(|name| name.to_str())
            {
                found.entry(name.to_owned()).or_insert(path);
            }
        }
    }
    found
}

/// The one name to list the dictionary called `name` under, as the same file has several on many systems:
/// its own, or that without the variant when the file has it too (`en_US` for `en_US-large`).
fn listed(name: &str, installed: &BTreeMap<String, PathBuf>) -> String {
    let file = |name: &str| installed.get(name)?.canonicalize().ok();
    let real = file(name);
    let own = real.as_deref().and_then(|real| real.file_stem()?.to_str());
    let plain = own.and_then(|own| {
        let (plain, _) = own.split_once('-')?;
        (script_of(plain) == script_of(own)).then_some(plain)
    });
    let better = plain.into_iter().chain(own).find(|better| file(better) == real);
    better.unwrap_or(name).to_owned()
}

/// What the system says of its distribution. Read along with the languages, off the UI thread.
static RELEASE: LazyLock<String> =
    LazyLock::new(|| std::fs::read_to_string("/etc/os-release").unwrap_or_default());

pub(super) async fn languages() -> Vec<String> {
    LazyLock::force(&RELEASE);
    let installed = installed(&directories());
    let listed: BTreeSet<String> = installed.keys().map(|name| listed(name, &installed)).collect();
    listed.into_iter().collect()
}

/// The language the system is set to, by the name its dictionary is listed under; English when it is set
/// to none.
pub(super) fn system_language() -> Option<String> {
    let set = if cfg!(test) {
        None
    } else {
        sys_locale::get_locale()
    };
    let language = set.filter(|language| !matches!(language.as_str(), "" | "C" | "POSIX"));
    let language = language.map_or_else(|| "en_US".to_owned(), |language| language.replace('-', "_"));
    known_as(&language, &installed(&directories())).or(Some(language))
}

/// The name the dictionary for `language` is listed under, whichever of its names that is.
fn known_as(language: &str, installed: &BTreeMap<String, PathBuf>) -> Option<String> {
    let name = installed.keys().find(|name| is_same(name, language))?;
    Some(listed(name, installed))
}

/// Says that the dictionary for `language`, called `name`, is missing, and its package as this distribution
/// names it.
pub(super) fn missing(language: &str, name: &str) -> SharedString {
    match package(language, &RELEASE) {
        Some(package) => text!("spelling.missing_package", language = name, package = package),
        None => text!("spelling.missing", language = name, code = language),
    }
}

/// The languages Debian has a `hunspell-<language>` package for, besides those `package` names itself.
const DEBIAN: [&str; 55] = [
    "af", "an", "ar", "be", "bg", "bn", "bo", "br", "bs", "ca", "cs", "da", "dz", "el", "eo", "es", "eu",
    "fr", "gd", "gl", "gu", "gug", "he", "hi", "hr", "hu", "id", "is", "it", "kk", "kmr", "ko", "lo", "lt",
    "lv", "ml", "mn", "ne", "nl", "oc", "pl", "ro", "ru", "si", "sk", "sl", "sr", "sv", "sw", "te", "th",
    "tr", "uk", "uz", "vi",
];

/// The package with the dictionary for `language`, on the distribution `release` (`/etc/os-release`)
/// describes; `None` on one we don't know the names of, and for a language it has no package for.
fn package(language: &str, release: &str) -> Option<String> {
    let like = |names: &[&str]| {
        release
            .lines()
            .filter_map(|line| line.strip_prefix("ID=").or_else(|| line.strip_prefix("ID_LIKE=")))
            .flat_map(|value| value.trim_matches('"').split_whitespace())
            .any(|id| names.contains(&id))
    };
    let primary = primary(language);
    let region = match (primary, language.split('_').nth(1)) {
        ("en", Some(region @ ("AU" | "CA" | "GB" | "ZA"))) => region.to_owned(),
        ("en", _) => "US".to_owned(),
        (_, Some(region)) => region.to_owned(),
        (_, None) => primary.to_uppercase(),
    };
    if matches!(primary, "fi" | "ja" | "zh") {
        return None;
    }
    Some(if like(&["debian", "ubuntu"]) {
        match (primary, region.as_str()) {
            ("en", _) | ("de", "AT" | "CH") | ("pt", "BR") => {
                format!("hunspell-{primary}-{}", region.to_lowercase())
            }
            ("de" | "pt", _) => format!("hunspell-{primary}-{primary}"),
            ("nb" | "nn" | "no", _) => "hunspell-no".to_owned(),
            _ if DEBIAN.contains(&primary) => format!("hunspell-{primary}"),
            _ => return None,
        }
    } else if like(&["arch"]) {
        match (primary, region.as_str()) {
            ("en", "ZA") | ("es", "GQ" | "PH" | "US") => return None,
            ("en" | "es", _) => format!("hunspell-{primary}_{}", region.to_lowercase()),
            ("de" | "el" | "fr" | "he" | "hu" | "it" | "nl" | "pl" | "ro" | "ru", _) => {
                format!("hunspell-{primary}")
            }
            _ => return None,
        }
    } else if like(&["fedora", "rhel"]) {
        match (primary, region.as_str()) {
            ("bs", _) | ("en", "ZA") => return None,
            ("en", _) => format!("hunspell-en-{region}"),
            _ => format!("hunspell-{primary}"),
        }
    } else if like(&["suse", "opensuse"]) {
        format!("myspell-{primary}_{region}")
    } else {
        return None;
    })
}

#[derive(Clone)]
pub(super) struct Dictionary {
    words: Arc<spellbook::Dictionary>,
    language: String,
}

impl Dictionary {
    pub(super) async fn open(language: Option<&str>) -> Option<Self> {
        let language = language?;
        let path = installed(&directories()).remove(language)?;
        match read(&path) {
            Ok(words) => Some(Self {
                words: Arc::new(words),
                language: language.to_owned(),
            }),
            Err(error) => {
                log::warn!("can't read the dictionary {}: {error}", path.display());
                None
            }
        }
    }

    /// Where the misspelt words of `line` are, in bytes.
    pub(super) async fn misspelt(&self, line: &str) -> Vec<Range<usize>> {
        words(line, Some(script_of(&self.language)))
            .filter(|word| !self.words.check(word.text) && !self.words.check(&straight(word.text)))
            .map(|word| word.range)
            .collect()
    }

    /// Corrections for the word at `word` of `line`.
    pub(super) async fn suggestions(&self, line: &str, word: Range<usize>) -> Vec<String> {
        let mut found = Vec::new();
        self.words.suggest(&straight(&line[word]), &mut found);
        found.truncate(SUGGESTIONS);
        found
    }

    /// The store has it already.
    pub(super) async fn learn(&self, _: &str) {}

    #[cfg(debug_assertions)]
    pub(super) async fn forget(&self, _: &str) {}
}

/// `word` with the apostrophes dictionaries have.
fn straight(word: &str) -> String {
    word.replace('\u{2019}', "'")
}

fn read(dic: &Path) -> Result<spellbook::Dictionary, String> {
    let aff = std::fs::read(dic.with_extension("aff")).map_err(|error| error.to_string())?;
    let words = std::fs::read(dic).map_err(|error| error.to_string())?;
    let encoding = encoding(&aff);
    let (aff, ..) = encoding.decode(&aff);
    let (words, ..) = encoding.decode(&words);
    spellbook::Dictionary::new(&aff, &words).map_err(|error| error.to_string())
}

/// The encoding both files of a dictionary are in: what `SET` in its `aff` says, else Latin 1.
fn encoding(aff: &[u8]) -> &'static encoding_rs::Encoding {
    let aff = aff.strip_prefix(b"\xef\xbb\xbf").unwrap_or(aff);
    let set = aff
        .split(|&byte| byte == b'\n')
        .find_map(|line| line.strip_prefix(b"SET "));
    let name = String::from_utf8_lossy(set.unwrap_or(b"ISO8859-1"))
        .trim()
        .to_lowercase();
    let name = name.strip_prefix("microsoft-").unwrap_or(&name);
    encoding_rs::Encoding::for_label(name.as_bytes()).unwrap_or(encoding_rs::WINDOWS_1252)
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::OnceLock;

    use super::*;

    /// The only place dictionaries are looked for in tests, none until a test sets it: nextest runs
    /// each in a process of its own.
    pub(crate) static DICTIONARIES: OnceLock<PathBuf> = OnceLock::new();

    fn dictionary(directory: &Path, name: &str, aff: &[u8], dic: &[u8]) {
        std::fs::write(directory.join(name).with_extension("aff"), aff).unwrap();
        std::fs::write(directory.join(name).with_extension("dic"), dic).unwrap();
    }

    #[test]
    fn a_dictionary_is_read_in_its_own_encoding() {
        let directory = tempfile::tempdir().unwrap();
        for (name, aff, dic, right) in [
            ("de_DE", &b"SET ISO8859-1\n"[..], &b"1\nZ\xfcrich\n"[..], "Zürich"),
            ("ru_RU", b"SET KOI8-R\n", b"1\n\xc4\xd2\xd5\xc7\n", "друг"),
            (
                "bg_BG",
                b"SET microsoft-cp1251\n",
                b"1\n\xe3\xf0\xe0\xe4\n",
                "град",
            ),
            (
                "fr_FR",
                "\u{feff}SET UTF-8\r\n".as_bytes(),
                "1\nété\n".as_bytes(),
                "été",
            ),
        ] {
            dictionary(directory.path(), name, aff, dic);
            let read = read(&directory.path().join(name).with_extension("dic")).unwrap();
            assert!(read.check(right), "{name}");
        }
    }

    #[gpui_kit::test]
    async fn a_curly_apostrophe_is_an_apostrophe(_: &mut gpui_kit::TestAppContext) {
        let directory = tempfile::tempdir().unwrap();
        dictionary(directory.path(), "en_US", b"SET UTF-8\n", b"1\ndoesn't\n");
        DICTIONARIES.set(directory.path().to_owned()).unwrap();
        let english = Dictionary::open(Some("en_US")).await.unwrap();
        let line = "doesn\u{2019}t dosen\u{2019}t";
        let misspelt = english.misspelt(line).await;
        assert_eq!(misspelt, vec![10..19]);
        assert_eq!(english.suggestions(line, 10..19).await, ["doesn't"]);
    }

    fn link(directory: &Path, target: &Path, name: &str) {
        for kind in ["aff", "dic"] {
            let link = directory.join(name).with_extension(kind);
            std::os::unix::fs::symlink(target.with_extension(kind), link).unwrap();
        }
    }

    #[gpui_kit::test]
    async fn each_dictionary_is_listed_once(_: &mut gpui_kit::TestAppContext) {
        let (first, second) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (first, second) = (first.path(), second.path());
        for name in ["en_US", "en_GB-large", "sr-Latn"] {
            dictionary(first, name, b"", b"0\n");
        }
        dictionary(second, "en_US", b"", b"0\n");
        dictionary(second, "f3b1", b"", b"0\n");
        std::fs::write(first.join("hyph_fr.dic"), b"").unwrap();
        link(first, &first.join("en_US"), "en_PH");
        link(first, &first.join("en_GB-large"), "en_GB");
        link(first, &first.join("sr-Latn"), "sr");
        link(first, &second.join("f3b1"), "de_DE");
        let both = installed(&[first.to_owned(), first.join("missing"), second.to_owned()]);
        assert_eq!(both["en_US"], first.join("en_US.dic"));
        DICTIONARIES.set(first.to_owned()).unwrap();
        assert_eq!(languages().await, ["de_DE", "en_GB", "en_US", "sr-Latn"]);
    }

    #[test]
    fn the_systems_language_is_found_under_every_name_of_its_dictionary() {
        let directory = tempfile::tempdir().unwrap();
        let directory = directory.path();
        for (name, others) in [
            ("en_AU-large", &["en_AU"][..]),
            ("en_GB-large", &["en_GB", "en_IN"]),
            ("en_US-large", &["en_US"]),
        ] {
            dictionary(directory, name, b"", b"0\n");
            for other in others {
                link(directory, &directory.join(name), other);
            }
        }
        let installed = installed(&[directory.to_owned()]);
        for (system, name) in [
            ("en_US", Some("en_US")),
            ("en_GB", Some("en_GB")),
            ("en_IN", Some("en_GB")),
            ("en_us", Some("en_US")),
            ("en_NZ", None),
        ] {
            assert_eq!(known_as(system, &installed).as_deref(), name, "{system}");
        }
    }

    #[test]
    fn the_missing_package_has_the_name_the_system_gives_it() {
        for (release, language, name) in [
            ("ID=ubuntu\nID_LIKE=debian\n", "en_IN", Some("hunspell-en-us")),
            ("ID=debian\n", "de_AT", Some("hunspell-de-at")),
            ("ID=debian\n", "de_LU", Some("hunspell-de-de")),
            ("ID=debian\n", "pt_AO", Some("hunspell-pt-pt")),
            ("ID=debian\n", "fr_FR", Some("hunspell-fr")),
            ("ID=debian\n", "nb_NO", Some("hunspell-no")),
            ("ID=debian\n", "nn_NO", Some("hunspell-no")),
            ("ID=debian\n", "ga_IE", None),
            ("ID=debian\n", "ja_JP", None),
            ("ID=cachyos\nID_LIKE=arch\n", "en_GB", Some("hunspell-en_gb")),
            ("ID=arch\n", "de_DE", Some("hunspell-de")),
            ("ID=arch\n", "es_MX", Some("hunspell-es_mx")),
            ("ID=arch\n", "es_US", None),
            ("ID=arch\n", "en_ZA", None),
            ("ID=arch\n", "pt_BR", None),
            ("ID=fedora\n", "en_US", Some("hunspell-en-US")),
            ("ID=fedora\n", "en_ZA", None),
            ("ID=fedora\n", "nb_NO", Some("hunspell-nb")),
            ("ID=fedora\n", "fi_FI", None),
            (
                "ID=\"opensuse-leap\"\nID_LIKE=\"suse opensuse\"\n",
                "fr",
                Some("myspell-fr_FR"),
            ),
            ("ID=nixos\n", "en_US", None),
        ] {
            assert_eq!(
                package(language, release).as_deref(),
                name,
                "{language} on {release}"
            );
        }
    }
}
