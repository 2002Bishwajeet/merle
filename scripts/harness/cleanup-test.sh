#!/usr/bin/env bash
# Runs cleanup.sh against a throwaway repo: worktrees locked by a dead pid, or by a reused pid whose
# start time no longer matches, are removed (their branches kept); a live holder's worktree is kept, and so
# is a dead holder's on a detached HEAD with a commit no remote has.
set -euo pipefail
cleanup=$(cd "$(dirname "$0")" && pwd)/cleanup.sh
tmp=$(mktemp -d)
sleep 600 & live=$!
trap 'kill $live 2>/dev/null; rm -rf "$tmp"' EXIT
export HOME=$tmp/home CARGO_TARGET_DIR=$tmp/target GIT_CONFIG_NOSYSTEM=1
export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@t GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@t
unset GH_TOKEN GITHUB_TOKEN
mkdir "$HOME"
git init -q --bare -b main "$tmp/origin.git"
git clone -q "$tmp/origin.git" "$tmp/repo" 2>/dev/null
cd "$tmp/repo"
git commit -q --allow-empty -m init && git push -q origin HEAD:main
bash -c 'exit 0' & dead=$!; wait $dead
start() { sed 's/.*) //' "/proc/$1/stat" | cut -d' ' -f20; }
add() {
  git worktree add -q -b "agent/$1" ".claude/worktrees/$1" main
  git -C ".claude/worktrees/$1" commit -q --allow-empty -m "$1"
  git -C ".claude/worktrees/$1" push -q origin "agent/$1"
  git worktree lock --reason "claude agent $1 (pid $2 start $3)" ".claude/worktrees/$1"
  find ".claude/worktrees/$1" -exec touch -h -d '3 hours ago' {} +
}
add live "$live" "$(start "$live")"
add dead "$dead" 1
add reused "$live" 1
add detached "$dead" 1
git -C .claude/worktrees/detached checkout -q --detach
git -C .claude/worktrees/detached commit -q --allow-empty -m unpushed
find .claude/worktrees/detached -exec touch -h -d '3 hours ago' {} +
"$cleanup" "$tmp/repo" >/dev/null 2>&1
fail=0
check() { if eval "$2"; then echo "ok   $1"; else echo "FAIL $1"; fail=1; fi; }
check "live holder's worktree kept" '[ -d .claude/worktrees/live ]'
check "dead holder's worktree removed" '[ ! -d .claude/worktrees/dead ]'
check "reused pid's worktree removed" '[ ! -d .claude/worktrees/reused ]'
check "detached HEAD with an unpushed commit kept" '[ -d .claude/worktrees/detached ]'
check "removed worktrees' branches kept" 'git rev-parse -q --verify agent/dead >/dev/null && git rev-parse -q --verify agent/reused >/dev/null'
exit $fail
