# Sourced by every Ergane shell script:  . "$(dirname "$(readlink -f "$0")")/lib.sh"
# Puts the shell in the target repo (ergane_enter <dir>) and loads .harness/config.toml into C_* variables
# (bin/config.mjs shell). Scripts never hard-code a repo, branch, label or path: they read C_*.
# The helpers below wrap everything GNU/Linux and macOS do differently; tests/portability-test.sh keeps it here.
if (( BASH_VERSINFO[0] * 100 + BASH_VERSINFO[1] < 404 )); then
  echo "ergane: bash $BASH_VERSION is too old: Ergane needs bash 4.4 or later. On macOS: brew install bash, and put $(brew --prefix 2>/dev/null || echo /opt/homebrew)/bin before /bin on PATH" >&2
  exit 2
fi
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

# A worktree's lock holds unless it reads `… (pid N start S)` and process N has exited. On Linux the start time S
# (field 22 of /proc/N/stat) must match too, so a reused pid doesn't count; macOS has no /proc, so a live pid holds.
# No lock: not held.
wt_held() {
  local f pid start
  f=$(git -C "$1" rev-parse --git-dir 2>/dev/null)/locked
  [ -f "$f" ] || return 1
  read -r pid start < <(sed -n 's/.*(pid \([0-9]*\) start \([0-9]*\)).*/\1 \2/p' "$f")
  [ -z "$pid" ] && return 0
  if [ -d /proc/self ]; then [ "$(sed 's/.*) //' "/proc/$pid/stat" 2>/dev/null | cut -d' ' -f20)" = "$start" ]
  else ps -p "$pid" >/dev/null 2>&1; fi
}

# A lock is left by a dead session: it exists, and wt_held says its holder has exited.
wt_dead() { [ -f "$(git -C "$1" rev-parse --git-dir 2>/dev/null)/locked" ] && ! wt_held "$1"; }

# Nothing on a worktree's HEAD is missing from origin/<branch> ($2), or, on a detached HEAD, from every remote branch.
wt_pushed() {
  local range=(HEAD --not --remotes)
  [ -n "$2" ] && range=("origin/$2..HEAD")
  [ -z "$(git -C "$1" log "${range[@]}" --oneline 2>/dev/null || echo unpushed)" ]
}

# The platform for services (timers, the throttle's memory cap): Linux or Darwin. ERGANE_OS overrides it (tests).
ERGANE_OS=${ERGANE_OS:-$(uname -s)}
ergane_macos() { [ "$ERGANE_OS" = Darwin ]; }

# Now as ISO 8601 with a colon in the offset (GNU `date -Iseconds`).
ergane_now_iso() { local t; t=$(date +%Y-%m-%dT%H:%M:%S%z); echo "${t%??}:${t: -2}"; }

# A date string (ISO 8601, as the deadline and the logs write it) → epoch seconds; exits 1 when it doesn't parse.
ergane_epoch() { node -e 'const t = Date.parse(process.argv[1]); if (isNaN(t)) process.exit(1); console.log(Math.floor(t / 1000))' "$1"; }

# Epoch seconds → `date` format $2 in local time.
ergane_date_fmt() { date -d "@$1" "+$2" 2>/dev/null || date -r "$1" "+$2"; }

# Modification times (epoch seconds) of the files given, one per line; missing files are skipped.
if stat -c %Y / >/dev/null 2>&1; then ergane_mtime() { stat -c %Y "$@" 2>/dev/null; }
else ergane_mtime() { stat -f %m "$@" 2>/dev/null; }; fi

# GB available on the filesystem holding $1, and GB used under $1 (rounded up).
ergane_free_gb() { df -Pk "$1" | awk 'NR == 2 { print int($4 / 1048576) }'; }
ergane_du_gb() { du -sk "$1" | awk '{ print int(($1 + 1048575) / 1048576) }'; }

# GB of memory available: MemAvailable on Linux, free + inactive + speculative pages on macOS.
ergane_mem_avail_gb() {
  if [ -r /proc/meminfo ]; then awk '/^MemAvailable:/ { print int($2 / 1048576) }' /proc/meminfo
  else vm_stat | awk '/page size of/ { p = $8 } /^Pages (free|inactive|speculative):/ { n += $NF } END { print int(n * p / 1073741824) }'; fi
}

