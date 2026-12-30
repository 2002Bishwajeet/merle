#!/usr/bin/env bash
# Runs rss.sh against a made-up /proc and /sys, and its --idle against small programs.
#   scripts/rss-test.sh [split|processes|budget|growth|spec|row|gpu|drivers|swap|wakeups|software|idle|mac-reading|mac-private|mac-refused|bench]
# The mac-* tests run rss-mac.sh against made-up macOS tools, and bench runs bench/rss.sh on a computer with no
# display, with the tools it starts itself again through made up.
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
  out=$(RSS_ROOT=${root-$tmp} "$rss" "$@" 2>&1); code=$?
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
# A real process with a child and a grandchild, each of which has the memory above.
bash -c 'bash -c "sleep 60 & wait" & wait' &
parent=$! child= grandchild=
for _ in $(seq 100); do
  child=$(pgrep -P "$parent") && grandchild=$(pgrep -P "$child") && break
  sleep 0.05
done
for p in "$parent" "$child" "$grandchild"; do cp -r "$proc" "$tmp/proc/$p"; done
check processes "counts the children of children" 0 " total 492 414 315 588" -- "$parent" 500 "with its processes"
kill "$grandchild" "$child" "$parent"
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
# spec_reading <file> <MB of the heap that is Merle's>
spec_reading() {
  printf '  %s\n' "heap  60 60 60 60" "  in use by the software renderer  47" "  in use by the rest  $2" \
    "Merle's own binary  12 11 4 13" "graphics driver code  63 62 7 64" "everything else  23 22 19 29" >"$tmp/$1"
}
spec_reading at-target 33
spec_reading under-target 32
check spec "counts a real driver in place of the software renderer" 0 \
  "memory at rest, as with a GPU: 98 MB, 31 of it the driver" -- spec "$tmp/under-target" 31 99 "at rest"
check spec "fails at the target of the spec" 1 \
  "FAIL memory: docs/SPEC.md asks for under 99 MB at rest" -- spec "$tmp/at-target" 31 99 "at rest"
check spec "fails when a reading is missing" 2 \
  "memory: no reading of the software renderer at rest" -- spec /dev/null 31 100 "at rest"
# run <file> <MB PSS, private, written and RSS> <MB of GPU memory>: a reading of --gpu.
run() {
  reading "$1" "${@:2:4}"
  printf '  %-40s %5d\n' all "$6" >>"$tmp/$1"
  echo "software renderer: not in use" >>"$tmp/$1"
}
run run1 131 129 60 136 30
run run2 129 128 60 135 30
run run3 130 128 60 135 30
check row "gives the median of the runs, the lowest and the highest" 0 \
  "| merle 1 | 3 | 130 (129-131) | 128 (128-129) | 135 (135-136) | 30 | not in use |" \
  -- row "merle 1" "$tmp/run1" "$tmp/run2" "$tmp/run3"
echo "warning: 61 MB of the process is swapped out, so the other numbers are too low" >>"$tmp/run2"
check row "fails when a run was swapped out" 1 -- row "merle 1" "$tmp/run1" "$tmp/run2" "$tmp/run3"
check row "fails when a run has no reading" 2 "memory: a reading of merle 1 is missing" \
  -- row "merle 1" "$tmp/run1" /dev/null
