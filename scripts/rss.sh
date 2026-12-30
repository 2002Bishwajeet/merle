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
#   scripts/rss.sh --gpu <pid>    on a computer with a GPU: no budget, and after the split the GPU memory, the driver
#                                 files, whether the software renderer draws, and the reading of --idle
#   scripts/rss.sh growth <file with the reading after a first sync> <the same after a restart> <allowed MB>
#   scripts/rss.sh spec <file with a reading> <MB of a real driver's code> <target MB> <what is measured>
#                                 a reading of the software renderer against the target in docs/SPEC.md, which is for a
#                                 computer with a GPU: with a real driver's code in place of the renderer's code and heap
#   scripts/rss.sh row <client> <file with a reading of --gpu>...    a row for docs/BENCHMARKS.md: the median of the
#                                 readings, with the lowest and the highest. Fails when one of them was swapped out
#
# With --idle it watches the process, without its children, for 60 seconds instead: the CPU time it used, how often its
# threads woke (a thread wakes once for each time it waited) and the bytes it read and wrote outside sockets. It fails
# when the CPU time, in % of one core, or the wake-ups a second are over their budget. A thread that ended meanwhile
# counts in the CPU time only.
#   scripts/rss.sh --idle <pid> [<CPU budget> <wake-ups budget> <what is measured>]
set -uo pipefail
root=${RSS_ROOT:-} # scripts/rss-test.sh reads a made-up /proc and /sys, with a clock of its own
if [ "$1" = --idle ]; then
  pid=$2 seconds=${IDLE_SECONDS:-60}
  snapshot() {
    # The clock of another process (CPUCLOCK_SCHED), in ns. /proc/<pid>/stat counts in steps of 10 ms.
    "$root/usr/bin/python3" -c 'import sys, time; print("cpu:", time.clock_gettime_ns(~int(sys.argv[1]) << 3 | 2))' "$pid"
    cat "$root/proc/$pid/io"
    grep -shE '^(Name|Pid|voluntary_ctxt_switches):' "$root/proc/$pid"/task/*/status
  } 2>/dev/null
  before=$(snapshot)
  "${RSS_SLEEP:-sleep}" "$seconds"
  after=$(snapshot)
  [ -r "$root/proc/$pid/io" ] || { echo "idle: no process $pid to measure"; exit 2; }
  [[ $before = cpu:* && $after = cpu:* ]] || { echo "idle: /usr/bin/python3 can't read the CPU time of process $pid"; exit 2; }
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
      printf "idle %sfor %d s: %.4f%% of one core%s, %.2f wake-ups a second%s\n", what, seconds, cpu, budget(cpu_budget, "%"), wakes / seconds, budget(wakes_budget)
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
if [ "$1" = spec ]; then
  awk -v driver="$3" -v target="$4" -v what="$5" '
    /^ *in use by the rest / { own += $NF; rows++ }
    /^ *(Merle.s own binary|everything else) / { own += $(NF - 3); rows++ }
    END {
      if (rows != 3) { print "memory: no reading of the software renderer " what; exit 2 }
      printf "memory %s, as with a GPU: %d MB, %d of it the driver\n", what, own + driver, driver
      if (own + driver >= target) { printf "FAIL memory: docs/SPEC.md asks for under %d MB %s\n", target, what; exit 1 }
    }' "$2"
  exit
fi
if [ "$1" = row ]; then
  client=$2 pss=() private=() rss=() gpu=()
  shift 2
  for reading; do
    read -r p v r < <(awk '$1 == "total" { print $2, $3, $5 }' "$reading")
    [ -n "$r" ] || { echo "memory: a reading of $client is missing"; exit 2; }
    pss+=("$p") private+=("$v") rss+=("$r")
    gpu+=("$(awk '$1 == "all" { mb = $2 } END { print mb + 0 }' "$reading")")
    drawn=$(sed -nE 's/^software renderer: (not in use|in use).*/\1/p' "$reading")
  done
  median() {
    printf '%s\n' "$@" | sort -n | awk '
      { n[NR] = $1 }
      END {
        printf "%s", NR % 2 ? n[(NR + 1) / 2] : (n[NR / 2] + n[NR / 2 + 1]) / 2
        if (n[1] != n[NR]) printf " (%s-%s)", n[1], n[NR]
      }'
  }
  echo "| $client | $# | $(median "${pss[@]}") | $(median "${private[@]}") | $(median "${rss[@]}") | $(median "${gpu[@]}") | $drawn |"
  ! grep -q '^warning: .* swapped out' "$@"
  exit
fi
if [ "$1" = --gpu ]; then
  gpu=1 pid=$2 budget='' what="of process $2"
else
  gpu='' pid=$1 budget=$2 what=$3
fi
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
[ -r "$root/proc/$pid/smaps" ] || { echo "memory: no process $pid to measure${budget:+ $what}"; exit 2; }
tree() { echo "$1"; for child in $(pgrep -P "$1"); do tree "$child"; done; }
pids=$(tree "$pid")
for p in $pids; do split_kb "$p" 2>/dev/null; done |
  awk -v budget="$budget" -v what="$what" -v thp="$(cat "$root/sys/kernel/mm/transparent_hugepage/enabled" 2>/dev/null)" \
    -v renderer="$([ -r "${RENDERER_HEAP:-}" ] && od -An -t d8 -N16 "$RENDERER_HEAP")" '
    { kb[$1, $2] += $3; all[$2] += $3 }
    function mb(kb) { return int(kb / 1024 + 0.5) }
    function line(name, row) {
      printf "  %-40s %5d %8d %8d %5d\n", name, mb(kb[row, "pss"]), mb(kb[row, "private"]), mb(kb[row, "written"]), mb(kb[row, "rss"])
    }
    END {
      printf "memory %s: %d MB PSS, %d MB private", what, mb(all["pss"]), mb(all["private"])
      if (budget != "") printf " (budget %d MB PSS)", budget
      print ""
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
      if (all["swap"] > 5 * 1024)
        printf "warning: %d MB of the process is swapped out, so the other numbers are too low\n", mb(all["swap"])
      exit budget != "" && mb(all["pss"]) > budget
    }'
code=$?
[ -n "$gpu" ] || exit $code

# Every open file's fdinfo, each starting with "pos:". Several descriptors share one GPU client, counted once. Its
# drm-memory-* lines are read; Intel's drivers have none, only drm-resident-*. A number without a unit is in bytes.
gpu_memory() {
  for p in $pids; do cat "$root/proc/$p/fdinfo/"* 2>/dev/null; done |
    awk '
      function client(   r) {
        if (id != "" && !seen[driver, pdev, id]++) {
          if (old) for (r in memory) sum[r] += memory[r]
          else for (r in resident) sum[r] += resident[r]
        }
        id = driver = pdev = ""; old = 0; split("", memory); split("", resident)
      }
      function kib() { return $3 == "KiB" ? $2 : $3 == "MiB" ? $2 * 1024 : $2 / 1024 }
      $1 == "pos:" { client() }
      $1 == "drm-client-id:" { id = $2 }
      $1 == "drm-driver:" { driver = $2 }
      $1 == "drm-pdev:" { pdev = $2 }
      /^drm-memory-/ { r = substr($1, 12, length($1) - 12); memory[r] = kib(); old = 1 }
      /^drm-resident-/ { r = substr($1, 14, length($1) - 14); resident[r] = kib() }
      END { client(); for (r in sum) printf "%s %d\n", r, sum[r] }' | sort -r
}
memory=$(gpu_memory)
if [ -z "$memory" ]; then echo "GPU memory: none reported by the driver"; else
  echo "GPU memory, MB, not in the total above"
  awk '{ printf "  %-40s %5d\n", $1, $2 / 1024 + 0.5; all += $2 }
    END { printf "  %-40s %5d\n", "all", all / 1024 + 0.5 }' <<<"$memory"
fi

files=$(for p in $pids; do cat "$root/proc/$p/smaps" 2>/dev/null; done |
  awk -v graphics="$graphics" '/^[0-9a-f]+-[0-9a-f]+ / && $0 ~ graphics { sub(/.*\//, ""); print }' | sort -u | xargs)
echo "graphics driver files: ${files:-none}"
# Lavapipe can stay loaded next to a real driver, so what the process holds of a GPU decides: a DRM client, which must
# have memory when lavapipe is loaded, or a device of NVIDIA's own driver, which reports nothing. NVIDIA's device is
# also held through GL alone, so a process set to use only lavapipe draws with it whatever it holds.
held=$(for p in $pids; do
  cat "$root/proc/$p/fdinfo/"* 2>/dev/null | grep '^drm-client-id:'
  readlink "$root/proc/$p/fd/"* | grep '^/dev/nvidia[0-9]'
done)
if tr '\0' '\n' 2>/dev/null <"$root/proc/$pid/environ" | grep -qE '^VK_(ICD_FILENAMES|DRIVER_FILES)=[^:]*lvp_icd[^:]*$'; then
  echo "software renderer: in use (the process is set to use only lavapipe)"
elif [[ $held = */dev/nvidia* && $files = *libvulkan_lvp* ]]; then
  echo "software renderer: not in use (NVIDIA's device alone says so, and lavapipe is loaded too)"
elif [[ $held = */dev/nvidia* ]] || [[ $memory =~ \ [1-9] ]] || { [ -n "$held" ] && [[ $files != *libvulkan_lvp* ]]; }; then
  echo "software renderer: not in use"
else
  echo "software renderer: in use (no GPU is held by the process)"
fi
exec "$0" --idle "$pid"
