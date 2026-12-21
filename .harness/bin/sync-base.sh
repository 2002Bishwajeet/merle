#!/usr/bin/env bash
# Brings a branch up to date with origin/<default branch> without an agent. Run it in the branch's worktree.
#   sync-base.sh [--push-to <branch>]     (--push-to: push a detached checkout to that branch, as the lander does)
# It merges the base. A conflict only in sync.lockfiles is resolved by taking the base's copy and running the
# entry's regen command. Then it runs gate.autofix, commits what changed, and pushes.
#   exit 0   up to date, or merged and pushed
#   exit 3   a real conflict (files listed); the merge is aborted and nothing is pushed
#   exit 2   not runnable here (no branch, uncommitted changes, autofix or push failed)
set -uo pipefail
. "$(dirname "$(readlink -f "$0")")/lib.sh"
ergane_enter
target=$(git branch --show-current)
[ "${1:-}" = --push-to ] && target=${2:-}
[ -n "$target" ] || { echo "sync-base: no branch to push; check one out or pass --push-to" >&2; exit 2; }
[ -n "$(git status --porcelain --untracked-files=no)" ] && { echo "sync-base: commit first" >&2; exit 2; }
base=origin/$C_default_branch
git fetch -q origin "$C_default_branch" || { echo "sync-base: could not fetch $base" >&2; exit 2; }
if git merge-base --is-ancestor "$base" HEAD; then echo "sync-base: up to date with $base"; exit 0; fi
if ! git merge -q --no-edit "$base" >/dev/null 2>&1; then
  locks=$(for entry in "${C_sync_lockfiles[@]}"; do jq -r .path <<<"$entry"; done)
  left=$(git diff --name-only --diff-filter=U | grep -vxF -f <(printf '%s\n' "$locks") || true)
  if [ -n "$left" ]; then
    git merge --abort
    echo "sync-base: real conflict with $base in:"; sed 's/^/  /' <<<"$left"; exit 3
  fi
  resolved=()
  for entry in "${C_sync_lockfiles[@]}"; do
    path=$(jq -r .path <<<"$entry") regen=$(jq -r '.regen // empty' <<<"$entry")
    git diff --name-only --diff-filter=U | grep -qxF "$path" || continue
    git checkout -q "$base" -- "$path" && { [ -z "$regen" ] || bash -c "$regen" >/dev/null 2>&1; } && git add "$path" \
      || { git merge --abort; echo "sync-base: regenerating $path failed ($regen)" >&2; exit 3; }
    resolved+=("$path")
  done
  git commit -q --no-edit || { git merge --abort; echo "sync-base: could not commit the merge" >&2; exit 2; }
  echo "sync-base: merged $base; regenerated ${resolved[*]}"
else
  echo "sync-base: merged $base"
fi
for fix in "${C_gate_autofix[@]}"; do bash -c "$fix" || { echo "sync-base: '$fix' failed" >&2; exit 2; }; done
if [ -n "$(git status --porcelain --untracked-files=no)" ]; then
  git commit -qam "$C_gate_autofix_message" && echo "sync-base: committed autofix changes"
fi
git push -q origin "HEAD:refs/heads/$target" 2>&1 | grep -v '^remote:' >&2
[ "${PIPESTATUS[0]}" = 0 ] || { echo "sync-base: push to $target failed" >&2; exit 2; }
echo "sync-base: pushed $target"
