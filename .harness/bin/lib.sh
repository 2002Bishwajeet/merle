# Sourced by every Ergane shell script:  . "$(dirname "$(readlink -f "$0")")/lib.sh"
# Puts the shell in the target repo (ergane_enter <dir>) and loads .harness/config.toml into C_* variables
# (bin/config.mjs shell). Scripts never hard-code a repo, branch, label or path: they read C_*.
ERGANE_BIN=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
export ERGANE_BIN

# cd into the git toplevel of $1 (default: the current directory) and load its config.
ergane_enter() {
  local top
  top=$(git -C "${1:-.}" rev-parse --show-toplevel 2>/dev/null) || { echo "ergane: ${1:-.} is not a git checkout" >&2; exit 2; }
  cd "$top" || exit 2
  local out
  out=$(node "$ERGANE_BIN/config.mjs" shell) || { echo "ergane: could not read .harness/config.toml" >&2; exit 2; }
  eval "$out"
}

# ergane_enter for hooks: returns 1 instead of exiting when $1 is no checkout or its config can't be read.
ergane_try_enter() {
  local top out
  top=$(git -C "$1" rev-parse --show-toplevel 2>/dev/null) && cd "$top" && out=$(node "$ERGANE_BIN/config.mjs" shell 2>/dev/null) && eval "$out"
}

# The main checkout (first worktree), where run state under .harness/ lives.
ergane_main_root() { git worktree list --porcelain 2>/dev/null | awk 'NR==1{print $2}'; }

# A worktree's lock holds unless it reads `… (pid N start S)` and process N with start time S (field 22 of
# /proc/N/stat, so a reused pid doesn't count) has exited. No lock: not held.
wt_held() {
  local f pid start
  f=$(git -C "$1" rev-parse --git-dir 2>/dev/null)/locked
  [ -f "$f" ] || return 1
  read -r pid start < <(sed -n 's/.*(pid \([0-9]*\) start \([0-9]*\)).*/\1 \2/p' "$f")
  [ -z "$pid" ] || [ "$(sed 's/.*) //' "/proc/$pid/stat" 2>/dev/null | cut -d' ' -f20)" = "$start" ]
}

# A lock is left by a dead session: it exists, and wt_held says its holder has exited.
wt_dead() { [ -f "$(git -C "$1" rev-parse --git-dir 2>/dev/null)/locked" ] && ! wt_held "$1"; }

# Nothing on a worktree's HEAD is missing from origin/<branch> ($2), or, on a detached HEAD, from every remote branch.
wt_pushed() {
  local range=(HEAD --not --remotes)
  [ -n "$2" ] && range=("origin/$2..HEAD")
  [ -z "$(git -C "$1" log "${range[@]}" --oneline 2>/dev/null || echo unpushed)" ]
}
