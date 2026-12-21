#!/usr/bin/env bash
set -euo pipefail

# docs/FEATURES.md theme, density, accent row lists Dusk as a fourth Appearance option.
grep -E 'Theme, density, accent.*[Dd]usk' docs/FEATURES.md

# docs/DESIGN.md and the Dusk palette agree on kbd.
grep -E 'Dusk.*kbd `#1b2129`' docs/DESIGN.md
grep -E 'kbd: "#1b2129"' crates/app/src/theme/palette.rs
cargo nextest run -p app -E 'test(roles_without_a_kit_key_equal_the_role_they_share_one_with) | test(every_text_role_reaches_4_5_to_1_on_its_roles)'
