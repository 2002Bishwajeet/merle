#!/usr/bin/env bash
# Acceptance contract for #426: thread list query reads a per-(mailbox, thread) table.
set -euo pipefail
cd "$(dirname "$0")/.."

# "A table keyed (mailbox_id, thread_id) holds each thread's newest date and id in that mailbox,
# with an index on (mailbox_id, newest date DESC, newest id DESC); it is kept right by every write
# that adds, removes, moves or re-threads a copy, and by snoozing and waking (snoozed copies don't count)."
cargo nextest run -p mail-store --lib -E 'test(the_thread_table_stays_in_step_with_every_write) | test(deleting_a_message_or_mailbox_takes_its_threads_out_of_the_table)'
cargo nextest run -p mail-store --test listing --test snooze --test threading

# "threads_in reads only that table and its index (EXPLAIN QUERY PLAN test: no temp B-tree), and
# returns exactly what today's query returns (property test over random adds, moves, deletes,
# snoozes and re-threads compared with the old query)."
cargo nextest run -p mail-store --lib -E 'test(listing_reads_only_the_thread_tables_index) | test(threads_in_lists_what_the_old_query_did)'

# "The migration fills the table from existing data."
cargo nextest run -p mail-store --lib -E 'test(an_upgraded_store_lists_the_threads_it_held)'

# "perf_lists_a_60000_message_inbox_in_under_10_ms in crates/store/tests/listing.rs (100k messages,
# 60k in the inbox, ~40k threads)."
cargo nextest run -p mail-store --test listing -E 'test(perf_lists_a_60000_message_inbox_in_under_10_ms)'
