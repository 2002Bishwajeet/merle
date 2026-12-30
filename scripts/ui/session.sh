# Drives a driver build of the app in a real window, for the scripts that measure it: memory.sh and
# scripts/bench/rss.sh, which source this. They set $bin, the build, and $work, a directory for its log, and export
# RUST_MAIL_HOME. The app starts with a session bus and a display of its own.
stop() { echo "FAIL memory: $1"; tail -20 "$work/app.log"; exit 1; }
# launch [<variable>=<value>...]: starts the app with these variables, as $pid. It reads commands from the script and
# answers each with a line (crates/app/src/driver.rs, `listen`).
launch() {
  coproc app { exec env "$@" GPUI_KIT_DRIVER=window "$bin" 2>"$work/app.log"; }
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
# settle <when> [<seconds at most, 180>]: waits until $pid has used almost no CPU for 10 seconds, longer than the quiet
# the app waits for before it gives memory back (crates/app/src/memory.rs).
settle() {
  local quiet=0 before=0 now started=$SECONDS
  while [ $quiet -lt 10 ]; do
    [ $((SECONDS - started)) -lt "${2:-180}" ] || stop "still busy after ${2:-180} seconds, $1"
    sleep 1
    now=$(awk '{ print $14 + $15 }' "/proc/$pid/stat" 2>/dev/null) || stop "the app ended, $1"
    if [ $((now - before)) -le 5 ]; then quiet=$((quiet + 1)); else quiet=0; fi
    before=$now
  done
  echo "memory: idle after $((SECONDS - started)) s, $1"
}
# Goes through a first launch as a user does, up to the Inbox of the fixture's bob, whose mail then syncs.
add_bob() {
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
}
