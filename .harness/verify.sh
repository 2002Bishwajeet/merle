#!/usr/bin/env bash
set -euo pipefail

# Typing followed by closing the window within 3 s keeps the typed text
# A draft autosaved locally and then closed before the 9 s pause reaches the server's Drafts
cargo nextest run -p app -E 'test(closing_the_window_within_the_autosave_keeps_the_draft_here_and_on_the_server)'

# After restart, reopening and closing an unchanged draft still saves it to the server
cargo nextest run -p app -E 'test(a_draft_kept_before_a_restart_is_saved_to_the_server_when_closed_unchanged)'

# Quit and flush keep the draft
cargo nextest run -p app -E 'test(flushing_keeps_the_draft_and_queues_its_save_to_the_server)'

# A refused send appends the draft to the server's Drafts mailbox
cargo nextest run -p app -E 'test(a_refused_send_appends_the_draft_to_the_servers_drafts)'

# A Drafts message can be reopened for editing
cargo nextest run -p app -E 'test(a_message_in_drafts_is_the_draft_kept_here_or_one_written_elsewhere)'

# A second failed new-message draft can be reached
cargo nextest run -p app -E 'test(the_older_of_two_failed_drafts_opens_from_drafts)'

# SMTP host, port and TLS mode come from the account profile; 587 STARTTLS sends against the fixture
cargo nextest run -p app -E 'test(a_sent_copy_is_appended_unless_the_configured_smtp_host_saves_one)'
cargo nextest run -p mail-smtp -E 'test(fixture_submission_on_the_starttls_port_delivers_too)'

# Quit keeps the draft (flush on app quit)
cargo nextest run -p app -E 'test(quitting_the_app_keeps_the_draft_and_queues_its_save_to_the_server)'

# An encrypted draft read back from Drafts is not edited (real openpgp output)
cargo nextest run -p app -E 'test(an_encrypted_draft_read_back_from_drafts_is_not_edited)'
