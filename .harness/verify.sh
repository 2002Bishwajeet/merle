#!/usr/bin/env bash
set -euo pipefail

# Closing a compose window or quitting the app flushes the draft to the store first (test: type,
# close within 1 s, reopen: the text is there; same for app quit).
cargo nextest run -p app -E 'test(closing_the_window_within_a_second_of_typing_keeps_the_text_for_reopening)'
cargo nextest run -p app -E 'test(quitting_within_a_second_of_typing_keeps_the_text_for_reopening)'

# A draft saved locally but not yet on the server is pushed on close or after the next start (test).
cargo nextest run -p app -E 'test(closing_the_window_before_typing_pauses_queues_the_save_to_the_server)'
cargo nextest run -p mail-store -E 'test(a_draft_kept_since_it_was_queued_for_the_server_is_owed_to_it)'
cargo nextest run -p app -E 'test(a_draft_kept_but_not_queued_for_the_server_is_saved_there_after_a_restart)'

# Editing a draft opened from the Drafts mailbox saves back to the same draft, and a second
# failed save is reported, not silently dropped (tests).
cargo nextest run -p mail-store -E 'test(a_draft_is_found_by_the_message_that_holds_its_save_on_the_server)'
cargo nextest run -p mail-store -E 'test(a_draft_adopted_from_its_copy_on_the_server_replaces_it_when_saved)'
cargo nextest run -p mail-mime -E 'test(/^build::tests::a_saved_draft_/) | test(/^build::tests::a_draft_with_.*_not_edited$/)'
cargo nextest run -p app -E 'test(a_message_in_drafts_is_the_draft_kept_here_or_one_written_elsewhere)'
cargo nextest run -p app -E 'test(an_encrypted_draft_read_back_from_drafts_is_not_edited)'
cargo nextest run -p app -E 'test(a_draft_opened_from_drafts_saves_back_to_the_same_draft_and_one_written_elsewhere_replaces_its_copy)'
cargo nextest run -p app -E 'test(a_refused_send_appends_the_draft_to_the_servers_drafts)'
cargo nextest run -p app -E 'test(a_second_failed_keep_of_the_draft_is_reported)'
