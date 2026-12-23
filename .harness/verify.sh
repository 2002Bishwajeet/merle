#!/usr/bin/env bash
set -euo pipefail

# Every applicable recipient note shows at once: a pending key change, a missing key and
# 'Won't be encrypted' are not mutually exclusive (test with all three).
cargo nextest run -p app -E 'test(/recipient_notes_show_at_once/)'

# A line typed after a list item or quote line continues it only when the user didn't end it
# (lazy continuation per CommonMark) (test).
cargo nextest run -p mail-mime -E 'test(/lazy_continuation/)'

# cid: images in quoted HTML still resolve in replies and forwards (test).
cargo nextest run -p mail-mime -E 'test(/quoted_cid_images/)'
cargo nextest run -p app -E 'test(/quoted_cid_images/)'

# Autosave no longer clones every image's bytes; unchanged images are referenced, not copied
# (test on allocation count or a counter).
cargo nextest run -p app -E 'test(/autosave_shares_image_bytes/)'
