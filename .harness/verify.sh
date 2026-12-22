#!/usr/bin/env bash
set -euo pipefail

# "An Avatar component draws the sender's initial in ink on label-n, where n is a stable hash of
# the lowercased address over label-1…4. Unit test: the same address always gets the same n, and
# the hash is spread over all four."
cargo nextest run -p app --lib -E 'test(the_same_address_always_gets_the_same_tint) | test(tints_spread_over_all_four_labels) | test(an_avatar_shows_the_first_letter_capitalised)'
cargo nextest run -p app --lib -E 'test(every_text_role_reaches_4_5_to_1)'

# "Comfortable rows (~84 px, 12 px padding): avatar lane; line 1 sender · time; line 2 subject —
# snippet, with the label chip at the end. Compact rows (36 px): dot lane, sender in a fixed
# column, subject — snippet, then time. Both come from Density, and the snippet is shown in real
# rows, not only in the gallery."
cargo nextest run -p app --test components -E 'test(rows_are_as_tall_as_their_density) | test(a_label_chip_sits_at_the_end_of_the_second_line)'
cargo nextest run -p mail-store -E 'test(a_thread_row_carries_its_newest_messages_snippet) | test(a_snippet_is_one_line_without_quotes) | test(a_snippet_leaves_out_image_link_and_heading_markup)'
cargo nextest run -p app --lib -E 'test(rows_take_the_snippet_from_the_store)'

# "Unread: sender and subject at 600 in ink, time in ink, and the unread-dot. Read: 400 in mute.
# The time is tabular and right-aligned in a fixed slot, and the flag has its own slot. The
# thread count is a mute '· 3'."
cargo nextest run -p app --test components -E 'test(read_rows_are_mute_at_400_and_unread_rows_ink_at_600) | test(the_flag_never_moves_the_time)'
cargo nextest run -p app --lib -E 'test(a_thread_count_reads_as_a_dot_and_the_count) | test(a_single_message_has_no_count)'

# "States, each visibly distinct in the gallery: hover (active), selected cursor (selected plus a
# 2 px ink bar), checked (active, with a check replacing the avatar in the same lane so the text
# never moves), and keyboard focus. components.rs test asserts the text's x offset is the same
# checked and unchecked."
cargo nextest run -p app --test components -E 'test(checked_rows_keep_the_text_where_it_was) | test(the_gallery_shows_every_row_state)'

# "scripts/ui/gallery.txt and inbox.txt produce screenshots of comfortable, compact and
# multi-select in light and dark at 1280×800"
cargo nextest run -p app --features driver --lib -E 'test(driver)'
for mode in light dark; do
  grep -Eq "^screenshot gallery-$mode\.png$" scripts/ui/gallery.txt
  for shot in inbox-1280x800 inbox-multi-select inbox-compact; do
    grep -Eq "^screenshot $shot-$mode\.png$" scripts/ui/inbox.txt
  done
done
