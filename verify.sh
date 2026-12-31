#!/usr/bin/env bash
set -euo pipefail
[ ! -f "$(dirname "$0")/lane" ] || [ -n "${ERGANE_THROTTLED:-}" ] || { echo "verify.sh runs only through the throttle here: <ergane>/bin/throttle.sh bash .harness/verify.sh" >&2; exit 2; }
only() { cargo nextest run -p mail-mime --test occurrences -E "test(=$1)"; }

# "The examples of RFC 5545 §3.8.5.3 give the listed dates."
only the_examples_of_rfc_5545_give_the_listed_dates

# "Checked-in cases made with python-dateutil agree, including daily across both daylight-saving changes, last
# weekday of the month, and 29 February."
only cases_made_with_dateutil_agree

# "EXDATE as a date and as a time, RDATE, a moved, a cancelled and a THISANDFUTURE occurrence, and an override that
# moves into the window from outside."
only excluded_dates_are_left_out_by_date_and_by_time
only added_dates_join_the_series
only a_moved_and_a_cancelled_occurrence_say_so
only this_and_future_changes_the_rest_of_the_series
only an_occurrence_moved_into_the_window_from_outside_is_in_it

# "Unknown zone names, Outlook's names and embedded VTIMEZONE parts resolve as invitations do today."
only zones_resolve_as_an_invitations_do
cargo nextest run -p mail-mime --lib -E 'test(/^invitation::tests::/)'

# "An every-second rule from 1970 asked for this month is refused within 10 ms, by our own step limit. 30 February
# ends. A daily series from 1900 gives the right days. A fuzz target finds no panic and no hang."
only perf_an_every_second_rule_is_refused_within_10_ms
only a_rule_with_too_many_steps_is_refused
only thirty_february_ends
only a_daily_series_from_1900_gives_the_right_days
only any_calendar_ends_without_a_panic
test -f fuzz/fuzz_targets/calendar.rs
grep -q '^name = "calendar"$' fuzz/Cargo.toml
grep -Eq '^    calendar\) ' scripts/fuzz.sh

# "No type of calcard-next is public." It is named only inside the body of one private function, so nothing else can
# name its types.
test "$(grep -rl calcard_next --include='*.rs' crates)" = crates/mime/src/event.rs
if grep -nE '^\S.*calcard_next' crates/mime/src/event.rs; then exit 1; fi
