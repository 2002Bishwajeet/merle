#!/usr/bin/env bash
# Reads a running process on a Mac, as scripts/rss.sh does on Linux: its physical footprint (the number Activity Monitor
# shows, graphics memory included) now and at its peak, the graphics memory and malloc's heap in it, and over 60 seconds
# its CPU time and the times it woke the processor from idle. Only the process itself is read, not its children.
# It uses tools that come with macOS, needs no administrator rights for your own processes, and prints nothing the
# tools say but numbers, the chip and the macOS version, so the output can be published.
#   scripts/rss-mac.sh PID
# Runs under macOS's bash 3.2 and awk.
set -uo pipefail
pid=${1:-}
case $pid in '' | *[!0-9]*) echo "usage: rss-mac.sh PID" >&2; exit 2 ;; esac
[ -n "$(ps -p "$pid" -o pid= 2>/dev/null)" ] || { echo "no process $pid to measure"; exit 2; }
seconds=${IDLE_SECONDS:-60}
refused="can't read process $pid (not allowed?)"

echo "chip: $(sysctl -n machdep.cpu.brand_string 2>/dev/null || echo unknown)"
echo "macOS: $(sw_vers -productVersion 2>/dev/null || echo unknown)"

# Before the minute, as footprint pauses the process while it reads.
if report=$(footprint -p "$pid" 2>/dev/null); then
  awk '
    function mb(number, unit) {
      return unit == "B" ? number / 1048576 : unit == "KB" ? number / 1024 : unit == "GB" ? number * 1024 : number
    }
    function shown(value) { return value == "" ? "not reported" : sprintf("%.1f MB", value) }
    $1 == "phys_footprint:" { now = mb($2, $3) }
    $1 == "phys_footprint_peak:" { peak = mb($2, $3) }
    # A row of the table: Dirty, Clean and Reclaimable with their units, the number of regions, the category.
    $2 ~ /^([KMG]?B)$/ {
      dirty = mb($1, $2)
      category = $0
      sub(/^ *([0-9.]+ +[KMG]?B +)+[0-9]+ +/, "", category)
      if (category == "TOTAL") table = 1
      else if (category ~ /^(IOSurface|IOAccelerator)|\(graphics\)$/) graphics += dirty
      else if (category ~ /^MALLOC/) heap += dirty
    }
    END {
      printf "footprint: %s now, %s at its peak\n", shown(now), shown(peak)
      if (!table) { print "  graphics and heap: footprint printed no table"; exit }
      printf "  %-40s %s\n", "graphics (IOSurface, IOAccelerator)", shown(graphics + 0)
      printf "  %-40s %s\n", "heap (MALLOC)", shown(heap + 0)
    }' <<<"$report"
else
  echo "footprint: $refused"
fi

# ps prints the CPU time as minutes:seconds.hundredths, with hours in front once there are some.
cpu_seconds() {
  ps -p "$pid" -o time= 2>/dev/null |
    awk -F: 'NF > 1 { for (i = 1; i <= NF; i++) total = total * 60 + $i; printf "%.2f", total }'
}
# top counts since the process started (-c e) and may mark a number with + or -.
wakeups() {
  top -l 1 -c e -pid "$pid" -stats pid,idlew 2>/dev/null |
    awk -v pid="$pid" '{ id = $1; count = $2; gsub(/[^0-9]/, "", id); gsub(/[^0-9]/, "", count) }
      id == pid && count != "" { print count; exit }'
}
cpu_before=$(cpu_seconds) wakeups_before=$(wakeups)
"${RSS_SLEEP:-sleep}" "$seconds"
cpu_after=$(cpu_seconds) wakeups_after=$(wakeups)

if [ -n "$cpu_before" ] && [ -n "$cpu_after" ]; then
  awk -v used="$cpu_after" -v before="$cpu_before" -v seconds="$seconds" 'BEGIN {
    used -= before
    printf "CPU time over %d s: %.0f ms (%.2f%% of one core)\n", seconds, used * 1000, used * 100 / seconds }'
else
  echo "CPU time: ps $refused"
fi
if [ -n "$wakeups_before" ] && [ -n "$wakeups_after" ]; then
  awk -v woken=$((wakeups_after - wakeups_before)) -v seconds="$seconds" 'BEGIN {
    printf "idle wake-ups over %d s: %d (%.2f a second)\n", seconds, woken, woken / seconds }'
else
  echo "idle wake-ups: top $refused"
fi
