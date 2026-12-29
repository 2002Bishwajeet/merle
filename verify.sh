#!/usr/bin/env bash
set -euo pipefail
[ ! -f "$(dirname "$0")/lane" ] || [ -n "${ERGANE_THROTTLED:-}" ] || { echo "verify.sh runs only through the throttle here: <ergane>/bin/throttle.sh bash .harness/verify.sh" >&2; exit 2; }
cd "$(git rev-parse --show-toplevel)"

# "Criterion benches: parse 1,000 messages, FTS search on 10k/100k, sync 2,000 envelopes from the fixture, list scroll
# frame time (GPUI test context)."
# Criterion runs each bench once under nextest. One command per bench, so that a bench that is gone fails here.
cargo nextest run --workspace --locked --bench parse -E 'test(=parse/1000_messages)'
cargo nextest run --workspace --locked --bench search -E 'test(/^search_10000\//)'
cargo nextest run --workspace --locked --bench search -E 'test(=search_100000/three_words)'
cargo nextest run --workspace --locked --bench fixture_envelopes -E 'test(=sync/2000_envelopes)'
cargo nextest run --workspace --locked --bench scroll -E 'test(=scroll/10000_messages)'

# "`scripts/bench/rss.sh` measures idle RSS of rust-mail with the fixture mailbox + 10k generated messages, and of
# Thunderbird with the same account if `thunderbird` is installed (skipped otherwise; owner can run it)."
# This job has no display server: the ui job runs the same steps on the real window (scripts/ui/memory.sh). Here, that
# the script reads the mailbox from the fixture's own scripts, and that a missing Thunderbird is skipped.
bash -n scripts/bench/rss.sh
grep -q 'fill.sh 10000' scripts/bench/rss.sh
if ! command -v thunderbird >/dev/null; then
  out=$(scripts/bench/rss.sh thunderbird)
  grep -q '^SKIP thunderbird' <<<"$out"
fi

# "`docs/BENCHMARKS.md` records the method, machine and results, with a table to fill for Thunderbird."
for heading in Method Machine Results; do grep -qE "^#+ .*$heading" docs/BENCHMARKS.md; done
grep -qE '^\|.*Thunderbird' docs/BENCHMARKS.md
# Merle's own memory at rest is filled in: a row with a number of runs and a PSS.
if grep -q MERLE_RESULT docs/BENCHMARKS.md; then exit 1; fi
grep -qE '^\| [Mm]erle [^|]*\| [0-9]+ \| [0-9]' docs/BENCHMARKS.md

# "Report private memory and PSS as well as RSS (`rss.sh`), the same way Flectar publishes its ~20 MiB private figure."
scripts/rss-test.sh split
scripts/rss-test.sh processes

# "Return memory when sync goes quiet, when the UI is idle and when the window goes to the tray; release SQLite caches at
# the same points; handle the Linux memory-pressure signal."
cargo nextest run --workspace --locked -E 'test(an_account_in_step_gives_memory_back_once_it_is_quiet) | test(a_rested_window_gives_memory_and_the_page_cache_back) | test(memory_and_code_are_given_back_once_for_each_closing)'
cargo nextest run --workspace --locked -E 'test(a_shortage_of_memory_gives_it_back_at_once_and_once_for_repeated_warnings) | test(the_portals_low_memory_warning_is_heard)'
