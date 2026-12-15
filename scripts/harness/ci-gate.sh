#!/usr/bin/env bash
# The full gate, run on GitHub instead of this machine: pushes the current branch, starts CI on it
# (gate + ui jobs, the same ones a PR gets, GUI tests included) and waits. Writes .harness/gate.json like
# scripts/gate.sh and prints each failing job's FAIL lines.
#   exit 0   CI passed          exit 1   CI failed (see the FAIL lines)
#   exit 75  CI still running after ~9 min: run this again; it picks up the same run, it doesn't start another.
set -uo pipefail
cd "$(git rev-parse --show-toplevel)"
R=2002Bishwajeet/rust-mail
branch=$(git branch --show-current)
case $branch in ""|main) echo "ci-gate: run it on a feature branch" >&2; exit 2 ;; esac
[ -n "$(git status --porcelain --untracked-files=no)" ] && { echo "ci-gate: commit first; CI checks what is committed" >&2; exit 2; }
sha=$(git rev-parse HEAD)
git push -q origin "HEAD:refs/heads/$branch" 2>&1 | grep -v '^remote:' >&2
run_id() { gh api "repos/$R/actions/runs?branch=$branch&event=workflow_dispatch&head_sha=$sha&per_page=1" --jq '.workflow_runs[0].id // empty' 2>/dev/null; }
id=$(run_id)
if [ -z "$id" ]; then
  gh workflow run ci.yml -R "$R" --ref "$branch" >/dev/null || { echo "ci-gate: could not start CI" >&2; exit 2; }
  for _ in $(seq 1 24); do sleep 5; id=$(run_id); [ -n "$id" ] && break; done
  [ -z "$id" ] && { echo "ci-gate: CI did not start; run this again" >&2; exit 75; }
fi
echo "ci-gate: CI run https://github.com/$R/actions/runs/$id for $branch @ ${sha:0:7}"
for _ in $(seq 1 18); do
  [ "$(gh api "repos/$R/actions/runs/$id" --jq .status)" = completed ] && break
  sleep 30
done
[ "$(gh api "repos/$R/actions/runs/$id" --jq .status)" = completed ] || { echo "ci-gate: still running; run this again to keep waiting (same run)"; exit 75; }
mkdir -p .harness
fail=0; gate_json=; ui=0
while read -r name conclusion job; do
  echo "$name: $conclusion"
  log=$(gh api "repos/$R/actions/jobs/$job/logs" 2>/dev/null | sed -E 's/^[0-9T:.Z-]+ //')
  [ "$name" = gate ] && gate_json=$(grep -E '^\{"sha":' <<<"$log" | tail -1)
  if [ "$conclusion" != success ] && [ "$conclusion" != skipped ]; then
    fail=1; [ "$name" = ui ] && ui=1
    grep -nE '^(FAIL|PASS|SKIP) |^ +FAIL \[|panicked at|^error(\[|:)|^\[ui-check\]|budget|exceeded' <<<"$log" | head -60 | sed 's/^/    /'
  fi
done < <(gh api "repos/$R/actions/runs/$id/jobs" --jq '.jobs[] | "\(.name) \(.conclusion) \(.id)"')
python3 - "$gate_json" "$ui" "$fail" "${sha:0:7}" > .harness/gate.json <<'PY'
import json, sys
raw, ui, fail, sha = sys.argv[1], sys.argv[2] == "1", sys.argv[3] == "1", sys.argv[4]
g = json.loads(raw) if raw else {"sha": sha, "checks": [{"check": "gate", "exit": 1 if fail else 0}]}
g["checks"].append({"check": "ui", "exit": 1 if ui else 0})
g["pass"] = not fail
g["where"] = "ci"
print(json.dumps(g, separators=(",", ":")))
PY
cat .harness/gate.json
exit $fail
