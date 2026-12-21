#!/usr/bin/env bash
set -euo pipefail

# compact_sidebar_below() gives the 1120 px threshold from DESIGN.md:56, so the 56 px icon rail shows where the spec puts it
cargo nextest run -p app -E 'test(the_pixel_widths_in_design_md_hold_at_the_rem_size)'

# reader_text_width and setup_form_width are restored to the DESIGN.md widths (about 660 px body column, and the setup form width) under the 14 px base
cargo nextest run -p app -E 'test(the_setup_form_keeps_its_448_px_width)'

# Kit Button and Input label text renders at 14 px, matching DESIGN.md's type table, without changing the 14 px base font
cargo nextest run -p app -E 'test(kit_control_text_is_14_px_under_the_14_px_base_font)'
cargo nextest run -p app -E 'test(the_base_font_size_is_14)'
