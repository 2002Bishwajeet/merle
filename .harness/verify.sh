#!/usr/bin/env bash
set -euo pipefail

# Below 1000 px of window width, one pane is shown at a time. Enter or a click opens the reader in place of the list, and Esc returns to the list with the same row selected and the same scroll position (UI test at 900×700).
cargo nextest run -p app --test ui -E 'test(narrow_window_shows_one_pane_at_a_time)'

# Below 1120 px the sidebar is a 56 px rail with the mark at its top and a tooltip and accessible name on every icon (UI test).
cargo nextest run -p app --test ui -E 'test(below_1120_px_the_sidebar_is_a_56_px_rail)'

# At 1000 px and above, the list column is resizable between 22 rem and 36 rem (28 rem preferred), and the width is persisted in settings (store test plus UI test).
cargo nextest run -p mail-store --test settings -E 'test(list_width)'
cargo nextest run -p app --test ui -E 'test(the_list_column_resizes)'

# scripts/ui/narrow.txt produces screenshots of the list and the reader at 900×700 and of the three panes at 1280×800, in light and dark.
test -f scripts/ui/narrow.txt
grep -q 'resize 900x700' scripts/ui/narrow.txt
grep -q 'resize 1280x800' scripts/ui/narrow.txt
cargo nextest run -p app -E 'test(list_width_breakpoints)'
