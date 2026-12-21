#!/usr/bin/env bash
# Acceptance contract for #249: UI B: colour role table in the theme (palette pending the owner's pick).
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
app() { scripts/harness/serial.sh cargo nextest run -p app --locked "$@"; }
store() { scripts/harness/serial.sh cargo nextest run -p mail-store --locked "$@"; }
engine() { scripts/harness/serial.sh cargo nextest run -p engine --locked "$@"; }

# "One table in crates/app/src/theme/ holds a light and a dark value for every role DESIGN.md
# lists, and the GPUI Kit theme keys are derived from it (background, sidebar, list.active, ring,
# primary, border, input.border, ...). The PR includes the role-to-key mapping."
test -f crates/app/src/theme/palette.rs
for role in frame sheet field line ink mute selected active kbd chip cta cta_ink unread_dot ok labels error; do
  grep -qE "^\s+pub $role:" crates/app/src/theme/palette.rs
done
# The bundled GPUI Kit colour file is gone: the keys are built from the table.
test ! -e crates/app/src/theme/rust-mail.json
app -E 'test(the_kit_keys_follow_the_role_table)'

# "Until the owner picks, the table holds placeholder values marked as placeholders in the code:
# today's neutral greys, with the existing Blue accent option for unread-dot and cta. No violet.
# Changing the palette changes only that table, and a test shows that swapping in a second table
# re-themes the app."
grep -qi 'placeholder' crates/app/src/theme/palette.rs
app -E 'test(the_placeholder_table_takes_the_blue_accent) | test(a_second_table_rethemes_the_app)'

# "Unit test: every text role reaches 4.5:1 on each role it is drawn on (ink and mute on frame,
# sheet, field, selected and active; cta-ink on cta; ink on chip and label-n), in light and dark.
# Extend the existing contrast tests in theme/mod.rs."
app -E 'test(every_text_role_reaches_4_5_to_1_on_its_roles) | test(light_theme_text_meets_wcag_aa) | test(dark_theme_text_meets_wcag_aa) | test(every_accent_meets_wcag_aa_in_light_and_dark)'

# "Unit test: no role value falls in the violet/indigo hue range (hue 255-330 degrees with
# saturation above 15%)."
app -E 'test(no_role_is_violet_or_indigo)'

# "Accent::Violet is gone. A stored 'violet' loads as the default, with an engine or store test.
# The rest of the accent setting waits for the palette decision and stays as it is."
! grep -rn 'Violet\|"violet"\|accent-violet' crates/engine/src crates/app/src scripts/ui
store -E 'test(a_stored_violet_accent_loads_as_the_default)'
engine -E 'test(every_choice_reads_back_from_its_key)'

# "The literal test (theme/literals.rs) still passes: no colour literal outside crates/app/src/theme/."
app -E 'test(app_code_outside_the_theme_has_no_colour_or_pixel_literals)'

# "The existing flows (scripts/ui/inbox.txt, reader.txt, settings.txt, gallery.txt) produce
# screenshots in light and dark at 1280x800": CI's ui job runs them; here, the flows still exist.
for flow in inbox reader settings gallery; do test -f "scripts/ui/$flow.txt"; done

echo "verify: #249 acceptance contract passed"
