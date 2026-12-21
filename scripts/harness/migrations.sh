#!/usr/bin/env bash
# Fails when two store migrations share a number: in this tree, or a migration the branch adds under a
# number origin/main has meanwhile given to a different file. A database that ran the other one would
# never run this one. Cheap, so the gate runs it before the build. Fix: `git fetch origin && git merge
# origin/main`, then renumber the branch's migration after main's last one.
set -uo pipefail
cd "$(git rev-parse --show-toplevel)"
dir=crates/store/migrations
fail=0
for num in $(ls "$dir" | cut -c1-4 | sort | uniq -d); do
  echo "migrations: number $num is taken by more than one file:"
  ls "$dir" | grep "^$num" | sed "s#^#  $dir/#"
  echo "  Renumber the branch's migration after the last one."
  fail=1
done
if git rev-parse -q --verify origin/main >/dev/null; then
  base=$(git merge-base HEAD origin/main)
  for added in $(git diff --diff-filter=A --name-only "$base" HEAD -- "$dir"); do
    num=$(basename "$added" | cut -c1-4)
    theirs=$(git ls-tree --name-only origin/main "$dir/" | grep "^$dir/$num" | grep -vx "$added")
    if [ -n "$theirs" ]; then
      echo "migrations: $added takes number $num, which origin/main already gave to $theirs."
      echo "  Merge origin/main and renumber it after main's last migration."
      fail=1
    fi
  done
else
  echo "migrations: no origin/main, only checked this tree"
fi
[ $fail = 0 ] && echo "migrations: clean"
exit $fail
