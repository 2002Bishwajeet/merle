#!/usr/bin/env bash
# The UI checks CI's `ui` job runs (ADR-0007). Builds the app (the `ci` profile on CI, the faster `ui` locally) with
# its headless driver, plays every scripts/ui/*.txt flow through it under xvfb-run, writing screenshots into
# $EVIDENCE_DIR, then the scripts/ui/fixture/*.txt flows against the local mail fixture when podman is installed (a
# fixture that doesn't start fails the check), after the first-launch/ ones, which each start from an empty profile.
# The others share one profile, which holds a demo account of 10,000 messages next to the fixture's. With that profile
# the real window is closed and opened again ten times (#737): each opening must take under 0.5 s and show the same
# mail at the same place, and closing must let go of Vulkan and not grow the app's memory. Last, with the fixture, it
# measures the memory of the real window under Xvfb after a first sync of 10,000 messages, closed to the tray and
# after a restart, and its CPU time and wake-ups at rest (scripts/ui/memory.sh, which holds the budgets). From seeding
# the fixture to the end it holds the host-wide lock the fixture_* tests take (crates/fixture), so it never resets the
# server under another worktree's tests; the fixture starts and seeds while the app builds. Renders with Mesa lavapipe
# when it is installed, so local and CI numbers compare. Exits non-zero on any failure.
#   scripts/ui-check.sh
#   EVIDENCE_DIR=evidence/13 scripts/ui-check.sh
set -uo pipefail
cd "$(git rev-parse --show-toplevel)"
out=$(realpath -m "${EVIDENCE_DIR:-evidence}")
lavapipe=$(ls /usr/share/vulkan/icd.d/lvp_icd*.json 2>/dev/null | head -1)
[ -n "$lavapipe" ] && export VK_ICD_FILENAMES=$lavapipe
xvfb=(xvfb-run -a -s '-screen 0 1280x800x24')

# CI builds the `ci` profile (Cargo.toml), which is release without the slow link. Locally `ui` rebuilds much faster;
# its readings are only a warning, CI's count.
cargo_profile=${UI_CHECK_PROFILE:-$([ -n "${CI:-}" ] && echo ci || echo ui)}
fixture=0
if command -v podman >/dev/null; then
  exec 9>/tmp/rust-mail-fixture.lock
  flock 9
  # podman's conmon outlives the container start and keeps every fd it inherits: with the lock's,
  # it would hold the lock until the fixture stops.
  (scripts/fixture/up.sh && scripts/fixture/seed.sh) 9>&- &
  fixture=$!
fi
bin=$(cargo build -p app --features driver --profile "$cargo_profile" --locked --message-format=json-render-diagnostics |
  jq -r 'select(.executable != null) | .executable' | tail -1)
[ -x "$bin" ] || { echo "ui-check: build failed"; wait; exit 1; }
mkdir -p "$out"
profile=$(mktemp -d)
trap 'rm -rf "$profile"' EXIT

fail=0
play() {
  echo "ui-check: ${1#"$PWD"/}"
  (cd "$out" && GPUI_KIT_DRIVER=stdin "${xvfb[@]}" "$bin" <"$1") || { echo "FAIL ${1##*/}"; fail=1; }
}
for flow in "$PWD"/scripts/ui/*.txt; do play "$flow"; done
DICPATH=$PWD/scripts/ui/spelling LC_ALL=en_US.UTF-8 play "$PWD/scripts/ui/spelling/spelling.txt"
root=$PWD; mkdir -p "$out/900x700"
(cd "$out/900x700" && GPUI_KIT_DRIVER_SIZE=900x700 GPUI_KIT_DRIVER=stdin "${xvfb[@]}" "$bin" <"$root/scripts/ui/onboarding.txt") ||
  { echo "FAIL onboarding.txt at 900x700"; fail=1; }
if [ $fixture = 0 ]; then echo "ui-check: SKIP scripts/ui/fixture, reopening the window and the memory and idle readings (podman is not installed)"
elif ! wait $fixture; then echo "FAIL the mail fixture didn't start or seed"; fail=1; fixture=0; fi
if [ $fixture != 0 ]; then
  # A first launch needs a profile without accounts: each of these gets a temporary one.
  for flow in "$PWD"/scripts/ui/fixture/first-launch/*.txt; do play "$flow"; done
  for flow in "$PWD"/scripts/ui/fixture/*.txt; do RUST_MAIL_HOME=$profile play "$flow"; done
  # Memory is private dirty plus swapped, and its growth is read over the last five openings: the first ones
  # fill caches. On lavapipe that was -18 to +8.7 MB in nine runs on a busy laptop, without a trend, so the
  # budget sees a leak of about 2.5 MB an opening. CI's first run grew 7.4 MB over all ten.
  reopen_budget_ms=500 growth_budget_kb=12288
  # Ubuntu's xvfb-run sends stderr to stdout, so only the lines that are numbers are kept.
  reopened=$(RUST_MAIL_HOME=$profile "${xvfb[@]}" "$bin" --reopen 10 | tee /dev/stderr | grep '^{')
  problems=$(jq -rs --argjson ms $reopen_budget_ms --argjson growth $growth_budget_kb '
    map(select(.opened != null)) as $opened | map(select(.closed != null)) as $closed |
    (.[] | .error // empty),
    (if ($opened | length) != 11 or ($closed | length) != 3 then "it did not open 11 times" else
      (if all($opened[1:][]; .ms <= $ms) then empty else "an opening took over \($ms) ms" end),
      (if ($opened | map({rows, first, selected, scroll}) | unique | length) == 1 and $opened[0].rows > 0 then empty
        else "it did not show the same mail, selection and scroll position each time" end),
      (if any($closed[]; .vulkan) then "Vulkan is still loaded with it closed" else empty end),
      (($closed | map(.private_dirty_kb + .swap_kb)) as $held |
        if $held[2] - $held[1] <= $growth then empty else "memory grew by over \($growth) kB in five openings" end)
    end)
  ' <<<"$reopened") || problems=${problems:-its output is not JSON}
  if [ -n "$problems" ]; then
    while read -r problem; do echo "FAIL reopening the window: $problem"; done <<<"$problems"; fail=1
  fi
  started=$SECONDS
  if ! dbus-run-session -- "${xvfb[@]}" scripts/ui/memory.sh "$bin" 9>&-; then
    if [ "$cargo_profile" = release ]; then echo "FAIL memory or idle budgets"; fail=1
    else echo "WARN memory or idle budgets, on the '$cargo_profile' profile; CI's release build decides"; fi
  fi
  echo "ui-check: the memory and idle readings took $((SECONDS - started)) s"
fi
exit $fail
