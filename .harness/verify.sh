#!/usr/bin/env bash
set -euo pipefail

# Recipients and subjects with Unicode format characters are refused; an IDN domain is shown as punycode.
cargo nextest run -p mail-mcp -E 'test(format_characters) | test(international_ones)'
CARGO_BUILD_JOBS=2 cargo nextest run -p app --test agent_card
