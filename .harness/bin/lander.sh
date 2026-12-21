#!/usr/bin/env bash
# Lands harness PRs so no agent sits waiting on CI. Run by a timer every 2 minutes (timers.sh).
#   lander.sh [repo checkout]
# For each open PR labelled labels.harness_pr (not draft, hold, ci_failed or blocked):
#   checks still running, or a gate.ci_jobs check not reported yet  → leave it for the next tick
#   all green                → merge (merge.method; only when merge.auto), then clean up its worktree. It first
#                              updates the branch instead, but only when the base's changes since it branched overlap
#                              the PR's files or its issue's Touches: resources (overlap.mjs), or GitHub requires it
#   after 2 updates          → another needed update labels the PR hold and reports, so the colliding issues are
#                              serialised instead of rebased forever
#   updated, before merging  → its review key (reuse-key.mjs review: patch-id, criteria, contract) must match the PR
#                              body's `<!-- ergane:reviewed-patch-id X -->`; if it changed, or the marker is in the
#                              older patch-id-only format, label ci_failed with a `kind: review` comment so the
#                              workflow reviews it again
#   a check red              → comment the failing job's log tail and label ci_failed, so the next harness
#                              wave sends a fix agent; after merge.max_ci_rounds reds, label blocked
#   red only on quarantined tests (.harness/flaky.tsv) or merge.owner_checks → rerun once, then report; never
#                              a fix round
#   conflict                 → sync-base.sh in a temporary worktree (merge the base, regenerate lockfiles, autofix,
#                              push); only a real conflict is labelled ci_failed, with a `kind: conflict` comment
# Its comments start with `<!-- lander:ci-failed kind: <ci|conflict|review> -->`; only `kind: ci` counts as a CI round.
# It stops merging while CI on the default branch is red. Its lock is $ERGANE_LOCK_DIR (default /tmp)/ergane-lander-<owner>-<repo>.lock.
set -uo pipefail
. "$(dirname "$(readlink -f "$0")")/lib.sh"
ergane_enter "${1:-.}"
lock=${ERGANE_LOCK_DIR:-/tmp}/ergane-lander-${C_repo//\//-}.lock
ergane_lock "$lock" 0 || exit 0
trap 'rm -rf "$lock"' EXIT
R=$C_repo MAX=$C_merge_max_ci_rounds
MARK='<!-- lander:ci-failed'
mkdir -p .harness
note() { echo "$(ergane_now_iso) $*" >> .harness/lander.log; }
updates() { cat ".harness/updates-$1" 2>/dev/null || echo 0; }
counted() { echo $(( $(updates "$1") + 1 )) > ".harness/updates-$1"; }
# The rebase cap: a PR already updated twice gets the hold label instead of a third update.
capped() { # pr why
  [ "$(updates "$1")" -ge 2 ] || return 1
  gh pr edit "$1" -R "$R" --add-label "$C_labels_hold" >/dev/null
  "$ERGANE_BIN/report-problem.sh" "PR #$1 needs a third update ($2). It is on hold: its issue collides with work landing on $C_default_branch, so schedule them one after the other." >/dev/null
  note "#$1 held after $(updates "$1") updates ($2)"
}

main_red=$(gh run list -R "$R" -b "$C_default_branch" -e push -w "$C_gate_ci_workflow" -L 1 --json conclusion -q '.[0].conclusion' 2>/dev/null)
if [ "$main_red" = failure ]; then
  [ -e .harness/main-red-reported ] || { touch .harness/main-red-reported; "$ERGANE_BIN/report-problem.sh" "CI is red on $C_default_branch; the lander has stopped merging until it is green again."; }
  note "$C_default_branch is red; not merging"; exit 0
fi
rm -f .harness/main-red-reported

fail() { # pr issue kind reason
  local pr=$1 issue=$2 kind=$3 reason=$4 rounds
  if [ "$kind" != ci ]; then
    gh pr comment "$pr" -R "$R" --body "$MARK kind: $kind -->
$reason" >/dev/null
    gh pr edit "$pr" -R "$R" --add-label "$C_labels_ci_failed" >/dev/null
    note "#$pr ${C_labels_ci_failed} ($kind)"; return
  fi
  rounds=$(gh pr view "$pr" -R "$R" --json comments -q "[.comments[].body | select(contains(\"$MARK\")) | select(test(\"kind: (conflict|review)\") | not)] | length")
  if [ "$rounds" -ge "$MAX" ]; then
    gh pr edit "$pr" -R "$R" --add-label "$C_labels_blocked" >/dev/null
    [ -n "$issue" ] && gh issue edit "$issue" -R "$R" --add-label "$C_labels_blocked" >/dev/null
    "$ERGANE_BIN/report-problem.sh" "PR #$pr still fails after $rounds CI fix rounds: $(head -c 300 <<<"$reason")"
    note "#$pr blocked after $rounds rounds"
  else
    gh pr comment "$pr" -R "$R" --body "$MARK kind: ci -->
CI fix round $((rounds + 1)) of $MAX needed.

$reason" >/dev/null
    gh pr edit "$pr" -R "$R" --add-label "$C_labels_ci_failed" >/dev/null
    note "#$pr ${C_labels_ci_failed} (round $((rounds + 1)))"
  fi
}

# A conflicting PR first gets the deterministic sync (sync-base.sh) in a throwaway worktree; only what that can't
# resolve goes to an agent, as a `kind: conflict` item that costs no CI round.
sync() { # pr branch issue
  local pr=$1 branch=$2 issue=$3 dir out code
  dir=$(mktemp -d)
  if ! { git fetch -q origin "$branch" && git worktree add -q --detach "$dir/wt" "origin/$branch"; } 2>/dev/null; then
    rm -rf "$dir"; note "#$pr conflicts, but $branch could not be checked out to sync"; return 1
  fi
  out=$(cd "$dir/wt" && "$ERGANE_BIN/sync-base.sh" --push-to "$branch" 2>&1); code=$?
  git worktree remove -f -f "$dir/wt" 2>/dev/null; rm -rf "$dir"; git worktree prune
  case $code in
    0) counted "$pr"; note "#$pr synced with $C_default_branch by sync-base.sh" ;;
    3) counted "$pr"; fail "$pr" "$issue" conflict "Merge conflict with $C_default_branch that \`sync-base.sh\` could not resolve. Merge \`origin/$C_default_branch\` into \`$branch\`, keep both sides' intent, and push.
