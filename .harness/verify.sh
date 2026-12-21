#!/usr/bin/env bash
# Acceptance contract for #250: UI B, bundle Inter and the type scale; unread and read rows differ.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
fonts=crates/app/assets/fonts
theme=crates/app/src/theme/rust-mail.json
nextest() { scripts/harness/serial.sh cargo nextest run -p app --locked "$@"; }

# "Inter 400, 500 and 600 are bundled as static faces and loaded at start-up. font.family is Inter,
# and Noto and system faces remain the fallback for other scripts. The font's licence is SIL OFL 1.1:
# put the licence text next to the files, credit it in THIRD_PARTY_NOTICES.md."
for face in Regular Medium SemiBold; do test -s "$fonts/Inter-$face.ttf"; done
grep -q 'SIL OPEN FONT LICENSE Version 1.1' "$fonts/OFL.txt"
grep -q 'Inter' THIRD_PARTY_NOTICES.md && grep -q 'OFL-1.1' THIRD_PARTY_NOTICES.md
[ "$(grep -c '"font.family": "Inter"' "$theme")" -eq 2 ]
grep -rq 'add_fonts' crates/app/src
nextest -E 'test(the_bundled_fonts_load)'

# "The base font size is 14. TextRole carries size, line height and weight for each row of
# DESIGN.md's type table (12, 13, 14, 15/1.7, 16/600, 22/600, 24/600). ... bundle no serif.
# Existing call sites move to the matching role."
[ "$(grep -c '"font.size": 14' "$theme")" -eq 2 ]
! grep -q '"font.size": 16' "$theme"
! ls "$fonts" | grep -qi serif
! grep -rnE 'TextRole::Title\b' crates/app/src
nextest -E 'test(the_type_scale_follows_the_design_table) | test(the_base_font_size_is_14)'

# "Times, counts and sizes use tabular figures where the face supports them."
grep -rq '"tnum"' crates/app/src/theme/mod.rs
nextest -E 'test(times_use_tabular_figures)'

# "A test proves 600 resolves to the bundled Semibold rather than the system face, through the
# text system's resolved font or a pixel comparison of an unread and a read row with the same text."
nextest -E 'test(semibold_resolves_to_the_bundled_inter_semibold)'

# "Read rows set the sender and subject in `mute` at 400, and unread rows in `ink` at 600
# (components.rs test)."
nextest --test components -E 'test(read_rows_are_mute_at_400_and_unread_rows_ink_at_600)'

# "scripts/ui/gallery.txt and inbox.txt produce screenshots in light and dark at 1280x800, in which
# unread and read rows are visibly different." The screenshots (evidence/250/, gitignored, and CI's
# ui job) are opened and judged by eye; here the flows must still take them.
grep -q 'screenshot gallery-light.png' scripts/ui/gallery.txt && grep -q 'screenshot gallery-dark.png' scripts/ui/gallery.txt
grep -q 'screenshot inbox-light.png' scripts/ui/inbox.txt && grep -q 'screenshot inbox-dark.png' scripts/ui/inbox.txt

echo "verify: #250 acceptance contract passed"
