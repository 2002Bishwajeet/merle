#!/usr/bin/env bash
# Acceptance contract for #465: perf_* tests with budgets under 50 ms stop flaking on shared CI runners.
set -euo pipefail
cd "$(dirname "$0")/.."

# "The test keeps what it protects with no wall-clock dependence: it asserts that the EXPLAIN QUERY
# PLAN for threads_in uses the per-thread table's index, with no temp B-tree and no scan of messages."
# Owner comment: "Widen the scope to every perf_* test with a budget under 50 ms. Assert the
# structure (query plan or operation count)": the contact suggestions and the thread-row page too.
cargo nextest run -p mail-store --retries 0 -E 'test(listing_reads_only_the_thread_tables_index) | test(a_page_of_thread_rows_reads_only_its_threads_by_index) | test(suggesting_reads_the_rank_index_in_order)'

# "The timing part takes the median of several runs, and its budget leaves headroom for a shared
# 4-core runner. The PR states the measured median on CI."
# Each perf test prints its medians; --success-output shows them in the CI log.
cargo nextest run -p mail-store --retries 0 --success-output immediate \
  -E 'test(/(^|::)perf_lists_/) | test(perf_suggests_among_20000_contacts)'

# "It passes 10 times in a row on CI, run with nextest `--retries 0`."
for run in $(seq 1 10); do
  echo "perf run $run of 10"
  cargo nextest run -p mail-store --retries 0 \
    -E 'test(/(^|::)perf_lists_/) | test(perf_suggests_among_20000_contacts)'
done
