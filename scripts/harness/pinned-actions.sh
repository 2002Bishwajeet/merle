#!/usr/bin/env bash
# Fails when a workflow uses an action by a movable tag or branch instead of a full commit SHA (#402): a retagged
# action runs new code in a job that may hold secrets. Local `./` actions are exempt. Dependabot bumps the pins.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
bad=$(grep -nE '^[[:space:]]*(-[[:space:]]+)?uses:' .github/workflows/*.yml .github/workflows/*.yaml 2>/dev/null |
  grep -vE 'uses:[[:space:]]*["'\'']?(\./|[^@[:space:]]+@[0-9a-f]{40}([[:space:]"'\'']|$))' || true)
if [ -n "$bad" ]; then
  echo "Actions not pinned to a full commit SHA (use owner/repo@<40-hex sha> # vX.Y.Z):"
  echo "$bad"
  exit 1
fi
echo "every action is pinned to a commit SHA"
