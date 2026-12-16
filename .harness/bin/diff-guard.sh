#!/usr/bin/env bash
# Fails when the branch adds ways to make checks pass without doing the work: deleted test files, fewer
# test functions than before, or added lines matching diff_guard.forbidden (skips, placeholders, lint
# suppressions) in diff_guard.files. A line containing `guard: <reason>` is let through (the reason shows up
# in review). On harness branches (branch_prefix) it also fails when a diff_guard.protected path (accepted
# decisions, the spec) is edited: those change in owner-approved PRs, never to make a branch agree with itself.
set -uo pipefail
. "$(dirname "$(readlink -f "$0")")/lib.sh"
ergane_enter
base=$(git merge-base HEAD "origin/$C_default_branch" 2>/dev/null) || { echo "diff-guard: no origin/$C_default_branch, skipped"; exit 0; }
files=("${C_diff_guard_files[@]}")
[ ${#files[@]} = 0 ] && files=(.)
fail=0
if [ -n "$C_diff_guard_forbidden" ]; then
  added=$(git diff "$base"...HEAD -U0 -- "${files[@]}" | grep -E '^\+[^+]' | grep -v 'guard:')
  bad=$(grep -nE -- "$C_diff_guard_forbidden" <<<"$added")
  [ -n "$bad" ] && { echo "diff-guard: added suppressions/placeholders:"; echo "$bad"; fail=1; }
fi
deleted_tests=$(git diff "$base"...HEAD --diff-filter=D --name-only | grep -E -- "$C_diff_guard_test_files")
[ -n "$deleted_tests" ] && { echo "diff-guard: deleted test files:"; echo "$deleted_tests"; fail=1; }
if [ -n "$C_diff_guard_test_fn" ]; then
  diff=$(git diff "$base"...HEAD -U0 -- "${files[@]}")
  removed=$(grep -E '^-[^-]' <<<"$diff" | cut -c2- | grep -cE -- "$C_diff_guard_test_fn")
  added_fns=$(grep -E '^\+[^+]' <<<"$diff" | cut -c2- | grep -cE -- "$C_diff_guard_test_fn")
  [ "$removed" -gt "$added_fns" ] && { echo "diff-guard: removes $removed test functions, adds $added_fns"; fail=1; }
fi
branch=${GITHUB_HEAD_REF:-${GITHUB_REF_NAME:-$(git branch --show-current)}}
if [[ $branch == "$C_branch_prefix"* ]] && [ ${#C_diff_guard_protected[@]} -gt 0 ]; then
  decisions=$(git diff "$base"...HEAD --diff-filter=MDR --name-only -- "${C_diff_guard_protected[@]}")
  [ -n "$decisions" ] && { echo "diff-guard: edits accepted decisions (owner-approved PRs only):"; echo "$decisions"
    echo "  Revert them. If the issue and the decision disagree, follow the issue and name the conflict in your summary."; fail=1; }
fi
[ $fail = 0 ] && echo "diff-guard: clean"
exit $fail
