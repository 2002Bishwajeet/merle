#!/usr/bin/env bash
set -euo pipefail
[ ! -f "$(dirname "$0")/lane" ] || [ -n "${ERGANE_THROTTLED:-}" ] || { echo "verify.sh runs only through the throttle here: <ergane>/bin/throttle.sh bash .harness/verify.sh" >&2; exit 2; }

# "The pop-out icon moves the reply to the panel with its text, caret and undo, and the message takes the whole reader again (UI test)."
cargo nextest run -p app -E 'test(a_reply_popped_out_keeps_its_text_caret_and_undo)'

# "Opening another message while a reply is under one takes the reply to the minimised strip instead of closing it (test). Going back to its message leaves it there."
cargo nextest run -p app -E 'test(another_message_takes_the_reply_to_the_folded_strip_where_it_stays)'

# "Reply on a message that already has an unfinished answer opens that answer, wherever it is (existing test, extended)."
cargo nextest run -p app -E 'test(reply_opens_the_unfinished_answer_wherever_it_is) or test(deleting_a_draft_from_drafts_starts_the_next_answer_afresh_until_undone)'

# "The quote is left out of the editor only while its message is above it, and is in what is sent either way (test)."
cargo nextest run -p app -E 'test(the_quote_is_left_out_only_under_its_message_and_always_in_the_draft)'

# "`Replies: In the panel` opens them there at once (test)."
cargo nextest run -p app -E 'test(with_replies_in_the_panel_they_open_there_at_once)'

# "With the window 700 px high, at least 200 px of the message stays in view over the reply (test on bounds)."
cargo nextest run -p app -E 'test(a_window_700_px_high_keeps_200_px_of_the_message_over_the_reply)'
