#!/usr/bin/env bash
set -euo pipefail

# "EmptyState has quiet (no selection: a mute key hint), empty (an empty folder: one sentence),
# zero (inbox zero: 'You're all caught up' at 16/500 plus one mute line) and error (one sentence
# with when it was last good, plus a Retry text button) variants. Each is centred on its pane
# (components.rs tests)."
cargo nextest run -p app --test components -E 'test(each_empty_state_variant_is_centred_on_its_pane) | test(the_error_state_retries) | test(inbox_zero_says_you_are_all_caught_up_at_16_500_over_one_mute_line)'
cargo nextest run -p app --test ui -E 'test(an_empty_inbox_says_you_are_all_caught_up) | test(an_empty_folder_says_so_in_one_sentence_and_the_reader_stays_blank)'

# "Loading rows: while a list has no rows yet and sync is running, it shows flat field bars at real
# row height and pitch, with no shimmer. Never 'No messages here.' while syncing (UI test)."
cargo nextest run -p app --lib -E 'test(a_mailbox_with_no_rows_shows_loading_rows_while_its_account_syncs)'

# "Offline and login refused: a thin neutral strip under the list header ('Offline · changes will
# sync when mail.example.com is back · Retry', or 'The server refused the password · Update
# password'). Retry wakes the worker. Update password opens the account dialog (UI test with
# Status::Offline and LoginRefused)."
cargo nextest run -p app --lib -E 'test(an_offline_account_shows_a_strip_under_the_list_header_whose_retry_wakes_sync) | test(a_refused_password_shows_a_strip_whose_button_opens_the_account_dialog) | test(retrying_sync_wakes_the_worker_and_shows_it_connecting)'

# "The reader's message-loading state uses loading bars at the body's size, and a body that fails
# to download shows the error variant with Retry."
cargo nextest run -p app --lib -E 'test(a_body_on_its_way_shows_flat_bars_at_the_reader_text_size) | test(a_body_that_failed_to_download_shows_the_error_state_with_retry) | test(retry_asks_for_the_shown_message_again)'

# "scripts/ui/states.txt produces each state in light and dark at 1280x800" (CI's ui job plays it;
# here every line must parse as a driver command, and it screenshots each state in both
# appearances at 1280x800).
cargo nextest run -p app --features driver --lib -E 'test(the_states_flow_screenshots_each_state_in_light_and_dark)'
