#!/usr/bin/env bash
# The full gate, run on GitHub instead of this machine: runs cargo fmt (committing any changes), pushes the
# current branch, starts CI on it (gate + ui jobs, the same ones a PR gets, GUI tests included) and waits.
# Writes .harness/gate.json like scripts/gate.sh and prints each failing job's FAIL lines.
#   exit 0   CI passed          exit 1   CI failed (see the FAIL lines), or migrations.sh failed before the push
#   exit 75  CI still running after ~9 min: run this again; it picks up the same run, it doesn't start another.
set -uo pipefail
cd "$(git rev-parse --show-toplevel)"
R=2002Bishwajeet/rust-mail
branch=$(git branch --show-current)
case $branch in ""|main) echo "ci-gate: run it on a feature branch" >&2; exit 2 ;; esac
# Every exit before CI's result is in must leave a failing gate.json, never one from an earlier run.
mkdir -p .harness
echo "{\"sha\":\"$(git rev-parse --short=7 HEAD)\",\"pass\":false,\"checks\":[{\"check\":\"ci-gate\",\"exit\":2}],\"where\":\"ci\"}" > .harness/gate.json
[ -n "$(git status --porcelain --untracked-files=no)" ] && { echo "ci-gate: commit first; CI checks what is committed" >&2; exit 2; }
# A formatting slip shouldn't cost a CI round: format and commit the fix-up before pushing.
cargo fmt --all || { echo "ci-gate: cargo fmt failed; fix the syntax error it printed" >&2; exit 2; }
if [ -n "$(git status --porcelain --untracked-files=no)" ]; then
  git commit -qam "style: cargo fmt" || { git diff | git apply -R; echo "ci-gate: could not commit the cargo fmt changes; run this again" >&2; exit 2; }
  echo "ci-gate: committed cargo fmt changes"
fi
sha=$(git rev-parse HEAD)
git fetch -q origin main
out=$(scripts/harness/migrations.sh 2>&1) || { echo "FAIL migrations (exit 1):"; sed 's/^/    /' <<<"$out"
  printf '{"sha":"%s","pass":false,"checks":[{"check":"migrations","exit":1}],"where":"local"}\n' "${sha:0:7}" > .harness/gate.json
  echo "ci-gate: CI was not started" >&2; exit 1; }
git push -q origin "HEAD:refs/heads/$branch" 2>&1 | grep -v '^remote:' >&2
# Newer gh refuses to print logs with colour codes unless told to; older gh has no such flag.
esc=; gh api --help 2>/dev/null | grep allow-escape-sequences >/dev/null && esc=--allow-escape-sequences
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
fail=0; parts=()
while read -r name conclusion job; do
  echo "$name: $conclusion"
  log=$(gh api $esc "repos/$R/actions/jobs/$job/logs" 2>/dev/null | sed -E 's/^[0-9T:.Z-]+ //; s/\x1b\[[0-9;]*m//g')
  # gate.sh prints its JSON last; jobs without one (ui) count as a single check.
  part=$(grep -E '^\{"sha":' <<<"$log" | tail -1)
  [ "$conclusion" = success ] || [ "$conclusion" = skipped ] || { fail=1
    grep -nE '^(FAIL|PASS|SKIP) |^ +FAIL \[|panicked at|^error(\[|:)|^\[ui-check\]|budget|exceeded' <<<"$log" | head -60 | sed 's/^/    /'; }
  parts+=("$name" "$conclusion" "${part:-}")
done < <(gh api "repos/$R/actions/runs/$id/jobs" --jq '.jobs[] | "\(.name) \(.conclusion) \(.id)"')
python3 - "${sha:0:7}" "$fail" "${parts[@]}" > .harness/gate.json <<'PY'
import json, sys
sha, fail, rest = sys.argv[1], sys.argv[2] == "1", sys.argv[3:]
checks = []
for name, conclusion, part in zip(rest[0::3], rest[1::3], rest[2::3]):
    if part:
        checks += json.loads(part)["checks"]
    elif conclusion != "skipped":
        checks.append({"check": name, "exit": 0 if conclusion == "success" else 1})
print(json.dumps({"sha": sha, "pass": not fail, "checks": checks, "where": "ci"}, separators=(",", ":")))
PY
cat .harness/gate.json
exit $fail
