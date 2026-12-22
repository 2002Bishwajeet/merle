#!/usr/bin/env bash
set -euo pipefail

# The platforms (macos-15) CI job is green: the app builds and the engine, store, mime and pgp tests pass on macOS.
# (The macOS build and test run is CI's platforms job; here the store's platform tests, which that job runs on macOS too.)
cargo nextest run -p mail-store -E 'test(profile_directory) | test(keychain)'

# New-mail notifications use the macOS notification centre; clicking one focuses the message, as on Linux. A unit test covers the platform-neutral part (what is shown, what a click opens).
cargo nextest run -p app -E 'test(/^desktop::tests::(a_message|a_sender|an_encrypted|a_summary|a_click)/)'

# A second launch focuses the running window instead of starting another, as on Linux.
cargo nextest run -p app -E 'test(a_second_instance_cannot_take_the_lock) | test(reopening_brings_up_the_one_inbox_window)'

# The app menu has About Merle, Settings (Cmd-,), Hide and Quit (Cmd-Q). Shortcuts that use Ctrl on Linux use Cmd on macOS, from one binding table (unit test on the table).
cargo nextest run -p app -E 'test(/^keys::tests::/) | test(/^menu::tests::/)'

# Credentials go to the macOS Keychain through the existing keyring code, and the data directory is ~/Library/Application Support/rust-mail (store test on the path).
cargo nextest run -p mail-store -E 'test(profile_directory)'
