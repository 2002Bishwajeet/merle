#!/usr/bin/env bash
set -euo pipefail
# Early on, save only uid_validity (with uid_next/message_count that cannot match the server), or save the full state only after every batch is fetched.
# An engine test makes a mid-fetch failure on first sync and asserts that the next non-sweep pass fetches the rest.
cargo nextest run -p mail-store --test sync -E 'test(failed_first_sync)'
