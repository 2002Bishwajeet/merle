#!/usr/bin/env bash
set -euo pipefail
[ ! -f "$(dirname "$0")/lane" ] || [ -n "${ERGANE_THROTTLED:-}" ] || { echo "verify.sh runs only through the throttle here: <ergane>/bin/throttle.sh bash .harness/verify.sh" >&2; exit 2; }
# "`new_mail_is_filed_by_the_headers_and_markup_the_server_holds` passes 20 runs in a row: `scripts/harness/rerun-test.sh 'new_mail_is_filed_by_the_headers_and_markup_the_server_holds'`"
# A SKIP line means the fixture never ran, so that run proves nothing.
log=$(mktemp)
for run in $(seq 20); do
  scripts/harness/rerun-test.sh 'new_mail_is_filed_by_the_headers_and_markup_the_server_holds' >"$log" 2>&1 || { cat "$log"; exit 1; }
  if grep -q 'SKIP:' "$log"; then cat "$log"; exit 1; fi
  echo "run $run passed"
done
rm -f "$log"
