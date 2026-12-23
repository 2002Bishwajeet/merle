#!/usr/bin/env bash
# Acceptance contract for #438: a refused summary FETCH fails its batch for a later retry, and
# body and part fetches are bounded.
set -euo pipefail
cd "$(dirname "$0")/.."

# "A whole-batch refusal fails the batch and retries it later; history_below and uid_next don't
# advance past UIDs that weren't stored. Test with a mock session that refuses a summary FETCH
# once: every message appears after the retry."
cargo nextest run -p mail-store --test sync -E 'test(new_mail_refused_once_arrives_on_the_next_sync) | test(new_mail_without_qresync_refused_once_arrives_on_the_next_sync) | test(history_refused_once_is_fetched_on_the_next_pass) | test(new_mail_moves_past_a_batch_whose_every_summary_cannot_be_read)'

# "fetch_body and fetch_whole detect a cut-short reply and fail instead of storing a truncated
# message (test)."
cargo nextest run -p engine -E 'test(bodies::tests::whole_fetch_cut_short_is_a_protocol_error) | test(bodies::tests::whole_fetch_of_nothing_is_a_protocol_error) | test(bodies::tests::whole_fetch_a_little_short_of_its_size_is_kept) | test(bodies::tests::opened_message_cut_short_is_not_stored)'

# "fetch_part stops at the part's BODYSTRUCTURE size; a server that keeps sending is a protocol
# error (test)."
cargo nextest run -p mail-store --test bodies -E 'test(part_fetch_stops_at_the_part_size) | test(part_fetch_from_a_server_that_keeps_sending_is_a_protocol_error)'
