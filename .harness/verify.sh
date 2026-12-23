#!/usr/bin/env bash
set -euo pipefail

# On archive, delete or snooze, the row's height collapses over ~140 ms ease-out while the next
# row moves up into the cursor. With reduced motion it is instant.
cargo nextest run -p app -E 'test(the_collapse_takes_140_ms_and_eases_out)'
cargo nextest run -p app -E 'test(reduced_motion_collapses_instantly)'
cargo nextest run -p app -E 'test(a_removed_row_is_found_by_comparing_the_lists)'

# One toast, at the bottom centre: 'Archived · "Weekly Digest" · Undo  Ctrl Z' for 5 s. A new
# action replaces the toast instead of stacking a second one.
cargo nextest run -p app -E 'test(toast_text_names_the_verb_and_the_subject)'
cargo nextest run -p app -E 'test(a_new_undo_toast_replaces_the_old_one)'
cargo nextest run -p app -E 'test(the_undo_toast_leaves_after_five_seconds)'

# Undo send uses the same toast ('Sending in 9 s · Undo  Ctrl Z', then 'Sent' or 'Queued, will
# send when online'), with no second notification.
cargo nextest run -p app -E 'test(a_status_toast_replaces_the_undo_toast)'
cargo nextest run -p app -E 'test(sending_counts_down_in_seconds)'

# scripts/ui/undo.txt produces the toast in light and dark at 1280x800 (CI's ui job runs it).
grep -q 'screenshot undo-01-archived-light.png' scripts/ui/undo.txt
grep -q 'screenshot undo-01-archived-dark.png' scripts/ui/undo.txt
