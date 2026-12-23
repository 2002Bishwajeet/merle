#!/usr/bin/env bash
set -euo pipefail

# "With Settings open, Archive, Delete, New message and the single-letter mail keys, from the
# keyboard or the command palette, change nothing in the mail list (test)"
cargo nextest run -p app --lib -E 'test(mail_actions_change_nothing_while_settings_is_open)'

# "With Settings open, top-bar search does not focus or mark-read the hidden list, and Esc still
# closes Settings (test)"
cargo nextest run -p app --lib -E 'test(the_top_bar_search_leaves_the_hidden_list_alone_while_settings_is_open)'

# "Changing a contact's key acceptance or deciding a pending key shows the Saved stamp (test)"
cargo nextest run -p app --lib -E 'test(deciding_on_a_contacts_key_shows_saved)'

# "Below the one-pane width the reader shows a Back control that returns to the list at its row;
# after archiving or deleting the open thread the list shows (test)"
cargo nextest run -p app --test ui -E 'test(the_one_pane_reader_has_a_back_control_to_the_list_at_its_row) | test(archiving_or_deleting_the_thread_open_in_one_pane_shows_the_list)'

# "A UI test drags the list resize handle: width follows the pointer, clamps to 22 to 36 rem, a
# drop outside the sheet still saves, double-click resets; the layout is one-pane at 999 px and
# two-pane at 1000 px (test)"
cargo nextest run -p app --test ui -E 'test(dragging_the_list_edge_follows_the_pointer_clamps_saves_anywhere_and_resets) | test(the_layout_is_one_pane_at_999_px_and_two_panes_at_1000)'

# "Snippets for bodies stored before 0027 are filled without blocking store open or the UI thread
# (test)"
cargo nextest run -p mail-store --lib -E 'test(a_body_stored_before_snippets_gets_one_after_open_not_during_it) | test(owed_snippets_fill_a_batch_at_a_time_and_resume_after_a_restart)'
cargo nextest run -p app --lib -E 'test(owed_snippets_fill_in_the_background_after_the_mail_opens)'

# "Local search result rows show the stored snippet (test)"
cargo nextest run -p mail-store --lib -E 'test(search_results_carry_the_stored_snippet)'
cargo nextest run -p app --lib -E 'test(found_rows_take_the_snippet_from_the_store)'