# --gpu: the same process, with its open files, threads, bytes and CPU clock. Waiting the minute runs $RSS_SLEEP, which
# moves the last three on.
export RSS_SLEEP=$tmp/minute
# thread <tid> <name> <times it has gone to sleep>
thread() {
  mkdir -p "$proc/task/$1"
  printf 'Name:\t%s\nPid:\t%s\nvoluntary_ctxt_switches:\t%s\nnonvoluntary_ctxt_switches:\t999\n' "$2" "$1" "$3" >"$proc/task/$1/status"
}
# used <ns of CPU time> <bytes read> <bytes written>
used() {
  printf '#!/bin/sh\necho cpu: %s\n' "$1" >"$tmp/usr/bin/python3"
  printf 'rchar: %s\nwchar: %s\nread_bytes: 0\nwrite_bytes: 0\n' "$2" "$3" >"$proc/io"
}
threads() {
  rm -rf "$proc/task"
  thread 7 merle 100; thread 8 "tokio worker" 50; thread 9 short 1
  used 1000000 100 10
}
mkdir -p "$tmp/usr/bin"
used 0 0 0
chmod +x "$tmp/usr/bin/python3"
{
  echo '#!/usr/bin/env bash'
  declare -f thread used
  printf 'tmp=%q proc=%q\n' "$tmp" "$proc"
  cat <<'MINUTE'
[ "$1" = 60 ] || exit 1
thread 7 merle 220
thread 8 "tokio worker" 53
rm -rf "$proc/task/9"
thread 10 late 6
used 31000000 300 58
MINUTE
} >"$RSS_SLEEP"
chmod +x "$RSS_SLEEP"
# fdinfo <fd> <drm-client-id, or none for a file that isn't the GPU's> <lines...>
fdinfo() {
  mkdir -p "$proc/fdinfo"
  {
    printf 'pos:\t0\nflags:\t02\n'
    [ -z "$2" ] || printf 'drm-driver:\tamdgpu\ndrm-pdev:\t0000:03:00.0\ndrm-client-id:\t%s\n' "$2"
    printf '%s\n' "${@:3}"
  } >"$proc/fdinfo/$1"
}

threads
fdinfo 1 ""
fdinfo 3 5 "drm-memory-vram: 20480 KiB" "drm-memory-gtt: 2 MiB" "drm-resident-vram: 999999 KiB" "drm-total-vram: 999999 KiB"
fdinfo 4 5 "drm-memory-vram: 20480 KiB" "drm-memory-gtt: 2 MiB"
fdinfo 5 6 "drm-memory-vram: 10485760"
check gpu "prints the split and each GPU client once" 0 \
  "memory of process $pid: 164 MB PSS, 138 MB private" \
  " total 164 138 105 196" \
  " heap 100 100 100 100" \
  "GPU memory, MB, not in the total above" \
  " vram 30" \
  " gtt 2" \
  " all 32" \
  -- --gpu "$pid"
check drivers "names the driver files and sees the GPU" 0 \
  "graphics driver files: libLLVM.so.20.1 libvulkan_lvp.so" \
  "software renderer: not in use" \
  -- --gpu "$pid"
check swap "warns about swapped memory" 0 \
  "warning: 8 MB of the process is swapped out, so the other numbers are too low" \
  -- --gpu "$pid"
threads
check wakeups "ends with the CPU time and each thread's wake-ups over a minute" 0 \
  "idle for 60 s: 0.0500% of one core, 2.15 wake-ups a second" \
  " CPU time 30.0 ms" \
  " read 200 bytes, 0 of them from disk" \
  " wrote 48 bytes, 0 of them to disk" \
  " 2.00 merle (7)" \
  " 0.10 late (10)" \
  " 0.05 tokio worker (8)" \
  -- --gpu "$pid"
mv "$tmp/usr/bin/python3" "$tmp/python3"
check wakeups "fails when the CPU time can't be read" 2 \
  "idle: /usr/bin/python3 can't read the CPU time of process $pid" -- --gpu "$pid"
mv "$tmp/python3" "$tmp/usr/bin/python3"
# A GPU client without memory counts only when lavapipe isn't loaded.
rm -rf "$proc/fdinfo"
fdinfo 3 5
check drivers "doubts a client without memory when lavapipe is loaded" 0 \
  "software renderer: in use (no GPU is held by the process)" -- --gpu "$pid"
cp "$proc/smaps" "$tmp/smaps"
sed -i 's/libvulkan_lvp/libvulkan_radeon/' "$proc/smaps"
check drivers "takes a client without memory for a GPU without lavapipe" 0 "software renderer: not in use" -- --gpu "$pid"
cp "$tmp/smaps" "$proc/smaps"
# Intel's drivers have no drm-memory-* lines.
rm -rf "$proc/fdinfo"
fdinfo 3 5 "drm-total-system0: 999999 KiB" "drm-resident-system0: 4096 KiB"
check gpu "reads what is resident where a driver has no drm-memory lines" 0 " system0 4" " all 4" -- --gpu "$pid"
# NVIDIA's own driver reports nothing, and opens device files of its own.
rm -rf "$proc/fdinfo"
mkdir -p "$proc/fd"
ln -s /dev/nvidia0 "$proc/fd/3"
check drivers "takes NVIDIA's device for a GPU" 0 "GPU memory: none reported by the driver" \
  "software renderer: not in use (NVIDIA's device alone says so, and lavapipe is loaded too)" -- --gpu "$pid"
