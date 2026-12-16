#!/usr/bin/env bash
# Fails when the branch conflicts with today's origin/main. Fix: `git fetch origin && git merge
# origin/main` and resolve. Migration-number collisions are scripts/harness/migrations.sh's job.
set -uo pipefail
cd "$(git rev-parse --show-toplevel)"
git rev-parse -q --verify origin/main >/dev/null || { echo "main-sync: no origin/main, skipped"; exit 0; }
if ! conflicts=$(git merge-tree --write-tree --name-only --no-messages HEAD origin/main 2>&1); then
  echo "main-sync: the branch conflicts with origin/main in:"
  tail -n +2 <<<"$conflicts" | sed 's/^/  /'
  echo "  Merge origin/main into the branch and resolve before anything else."
  exit 1
fi
echo "main-sync: clean"
