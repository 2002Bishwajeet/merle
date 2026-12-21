#!/usr/bin/env bash
set -euo pipefail
# Early on, save only uid_validity (with uid_next/message_count that cannot match the server), or save the full state only after every batch is fetched.
# Stored-state test discriminates; mid_fetch_failure test documents the resume (passes on base too, history resume refetches regardless).
cargo nextest run -p mail-store --test sync -E 'test(failed_first_sync) | test(mid_fetch_failure)'
