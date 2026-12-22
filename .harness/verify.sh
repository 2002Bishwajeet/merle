#!/usr/bin/env bash
set -euo pipefail
# One test binary per crate and few parallel rustc jobs: the app's full test build outgrows the local memory cap.
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}"

# The platforms (windows-2025) CI job is green: the app builds and the engine, store, mime and pgp tests pass on Windows.
# A Windows checkout keeps the test corpus byte for byte (no CRLF conversion), so the mime corpus snapshots hold there.
git check-attr text -- crates/mime/tests/corpus/26-mailing-list-signed-with-footer.eml | grep -q ': text: unset$'
cargo nextest run -p mail-mime --test corpus -E 'test(corpus)'

# New-mail notifications are Windows toasts; clicking one focuses the message. The platform-neutral unit test covers it.
cargo nextest run -p app --lib -E 'test(a_click_opens_the_message_and_a_summary_opens_the_inbox) | test(a_message_shows_its_sender_name_and_subject)'

# A second launch focuses the running window. The tray icon shows the unread count and opens the window.
cargo nextest run -p app --lib -E 'test(opening_from_the_tray_or_a_second_launch_shows_one_window) | test(the_tray_count_follows_the_unread_inbox_mail_in_the_store) | test(the_tooltip_counts_unread_mail)'

# Credentials go to Windows Credential Manager through the existing keyring code, and the data directory is
# %APPDATA%\rust-mail (store test on the path). Paths in attachments and saves handle drive letters and backslashes (unit test).
cargo nextest run -p mail-store --lib -E 'test(the_profile_lives_in_rust_mail_in_the_data_directory_unless_overridden)'
cargo nextest run -p app --lib -E 'test(windows_paths_in_attachment_names_become_one_file_name)'
