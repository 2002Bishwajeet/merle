#!/usr/bin/env bash
# Prints the memory a running process (with its children) holds, and fails when its PSS is over a budget. PSS, the
# headline, divides memory shared with other programs between them; private memory is what ending the process frees, and
# the written part of it what the kernel can't drop and read again from disk. The rows split that by who holds it:
#   heap                  unnamed memory a program writes to, which is almost all malloc's. With RENDERER_HEAP naming the
#                         file scripts/ui/renderer-heap.c counts in, also what of malloc's is in use by the graphics
#                         driver and by the rest, including what they haven't written to yet
#   Merle's own binary    the program's file, whatever it is called
#   graphics driver code  the driver's libraries, which depend on the machine and not on the app
#   everything else       other libraries and files, stacks, buffers shared with the display
# Huge pages are a part of the rows; whether the system hands them out changes every number, so its setting is printed
# too. Memory moved to swap is in none of the rows, so a reading with much of it says little. Reads smaps: VmRSS in
# /proc/<pid>/status is an estimate that newer kernels let drift by tens of MB.
#   scripts/rss.sh <pid> <budget-MB> <what is measured>
#   scripts/rss.sh growth <file with the reading after a first sync> <the same after a restart> <allowed MB>
#
# With --idle it watches the process, without its children, for 60 seconds instead: the CPU time it used, how often its
# threads woke (a thread wakes once for each time it waited) and the bytes it read and wrote outside sockets. It fails
# when the CPU time, in % of one core, or the wake-ups a second are over their budget. A thread that ended meanwhile
# counts in the CPU time only.
#   scripts/rss.sh --idle <pid> [<CPU budget> <wake-ups budget> <what is measured>]
set -uo pipefail
if [ "$1" = --idle ]; then
  pid=$2 seconds=${IDLE_SECONDS:-60}
  snapshot() {
    # The clock of another process (CPUCLOCK_SCHED), in ns. /proc/<pid>/stat counts in steps of 10 ms.
    /usr/bin/python3 -c 'import sys, time; print("cpu:", time.clock_gettime_ns(~int(sys.argv[1]) << 3 | 2))' "$pid"
    cat "/proc/$pid/io"
    grep -shE '^(Name|Pid|voluntary_ctxt_switches):' "/proc/$pid"/task/*/status
  } 2>/dev/null
  before=$(snapshot)
  sleep "$seconds"
  after=$(snapshot)
  [ -r "/proc/$pid/io" ] || { echo "idle: no process $pid to measure"; exit 2; }
  awk -v seconds="$seconds" -v cpu_budget="${3:-}" -v wakes_budget="${4:-}" -v what="${5:+$5 }" '
    NR == FNR { sign = -1 }
    NR != FNR { sign = 1 }
    $1 == "Name:" { name = $0; sub(/^Name:[ \t]*/, "", name) }
    $1 == "Pid:" { id = $2; if (sign == 1) thread[id] = name " (" id ")"; next }
    $1 == "voluntary_ctxt_switches:" { woken[id] += sign * $2; next }
    { sum[$1] += sign * $2 }
    function budget(limit, unit) { return limit == "" ? "" : " (budget " limit unit ")" }
    END {
      for (id in thread) wakes += woken[id]
      cpu = sum["cpu:"] / seconds / 1e7
      printf "idle %sfor %d s: %.3f%% of one core%s, %.2f wake-ups a second%s\n", what, seconds, cpu, budget(cpu_budget, "%"), wakes / seconds, budget(wakes_budget)
      printf "  CPU time %.1f ms\n", sum["cpu:"] / 1e6
      printf "  read %.0f bytes, %.0f of them from disk\n", sum["rchar:"], sum["read_bytes:"]
      printf "  wrote %.0f bytes, %.0f of them to disk\n", sum["wchar:"], sum["write_bytes:"]
      print "  wake-ups a second  thread"
      fflush()
      for (id in thread) printf "  %17.2f  %s\n", woken[id] / seconds, thread[id] | "sort -rn"
      close("sort -rn")
      exit (cpu_budget != "" && cpu > cpu_budget + 0) || (wakes_budget != "" && wakes / seconds > wakes_budget + 0)
    }' <(echo "$before") <(echo "$after")
  exit
