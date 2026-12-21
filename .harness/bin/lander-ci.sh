#!/usr/bin/env bash
# The lander as a scheduled GitHub Actions job (templates/lander.yml, vendored into .harness/bin/): one lander per
# repo however many operators run Ergane. A runner starts empty, so the lander's files (landed.tsv, the rebase-cap
# counts, the owner-check markers, the last 2000 lines of lander.log for health.mjs) live in _lander/ on the
# ergane-state branch: restored first, saved back after. This run's log lines go to the job output.
#   lander-ci.sh [repo checkout]
set -uo pipefail
here=$(dirname "$(readlink -f "$0")")
cd "${1:-.}" || exit 2
mkdir -p .harness
node "$here/state.mjs" restore _lander .harness
seen=$(cat .harness/lander.log 2>/dev/null | wc -l)
"$here/lander.sh" .; code=$?
tail -n +"$((seen + 1))" .harness/lander.log 2>/dev/null
tail -n 2000 .harness/lander.log > .harness/lander.log.tmp 2>/dev/null && mv .harness/lander.log.tmp .harness/lander.log
shopt -s nullglob
node "$here/state.mjs" save _lander .harness/landed.tsv .harness/lander.log .harness/updates-* .harness/owner-rerun-* .harness/owner-reported-* .harness/main-red-reported || code=1
exit $code
