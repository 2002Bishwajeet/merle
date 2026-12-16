#!/usr/bin/env bash
# Fails when the branch can't land on today's origin/main: a merge conflict, or a store migration
# whose number main has meanwhile given to a different file. Fix: `git fetch origin && git merge
# origin/main`, resolve, and renumber the branch's migration after main's last one.
set -uo pipefail
cd "$(git rev-parse --show-toplevel)"
git rev-parse -q --verify origin/main >/dev/null || { echo "main-sync: no origin/main, skipped"; exit 0; }
fail=0
if ! conflicts=$(git merge-tree --write-tree --name-only --no-messages HEAD origin/main 2>&1); then
  echo "main-sync: the branch conflicts with origin/main in:"
  tail -n +2 <<<"$conflicts" | sed 's/^/  /'
  echo "  Merge origin/main into the branch and resolve before anything else."
  fail=1
fi
dir=crates/store/migrations
base=$(git merge-base HEAD origin/main)
for added in $(git diff --diff-filter=A --name-only "$base" HEAD -- "$dir"); do
  num=$(basename "$added" | cut -c1-4)
  theirs=$(git ls-tree --name-only origin/main "$dir/" | grep "/$num" | grep -vx "$added")
  if [ -n "$theirs" ]; then
    echo "main-sync: $added takes number $num, which origin/main already gave to $theirs."
    echo "  A database that ran main's $num would never run this one. Renumber it after main's last migration."
    fail=1
  fi
done
[ $fail = 0 ] && echo "main-sync: clean"
exit $fail
