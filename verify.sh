#!/usr/bin/env bash
# Acceptance contract of #690.
set -euo pipefail
[ ! -f "$(dirname "$0")/lane" ] || [ -n "${ERGANE_THROTTLED:-}" ] || { echo "verify.sh runs only through the throttle here: <ergane>/bin/throttle.sh bash .harness/verify.sh" >&2; exit 2; }
cd "$(git rev-parse --show-toplevel)"
lib() { cargo nextest run -p app --lib -E "test(=$1)"; }

# "A pure function gives each account's state and next step: no key, not backed up, backed up, expires within
# 30 days, expired, can't encrypt, belongs to another address (table test)."
lib openpgp::tests::each_state_of_a_key_has_its_next_step

# "The row of the first account that needs something is open, else the first (test)."
lib settings::tests::the_first_account_whose_key_needs_something_is_open_else_the_first

# "`Create a key`, `Use my own key…`, `Back up…`, `Copy public key`, `Save public key…` and `Set an expiry…` work
# by keyboard, and their failures are said in the row (existing tests, extended)."
lib settings::tests::a_key_is_created_and_brought_along_with_the_keyboard
lib settings::tests::a_key_is_backed_up_copied_saved_and_given_an_expiry_with_the_keyboard
lib settings::tests::what_fails_with_a_key_is_said_in_its_row

# "An account without a key also says that it works with every provider, Gmail too, because Merle encrypts the
# mail itself, and that sender, recipients, time and subject stay readable to the provider (test on the text)."
lib settings::tests::an_account_without_a_key_says_what_one_does_with_every_provider

# "The backup's passphrase is asked twice, never kept, and the file is written readable by the user only (test)."
lib settings::tests::the_passphrase_of_a_backup_is_asked_twice_and_not_kept
lib openpgp::tests::a_backup_can_be_read_by_its_user_only

# "The card never says the backup still exists: the word is the date it was written (test on the text)."
lib settings::tests::the_card_gives_the_date_of_the_backup_and_claims_no_more

# "The fingerprint is read to screen readers in groups, can be selected, and fits at the largest text size (test)."
lib settings::tests::the_fingerprint_is_read_in_groups_can_be_selected_and_fits_at_the_largest_text

# "An account with an S/MIME certificate and no OpenPGP key says so and isn't told it can't encrypt (test)."
lib settings::tests::an_account_with_certificates_and_no_key_says_what_they_do

# "Every state in light, dark and dusk at both sizes, screenshots opened."
# CI's ui job plays the flow; the PR body says the screenshots were opened.
for size in 1280x800 900x700; do
  grep -qx "resize $size" scripts/ui/keys.txt
  for state in no-key not-backed-up backed-up expires expired cant-encrypt other-address certificate; do
    for theme in light dark dusk; do grep -qx "screenshot keys-$size-$state-$theme.png" scripts/ui/keys.txt; done
  done
done
