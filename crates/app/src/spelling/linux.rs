//! The Hunspell dictionaries installed on the system, checked with spellbook. The user's own words are
//! kept in Merle's store: Hunspell has no place for them that programs share.

use std::collections::{BTreeMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

use gpui_kit::SharedString;

use super::words::{script_of, words};
use super::{SUGGESTIONS, primary};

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

/// The languages with a dictionary in `directories`, and where each is. Of one that is there under
/// several names, as `en_US` is on many systems, only its own is listed.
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
    let real = |path: &PathBuf| path.canonicalize().unwrap_or_else(|_| path.clone());
    let own_names: HashSet<PathBuf> = found
        .iter()
        .map(|(name, path)| (name, real(path)))
        .filter(|(name, real)| real.file_stem().is_some_and(|stem| stem == name.as_str()))
        .map(|(_, real)| real)
        .collect();
    found.retain(|name, path| {
        let real = real(path);
        !own_names.contains(&real) || real.file_stem().is_some_and(|stem| stem == name.as_str())
    });
    found
}

/// What the system says of its distribution. Read along with the languages, off the UI thread.
static RELEASE: LazyLock<String> =
    LazyLock::new(|| std::fs::read_to_string("/etc/os-release").unwrap_or_default());

pub(super) async fn languages() -> Vec<String> {
    LazyLock::force(&RELEASE);
    installed(&directories()).into_keys().collect()
}

/// The language the system is set to; English when it is set to none.
pub(super) fn system_language() -> Option<String> {
    let variables: &[&str] = if cfg!(test) {
        &[]
    } else {
        &["LC_ALL", "LC_MESSAGES", "LANG"]
    };
    let set = variables
        .iter()
        .find_map(|name| std::env::var(name).ok().filter(|locale| !locale.is_empty()));
    let locale = set.unwrap_or_default();
    let language = locale.split(['.', '@']).next();
    language
        .filter(|language| !matches!(*language, "" | "C" | "POSIX"))
        .or(Some("en_US"))
        .map(str::to_owned)
}

/// Says that the dictionary for `language`, called `name`, is missing, and its package as this distribution
/// names it.
pub(super) fn missing(language: &str, name: &str) -> SharedString {
    match package(language, &RELEASE) {
        Some(package) => text!("spelling.missing_package", language = name, package = package),
        None => text!("spelling.missing", language = name, code = language),
    }
}

/// The package with the dictionary for `language`, on the distribution `release` (`/etc/os-release`)
/// describes; `None` on one we don't know the names of, and for a language Arch has no package for.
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
    Some(if like(&["debian", "ubuntu"]) {
        match primary {
            "de" | "en" | "pt" => format!("hunspell-{primary}-{}", region.to_lowercase()),
            _ => format!("hunspell-{primary}"),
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
        match primary {
            "en" => format!("hunspell-en-{region}"),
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

    #[test]
    fn each_dictionary_is_listed_once() {
        let (first, second) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        dictionary(first.path(), "en_US", b"", b"0\n");
        dictionary(second.path(), "en_US", b"", b"0\n");
        dictionary(second.path(), "f3b1", b"", b"0\n");
        std::fs::write(first.path().join("hyph_fr.dic"), b"").unwrap();
        let first = first.path();
        for kind in ["aff", "dic"] {
            let link = |target: PathBuf, name: &str| {
                std::os::unix::fs::symlink(target.with_extension(kind), first.join(name).with_extension(kind))
            };
            link(first.join("en_US"), "en_PH").unwrap();
            link(second.path().join("f3b1"), "de_DE").unwrap();
        }
        let found = installed(&[first.to_owned(), first.join("missing")]);
        assert_eq!(found.into_keys().collect::<Vec<_>>(), ["de_DE", "en_US"]);
        let both = installed(&[first.to_owned(), second.path().to_owned()]);
        assert_eq!(both["en_US"], first.join("en_US.dic"));
    }

    #[test]
    fn the_missing_package_has_the_name_the_system_gives_it() {
        for (release, language, name) in [
            ("ID=ubuntu\nID_LIKE=debian\n", "en_IN", Some("hunspell-en-us")),
            ("ID=debian\n", "de_AT", Some("hunspell-de-at")),
            ("ID=debian\n", "fr_FR", Some("hunspell-fr")),
            ("ID=cachyos\nID_LIKE=arch\n", "en_GB", Some("hunspell-en_gb")),
            ("ID=arch\n", "de_DE", Some("hunspell-de")),
            ("ID=arch\n", "es_MX", Some("hunspell-es_mx")),
            ("ID=arch\n", "es_US", None),
            ("ID=arch\n", "en_ZA", None),
            ("ID=arch\n", "pt_BR", None),
            ("ID=fedora\n", "en_US", Some("hunspell-en-US")),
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
