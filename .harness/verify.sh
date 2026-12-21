#!/usr/bin/env bash
# Acceptance contract for #77: POP3 accounts download into the local store (UIDL, leave on server).
set -euo pipefail

# "Here: the engine `Account`/`Protocol::Pop3` and `mail_pop3::open` support it, with tests."
cargo nextest run -p mail-store --test pop3 -E 'test(a_pop3_account_round_trips_with_its_rule) | test(saving_a_pop3_account_again_keeps_its_mail)'
cargo nextest run -p mail-pop3 --lib -E 'test(a_plain_text_account_is_refused_before_connecting) | test(logs_in_with_apop_when_the_greeting_offers_it) | test(logs_in_with_user_and_pass_when_the_greeting_offers_no_apop)'

# "Poll on an interval and on demand: UIDL diff against the store's seen-set, RETR only new
# messages, parse with the existing MIME crate, write to the account's local Inbox (engine
# `poll_pop3`/`watch_pop3`)."
cargo nextest run -p engine --lib -E 'test(new_messages_are_the_undownloaded_ones_newest_first) | test(a_second_poll_downloads_nothing) | test(the_watcher_polls_every_five_minutes) | test(waking_the_watcher_does_not_cut_the_login_delay_short)'
cargo nextest run -p mail-store --test pop3 -E 'test(a_download_lands_unread_in_the_local_inbox_with_its_body) | test(downloads_are_recorded_by_uidl_and_listed_size) | test(a_downloaded_body_is_searchable)'

# "Leave on server (default on); optional delete from server after N days; never DELE before the
# message is committed to the store."
cargo nextest run -p engine --lib -E 'test(messages_stay_on_the_server_by_default) | test(a_download_as_old_as_the_rule_is_due_for_removal) | test(zero_days_removes_a_download_at_once) | test(each_message_is_stored_before_the_next_is_retrieved_and_quit_comes_last) | test(a_failed_store_ends_the_session_without_deleting_or_quitting)'

# "Flags, moves and deletes stay local. Sent, Drafts, Archive and Trash are local folders for POP3
# accounts."
cargo nextest run -p mail-store --test pop3 -E 'test(a_pop3_account_has_a_local_inbox_sent_drafts_archive_and_trash) | test(a_flag_change_on_a_pop3_account_is_made_locally_and_not_queued) | test(a_move_on_a_pop3_account_gives_the_message_a_uid_in_its_new_mailbox) | test(a_delete_on_a_pop3_account_keeps_the_download_record) | test(trashing_and_archiving_on_a_pop3_account_file_locally_and_queue_nothing) | test(undoing_a_move_on_a_pop3_account_puts_the_message_back) | test(mail_sent_from_a_pop3_account_is_filed_read_in_its_local_sent) | test(a_draft_of_a_pop3_account_is_saved_locally_in_place_of_its_last_version)'
cargo nextest run -p mail-mcp --test server -E 'test(draft_of_a_pop3_account_lands_in_its_local_drafts_not_on_a_server)'

# "Connection loss mid-download resumes without duplicates or loss (test by stopping the fixture
# mid-poll)."
cargo nextest run -p engine --lib -E 'test(a_failed_retrieve_ends_the_session_without_quit_keeping_what_was_stored)'
cargo nextest run -p mail-store --test fixture_pop3 -E 'test(a_connection_lost_mid_download_resumes_without_duplicates_or_loss)'

# "E2e tests against the fixture's POP3 listener."
cargo nextest run -p mail-pop3 --test fixture_pop3
cargo nextest run -p mail-store --test fixture_pop3

# "QUIT (which commits DELE) only after originals are durably in the store; messages identified by
# UIDL plus size."
cargo nextest run -p engine --lib -E 'test(each_message_is_stored_before_the_next_is_retrieved_and_quit_comes_last) | test(a_failed_retrieve_ends_the_session_without_quit_keeping_what_was_stored) | test(a_message_listed_with_another_size_than_its_download_stays) | test(messages_sharing_a_uidl_stay) | test(a_uidl_listed_twice_downloads_only_its_newest_message)'
cargo nextest run -p mail-pop3 --test fixture_pop3 -E 'test(a_session_dropped_without_quit_deletes_nothing) | test(a_deletion_takes_effect_at_quit)'

# "Per-session time and message-count limits; respect the server's minimum login interval and
# 'mailbox in use' replies."
cargo nextest run -p engine --lib -E 'test(the_download_limit_leaves_the_oldest_for_the_next_session) | test(the_removal_limit_leaves_the_rest_for_the_next_session) | test(a_spent_session_time_downloads_nothing_but_still_quits) | test(a_session_that_fails_after_login_is_retried_no_sooner_than_its_login_delay) | test(a_maildrop_in_use_is_retried_after_a_minute_then_two) | test(a_pause_held_from_before_is_waited_out_before_connecting)'
cargo nextest run -p mail-pop3 --lib -E 'test(a_maildrop_in_use_is_a_busy_server_not_a_bad_password) | test(login_reads_the_login_delay) | test(in_use_asks_to_come_back_later) | test(login_delay_asks_to_come_back_later) | test(too_many_connections_is_not_a_refused_password)'

# "The response parser is fuzzed."
cargo nextest run -p mail-pop3 --lib -E 'test(/^fuzz::/)'
