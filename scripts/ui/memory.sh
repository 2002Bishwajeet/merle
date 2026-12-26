#!/usr/bin/env bash
# Measures the real window's memory (scripts/rss.sh) at three points and fails when one is over its budget or a first
# sync leaves too much behind. Runs under Xvfb with a session bus of its own (scripts/ui-check.sh); needs podman's mail
# fixture up, and starts from an empty profile.
#   scripts/ui/memory.sh <app>
# The budgets, in MB of PSS, are about 10% over what CI's release build measures. docs/HARNESS.md says what each is for.
set -uo pipefail
cd "$(git rev-parse --show-toplevel)"
app=$1 messages=10000
synced_budget=300 closed_budget=300 restart_budget=300 kept_mb=25
work=$(mktemp -d)
export RUST_MAIL_HOME=$work/profile RENDERER_HEAP=$work/renderer-heap
trap 'kill $(jobs -p) 2>/dev/null; wait; rm -rf "$work"' EXIT
fail=0
stop() { echo "FAIL memory: $1"; tail -20 "$work/app.log"; exit 1; }

cc -O2 -shared -fPIC -ftls-model=initial-exec -o "$work/renderer-heap.so" scripts/ui/renderer-heap.c || stop "no cc"
{ scripts/fixture/seed.sh && scripts/fixture/fill.sh $messages; } || stop "the fixture took no mail"
echo "account bob" | GPUI_KIT_DRIVER=stdin "$app" >"$work/app.log" 2>&1 || stop "the driver kept no account"
/usr/bin/python3 scripts/ui/desktop.py tray >"$work/tray.log" 2>&1 &
for _ in $(seq 50); do grep -q ready "$work/tray.log" && break; sleep 0.1; done

launch() {
  rm -f "$RENDERER_HEAP"
  LD_PRELOAD=$work/renderer-heap.so "$app" >"$work/app.log" 2>&1 & pid=$!
}
# Waits until the app has used almost no CPU for 10 seconds, longer than the quiet it waits for before it gives memory
# back (crates/app/src/memory.rs).
settle() {
  local quiet=0 before=0 now started=$SECONDS
  while [ $quiet -lt 10 ]; do
    [ $((SECONDS - started)) -lt 180 ] || stop "still busy after 3 minutes, $1"
    sleep 1
    now=$(awk '{ print $14 + $15 }' "/proc/$pid/stat" 2>/dev/null) || stop "the app ended, $1"
    if [ $((now - before)) -le 5 ]; then quiet=$((quiet + 1)); else quiet=0; fi
    before=$now
  done
  echo "memory: idle after $((SECONDS - started)) s, $1"
}
# measure <budget> <when>: prints the reading and sets `private`.
measure() {
  local reading
  settle "$2"
  reading=$(scripts/rss.sh "$pid" "$1" "$2") || { echo "FAIL memory over budget $2"; fail=1; }
  echo "$reading"
  private=$(sed -n 's/^memory .* MB PSS, \([0-9]*\) MB private.*/\1/p' <<<"$reading")
}
unread() {
  dbus-send --session --print-reply=literal --dest="org.kde.StatusNotifierItem-$pid-1" /StatusNotifierItem \
    org.freedesktop.DBus.Properties.Get string:org.kde.StatusNotifierItem string:Title
}

launch
measure $synced_budget "after a first sync"
synced=$private
title=$(unread)
[[ $title = *"($messages unread)"* ]] || stop "the sync didn't bring all $messages messages: $title"
/usr/bin/python3 scripts/ui/desktop.py close || stop "the window didn't close"
measure $closed_budget "with the window closed"
kill "$pid"; wait "$pid"
launch
measure $restart_budget "after a restart"
scripts/rss.sh growth "$synced" "$private" $kept_mb || { echo "FAIL memory left over from a first sync"; fail=1; }
exit $fail
