#!/usr/bin/env bash
set -euo pipefail
# Fetch RFC822.SIZE first. Stop at that size, and treat a chunk longer than requested as a protocol error.
cargo nextest run -p engine -E 'test(whole_fetch_of_a_server_that_ignores_ranges_is_a_protocol_error) | test(whole_message_fetch_stops_past_the_cap_and_succeeds_at_it)'
# A configurable max body size (default e.g. 50 MB). Larger bodies are not downloaded.
cargo nextest run -p engine -E 'test(whole_fetch_of_an_oversized_message_downloads_nothing) | test(text_part_over_the_cap_is_left_on_the_server) | test(text_parts_over_the_cap_are_too_large)'
# Tests (mock session): a server that returns the full body for every partial; an oversized message.
cargo nextest run -p engine -E 'test(ignores_ranges) | test(oversized_message)'
