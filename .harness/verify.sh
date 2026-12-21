#!/usr/bin/env bash
set -euo pipefail

# "Flag changes outside the 1,000 window are caught on a bounded schedule, either by sliding the
# window each sweep (sweep N compares slice N) or by a full compare every Kth sweep. An engine test
# covers a 2,500-message mailbox without CONDSTORE."
cargo nextest run -p mail-store --test sync -E 'test(watcher_without_condstore_compares_every_flag_of_2500_messages_on_every_fourth_sweep)'

# "The 'needs full compare' state after a refused action is saved and cleared only after a
# successful Compare::All. A test extends
# watcher_with_condstore_compares_every_flag_after_a_refused_actions_sync_failed to the
# no-CONDSTORE case."
cargo nextest run -p mail-store --test sync -E 'test(watcher_without_condstore_compares_every_flag_after_a_refused_actions_sync_failed) | test(watcher_without_condstore_compares_every_flag_after_a_reconnect_whose_compare_failed_too) | test(mailbox_sync_without_condstore_after_a_refused_action_compares_every_flag) | test(refused_actions_mailbox_is_compared_in_full_until_one_compare_succeeds)'

# "The existing #108 tests still pass."
cargo nextest run -p mail-store --test sync
cargo nextest run -p engine --lib -E 'test(sync::) | test(notifications::)'