\`\`\`
$out
\`\`\`" ;;
    *) note "#$pr sync-base.sh failed (exit $code): $(tail -1 <<<"$out")" ;;
  esac
}

gh label create "$C_labels_ci_failed" --color D93F0B --description "CI failed; the next harness wave fixes it" -R "$R" 2>/dev/null || true
skip=$(printf '. == "%s" or ' "$C_labels_hold" "$C_labels_ci_failed" "$C_labels_blocked")
prs=$(gh pr list -R "$R" --state open --label "$C_labels_harness_pr" --json number,isDraft,labels \
  -q ".[] | select(.isDraft | not) | select([.labels[].name] | any(${skip% or }) | not) | .number")
del=; [ "$C_merge_delete_branch" = true ] && del=--delete-branch
for pr in $prs; do
  info=$(gh pr view "$pr" -R "$R" --json headRefName,mergeable,mergeStateStatus,closingIssuesReferences,statusCheckRollup,body)
  branch=$(jq -r .headRefName <<<"$info")
  op=${branch#"$C_branch_prefix"}; [[ $op == */* ]] && export ERGANE_OPERATOR=${op%%/*} || unset ERGANE_OPERATOR   # reports mention the PR's operator
  issue=$(jq -r '.closingIssuesReferences[0].number // empty' <<<"$info")
  rollup=$(jq -r '.statusCheckRollup[] | "\(.name)\t\(.status)\t\(.conclusion)\t\(.detailsUrl // "")"' <<<"$info")
  if [ "$(jq -r .mergeable <<<"$info")" = CONFLICTING ]; then capped "$pr" "a conflict" || sync "$pr" "$branch" "$issue"; continue; fi
  for need in "${C_gate_ci_jobs[@]}"; do cut -f1 <<<"$rollup" | grep -qxF "$need" || continue 2; done
  grep -qv $'\tCOMPLETED\t' <<<"$rollup" && continue
  red=$(grep $'\tCOMPLETED\t' <<<"$rollup" | grep -vE $'\t(SUCCESS|SKIPPED|NEUTRAL)\t' || true)
  # merge.owner_checks (CLA and the like) are never the code's fault: rerun once, then ask the owner; never a fix round.
  owner_red=; for c in "${C_merge_owner_checks[@]}"; do owner_red+=$(awk -F'\t' -v c="$c" '$1==c' <<<"$red"); done
  for c in "${C_merge_owner_checks[@]}"; do red=$(awk -F'\t' -v c="$c" '$1!=c' <<<"$red"); done
  # Red only on tests flaky.sh quarantined (.harness/flaky.tsv): handled like an owner check, never a fix round.
  if [ -n "$red" ] && [ -n "$C_flaky_test_pattern" ] && [ -s .harness/flaky.tsv ]; then
    run=$(head -1 <<<"$red" | cut -f4 | sed -nE 's#.*/runs/([0-9]+).*#\1#p')
    names=$( [ -n "$run" ] && gh run view "$run" -R "$R" --log-failed 2>/dev/null | cut -f3- | sed -E 's/^[0-9T:.Z-]+ //' | "$ERGANE_BIN/flaky.sh" --names)
    if [ -n "$names" ] && ! grep -vxF -f <(cut -f2 .harness/flaky.tsv) <<<"$names" >/dev/null; then
      note "#$pr red only on quarantined tests: $(tr '\n' ' ' <<<"$names")"; owner_red+=$red; red=
    fi
  fi
  if [ -n "$owner_red" ] && [ -z "$red" ]; then
    run=$(head -1 <<<"$owner_red" | cut -f4 | sed -nE 's#.*/runs/([0-9]+).*#\1#p')
    if [ -n "$run" ] && [ ! -e ".harness/owner-rerun-$pr" ] && gh run rerun "$run" --failed -R "$R" >/dev/null 2>&1; then
      touch ".harness/owner-rerun-$pr"; note "#$pr $(cut -f1 <<<"$owner_red" | tr '\n' ' ')failed; reran once"
    elif [ ! -e ".harness/owner-reported-$pr" ]; then
      touch ".harness/owner-reported-$pr"; note "#$pr owner check still failing; reported"
      "$ERGANE_BIN/report-problem.sh" "PR #$pr: $(cut -f1 <<<"$owner_red" | tr '\n' ' ')still fails after a rerun. It needs the owner, not a fix round." >/dev/null
    fi
    continue
  fi
  if [ -n "$red" ]; then
    run=$(head -1 <<<"$red" | cut -f4 | sed -nE 's#.*/runs/([0-9]+).*#\1#p')
    logs=$( [ -n "$run" ] && gh run view "$run" -R "$R" --log-failed 2>/dev/null | cut -f2- | grep -vE '^[[:space:]]*$' | tail -60)
    fail "$pr" "$issue" ci "Failed checks: $(cut -f1 <<<"$red" | tr '\n' ' ')
\`\`\`
${logs:-no log available; see the checks tab}
\`\`\`"; continue
  fi
  fetched=; git fetch -q origin "$C_default_branch" "$branch" 2>/dev/null && fetched=1
  why=
  if [ "$(jq -r .mergeStateStatus <<<"$info")" = BEHIND ]; then why="GitHub requires an up-to-date branch"
  elif [ -n "$fetched" ]; then
    body=; [ -n "$issue" ] && body=$(gh issue view "$issue" -R "$R" --json body -q .body 2>/dev/null)
    hit=$(node "$ERGANE_BIN/overlap.mjs" "origin/$C_default_branch" "origin/$branch" <<<"$body" 2>/dev/null | head -5 | tr '\n' ' ')
    [ -n "$hit" ] && why="$C_default_branch changed ${hit% } since it branched"
  fi
  if [ -n "$why" ]; then
    capped "$pr" "$why" && continue
    if gh pr update-branch "$pr" -R "$R" >/dev/null 2>&1; then counted "$pr"; note "#$pr updated: $why"; else note "#$pr update refused: $why"; fi
    continue
  fi
  reviewed=$(jq -r .body <<<"$info" | sed -n 's/.*<!-- ergane:reviewed-patch-id \([0-9a-z ]*[0-9a-z]\) -->.*/\1/p' | tail -1)
  if [ "$(updates "$pr")" -gt 0 ] && [ -n "$reviewed" ] && [ -n "$fetched" ]; then
    now=$(gh issue view "$issue" -R "$R" --json body -q .body 2>/dev/null | node "$ERGANE_BIN/reuse-key.mjs" review "origin/$branch" 2>/dev/null)
    if [ "$now" != "$reviewed" ]; then
      fail "$pr" "$issue" review "The update from $C_default_branch changed what the reviewer approved: the patch, the issue's criteria or the acceptance contract (key $reviewed, now ${now:-unknown}). Review the PR again before it merges."
      continue
    fi
  fi
  [ "$C_merge_auto" = true ] || { note "#$pr green; merge.auto is off, leaving it for a person"; continue; }
  if gh pr merge "$pr" -R "$R" "--$C_merge_method" $del >/dev/null 2>&1; then
    note "#$pr merged (issue #${issue:-?})"
    printf '%s\t%s\t%s\n' "$(ergane_now_iso)" "$pr" "${issue:-}" >> .harness/landed.tsv
    rm -f ".harness/updates-$pr"
    wt=$(git worktree list --porcelain | awk -v b="refs/heads/$branch" '/^worktree /{w=$2} $0=="branch " b {print w}')
    [ -n "$wt" ] && git worktree remove -f -f "$wt" 2>/dev/null
    git branch -D "$branch" >/dev/null 2>&1; git worktree prune
    git pull -q --ff-only 2>/dev/null || true
    "$ERGANE_BIN/cleanup.sh" "$PWD" >/dev/null 2>&1 || true
  else
    note "#$pr merge refused; will retry"
  fi
done
