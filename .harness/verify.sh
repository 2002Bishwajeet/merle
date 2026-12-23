#!/usr/bin/env bash
# Acceptance contract for #500: seven tests quarantined after a CI failure that passed on rerun.
# `a_send_that_arrives_behind_settings_asks_for_no_frames` is not on main: it lives on the open
# PR for #397 (crates/app/tests/agent_card.rs there), so it has no block here.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"

app_tests=(
  theme::literals::app_code_outside_the_theme_has_no_colour_or_pixel_literals
  mail::tests::another_agent_call_keeps_the_waiting_sends_files_listed
  inbox::tests::the_approve_shortcut_needs_the_card_shown
  compose::tests::the_headers_sum_up_once_the_text_has_focus_and_open_again_on_to
)
ui_test=close_sits_alone_at_the_top_right_and_send_leads_the_bottom_bar
mcp_test=run::tests::keyring_connect_signs_in_with_the_password_it_reads_and_remembers_what_it_refused

app_filter=$(printf 'test(=%s) | ' "${app_tests[@]}")
app_filter="${app_filter% | }"
run_all() {
  cargo nextest run -p app --lib --retries 0 --no-tests=fail -E "$app_filter"
  cargo nextest run -p app --test ui --retries 0 --no-tests=fail -E "test(=$ui_test)"
  cargo nextest run -p mail-mcp --lib --retries 0 --no-tests=fail -E "test(=$mcp_test)"
}

# "For each test, the PR names the cause of the flake, and fixes the test, or the code under test
# when it is a real race (test)."
# The literals test reads the sources of the checkout it runs in, not the one that built its binary:
# a reused binary scanning another checkout passed the literal it should have caught.
cargo nextest run -p app --lib --retries 0 --no-tests=fail \
  -E 'test(=theme::literals::the_scan_reads_the_checkout_the_test_runs_in)'
run_all

# "No test waits on wall-clock sleeps; each waits on a deterministic signal (the GPUI executor run
# until parked, a channel, or an explicit event)."
body() { awk -v name="fn ${1##*::}(" 'index($0, name) { on = 1; print; next } on && /^ *#\[/ { exit } on' "${@:2}"; }
no_clock() {
  local text
  text=$(body "$@")
  [ -n "$text" ] || { echo "no body found for $1" >&2; exit 1; }
  if grep -nE 'sleep\(|\.timer\(|Instant::now' <<<"$text"; then echo "$1 waits on the clock" >&2; exit 1; fi
}
for test in "${app_tests[@]}"; do no_clock "$test" crates/app/src/*.rs crates/app/src/theme/*.rs; done
no_clock "$ui_test" crates/app/tests/ui.rs
no_clock "$mcp_test" crates/mcp/src/run.rs
run_all

# "Each passes 10 times in a row on CI with nextest `--retries 0`, and is taken out of quarantine."
for run in $(seq 1 10); do
  echo "run $run of 10"
  run_all
done
