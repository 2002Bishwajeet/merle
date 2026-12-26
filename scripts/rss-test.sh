#!/usr/bin/env bash
# Runs rss.sh against a made-up /proc and /sys, and its --idle against small programs.
#   scripts/rss-test.sh [split|budget|growth|idle]
set -uo pipefail
rss=$(cd "$(dirname "$0")" && pwd)/rss.sh
tmp=$(mktemp -d)
trap 'kill $(jobs -p) 2>/dev/null; rm -rf "$tmp"' EXIT
fail=0 ran=0 only=${1:-}
pid=99999999 # past the kernel's largest pid, so it has no children
proc=$tmp/proc/$pid
mkdir -p "$proc" "$tmp/sys/kernel/mm/transparent_hugepage"
echo "always [madvise] never" >"$tmp/sys/kernel/mm/transparent_hugepage/enabled"
ln -s "/opt/my apps/merle" "$proc/exe"

# mapping <permissions and offset> <name> <MB RSS> <MB PSS> <MB private and clean> <MB private and dirty> <MB huge>
mapping() {
  echo "7f0000000000-7f0010000000 $1 00:00 0                  $2"
  printf '%s: %d kB\n' Rss $(($3 * 1024)) Pss $(($4 * 1024)) Pss_Dirty 999999 Shared_Clean 999999 \
    Private_Clean $(($5 * 1024)) Private_Dirty $(($6 * 1024)) AnonHugePages $(($7 * 1024)) \
    Swap 999999 SwapPss 1024
  echo "VmFlags: rd wr mr"
}
{
  mapping "rw-p 00000000" "[heap]" 40 40 0 40 6
  mapping "rw-p 00000000" "" 60 60 0 60 4
  mapping "r-xp 00001000" "/opt/my apps/merle" 30 30 28 0 0
  mapping "r--p 00001000" "/usr/lib/libLLVM.so.20.1" 50 25 5 1 0
  mapping "r-xp 00001000" "/usr/lib/libvulkan_lvp.so" 10 5 0 0 0
  mapping "r-xp 00000000" "" 3 3 0 3 0
  mapping "rw-p 00000000" "[stack]" 1 1 0 1 0
  mapping "r-xp 00001000" "/usr/lib/libc.so.6" 2 0 0 0 0
} >"$proc/smaps"
printf '\x00\x00\x40\x05\x00\x00\x00\x00\x00\x00\x20\x06\x00\x00\x00\x00' >"$tmp/renderer" # 84 MB of 98 MB

# check <group> <name> <exit> <lines the output must hold, spaces squeezed...> -- <rss.sh arguments...>
# With match=-E the lines are patterns.
check() {
  local group=$1 name=$2 want=$3 words=(); shift 3
  while [ "$1" != -- ]; do words+=("$1"); shift; done; shift
  [ -z "$only" ] || [ "$only" = "$group" ] || return 0
  ran=1
  out=$(RSS_ROOT=$tmp "$rss" "$@" 2>&1); code=$?
  out=$(tr -s ' ' <<<"$out")
  [ "$code" = "$want" ] || { echo "FAIL $name: exit $code, want $want:"; sed 's/^/    /' <<<"$out"; fail=1; return; }
  for w in "${words[@]}"; do
    grep -qx "${match:--F}" -- "$w" <<<"$out" || { echo "FAIL $name: no line '$w' in:"; sed 's/^/    /' <<<"$out"; fail=1; return; }
  done
  echo "ok $name"
}

RENDERER_HEAP=$tmp/renderer check split "splits memory by who holds it" 0 \
  "memory after a restart: 164 MB PSS, 138 MB private (budget 164 MB PSS)" \
  " MB PSS private written RSS" \
  " heap 100 100 100 100" \
  " in use by the software renderer 84" \
  " in use by the rest 14" \
  " Merle's own binary 30 28 0 30" \
  " graphics driver code 30 6 1 60" \
  " everything else 4 4 4 6" \
  " total 164 138 105 196" \
  " in huge pages, of the total 10" \
  " moved to swap, not in the total 8" \
  " transparent huge pages on this system: always [madvise] never" \
  -- "$pid" 164 "after a restart"
check budget "fails over the budget" 1 \
  "memory after a restart: 164 MB PSS, 138 MB private (budget 163 MB PSS)" -- "$pid" 163 "after a restart"
check budget "fails when the process is gone" 2 \
  "memory: no process 99999998 to measure after a restart" -- 99999998 500 "after a restart"
# reading <file> <MB PSS, private, written and RSS>: the line of a reading that has its totals.
reading() { printf '  %-40s %5d %8d %8d %5d\n' total "${@:2}" >"$tmp/$1"; }
reading restarted 188 187 66 194
reading synced 213 212 87 219
reading synced-more 214 213 87 220
check growth "allows a first sync to leave 25 MB of private memory" 0 \
  "memory: a first sync left 25 MB of private memory more than a restart holds (at most 25 MB allowed)" \
  -- growth "$tmp/synced" "$tmp/restarted" 25
check growth "fails when a first sync leaves more, though less of it is written" 1 \
  "memory: a first sync left 26 MB of private memory more than a restart holds (at most 25 MB allowed)" \
  -- growth "$tmp/synced-more" "$tmp/restarted" 25
check growth "fails when a reading is missing" 2 "memory: a reading is missing" \
  -- growth "$tmp/synced" /dev/null 25

if [ -z "$only" ] || [ "$only" = idle ]; then
  export IDLE_SECONDS=2
  /usr/bin/python3 -c 'import time
while True: time.sleep(0.02)' &
  waking=$!
  # Its CPU time goes to threads that have ended by the time anyone looks.
  /usr/bin/python3 -c 'import threading, time
def work():
    end = time.monotonic() + 0.05
    while time.monotonic() < end: pass
while True:
    thread = threading.Thread(target=work)
    thread.start()
    thread.join()' &
  busy=$!
  match=-E check idle "prints CPU time, wake-ups and bytes at rest" 0 \
    "idle for 2 s: [0-9.]+% of one core, [0-9.]+ wake-ups a second" \
    " CPU time [0-9.]+ ms" \
    " read [0-9]+ bytes, [0-9]+ of them from disk" \
    " wrote [0-9]+ bytes, [0-9]+ of them to disk" \
    " wake-ups a second thread" \
    " [345][0-9]\.[0-9]+ python3 \($waking\)" \
    -- --idle "$waking"
  check idle "allows a program that stays under its budgets" 0 -- --idle "$waking" 100 75 "a program"
  match=-E check idle "fails when a program wakes 50 times a second" 1 \
    "idle a program for 2 s: [0-9.]+% of one core \(budget 100%\), [345][0-9]\.[0-9]+ wake-ups a second \(budget 2\)" \
    -- --idle "$waking" 100 2 "a program"
  check idle "fails when threads that have ended used the CPU" 1 -- --idle "$busy" 20 1000000 "a program"
  check idle "fails when there is no process to watch" 2 "idle: no process 99999998 to measure" -- --idle 99999998
fi
[ $ran = 1 ] || { echo "FAIL no test is called '$only'"; fail=1; }
exit $fail
