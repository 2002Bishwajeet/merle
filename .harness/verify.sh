#!/usr/bin/env bash
# Acceptance contract for #440: the updater writes no environment, trusts only a signed manifest
# version, and keeps the downloaded package on disk in the cache directory.
set -euo pipefail
cd "$(dirname "$0")/.."

# "SSL_CERT_FILE and SSL_CERT_DIR are set in main before any thread starts, so check() never writes
# the environment (test that check() leaves the environment unchanged)."
cargo nextest run -p app -E 'test(update::tests::checking_leaves_the_environment_unchanged)'
grep -n 'set_certificate_paths' crates/app/src/main.rs

# "The manifest's version is authenticated: the release signs the manifest (or version+hash), and
# the app refuses an update whose signed version doesn't match or is not newer than the running one
# (tests with a tampered manifest and a downgrade)."
cargo nextest run -p app -E 'test(update::tests::a_manifest_changed_after_signing_is_refused) | test(update::tests::an_unsigned_manifest_is_refused) | test(update::tests::a_manifest_signed_with_another_key_is_refused) | test(update::tests::a_signed_downgrade_is_not_offered) | test(update::tests::an_update_that_is_not_the_signed_release_is_refused)'
grep -n 'signer sign' scripts/release/manifest.sh

# "The downloaded package is kept in the user's cache directory on disk, not in tmpfs, and removed
# after install."
cargo nextest run -p app -E 'test(update::tests::the_package_downloads_into_the_cache_directory) | test(update::tests::downloads_go_to_the_users_cache_directory) | test(update::tests::the_package_is_removed_once_installed)'