fi
if [ "$1" = growth ]; then
  private() { awk '$1 == "total" { print $3 }' "$1"; }
  synced=$(private "$2") restarted=$(private "$3")
  [ -n "$synced" ] && [ -n "$restarted" ] || { echo "memory: a reading is missing"; exit 2; }
  grown=$((synced - restarted))
  echo "memory: a first sync left $grown MB of private memory more than a restart holds (at most $4 MB allowed)"
  [ "$grown" -le "$4" ]
  exit
fi
pid=$1 budget=$2 what=$3
root=${RSS_ROOT:-} # scripts/rss-test.sh reads a made-up /proc and /sys
graphics='/(libLLVM|libgallium|libvulkan|libnvidia-|lib(EGL|GLX)_(mesa|nvidia)|libGLdispatch|libdrm|libgbm)[^/]*$'

# Lines of "<row> <field> <kB>" for one process.
split_kb() {
  awk -v binary="$(readlink "$root/proc/$1/exe")" -v graphics="$graphics" '
    /^[0-9a-f]+-[0-9a-f]+ / {
      file = $6
      for (i = 7; i <= NF; i++) file = file " " $i
      if (file == binary) row = "binary"
      else if (file ~ graphics) row = "graphics"
      else if (file == "[heap]" || (NF == 5 && $2 ~ /^rw/)) row = "heap"
      else row = "other"
      next
    }
    $1 == "Pss:" { print row, "pss", $2 }
    $1 == "Rss:" { print row, "rss", $2 }
    $1 == "Private_Clean:" || $1 == "Private_Dirty:" { print row, "private", $2 }
    $1 == "Private_Dirty:" { print row, "written", $2 }
    $1 == "AnonHugePages:" { print row, "huge", $2 }
    $1 == "SwapPss:" { print row, "swap", $2 }' "$root/proc/$1/smaps"
}
[ -r "$root/proc/$pid/smaps" ] || { echo "memory: no process $pid to measure $what"; exit 2; }
for p in "$pid" $(pgrep -P "$pid"); do split_kb "$p" 2>/dev/null; done |
  awk -v budget="$budget" -v what="$what" -v thp="$(cat "$root/sys/kernel/mm/transparent_hugepage/enabled" 2>/dev/null)" \
    -v renderer="$([ -r "${RENDERER_HEAP:-}" ] && od -An -t d8 -N16 "$RENDERER_HEAP")" '
    { kb[$1, $2] += $3; all[$2] += $3 }
    function mb(kb) { return int(kb / 1024 + 0.5) }
    function line(name, row) {
      printf "  %-40s %5d %8d %8d %5d\n", name, mb(kb[row, "pss"]), mb(kb[row, "private"]), mb(kb[row, "written"]), mb(kb[row, "rss"])
    }
    END {
      printf "memory %s: %d MB PSS, %d MB private (budget %d MB PSS)\n", what, mb(all["pss"]), mb(all["private"]), budget
      printf "  %-40s %5s %8s %8s %5s\n", "MB", "PSS", "private", "written", "RSS"
      line("heap", "heap")
      if (split(renderer, used, " ") == 2) {
        printf "  %-40s %5d\n", "  in use by the software renderer", mb(used[1] / 1024)
        printf "  %-40s %5d\n", "  in use by the rest", mb((used[2] - used[1]) / 1024)
      }
      line("Merle\047s own binary", "binary")
      line("graphics driver code", "graphics")
      line("everything else", "other")
      printf "  %-40s %5d %8d %8d %5d\n", "total", mb(all["pss"]), mb(all["private"]), mb(all["written"]), mb(all["rss"])
      printf "  %-40s %5d\n", "in huge pages, of the total", mb(all["huge"])
      printf "  %-40s %5d\n", "moved to swap, not in the total", mb(all["swap"])
      printf "  transparent huge pages on this system: %s\n", thp == "" ? "none" : thp
      exit mb(all["pss"]) > budget
    }'
