#!/usr/bin/env bash
set -euo pipefail

# Settings opens in the sheet with the shell kept, the sidebar listing the areas (Accounts, Appearance, Notifications, Compose, Encryption, Agents, About), one view per area titled at 24/600, and Esc back to mail (UI test).
cargo nextest run -p app --test ui -E 'test(settings_open_in_the_sheet_with_the_areas_in_the_sidebar)'

# Each section is a label column (16/500 title, 14 px mute description) beside a ~640 px panel on field, split by line rules. Controls sit inside the panel next to their labels. Choices of 2–4 options are segmented controls, and toggles are 28×16 with cta when on.
cargo nextest run -p app --test ui -E 'test(settings_sections_set_a_label_column_beside_a_panel)'
cargo nextest run -p app --lib -E 'test(a_settings_section_title_is_16_500)'

# One save model: every control saves itself and shows a quiet 'Saved' (ok). Account edits are the exception, in a dialog with one Save.
cargo nextest run -p app --test ui -E 'test(a_setting_saves_itself_and_shows_saved)'
cargo nextest run -p app --test ui -E 'test(renaming_an_account_is_a_dialog_with_one_save)'

# Each account is a row with avatar, name, address and status, plus a ⋯ menu. Remove comes last in the menu in error, and its confirm names the account and uses a solid error button. Fingerprints are in monospace (UI test on the menu and the confirm).
cargo nextest run -p app --test ui -E 'test(the_account_menu_ends_with_remove_and_its_confirm_names_the_account)'
cargo nextest run -p app --lib -E 'test(danger_buttons_are_solid_error)'

# scripts/ui/settings.txt produces every area in light and dark at 1280×800, and the PR says the screenshots were opened and checked against docs/DESIGN.md (tokens by name, states, Review checklist).
cargo nextest run -p app --lib -E 'test(the_settings_flow_shoots_every_area_in_light_and_dark)'
