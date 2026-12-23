#!/usr/bin/env bash
set -euo pipefail
# start() clears the previous sync's progress counts (test).
cargo nextest run -p app -E 'test(a_restart_clears_the_previous_syncs_progress)'
# Keyboard-cursor and selected states use a colour distinct from hover, by theme role (test on the theme table).
cargo nextest run -p app -E 'test(the_selected_row_differs_from_hover_in_light_dark_and_dusk)'
# GPUI Kit labels render at the DESIGN.md size.
cargo nextest run -p app -E 'test(kit_control_text_is_14_px_under_the_14_px_base_font) | test(a_window_draws_rems_at_16_px_and_text_at_the_base_font_size)'
