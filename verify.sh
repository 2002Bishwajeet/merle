#!/usr/bin/env bash
set -euo pipefail
[ ! -f "$(dirname "$0")/lane" ] || [ -n "${ERGANE_THROTTLED:-}" ] || { echo "verify.sh runs only through the throttle here: <ergane>/bin/throttle.sh bash .harness/verify.sh" >&2; exit 2; }

# "`compose::tests::a_refusal_stays_when_sending_turns_the_typed_address_into_a_chip` passes 20 runs in a row:
# `scripts/harness/rerun-test.sh 'compose::tests::a_refusal_stays_when_sending_turns_the_typed_address_into_a_chip'`"
for run in $(seq 20); do
  echo "run $run of 20"
  scripts/harness/rerun-test.sh 'compose::tests::a_refusal_stays_when_sending_turns_the_typed_address_into_a_chip'
done
