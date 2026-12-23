#!/usr/bin/env bash
set -euo pipefail

# "The toolbar sits over the reader, with labelled 32 px ghost buttons in groups split by line
# rules: Archive, Delete | Snooze, Move | Mark unread. Each tooltip shows the key ('Archive  E').
# Below 1200 px the groups collapse to icons, keeping their tooltips. A disabled button's tooltip
# says why. UI test on the tooltips and the collapse."
cargo nextest run -p app --test ui -E 'test(the_reader_toolbar_groups_labelled_32_px_buttons_split_by_rules) | test(below_1200_px_the_reader_toolbar_collapses_to_icons_with_their_tooltips)'
cargo nextest run -p app --test components -E 'test(a_toolbar_tooltip_shows_the_key_bound_in_its_context) | test(a_disabled_toolbar_button_says_why_in_its_tooltip)'

# "Header: the subject at 22/600 with its folder as a chip; an avatar (from the list-rows issue);
# the sender name at 14/600 and the address in mute; 'to me' or the recipients; the date
# right-aligned. Unsubscribe is a quiet text button next to the sender. Original / Simplified is a
# segmented control."
cargo nextest run -p app --test ui -E 'test(the_reader_header_has_the_subject_folder_avatar_sender_and_date) | test(original_and_simplified_is_a_segmented_control)'
cargo nextest run -p app --test components -E 'test(unsubscribe_is_a_text_button_beside_the_sender)'
cargo nextest run -p app --lib -E 'test(recipients_say_to_me_for_the_users_own_address)'

# "The trust line shows only for encrypted or signed mail: 'Encrypted · Signed by Alice' with an
# ok seal. A failed signature is in error. 'Key not verified' gets a warning glyph and a Review key
# button on the same line. Plain mail shows no trust line (reader_header.rs tests for each case)."
cargo nextest run -p app --lib -E 'test(plain_mail_has_no_trust_line) | test(encrypted_and_signed_mail_reads_as_one_line_with_an_ok_seal) | test(a_failed_signature_is_in_error) | test(a_key_not_verified_warns_and_offers_review_key)'

# "Body 15/1.7, at most ~660 px, centred, with 36–48 px of reader padding. Reply (R), Reply all (A)
# and Forward (F) are buttons under the body (UI test)."
cargo nextest run -p app --test ui -E 'test(the_body_is_centred_at_most_660_px_with_reply_buttons_under_it)'

# "The remote-content bar is one line aligned to the body column, 'Images blocked · Load · Always
# for this sender', in mute on field, and it does not wrap at 1280 px (UI test on its height)."
cargo nextest run -p app --test ui -E 'test(the_remote_content_bar_is_one_line_at_1280_px)'

# "scripts/ui/reader.txt and fixture/reader.txt produce screenshots (HTML, plain, signed,
# encrypted, remote blocked) in light and dark at 1280×800" (CI's ui job plays them; here every
# line of both flows must parse as a driver command).
cargo nextest run -p app --features driver --lib -E 'test(the_reader_flows_parse)'
