#!/usr/bin/env bash
set -euo pipefail

# "A profile with no accounts opens on the welcome card (440 px, centred on frame): the mark,
# 'Your mail, fast and private.' at 24/600, one mute sentence, and an 'Add an account' cta button
# that is focused and goes on to account setup with Enter (UI test)."
cargo nextest run -p app --test ui -E 'test(a_profile_without_accounts_opens_the_welcome_card) | test(enter_on_the_welcome_opens_the_account_setup)'

# "'Import from Thunderbird' is not shown, because import doesn't exist."
cargo nextest run -p app --test ui -E 'test(the_welcome_card_offers_no_import)'

# "Settings -> Add account skips the welcome and opens account setup directly (UI test)."
cargo nextest run -p app --test ui -E 'test(settings_add_account_skips_the_welcome)'

# "scripts/ui/onboarding.txt produces the welcome screenshot in light and dark at 1280x800 and
# 900x700"
test "$(grep -c '^screenshot welcome-' scripts/ui/onboarding.txt)" -ge 2
grep -q 'welcome-' scripts/ui-check.sh
