#!/usr/bin/env bash
set -euo pipefail
# The PR names the cause (shared state, port, timing or keyring mock) and fixes it there.
# The test passes 200 runs in a row locally (cause: it relied on accounts another test seeded).
cargo nextest run -p mail-mcp -E 'test(keyring_connect_signs_in)'
