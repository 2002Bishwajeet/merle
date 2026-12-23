#!/usr/bin/env bash
set -euo pipefail

# Save reports 'Saved' when the file is written, not after the keep copy finishes (test).
cargo nextest run --no-tests=pass -p app -E 'test(a_download_is_finished_without_waiting_for_the_kept_copy)'

# The store lock is not held while the file is written (test).
cargo nextest run --no-tests=pass -p app -E 'test(a_kept_attachment_is_written_without_holding_the_body_store)'

# attachment:N (and cid:) references don't count toward MAX_REQUESTS (test with 70 inline images).
cargo nextest run --no-tests=pass -p mail-render -E 'test(seventy_inline_images_are_all_painted_past_the_request_cap)'