printf 'HOME=/root\0VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/lvp_icd.x86_64.json\0' >"$proc/environ"
check drivers "believes a process set to use only lavapipe over NVIDIA's device" 0 \
  "software renderer: in use (the process is set to use only lavapipe)" -- --gpu "$pid"
rm "$proc/environ"
rm -rf "$proc/fd"
check software "runs without a GPU and says so" 0 \
  "software renderer: in use (no GPU is held by the process)" \
  "GPU memory: none reported by the driver" \
  " total 164 138 105 196" \
  " wake-ups a second thread" \
  -- --gpu "$pid"
check software "fails when the process is gone" 2 "memory: no process 99999998 to measure" -- --gpu 99999998

# rss-mac.sh, with macOS's tools made up: their output is in the layout footprint(1), ps(1) and top(1) print. Waiting
# the minute marks the clock, and ps and top then answer with their later numbers. An empty file "refused-<tool>" makes
# that tool fail, naming a path the way the real ones may.
mac=$tmp/mac
mkdir -p "$mac"
cat >"$mac/footprint.out" <<'OUT'
======================================================================
merle [4242]: 64-bit    Footprint: 39 MB (16384 bytes per page)
======================================================================

  Dirty      Clean  Reclaimable    Regions    Category
    ---        ---          ---        ---    ---
  12 MB        0 B          0 B          9    IOAccelerator (graphics)
  8192 KB      0 B          0 B          4    IOSurface
  2048 KB      0 B          0 B          2    Owned physical footprint (unmapped) (graphics)
  9216 KB      0 B       128 KB          7    MALLOC_SMALL
  3 MB         0 B          0 B          1    MALLOC_LARGE
  512 KB       0 B          0 B          5    MALLOC metadata
  1024 KB  40 MB            0 B        310    __TEXT
  2048 KB      0 B          0 B          1    /Users/someone/Library/mail.db
    ---        ---          ---        ---    ---
  39 MB     40 MB       128 KB        339    TOTAL

Auxiliary data:
    phys_footprint: 39 MB
    phys_footprint_peak: 1 GB
OUT
stub() { { echo '#!/bin/sh'; cat; } >"$mac/$1"; chmod +x "$mac/$1"; }
refusable() { printf '[ ! -e %q ] || { echo "%s: /Users/someone/merle: not permitted" >&2; exit 1; }\n' "$mac/refused-$1" "$1"; }
{ refusable footprint; printf '[ "$*" = "-p 4242" ] && cat %q\n' "$mac/footprint.out"; } | stub footprint
{
  printf '[ "$2" = 4242 ] || exit 1\n[ "$4" = pid= ] && { echo " 4242"; exit; }\n'
  refusable ps
  printf 'if [ -e %q ]; then echo "  1:02.30"; else echo "  0:59.90"; fi\n' "$mac/later"
} | stub ps
{
  refusable top
  printf '[ "$*" = "-l 1 -c e -pid 4242 -stats pid,idlew" ] || exit 1\n'
  printf 'printf "Processes: 500 total\\nLoad Avg: 1.00\\n\\nPID    IDLEW\\n"\n'
  printf 'if [ -e %q ]; then echo "4242   1620+"; else echo "4242   1500"; fi\n' "$mac/later"
} | stub top
echo 'echo "Apple M3 Pro"' | stub sysctl
echo 'echo 15.5' | stub sw_vers
printf '[ "$1" = 60 ] && : >%q\n' "$mac/later" | stub minute

