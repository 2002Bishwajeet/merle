#!/usr/bin/env bash
set -euo pipefail
[ ! -f "$(dirname "$0")/lane" ] || [ -n "${ERGANE_THROTTLED:-}" ] || { echo "verify.sh runs only through the throttle here: <ergane>/bin/throttle.sh bash .harness/verify.sh" >&2; exit 2; }
cd "$(git rev-parse --show-toplevel)"

# "At the end of the undo-send window the task pushes Sending or Queued [...] pushes 'Queued, will send when online' over
# the 'Sent' toast. [...] The Failed case is similar"
cargo nextest run --locked -p app --lib -E 'test(=inbox::tests::a_send_reported_before_its_undo_window_ends_keeps_what_was_said)'

# "The 'Sending in N s' countdown calls push_undo_toast once per second [...] update the message in place"
cargo nextest run --locked -p app --lib -E 'test(=inbox::tests::the_countdown_of_a_send_changes_in_the_toast_already_up)'

# "After Retry the strip disappears and the account shows as syncing for that whole time with no connection attempt"
# "Status::Offline is set for every SyncEvent::Retrying, including a busy server or too many connections"
cargo nextest run --locked -p mail-store --test sync -E 'test(=woken_while_a_busy_server_is_left_alone_the_watcher_says_so_again)'
cargo nextest run --locked -p app --lib -E 'test(=inbox::tests::a_retry_a_busy_server_puts_off_brings_the_strip_and_its_button_back)'
cargo nextest run --locked -p app --lib -E 'test(=inbox::tests::an_offline_account_has_a_strip_under_the_list_header_whose_retry_says_so)'

# "Show inbox zero or the folder sentence only when every listed mailbox has synced and has no history left [...] Add a
# test with history_below set and SyncEvent::Retrying"
# "Show inbox zero only when every Inbox listed has synced [...] Add a test with an unsynced Inbox and Status::Offline"
cargo nextest run --locked -p app --lib -E 'test(=inbox::tests::a_folder_whose_first_fetch_was_cut_off_is_not_called_empty)'

# "Any sentence wider than the pane is cut off instead of wrapped [...] Add a components test that a long error sentence
# stays inside a narrow pane, and have the driver's body failed include the last-synced text"
cargo nextest run --locked -p app --test components -E 'test(=a_long_sentence_wraps_inside_a_narrow_pane)'
grep -q '^expect-label empty-state mail last synced' scripts/ui/states.txt

# From the review of the fix for "a busy server or too many connections [...] waking the worker does not end the pause":
# an answered wake must not have filing sign in to the server meanwhile
cargo nextest run --locked -p mail-service --lib -E 'test(=tests::inbox::filing_leaves_alone_a_server_that_sync_failed_to_reach)'
