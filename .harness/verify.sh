#!/usr/bin/env bash
set -euo pipefail
# Each test asserts the query plan it protects (EXPLAIN QUERY PLAN uses the intended index, no temp B-tree, no full scan of messages) with no wall-clock dependence
cargo nextest run -p mail-store -E 'test(paging_rows_reads_the_mailbox_index_without_scanning_messages)'
cargo nextest run -p mail-store -E 'test(searching_reads_the_search_index_without_scanning_messages)'
# The timing part takes the median of several runs through one shared helper
cargo nextest run -p mail-store --run-ignored all --retries 0 -E 'test(perf_lists_and_pages_ten_thousand_messages_quickly) | test(perf_searches_ten_thousand_messages_in_under_50_ms)'
