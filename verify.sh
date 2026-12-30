#!/usr/bin/env bash
set -euo pipefail
[ ! -f "$(dirname "$0")/lane" ] || [ -n "${ERGANE_THROTTLED:-}" ] || { echo "verify.sh runs only through the throttle here: <ergane>/bin/throttle.sh bash .harness/verify.sh" >&2; exit 2; }

# "`the_worker_downloads_the_maildrop_and_polls_again_when_asked` passes 20 runs in a row:
# `scripts/harness/rerun-test.sh 'the_worker_downloads_the_maildrop_and_polls_again_when_asked'`"
log=$(mktemp)
trap 'rm -f "$log"' EXIT
for run in $(seq 20); do
  scripts/harness/rerun-test.sh 'the_worker_downloads_the_maildrop_and_polls_again_when_asked' >"$log" 2>&1 || { cat "$log"; exit 1; }
  # Without podman the fixture test skips and still passes.
  if grep -q SKIP "$log"; then cat "$log"; exit 1; fi
  echo "run $run passed: $(grep -E 'Summary' "$log")"
done
