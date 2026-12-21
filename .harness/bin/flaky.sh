#!/usr/bin/env bash
# Flaky-test quarantine. ci-gate.sh runs it when CI fails; the lander uses --names. Run it in the branch's worktree.
#   flaky.sh <test>…     rerun each failing test on origin/<default branch> and once more on HEAD (flaky.rerun,
#                        {test} replaced by the name, through throttle.sh). A test that passes on the rerun (flip)
#                        or fails on the base too (base) isn't this PR's fault: it is recorded in .harness/flaky.tsv
#                        of the main checkout (time, test, kind, branch, sha, repair issue) and gets one repair issue (issue-create). Prints `test<TAB>kind`,
#                        kind flip, base or real. Exit 0 when none is real, 1 when one is, 2 when flaky.rerun is unset.
#   flaky.sh --names     test names in the log on stdin (flaky.test_pattern, first capture group), one per line
# The repair issue says to fix the test or the code; never to weaken an assertion, skip or delete the test.
set -uo pipefail
. "$(dirname "$(readlink -f "$0")")/lib.sh"
ergane_enter
if [ "${1:-}" = --names ]; then
  [ -n "$C_flaky_test_pattern" ] || exit 0
  node -e 'const re = new RegExp(process.argv[1]); let s = ""; process.stdin.on("data", (d) => (s += d)).on("end", () => {
    const names = s.split("\n").map((l) => re.exec(l)?.[1]).filter(Boolean); console.log([...new Set(names)].join("\n")); })' "$C_flaky_test_pattern" | sed '/^$/d'
  exit 0
fi
[ -n "$C_flaky_rerun" ] || { echo "flaky: flaky.rerun is unset; skipped" >&2; exit 2; }
[ $# -gt 0 ] || exit 0
root=$(ergane_main_root) here=$PWD branch=$(git branch --show-current) sha=$(git rev-parse --short=7 HEAD)
git fetch -q origin "$C_default_branch" 2>/dev/null
dir=$(mktemp -d)
trap 'git -C "$here" worktree remove -f -f "$dir/base" 2>/dev/null; rm -rf "$dir"; git -C "$here" worktree prune' EXIT
git worktree add -q --detach "$dir/base" "origin/$C_default_branch" || { echo "flaky: could not check out origin/$C_default_branch" >&2; exit 2; }
passes() { (cd "$1" && "$ERGANE_BIN/throttle.sh" bash -c "${C_flaky_rerun//\{test\}/$2}") >/dev/null 2>&1; }
real=0
for t in "$@"; do
  if ! passes "$dir/base" "$t"; then kind=base
  elif passes "$here" "$t"; then kind=flip
  else kind=real; real=1; fi
  printf '%s\t%s\n' "$t" "$kind"
  [ "$kind" = real ] && continue
  url=$(awk -F'\t' -v t="$t" '$2 == t && $6 != "" { u = $6 } END { print u }' "$root/.harness/flaky.tsv" 2>/dev/null)
  if [ -z "$url" ]; then
    cmd=${C_flaky_rerun//\{test\}/$t}
    why="it failed on CI for $branch, then passed when rerun"; [ "$kind" = base ] && why="it fails on $C_default_branch too"
    url=$("$ERGANE_BIN/issue-create" --title "Repair flaky test $t" \
      --goal "\`$t\` is quarantined because $why ($(date +%F)). Its failures no longer count against PRs, so repair it by $(ergane_date_fmt $(( $(date +%s) + 7 * 86400 )) %F): find why it is nondeterministic or broken and fix the test or the code under test." \
      --criterion "\`$t\` passes 20 runs in a row: \`$cmd\`" --verify "$cmd" \
      --stop "Never weaken an assertion, skip or delete the test, or widen a timeout to hide the problem. If the code under test is wrong, fix the code." 2>/dev/null | tail -1)
  fi
  printf '%s\t%s\t%s\t%s\t%s\t%s\n' "$(ergane_now_iso)" "$t" "$kind" "$branch" "$sha" "$url" >> "$root/.harness/flaky.tsv"
done
exit $real
