#!/usr/bin/env bash
# Measures what Merle and Thunderbird hold in memory at rest, with the same account: bob of the mail fixture, with
# 10,000 generated messages in his Inbox. Each starts from an empty profile and syncs. Then it is started again, left
# alone for five minutes with its window open, and read with scripts/rss.sh --gpu, its child processes included: five
# times over. Ends with a table of the medians, each with the lowest and the highest run, for docs/BENCHMARKS.md, which
# says how to read it.
#   scripts/bench/rss.sh [merle] [thunderbird]   both when none is named
#   RUNS=5 REST=300                              how often each is read, and after how many seconds
#   MERLE=<path>                                 a driver build of Merle to measure instead of building one
# A Thunderbird that isn't installed is skipped. Merle is built with its headless driver, which takes the account from
# this script and trusts the fixture's certificate. The windows open on the desktop this runs on, so leave the computer
# alone meanwhile. Without a desktop they open in Xvfb with Mesa's software renderer, whose numbers say nothing about a
# computer with a GPU. It resets the mail fixture.
set -uo pipefail
cd "$(git rev-parse --show-toplevel)"
runs=${RUNS:-5} rest=${REST:-300}
busy=1200 # seconds a client may take to sync, and to come to rest: Thunderbird indexes mail for over five minutes
[ $# -gt 0 ] || set -- merle thunderbird
clients=()
for client; do
  case $client in
    merle) clients+=(merle) ;;
    thunderbird)
      if command -v thunderbird >/dev/null; then clients+=(thunderbird)
      else echo "SKIP thunderbird: it isn't installed"; fi ;;
    *) echo "usage: scripts/bench/rss.sh [merle] [thunderbird]"; exit 2 ;;
  esac
done
[ ${#clients[@]} -gt 0 ] || exit 0

if [ -z "${DISPLAY:-}${WAYLAND_DISPLAY:-}" ]; then
  lavapipe=$(ls /usr/share/vulkan/icd.d/lvp_icd*.json 2>/dev/null | head -1)
  [ -z "$lavapipe" ] || export VK_ICD_FILENAMES=$lavapipe
  # Under a session bus of its own, podman finds no systemd to start a container with.
  flock -o /tmp/rust-mail-fixture.lock scripts/fixture/up.sh || exit 1
  exec dbus-run-session -- xvfb-run -a -s '-screen 0 1280x800x24' "$0" "${clients[@]}"
fi

work=$(mktemp -d)
trap 'kill $(jobs -p) 2>/dev/null; wait; rm -rf "$work"' EXIT
touch "$work/app.log"
source scripts/ui/session.sh

if [[ " ${clients[*]} " = *" merle "* ]]; then
  bin=${MERLE:-$(cargo build --release -p app --features driver --locked --message-format=json-render-diagnostics |
    jq -r 'select(.executable != null) | .executable' | tail -1)}
  [ -x "$bin" ] || stop "no build of Merle"
fi

# The lock scripts/ui-check.sh takes too. Nothing that may outlive this script inherits it.
exec 9>/tmp/rust-mail-fixture.lock
flock 9
{ scripts/fixture/up.sh && scripts/fixture/seed.sh && scripts/fixture/fill.sh 10000; } 9>&- ||
  stop "the fixture took no mail"

# start <client>: on its profile, as $pid.
start() {
  case $1 in
    merle) RUST_MAIL_HOME=$work/merle launch 9>&- ;;
    thunderbird)
      TMPDIR=$work thunderbird --no-remote --profile "$work/thunderbird" >"$work/app.log" 2>&1 9>&- &
      pid=$! ;;
  esac
}
end() { kill "$pid"; wait "$pid"; } 2>/dev/null

# first_sync <client>: from an empty profile until the list of all the mail is stored, in a file of over 4 MB.
first_sync() {
  local list=mail.db
  mkdir "$work/$1"
  if [ "$1" = thunderbird ]; then
    list=INBOX.msf
    /usr/bin/python3 scripts/bench/thunderbird-profile.py "$work/thunderbird" || stop "no profile for Thunderbird"
  fi
  start "$1"
  [ "$1" != merle ] || add_bob
  for _ in $(seq $busy); do
    [ -z "$(find "$work/$1" -name "$list" -size +4M)" ] || { settle "$1, after its first sync" $busy; end; return; }
    sleep 1
  done
  stop "$1 didn't sync the mail"
}

# median <numbers...>: with the lowest and the highest when they differ.
median() {
  printf '%s\n' "$@" | sort -n | awk '
    { n[NR] = $1 }
    END {
      printf "%s", NR % 2 ? n[(NR + 1) / 2] : (n[NR / 2] + n[NR / 2 + 1]) / 2
      if (n[1] != n[NR]) printf " (%s-%s)", n[1], n[NR]
    }'
}

table=
for client in "${clients[@]}"; do
  first_sync "$client"
  pss=() private=() rss=() gpu=()
  for run in $(seq "$runs"); do
    start "$client"
    sleep "$rest"
    settle "$client, run $run" $busy
    scripts/rss.sh --gpu "$pid" >"$work/reading" || stop "no reading of $client"
    cat "$work/reading"
    read -r p v r < <(awk '$1 == "total" { print $2, $3, $5 }' "$work/reading")
    pss+=("$p") private+=("$v") rss+=("$r")
    gpu+=("$(awk '$1 == "all" { mb = $2 } END { print mb + 0 }' "$work/reading")")
    drawn=$(sed -nE 's/^software renderer: (not in use|in use).*/\1/p' "$work/reading")
    end
  done
  if [ "$client" = merle ]; then version=$("$bin" --version); else version=$(thunderbird --version); fi
  table+="| $version | $runs | $(median "${pss[@]}") | $(median "${private[@]}") | $(median "${rss[@]}")"
  table+=" | $(median "${gpu[@]}") | $drawn |"$'\n'
done
echo
echo "| Client | Runs | PSS, MB | Private, MB | RSS, MB | GPU memory, MB | Software renderer |"
echo "|---|---|---|---|---|---|---|"
echo -n "$table"
