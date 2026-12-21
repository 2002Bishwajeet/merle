#!/usr/bin/env bash
# For problems with the task or environment that the owner must fix (missing package, broken tool, bad
# credentials, contradictory issue). Logs it to .harness/problems.tsv, comments on the owner checklist issue
# (.harness/owner-issue, else report.owner_issue) and runs report.notify "<message>" when that command exists.
# With `owners` set, the comment mentions the operator ($ERGANE_OPERATOR, else config.mjs operator) when listed.
#   report-problem.sh "<what is wrong and what you need>" [issue#]
set -uo pipefail
. "$(dirname "$(readlink -f "$0")")/lib.sh"
ergane_enter
msg=$1 issue=${2:-}
root=$(ergane_main_root)
mkdir -p "$root/.harness"
printf '%s\t%s\t%s\n' "$(ergane_now_iso)" "${issue:-run}" "$msg" >>"$root/.harness/problems.tsv"
owner=$(cat "$root/.harness/owner-issue" 2>/dev/null)
[ -z "$owner" ] && [ "$C_report_owner_issue" != 0 ] && owner=$C_report_owner_issue
mention=
if [ -n "$owner" ] && [ ${#C_owners[@]} -gt 0 ]; then
  op=${ERGANE_OPERATOR:-$(node "$ERGANE_BIN/config.mjs" operator)}
  for o in "${C_owners[@]}"; do [ -n "$op" ] && [ "$o" = "$op" ] && mention="@$op "; done
fi
[ -n "$owner" ] && gh issue comment "$owner" -R "$C_repo" --body "${mention}Harness problem${issue:+ on #$issue}: $msg" >/dev/null
read -r notify_bin _ <<<"$C_report_notify"
[ -n "$notify_bin" ] && command -v "$notify_bin" >/dev/null && $C_report_notify "${C_repo#*/} harness: $msg" >/dev/null 2>&1
echo "reported"
