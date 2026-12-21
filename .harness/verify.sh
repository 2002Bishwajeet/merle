#!/usr/bin/env bash
set -euo pipefail

# Ghost button and menu item hover draw the active role, not selected, in light and dark mode
cargo nextest run -p app --lib -E 'test(hover_draws_the_active_role_and_the_selected_row_stays_opaque) | test(keys_follow) | test(readable)'
cargo nextest run -p app --lib -E 'test(rows_start_without_the_cursor)'
