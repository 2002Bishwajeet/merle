#!/usr/bin/env bash
set -euo pipefail

# "A test: a queued MOVE into the Inbox, replayed and synced, raises no alert."
cargo nextest run -p mail-store --test sync -E 'test(a_queued_move_into_the_inbox_raises_no_alert_once_replayed_and_synced)'

# "A test: a state line with alert id `u64::MAX` is skipped (`checked_add`), and
# `a_damaged_queue_loads_what_it_can` covers it."
cargo nextest run -p engine -E 'test(a_damaged_queue_loads_what_it_can)'
grep -q 'u64::MAX' <(sed -n '/fn a_damaged_queue_loads_what_it_can/,/^    }/p' crates/engine/src/notifications.rs)

# "A test: a full flag compare with no seen/deleted changes reports no `Gone` keys."
cargo nextest run -p mail-store --test sync -E 'test(a_full_flag_compare_with_no_seen_or_deleted_change_reports_nothing_gone)'
