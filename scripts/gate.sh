#!/usr/bin/env bash
# The definition of done. Runs every check, records each exit code in .harness/gate.json,
# prints a one-line verdict per check and the tail of each failure, and exits non-zero if any failed.
#   scripts/gate.sh            all checks
#   scripts/gate.sh -p <crate> clippy/tests for one crate only (fmt, deny and diff guard still run)
#   scripts/gate.sh --changed  clippy/tests only for the crates scripts/affected.sh lists (touched crates and
#                              their dependents; all on workspace-wide changes; none for docs/scripts).
#                              PR CI and the local default; pushes to main run everything.
set -uo pipefail
cd "$(git rev-parse --show-toplevel)"
scope=(--workspace)
[ "${1:-}" = -p ] && scope=(-p "$2")
if [ "${1:-}" = --changed ]; then
  affected=$(scripts/affected.sh)
  case $affected in
    ALL) ;;
    "") scope=() ;;
    *) scope=(); for p in $affected; do scope+=(-p "$p"); done ;;
  esac
fi
# The patched copies in third_party/ aren't workspace members, so `--workspace` would leave their tests out.
tests=("${scope[@]}")
if [ "${scope[0]:-}" = --workspace ]; then
  members=$(cargo metadata --format-version 1 --no-deps | python3 -c 'import json, sys; print(*(p["name"] for p in json.load(sys.stdin)["packages"]))') || exit 1
  tests=(); for p in $members; do tests+=(-p "$p"); done
  redgreen=("${tests[@]}")
  for d in third_party/*/; do
    [ -d "$d" ] || continue
    tests+=(-p "$(basename "$d")")
    # A copy brings the tests it was published with. They pass on a base that takes the crate from crates.io too, so
    # red/green asks only about the copies with a test target of ours.
    if grep -q '^\[\[test\]\]' "$d/Cargo.toml"; then redgreen+=(-p "$(basename "$d")"); fi
  done
fi
# Red/green (the diff guard's redgreen.command) builds only these crates, on the branch and on the base commit.
export GATE_SCOPE="${redgreen[*]:-${tests[*]}}"
mkdir -p .harness/gate
sha=$(git rev-parse --short HEAD)
results=()
fail=0
# GATE_PART=lint runs everything but the tests, GATE_PART=test only the tests and the branch's acceptance contract (CI
# runs them as parallel jobs).
check() {
  local name=$1; shift
  case ${GATE_PART:-all} in lint) [ "$name" = test ] && return ;; test) [[ $name != test && $name != verify ]] && return ;; esac
  local log=.harness/gate/$name.log
  "$@" >"$log" 2>&1
  local code=$?
  results+=("{\"check\":\"$name\",\"exit\":$code}")
  if [ $code = 0 ]; then echo "PASS $name"; else
    echo "FAIL $name (exit $code) — last lines of $log:"; tail -25 "$log" | sed 's/^/    /'; fail=1
  fi
}
check migrations scripts/harness/migrations.sh
check migrations-test scripts/harness/migrations-test.sh
check manifest-test scripts/release/manifest-test.sh
check alpha-channel-test scripts/release/alpha-channel-test.sh
check channels-test scripts/release/channels-test.sh
check rss-test scripts/rss-test.sh
check patches scripts/harness/patches.sh
check patches-test scripts/harness/patches-test.sh
check fmt cargo fmt --all -- --check
if [ ${#scope[@]} = 0 ]; then echo "SKIP clippy, test (no crate affected)"; else
  check clippy cargo clippy "${scope[@]}" --all-targets --locked -- -D warnings
  # Off CI, skip the GUI crates' tests: linking their debug test binaries swaps a 16 GB machine
  # until the OOM killer takes the desktop. The PR's CI runs them; clippy still checks them here.
  if [ -z "${CI:-}" ]; then
    gui=(app mail-render)
    kept=(); for ((i = 0; i < ${#tests[@]}; i += 2)); do
      [[ " ${gui[*]} " = *" ${tests[i+1]} "* ]] || kept+=(-p "${tests[i+1]}")
    done; tests=("${kept[@]}")
  fi
  if [ ${#tests[@]} = 0 ]; then echo "SKIP test (GUI crates only; CI runs them)"
  else
    # perf_* tests assert wall-clock budgets; a loaded local machine fails them without a regression.
    [ -z "${CI:-}" ] && tests+=(-E 'not test(/(^|::)perf_/)')
    check test cargo nextest run "${tests[@]}" --locked --no-tests=warn
  fi
fi
# The branch's acceptance contract, when it has one: verify.sh on its trail ref, which the harness pushes before the
# branch. It runs here, after the suite, with the test binaries built (gate.contract in .harness/config.toml). `ergane
# ci-gate` compares the hash with the trail's and reads the output for blocks that ran no tests.
contract=
if [ -n "${CI:-}" ] && [ "${GATE_PART:-all}" != lint ] && [ "${GITHUB_EVENT_NAME:-}" != push ]; then
  trail=refs/ergane/trail/${GITHUB_HEAD_REF:-${GITHUB_REF_NAME:-}}
  git ls-remote --exit-code origin "$trail" > /dev/null; code=$?
  if [ $code = 2 ]; then : # no trail: not a harness branch
  elif [ $code != 0 ] || ! git fetch -q --depth 1 origin "$trail"; then
    check verify bash -c 'echo "could not read the trail ref from origin"; exit 1'
  elif ! contract=$(git rev-parse -q --verify FETCH_HEAD:verify.sh); then echo "SKIP verify (no contract on the trail)"
  else
    # Through run_contract, so a script that can't be written fails instead of running as an empty one.
    run_contract() { git show "$contract" > .harness/gate/contract.sh && bash .harness/gate/contract.sh; }
    check verify run_contract
    echo "contract-log-begin $contract"; cat .harness/gate/verify.log; printf '\ncontract-log-end %s\n' "$contract"
  fi
fi
check deny cargo deny --log-level error check
check boundaries scripts/harness/boundaries.sh
check pinned-actions scripts/harness/pinned-actions.sh
# Main sync and the diff guard are Ergane's (private, never committed here): CI fetches them into ERGANE_BIN; locally
# they come from the installed plugin.
ergane_run=${XDG_DATA_HOME:-$HOME/.local/share}/ergane/bin/ergane-run
if [ -n "${ERGANE_BIN:-}" ]; then ergane=("$ERGANE_BIN/ergane")
elif [ -x "$ergane_run" ]; then ergane=("$ergane_run")
elif command -v ergane >/dev/null; then ergane=(ergane)
else ergane=(); fi
if [ ${#ergane[@]} = 0 ]; then
  case ${GATE_PART:-all} in test) ;; *) echo "SKIP main-sync, diff-guard (Ergane's helpers unavailable: no ERGANE_BIN, as on fork PRs, and no installed Ergane plugin)" ;; esac
else
  check main-sync "${ergane[@]}" main-sync
  check diff-guard "${ergane[@]}" diff-guard
fi
printf '{"sha":"%s","pass":%s,"contract":"%s","checks":[%s]}\n' "$sha" "$([ $fail = 0 ] && echo true || echo false)" "$contract" "$(IFS=,; echo "${results[*]}")" > .harness/gate.json
cat .harness/gate.json
exit $fail
