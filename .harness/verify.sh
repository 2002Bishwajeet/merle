#!/usr/bin/env bash
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
# During backfill, a `sync_changed(by_status = true)` pass plus an Inbox flag check run every N history batches or on a timer. Engine test: during a long backfill, mail appended to Sent appears.
scripts/harness/serial.sh cargo nextest run -p mail-store --test sync -E 'test(watcher_stores_mail_appended_to_sent_during_a_long_history) | test(watcher_compares_the_inbox_flags_every_few_history_batches) | test(watcher_opens_every_mailbox_once_15_minutes_into_a_long_history)'
# `sync_mailbox` stores at most a bounded number of history batches and leaves the rest to the watcher. Engine test.
scripts/harness/serial.sh cargo nextest run -p mail-store --test sync -E 'test(mailbox_sync_stores_a_bounded_part_of_the_history)'
# Two connections backfilling the same mailbox never raise `history_below` (no repeated ranges). Test or documented invariant.
scripts/harness/serial.sh cargo nextest run -p mail-store --test sync -E 'test(two_connections_backfilling_one_mailbox)'
