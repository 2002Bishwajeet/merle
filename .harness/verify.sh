#!/usr/bin/env bash
# Acceptance contract for #273: auto-update, signed updates from GitHub Releases, applied on restart.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"

# "Uses cargo-packager-updater against a manifest on the repo's latest GitHub release. It checks at
# start and every 24 hours on a spawned task, never on the UI thread, and downloads in the background."
grep -q '^cargo-packager-updater = ' crates/app/Cargo.toml
grep -q 'releases/latest/download/latest.json' crates/app/src/update.rs
cargo nextest run -p app --lib -E 'test(/^update::tests::checks_at_start_and_again_every_day/) | test(/^update::tests::a_signed_update_is_downloaded_in_the_background/)'

# "Every update is verified against the public key compiled into the app (minisign). A tampered package
# or manifest is rejected and nothing is installed (test with a local HTTP server and a test key pair;
# the private key never enters the repo)."
cargo nextest run -p app --lib -E 'test(/^update::tests::a_signed_update_is_downloaded/) | test(/^update::tests::a_tampered_package_is_rejected/) | test(/^update::tests::a_manifest_signed_with_another_key_is_rejected/) | test(/^update::tests::a_package_changed_after_download_is_not_installed/)'
if git ls-files -z -- ':!.harness/verify.sh' | xargs -0 grep -l 'minisign encrypted secret key' --; then
  echo "verify: a minisign secret key is committed" >&2
  exit 1
fi

# "When an update is ready, About shows 'Merle 0.4.0 is ready · Restart to update', and one quiet toast
# says the same once. Nothing restarts without the user. Settings → About has 'Check for updates
# automatically' (on by default) and 'Check now' (UI test)."
cargo nextest run -p app --lib -E 'test(/^update::tests::a_ready_update_says_restart_to_update/) | test(/^update::tests::the_ready_toast_shows_once/) | test(/^update::tests::about_checks_automatically_by_default_and_offers_check_now/)'
cargo nextest run -p mail-store -E 'test(settings_survive_reopening_the_store) | test(a_new_store_has_the_default_settings)'

# "AppImage, .app and the Windows install update themselves. A .deb install shows 'Update with your
# package manager' instead (unit test on the per-format choice)."
cargo nextest run -p app --lib -E 'test(/^update::tests::appimage_app_and_windows_installs_update_themselves/) | test(/^update::tests::a_deb_install_is_told_to_use_its_package_manager/)'

# "Version comparison is semver and never downgrades (unit test). The check sends no identifiers beyond
# the HTTP request itself, and idle RSS does not grow between checks (scripts/rss.sh before and after,
# in the PR)."
cargo nextest run -p app --lib -E 'test(/^update::tests::versions_compare_by_semver_and_never_downgrade/) | test(/^update::tests::an_older_or_equal_release_is_not_offered/) | test(/^update::tests::the_check_sends_no_identifiers/)'

# "docs/RELEASING.md says how to make the signing key, where its public half lives, and that the
# private half is a repository secret the release workflow uses."
grep -q 'cargo packager signer generate' docs/RELEASING.md
grep -q 'packaging/updater.pub' docs/RELEASING.md
grep -q 'CARGO_PACKAGER_SIGN_PRIVATE_KEY' docs/RELEASING.md
