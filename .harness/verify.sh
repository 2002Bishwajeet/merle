#!/usr/bin/env bash
set -euo pipefail

# Ghost button and menu item hover draw the active role, not selected, in light and dark mode
cargo nextest run -p app --lib -E 'test(theme::tests::) | test(rows_start_without_the_cursor)'
