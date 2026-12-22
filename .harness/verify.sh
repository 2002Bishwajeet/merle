#!/usr/bin/env bash
# Acceptance contract for #257: the add-account form (docs/DESIGN.md "Onboarding", step 2).
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"

# "By default only Email and App password are shown (40 px fields). Once autoconfig answers, one
# line reads 'Found settings for example.com · IMAP 993 TLS · SMTP 465 TLS · Edit'. Edit reveals
# the IMAP fields and the SMTP fields (host, port, security as a segmented control, username),
# pre-filled. UI test."
cargo nextest run -p app --lib -E 'test(only_the_address_and_app_password_show_until_edit_reveals_imap_and_smtp) | test(the_address_and_app_password_fields_are_40_px) | test(the_smtp_server_found_goes_with_the_account)'

# "A guessed (untrusted) server is one inline notice under the server line, with an
# 'I trust imap.example.com' checkbox, instead of today's three elements in two colours."
cargo nextest run -p app --lib -E 'test(a_guessed_server_is_one_notice_with_a_trust_checkbox) | test(a_server_guessed_from_dns_is_never_connected_to_unchecked) | test(editing_only_the_username_keeps_a_guessed_server_unchecked)'

# "Errors sit under the field they concern, in one sentence: auth under the password, unreachable
# under the server. OS detail is behind a 'Details' toggle (unit test on the message split;
# fixture_setup test on the auth and unreachable placement)."
cargo nextest run -p app --lib -E 'test(an_unreachable_server_keeps_the_os_detail_apart) | test(errors_sit_under_their_field_with_details_behind_a_toggle)'
cargo nextest run -p app --test fixture_setup -E 'test(fixture_a_refused_login_sits_under_the_password) | test(fixture_an_unreachable_server_sits_under_the_server_with_details)'

# "While connecting, the form is disabled and the Sign in button shows a spinner. The form doesn't
# move as notices appear, because it is top-anchored (UI test comparing the field's y before and
# after the lookup line appears)."
cargo nextest run -p app --lib -E 'test(connecting_disables_the_form_and_spins_the_sign_in_button) | test(the_form_stays_put_as_the_lookup_line_appears)'

# "Edit account in Settings opens the same form as a dialog over Settings, with its own Save, not
# a full-screen replacement."
cargo nextest run -p app --test ui -E 'test(settings_add_account_opens_the_form_as_a_dialog_over_settings) | test(settings_edit_account_opens_the_form_as_a_dialog_with_its_own_save)'

# "scripts/ui/onboarding.txt produces screenshots of the empty form, found, edited (IMAP and SMTP
# shown), auth error and connecting, in light and dark at 1280×800" (the ui job plays it; the
# auth error needs the fixture, so scripts/ui/fixture/alice.txt takes it).
for shot in setup-empty setup-found setup-edited setup-connecting; do
  for mode in light dark; do grep -q "screenshot $shot-$mode.png" scripts/ui/onboarding.txt; done
done
for mode in light dark; do grep -q "screenshot setup-auth-error-$mode.png" scripts/ui/fixture/alice.txt; done
