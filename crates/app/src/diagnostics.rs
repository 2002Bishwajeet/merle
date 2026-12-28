//! The app's log and crash reports, in its profile ([`mail_service::diagnostics`]).

use mail_store::{HOME_VARIABLE, profile_directory};

/// Starts them. A driver build without `$RUST_MAIL_HOME` keeps none, as its profile is a temporary one.
pub fn start() {
    if cfg!(feature = "driver") && std::env::var_os(HOME_VARIABLE).is_none() {
        return;
    }
    if let Some(profile) = profile_directory() {
        mail_service::diagnostics::start("merle", &profile);
    }
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::*;

    #[test]
    fn the_app_logs_and_reports_crashes_in_its_profile() {
        const CHILD: &str = "MERLE_TEST_CHILD";
        if std::env::var_os(CHILD).is_some() {
            start();
            panic!("on purpose");
        }
        let profile = tempfile::tempdir().unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "diagnostics::tests::the_app_logs_and_reports_crashes_in_its_profile",
                "--exact",
            ])
            .env(CHILD, "1")
            .env(HOME_VARIABLE, profile.path())
            .env_remove("RUST_LOG")
            .output()
            .unwrap();
        let log = std::fs::read_to_string(profile.path().join("logs/merle.log")).unwrap_or_default();
        let crashes = std::fs::read_dir(profile.path().join("crashes")).map_or(0, Iterator::count);
        assert!(
            log.contains("merle ERROR") && log.contains("panicked at crates/app/src/diagnostics.rs"),
            "{log:?} {output:?}"
        );
        assert_eq!(crashes, 1, "{output:?}");
    }
}
