#!/usr/bin/env bash
# Fails when the branch adds ways to make checks pass without doing the work: ignored or deleted
# tests, todo!/unimplemented!/dbg!, or new clippy/lint suppressions. A line ending in
# `// guard: <reason>` is allowed through (the reason shows up in review). On agent branches it also
# fails when an accepted decision (docs/adr/*, docs/SPEC.md) is edited: those change in owner-approved
# docs PRs, never to make a feature branch agree with itself.
set -uo pipefail
base=$(git merge-base HEAD origin/main 2>/dev/null) || exit 0
added=$(git diff "$base"...HEAD -U0 -- '*.rs' | grep -E '^\+[^+]' | grep -v '// guard:')
bad=$(grep -nE '#\[ignore|todo!\(|unimplemented!\(|dbg!\(|#!?\[(allow|expect)\((clippy|dead_code|unused)' <<<"$added")
deleted_tests=$(git diff "$base"...HEAD --diff-filter=D --name-only | grep -E '(^|/)tests?/|_test\.rs$')
removed_test_fns=$(git diff "$base"...HEAD -U0 -- '*.rs' | grep -cE '^-\s*#\[(tokio::|gpui::|gpui_kit::)?test')
added_test_fns=$(git diff "$base"...HEAD -U0 -- '*.rs' | grep -cE '^\+\s*#\[(tokio::|gpui::|gpui_kit::)?test')
branch=${GITHUB_HEAD_REF:-${GITHUB_REF_NAME:-$(git branch --show-current)}}
decisions=""
[[ $branch == agent/* ]] && decisions=$(git diff "$base"...HEAD --diff-filter=MDR --name-only -- docs/adr docs/SPEC.md)
fail=0
[ -n "$bad" ] && { echo "diff-guard: added suppressions/placeholders:"; echo "$bad"; fail=1; }
[ -n "$deleted_tests" ] && { echo "diff-guard: deleted test files:"; echo "$deleted_tests"; fail=1; }
[ "$removed_test_fns" -gt "$added_test_fns" ] && { echo "diff-guard: removes $removed_test_fns test fns, adds $added_test_fns"; fail=1; }
[ -n "$decisions" ] && { echo "diff-guard: edits accepted decisions (owner-approved docs PRs only):"; echo "$decisions"
  echo "  Revert them. If the issue and the ADR/SPEC disagree, follow the issue and name the conflict in your summary."; fail=1; }
[ $fail = 0 ] && echo "diff-guard: clean"
exit $fail
