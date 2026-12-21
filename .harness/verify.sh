#!/usr/bin/env bash
set -euo pipefail

# Settings -> Appearance offers Light, Dark, Dusk and System; Dusk is saved (store round-trip)
# and choosing it re-themes the app.
cargo nextest run -p mail-store -E 'test(dusk_survives_reopening_the_store)'
cargo nextest run -p engine -E 'test(every_choice_reads_back_from_its_key)'
cargo nextest run -p app --lib -E 'test(choosing_dusk_rethemes_the_app_and_system_never_picks_it)'

# Dusk is one more table of the same roles: every text role reaches 4.5:1 and no value is violet.
cargo nextest run -p app --lib -E 'test(every_text_role_reaches_4_5_to_1_on_its_roles) | test(no_role_is_violet_or_indigo) | test(dusk_theme_text_meets_wcag_aa) | test(the_kit_keys_follow_the_role_table)'

# System follows the OS between Light and Dark, never Dusk.
cargo nextest run -p app --lib -E 'test(choosing_dusk_rethemes_the_app_and_system_never_picks_it)'
