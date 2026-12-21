#!/usr/bin/env bash
# The stable patch-id of a branch's own change: the diff from its merge base with origin/<default branch>, so a
# merge of the base that changes nothing in the PR keeps the same id. The reviewer's verdict is recorded against
# it, with the issue's criteria and the contract (reuse-key.mjs review), in the PR body's `<!-- ergane:reviewed-patch-id … -->`.
# The run files (.harness/decisions.tsv, progress.md, verify.sh) are left out: the publisher drops them before the PR opens.
#   patch-id.sh [ref]     (default HEAD)
set -uo pipefail
. "$(dirname "$(readlink -f "$0")")/lib.sh"
ergane_enter
ref=${1:-HEAD}
mb=$(git merge-base "origin/$C_default_branch" "$ref") || { echo "patch-id: no merge base for $ref" >&2; exit 2; }
git diff "$mb" "$ref" -- . ':(exclude).harness/decisions.tsv' ':(exclude).harness/progress.md' ':(exclude).harness/verify.sh' | git patch-id --stable | cut -d' ' -f1
