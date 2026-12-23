#!/usr/bin/env bash
set -euo pipefail
# "After a successful sign-in, a 'Getting your mail' step shows a progress bar at the true ratio,
# with 'Inbox · 3,120 of 5,040 headers' from SyncEvent::Progress. It updates as batches land."
cargo nextest run -p app -E 'test(sync_progress_reads_as_headers_with_grouped_counts) | test(first_sync_shows_the_true_ratio_and_updates_as_batches_land) | test(signing_in_from_the_welcome_opens_the_first_sync_step)'
# "On the same step, Appearance (Light / Dark / System swatches) and Density (Comfortable /
# Compact) apply live and are saved to Settings (UI test)."
cargo nextest run -p app -E 'test(first_sync_appearance_and_density_apply_live_and_are_saved)'
# "Continue is enabled at once, so reading can start before the sync finishes. Mail can be read
# once the newest headers are in."
cargo nextest run -p app -E 'test(first_sync_continue_is_enabled_at_once_and_opens_the_inbox)'
# "A fixture script produces the step mid-sync, in light and dark at 1280x800": the driver reads
# the progress command the script uses, and the script takes both screenshots.
cargo nextest run -p app --features driver -E 'test(progress_takes_a_mailbox_and_counts)'
grep -q '^progress INBOX 3120 5040$' scripts/ui/fixture/first-launch/first-sync.txt
grep -q '^screenshot first-sync-mid-light.png$' scripts/ui/fixture/first-launch/first-sync.txt
grep -q '^screenshot first-sync-mid-dark.png$' scripts/ui/fixture/first-launch/first-sync.txt
