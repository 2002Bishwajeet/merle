#!/usr/bin/env bash
set -euo pipefail

# "The top bar (48 px, on frame) shows the drawn monogram mark (cta fill, cta-ink stroke, no
# wordmark) on the left, a centred 32 px search field with a / key hint, and the account button on
# the right. Pressing / focuses the search field (UI test). The search behaves as today's search."
cargo nextest run -p app --test ui -E 'test(the_top_bar_holds_the_mark_the_centred_search_and_the_account_button) | test(pressing_slash_focuses_the_search_in_the_top_bar) | test(searching_lists_the_matching_messages_as_you_type)'
cargo nextest run -p app --lib -E 'test(loads_the_monogram_mark)'

# "The sheet sits on frame, butting against the sidebar and top bar, inset 8 px from the right and
# bottom, with a 1 px line edge, the sheet radius and no shadow. There is no rule between the
# sidebar and the top bar."
cargo nextest run -p app --test ui -E 'test(the_sheet_butts_against_the_sidebar_and_top_bar_inset_from_the_window_edge)'
cargo nextest run -p app --lib -E 'test(the_pixel_widths_in_design_md_hold_at_the_base_font_size) | test(overlays_alone_cast_shadows)'

# "Sidebar order: Compose button (cta / cta-ink, 40 px, key C), then the account's Inbox, Snoozed,
# Sent, Drafts, Archive, then the other folders with + (New folder) in the group header, then
# Accounts, then Scheduled. Settings is one left-aligned row at the bottom. Rows are 36 px, and the
# active row is a selected pill at 600 in ink. UI test on the order and on C."
cargo nextest run -p app --test ui -E 'test(the_sidebar_lists_compose_the_folders_accounts_scheduled_and_settings_in_order) | test(pressing_c_and_clicking_compose_open_a_new_message) | test(sidebar_rows_are_36_px)'
cargo nextest run -p app --lib -E 'test(special_mailboxes_come_first_in_a_fixed_order)'

# "Counts: Inbox and user folders show unread, Drafts its total, and Archive, Sent and Trash none
# (unit test on the count rule)."
cargo nextest run -p app --lib -E 'test(the_sidebar_counts_unread_in_inboxes_and_folders_the_total_in_drafts_and_nothing_else)'

# "The footer status paragraph is removed. Account status shows as a glyph with a tooltip on the
# account, plus one 12 px mute line under it while syncing, with real counts from
# SyncEvent::Progress ('Fetching Inbox · 3,120 of 5,040'). UI test with a seeded syncing account.
# Add account moves to the account button's menu and to Settings."
cargo nextest run -p app --lib -E 'test(a_syncing_account_shows_its_progress_under_its_name_and_no_footer_paragraph) | test(sync_progress_reads_with_grouped_counts)'

# "scripts/ui/inbox.txt produces screenshots in light and dark at 1280×800 and 900×700"
cargo nextest run -p app --features driver --lib -E 'test(resize_takes_a_width_and_a_height)'
for size in 1280x800 900x700; do
  grep -Eq "^resize $size$" scripts/ui/inbox.txt
  for mode in light dark; do
    grep -Eq "^screenshot inbox-$size-$mode\.png$" scripts/ui/inbox.txt
  done
done