linux_rss=$rss linux_path=$PATH rss=${rss%/*}/rss-mac.sh PATH=$mac:$PATH
export RSS_SLEEP=$mac/minute
mac_check() { rm -f "$mac/later"; check "$@"; }
mac_check mac-reading "prints footprint, graphics, heap, CPU time and wake-ups" 0 \
  "chip: Apple M3 Pro" \
  "macOS: 15.5" \
  "footprint: 39.0 MB now, 1024.0 MB at its peak" \
  " graphics (IOSurface, IOAccelerator) 22.0 MB" \
  " heap (MALLOC) 12.5 MB" \
  "CPU time over 60 s: 2400 ms (4.00% of one core)" \
  "idle wake-ups over 60 s: 120 (2.00 a second)" \
  -- 4242
if [ -z "$only" ] || [ "$only" = mac-private ]; then
  ran=1
  for tool in '' footprint; do
    rm -f "$mac/later" "$mac"/refused-*
    [ -z "$tool" ] || : >"$mac/refused-$tool"
    out=$("$rss" 4242 2>&1)
    if grep -qE "/|someone|merle|$(uname -n)" <<<"$out"; then
      echo "FAIL names something about the computer or its user:"; sed 's/^/    /' <<<"$out"; fail=1
    else echo "ok names nothing about the computer or its user"; fi
  done
  rm -f "$mac"/refused-*
fi
: >"$mac/refused-footprint"
mac_check mac-refused "says footprint can't read the process and prints the rest" 0 \
  "chip: Apple M3 Pro" \
  "footprint: can't read process 4242 (not allowed?)" \
  "CPU time over 60 s: 2400 ms (4.00% of one core)" \
  "idle wake-ups over 60 s: 120 (2.00 a second)" \
  -- 4242
rm "$mac/refused-footprint"
: >"$mac/refused-top"
mac_check mac-refused "says top can't read the process and prints the rest" 0 \
  "footprint: 39.0 MB now, 1024.0 MB at its peak" \
  "CPU time over 60 s: 2400 ms (4.00% of one core)" \
  "idle wake-ups: top can't read process 4242 (not allowed?)" \
  -- 4242
rm "$mac/refused-top"
: >"$mac/refused-ps"
mac_check mac-refused "says ps can't read the process and prints the rest" 0 \
  "footprint: 39.0 MB now, 1024.0 MB at its peak" \
  "CPU time: ps can't read process 4242 (not allowed?)" \
  "idle wake-ups over 60 s: 120 (2.00 a second)" \
  -- 4242
rm "$mac/refused-ps"
mac_check mac-refused "fails when there is no process to measure" 2 "no process 99999998 to measure" -- 99999998
mac_check mac-refused "takes only a process number" 2 "usage: rss-mac.sh PID" -- merle
rss=$linux_rss PATH=$linux_path
unset RSS_SLEEP

if [ -z "$only" ] || [ "$only" = idle ]; then
  export IDLE_SECONDS=2 root=
  unset RSS_SLEEP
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

if [ -z "$only" ] || [ "$only" = bench ]; then
  ran=1
  mkdir "$tmp/bench"
  printf '#!/bin/sh\n' >"$tmp/bench/flock"
  printf '#!/bin/sh\nshift; exec "$@"\n' >"$tmp/bench/dbus-run-session"
  printf '#!/bin/sh\nshift 3; DISPLAY=:0 exec "$@"\n' >"$tmp/bench/xvfb-run"
  chmod +x "$tmp/bench"/*
  bench=${rss%/*}/bench
  # Without a build to measure it stops right after it has started again, before it touches the fixture.
  for call in "$bench ./rss.sh" "${rss%/*/*} scripts/bench/rss.sh" "$tmp $bench/rss.sh"; do
    dir=${call% *} script=${call##* }
    out=$(cd "$dir" && env -u DISPLAY -u WAYLAND_DISPLAY PATH="$tmp/bench:$PATH" MERLE=/no/build timeout 20 "$script" merle 2>&1)
    if grep -qx "FAIL memory: no build of Merle" <<<"$out"; then echo "ok starts again without a display, called as $script"
    else echo "FAIL starts again without a display, called as $script:"; sed 's/^/    /' <<<"$out"; fail=1; fi
  done
fi
[ $ran = 1 ] || { echo "FAIL no test is called '$only'"; fail=1; }
exit $fail
