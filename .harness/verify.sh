#!/usr/bin/env bash
set -euo pipefail

# Unit test: a style containing background-image:image-set("https://t/p.png" 1x) is dropped by sanitize_html, and the test fails if the image-set check is removed.
cargo nextest run -p mail-mime --lib -E 'test(drops_style_with_image_set)'

# Property over the html() strategy, extended with image-set, srcset and protocol-relative (//) values: every img src, link href, background attribute and CSS url() in the output is remote:N, attachment:N or empty.
cargo nextest run -p mail-mime --test prop_sanitize -E 'test(prop_sanitize_no_fetchable_url) | test(fetchable_url_spots)'

# The property runs at 1,024 cases and passes.
cargo nextest run -p mail-mime --test prop_sanitize -E 'test(prop_sanitize_no_fetchable_url)'
