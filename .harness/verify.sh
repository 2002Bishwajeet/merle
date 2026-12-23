#!/usr/bin/env bash
set -euo pipefail
t() { cargo nextest run -p mail-store --test "$1" -E "test(=$2)"; }

# The history probe only counts as answered when it returns data for a stored UID; an OK-with-no-data answer leaves the history cursor where it was and the batch is fetched again later (test)
t sync first_history_batch_refused_is_fetched_once_the_server_answers
t sync history_probe_of_a_message_gone_from_the_server_keeps_the_batch

# A mailbox with no stored messages whose first summary batch is unanswerable saves its sync state and a later sync progresses once the server answers (test)
t sync empty_mailbox_with_new_mail_refused_saves_its_state_and_fetches_it_later

# `fetch_part` accepts a part whose bytes exceed the BODYSTRUCTURE size by a line-end difference, as `fetch_whole` does, and still rejects a server that ignores the requested length (test)
t bodies part_fetch_accepts_a_part_longer_than_its_size_by_its_line_ends
t bodies part_fetch_from_a_server_that_keeps_sending_is_a_protocol_error
t bodies part_fetch_from_a_server_that_sends_more_than_asked_is_a_protocol_error

# An undeleted cancelled draft whose retry fails with a network or auth error stays queued durably and is deleted by a later replay or session (test)
t sync cancelled_draft_left_by_a_lost_connection_is_deleted_by_the_next_session
t sync cancelled_draft_left_by_a_refused_login_is_deleted_by_a_later_replay

# A persistently refused EXPUNGE in Drafts keeps the id queued and reports a failure each time (test)
t sync refused_drafts_expunge_keeps_the_draft_queued_and_reports_each_replay

# A session that ends during the retry leaves the id queued for the next session (test)
t sync session_ending_during_the_drafts_retry_leaves_the_draft_for_the_next_session