# $1 random lines of stdin (GNU `shuf -n`).
ergane_shuf() { awk 'BEGIN { srand() } { print rand() "\t" $0 }' | sort -n | cut -f2- | head -n "$1"; }

# Pid $1 and all its descendants, one per line (`ps` reads the same on Linux and macOS).
ergane_tree() {
  ps -A -o pid= -o ppid= | awk -v r="$1" '{ kids[$2] = kids[$2] " " $1 }
    END { q[1] = r; n = 1; for (i = 1; i <= n; i++) { print q[i]; m = split(kids[q[i]], k, " "); for (j = 1; j <= m; j++) q[++n] = k[j] } }'
}
# Signal ($2, default TERM) pid $1 and its descendants.
ergane_kill_tree() { local pids; pids=$(ergane_tree "$1"); kill -"${2:-TERM}" $pids 2>/dev/null; }
# Resident memory of pid $1 and its descendants, in KB.
ergane_tree_rss_kb() {
  ps -A -o pid= -o ppid= -o rss= | awk -v r="$1" '{ kids[$2] = kids[$2] " " $1; rss[$1] = $3 }
    END { q[1] = r; n = 1; for (i = 1; i <= n; i++) { s += rss[q[i]]; m = split(kids[q[i]], k, " "); for (j = 1; j <= m; j++) q[++n] = k[j] } print s + 0 }'
}

# Pids whose working directory is $1 (an absolute physical path) or below it: /proc on Linux, lsof on macOS.
ergane_cwd_pids() {
  local p cwd
  if [ -d /proc/self ]; then
    for p in /proc/[0-9]*; do
      cwd=$(readlink "$p/cwd" 2>/dev/null) || continue
      case $cwd in "$1"|"$1"/*) echo "${p#/proc/}" ;; esac
    done
  else
    lsof -a -d cwd -Fpn 2>/dev/null | awk -v d="$1" '/^p/ { p = substr($0, 2) } /^n/ { c = substr($0, 2); if (c == d || index(c, d "/") == 1) print p }'
  fi
}

# A machine-wide lock: the directory $1, holding the holder's pid ($$). A lock whose pid has
# exited, or that has had no pid for a minute (its holder died between mkdir and writing it), is reclaimed.
#   ergane_lock <dir> [tries]   waits a second between tries; no tries: wait forever; 0: try once. 1 if not taken.
ergane_lock() {
  local tries=${2:--1} pid
  until mkdir "$1" 2>/dev/null; do
    pid=$(cat "$1/pid" 2>/dev/null)
    if [ -n "$pid" ]; then
      ps -p "$pid" >/dev/null 2>&1 || { rm -rf "$1"; continue; }
    elif [ -n "$(find "$1" -maxdepth 0 -mmin +1 2>/dev/null)" ]; then
      rm -rf "$1"; continue
    fi
    [ "$tries" = 0 ] && return 1
    [ "$tries" -gt 0 ] && tries=$((tries - 1))
    sleep 1
  done
  echo $$ >"$1/pid"
}

# Runs a command, killing it and its descendants after $1 seconds (TERM, then KILL 30 s later); 124 on timeout.
# GNU timeout where it exists; macOS has none, so _ergane_timeout does the same with a watcher.
ergane_timeout() { if command -v timeout >/dev/null; then timeout -k 30s "$@"; else _ergane_timeout "$@"; fi; }
_ergane_timeout() {
  local secs=$1 hit pid watcher code
  shift
  hit=$(mktemp)
  "$@" <&0 &
  pid=$!
  ( sleep "$secs"; echo 1 >"$hit"; ergane_kill_tree "$pid" TERM; sleep 30; ergane_kill_tree "$pid" KILL ) 2>/dev/null &
  watcher=$!
  wait "$pid"; code=$?
  ergane_kill_tree "$watcher" KILL
  wait "$watcher" 2>/dev/null
  [ -s "$hit" ] && code=124
  rm -f "$hit"
  return "$code"
}
