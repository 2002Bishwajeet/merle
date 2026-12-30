#!/usr/bin/env bash
# Measures the real window's memory (scripts/rss.sh) at four points and fails when one is over its budget or a first
# sync leaves too much behind. Closed to the tray and after the restart, it also watches for a minute what the app does
# at rest, and fails when that takes more CPU time or wake-ups than its budgets. It goes through a first launch as a
# user does: the onboarding, bob's account, and the first sync of his 10,000 messages. Runs under Xvfb with a session
# bus of its own (scripts/ui-check.sh). It resets the mail fixture, which has to be up, and uses a profile of its own.
#   scripts/ui/memory.sh <app>
# The memory budgets, in MB of PSS, are about 10% over what CI's build (the `ci` profile) measures, and the ones at rest, in % of
# one core and wake-ups a second, 20%. docs/HARNESS.md says what each is for.
set -uo pipefail
cd "$(git rev-parse --show-toplevel)"
bin=$1 messages=10000
synced_budget=219 closed_budget=108 restart_budget=145 started_budget=207
tray_cpu=0.0042 tray_wakes=0.6 open_cpu=0.2 open_wakes=12
work=$(mktemp -d)
export RUST_MAIL_HOME=$work/profile RENDERER_HEAP=$work/renderer-heap
trap 'kill $(jobs -p) 2>/dev/null; wait; rm -rf "$work"' EXIT
fail=0
touch "$work/app.log"
stop() { echo "FAIL memory: $1"; tail -20 "$work/app.log"; exit 1; }

cc -O2 -shared -fPIC -ftls-model=initial-exec -o "$work/renderer-heap.so" scripts/ui/renderer-heap.c || stop "no cc"
{ scripts/fixture/seed.sh && scripts/fixture/fill.sh $messages; } || stop "the fixture took no mail"
/usr/bin/python3 scripts/ui/tray.py >"$work/tray.log" 2>&1 &
for _ in $(seq 50); do grep -q ready "$work/tray.log" && break; sleep 0.1; done

# The app reads commands from this script and answers each with a line (crates/app/src/driver.rs, `listen`).
launch() {
  rm -f "$RENDERER_HEAP"
  coproc app { LD_PRELOAD=$work/renderer-heap.so GPUI_KIT_DRIVER=window exec "$bin" 2>"$work/app.log"; }
  pid=$app_PID
}
# Repeats a command for up to 30 seconds, until what it names shows.
app() {
  local answer=
  for _ in $(seq 150); do
    echo "$1" >&"${app[1]}"
    IFS= read -r -t 30 answer <&"${app[0]}" || break
    [[ $answer = '{"ok":true'* ]] && return
    sleep 0.2
  done
  stop "$1: ${answer:-no answer}"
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
# measure <budget> <when>: prints the reading and keeps it in "$work/<when>".
measure() {
  settle "$2"
  scripts/rss.sh "$pid" "$1" "$2" >"$work/$2" || { echo "FAIL memory over budget $2"; fail=1; }
  cat "$work/$2"
}
# rest <CPU budget> <wake-ups budget> <when>: watches the app at rest, then has a message arrive, which shows within
# seconds only when the account was connected and in IDLE: without it, sync looks for mail every 5 minutes.
rest() {
  scripts/rss.sh --idle "$pid" "$1" "$2" "$3" || { echo "FAIL busy at rest $3"; fail=1; }
  scripts/fixture/fill.sh 1 >/dev/null || stop "the fixture took no message"
  messages=$((messages + 1))
  for _ in $(seq 100); do [[ $(title) = *"($messages unread)"* ]] && return; sleep 0.1; done
  stop "the account wasn't in IDLE $3: $(title)"
}
# The tray icon's title, which counts the unread mail.
title() {
  dbus-send --session --print-reply=literal --dest="org.kde.StatusNotifierItem-$pid-1" /StatusNotifierItem \
    org.freedesktop.DBus.Properties.Get string:org.kde.StatusNotifierItem string:Title
}

launch
while IFS= read -r command; do app "$command"; done <<'COMMANDS'
click welcome-get-started
expect setup-email
type bob@rust-mail.test
key enter
expect setup-sign-in
click setup-host
type 127.0.0.1
click setup-port
key ctrl-a
type 31993
click setup-password
type bob-fixture-pw
key enter
click seal-go
click seal-continue
click first-sync-continue
expect sender-photos-question
key escape
expect bob@rust-mail.test/Inbox
COMMANDS
measure $synced_budget "after a first sync"
[[ $(title) = *"($messages unread)"* ]] || stop "the sync didn't bring all $messages messages: $(title)"
app close
measure $closed_budget "with the window closed"
rest $tray_cpu $tray_wakes "with the window closed"
kill "$pid"; wait "$pid"
launch
# Read twice: at once, as a first sync's leftovers are told against it, and once nobody has used the window for a
# minute, when the program's code has been given back (crates/app/src/memory.rs, `REST`).
measure $started_budget "after a restart"
sleep 60
measure $restart_budget "after a restart, at rest"
rest $open_cpu $open_wakes "with the window open"
scripts/rss.sh growth "$work/after a first sync" "$work/after a restart" 25 || { echo "FAIL memory left over from a first sync"; fail=1; }
exit $fail
