#!/usr/bin/env bash
set -euo pipefail

# "Compose opens as a pane over the reader. For a reply, the original stays visible above the
# draft (UI test that the original's subject is visible while replying)."
cargo nextest run -p app --test ui -E 'test(replying_keeps_the_original_in_view_above_the_draft)'

# "Header: To with 'Cc Bcc' text toggles at its right, then Subject. Unfocused, the fields
# collapse to one line ('To Ada, Bob · Q1 roadmap'), and focusing it expands them (UI test)."
cargo nextest run -p app --test ui -E 'test(the_compose_headers_sum_up_in_one_line_until_focused) | test(cc_and_bcc_are_text_toggles_at_the_right_of_to)'

# "The body is borderless on sheet, with no focus ring around it. Recipient suggestions show in a
# popover, without pushing the fields down."
cargo nextest run -p app --test ui -E 'test(recipient_suggestions_float_over_the_fields_without_moving_them)'

# "Bottom bar: Send (cta / cta-ink, Ctrl-Enter, split arrow for Send later), attach, formatting,
# the encryption toggle with its state and reason in the tooltip, and Discard at the far right.
# Close sits alone at the pane's top right (UI test on Ctrl-Enter and on Close's position)."
cargo nextest run -p app --test ui -E 'test(ctrl_enter_sends_the_draft) | test(close_sits_alone_at_the_top_right_and_send_leads_the_bottom_bar)'

# "scripts/ui/compose.txt produces new, reply, written and attachments in light and dark at
# 1280x800"
for shot in new reply written attachments; do
  for mode in light dark; do
    grep -Eq "^screenshot compose-[0-9]+-$shot-$mode\.png$" scripts/ui/compose.txt
  done
done
