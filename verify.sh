#!/usr/bin/env bash
set -euo pipefail
[ ! -f "$(dirname "$0")/lane" ] || [ -n "${ERGANE_THROTTLED:-}" ] || { echo "verify.sh runs only through the throttle here: <ergane>/bin/throttle.sh bash .harness/verify.sh" >&2; exit 2; }

# [must] open_palette reads every checked row from the store, then keeps only the first. Fix: take the first row only.
cargo nextest run -p app -E 'test(the_palette_reads_one_page_of_rows_however_many_are_checked)'

# [should] A key extended by its owner counts as a new one. Fix: file a follow-up issue. Filed as #916; no code here.

# [should] A failed Resume or another failed switch starts a new pause instead of restoring the end that was kept, and an
# end already over comes back. Fix: restore the end load(&still) read, then follow the clock.
cargo nextest run -p engine -E 'test(a_pause_taken_from_another_notifier_keeps_its_end_unless_that_is_over)'
cargo nextest run -p app -E 'test(a_change_that_is_not_written_leaves_the_pause_with_the_end_it_had)'

# [should] Esc during a list resize leaves the half-dragged width on screen, and a later click outside the content saves
# it. Fix: Esc restores the saved width; a normal release still saves.
cargo nextest run -p app -E 'test(escape_while_the_list_is_resized_restores_its_width_and_a_release_saves_it)'

# [should] 'The New York Times' or 'Dr. Jane Smith' gets the button 'Always from The' or 'Always from Dr.'. Fix: the whole
# display name.
cargo nextest run -p app -E 'test(the_toast_of_a_move_offers_always_from_one_sender_by_name_and_only_undo_for_several)'

# [should] Mail::discard_tab calls Store::delete_tab on the UI thread. Fix: discard in the background, and `Delete tab…`
# on a new tab without a name and rules deletes it once, without an error.
cargo nextest run -p app -E 'test(a_new_tab_is_discarded_off_the_ui_thread_and_only_once)'

# [should] Typing Mar in From, then pasting "reed.example, park.example" over it adds the highlighted contact and loses
# both domains. Fix: accept the suggestion only for the text it was offered for.
cargo nextest run -p app -E 'test(a_list_pasted_over_a_name_adds_its_rules_and_not_the_contact_offered_for_the_name)'
