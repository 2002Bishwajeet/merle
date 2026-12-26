#!/usr/bin/env bash
# Acceptance contract of #681.
set -euo pipefail
[ ! -f "$(dirname "$0")/lane" ] || [ -n "${ERGANE_THROTTLED:-}" ] || { echo "verify.sh runs only through the throttle here: <ergane>/bin/throttle.sh bash .harness/verify.sh" >&2; exit 2; }
cd "$(git rev-parse --show-toplevel)"
lib() { cargo nextest run -p app --lib -E "test(=$1)"; }
ui() { cargo nextest run -p app --test ui -E "test(=$1)"; }

# "A row opens and closes by click, Return and Space, one at a time; everything the `⋯` menu had is in it, and the
# menu is gone (UI test)."
lib settings::tests::an_account_opens_to_all_its_menu_had_one_at_a_time

# "Trouble and its button show on a closed row too, in the words used today (existing tests)."
lib settings::tests::trouble_and_its_fix_show_on_a_closed_and_on_an_open_account
lib account_page::tests::a_trouble_rows_fix_asks_for_the_password_and_a_new_one_ends_it

# "Changing the name saves on leaving the field and on Return, Esc brings the old one back, and an empty one is allowed
# and shows the address (test)."
lib settings::tests::the_name_others_see_saves_on_return_and_on_leaving_and_escape_brings_it_back
ui an_empty_name_is_allowed_and_shows_the_address

# "The three circles are true: the Gravatar one is the photo only after Gravatar answered with one, and the key one
# only when the key holds one (always the letter until #698) (test)."
lib photo_dialog::tests::the_circles_have_a_photo_only_where_gravatar_answered_with_one

# "`On Gravatar` says "Not looked up yet." with `Look now` until the user asks, and asks only then (test counting
# requests)."
lib photo_dialog::tests::only_look_now_asks_gravatar_and_its_answer_is_kept

# "`Remove…` still asks in a dialog that names the account (existing test)."
ui removing_an_account_asks_in_a_dialog_that_names_it

# "One account, ten accounts, a 60 character address and no name each fit at 900×700 in light and dark (UI flow,
# screenshots opened)."
# CI's ui job plays the flow; the PR body says the screenshots were opened.
for state in one ten long-address no-name; do
  for theme in light dark; do grep -qx "screenshot accounts-900x700-$state-$theme.png" scripts/ui/accounts.txt; done
done
