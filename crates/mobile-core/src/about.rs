//! What About says: where the source is, what Merle includes, and the details a report of a problem starts with.

use std::env::consts::ARCH;

const SOURCE: &str = "https://github.com/2002Bishwajeet/merle";
/// `name|version|licence` on each line, written by `build.rs`.
const INCLUDED: &str = include_str!(concat!(env!("OUT_DIR"), "/included.txt"));

/// A library built into the apps.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct IncludedCode {
    pub name: String,
    pub version: String,
    /// As its author wrote it, such as "MIT OR Apache-2.0".
    pub licence: String,
}

#[uniffi::export]
pub fn source_link() -> String {
    SOURCE.to_owned()
}

/// What "Copy details for a report" copies, for a phone of this `model`, such as "iPhone 18 Pro", with this `system`,
/// such as "iOS 26.1". The app never passes the phone's own name, which people give their name to.
#[uniffi::export]
pub fn report_details(system: &str, model: &str) -> String {
    format!(
        "Merle {}\nSystem: {system} {ARCH}\nPhone: {model}",
        crate::version()
    )
}

/// The libraries in this build with their licences, by name.
#[uniffi::export]
pub fn included_code() -> Vec<IncludedCode> {
    let library = |line: &str| {
        let mut fields = line.split('|').map(str::to_owned);
        Some(IncludedCode {
            name: fields.next()?,
            version: fields.next()?,
            licence: fields.next()?,
        })
    };
    INCLUDED.lines().filter_map(library).collect()
}

/// The code Merle adapted from others and the files it ships, with their licences, as Markdown.
#[uniffi::export]
pub fn third_party_notices() -> String {
    include_str!("../../../THIRD_PARTY_NOTICES.md").to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_says_the_version_the_system_and_the_phone_and_nothing_else() {
        let details = report_details("iOS 26.1", "iPhone 18 Pro");
        let version = env!("CARGO_PKG_VERSION");
        assert_eq!(
            details,
            format!("Merle {version}\nSystem: iOS 26.1 {ARCH}\nPhone: iPhone 18 Pro")
        );
    }

    #[test]
    fn every_library_is_named_once_with_its_licence_and_no_path() {
        let included = included_code();
        let named = |name: &str| included.iter().filter(|code| code.name == name).count();
        assert_eq!((named("jiff"), named("uniffi")), (1, 1));
        // C sources that only a build script depends on, but not what builds them.
        assert_eq!((named("openssl-src"), named("sqlcipher-src")), (1, 1));
        assert_eq!((named("cc"), named("pkg-config")), (0, 0));
        // Merle's own crates are under its own licence, and the test server isn't in the apps.
        assert_eq!(
            (named("engine"), named("mobile-core"), named("fixture")),
            (0, 0, 0)
        );
        for code in &included {
            assert!(!code.licence.is_empty() && !code.version.is_empty(), "{code:?}");
            assert!(!code.version.contains(['/', '(']), "{code:?}");
        }
        let mut once = included.clone();
        once.dedup();
        assert_eq!(once, included);
        assert!(third_party_notices().contains("# Third-party notices"));
    }
}
