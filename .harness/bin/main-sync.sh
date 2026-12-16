#!/usr/bin/env bash
# Fails when the branch conflicts with today's origin/<default branch>. Fix: `git fetch origin && git merge
# origin/<default branch>` and resolve. Runs in the project's CI gate and in ci-gate.sh.
set -uo pipefail
. "$(dirname "$(readlink -f "$0")")/lib.sh"
ergane_enter
base=origin/$C_default_branch
git rev-parse -q --verify "$base" >/dev/null || { echo "main-sync: no $base, skipped"; exit 0; }
if ! conflicts=$(git merge-tree --write-tree --name-only --no-messages HEAD "$base" 2>&1); then
  echo "main-sync: the branch conflicts with $base in:"
  tail -n +2 <<<"$conflicts" | sed 's/^/  /'
  echo "  Merge $base into the branch and resolve before anything else."
  exit 1
fi
echo "main-sync: clean"
