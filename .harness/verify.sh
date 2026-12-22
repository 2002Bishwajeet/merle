#!/usr/bin/env bash
set -euo pipefail
# The MCP search excludes hidden accounts and mailboxes inside the query, before LIMIT and before the any-word decision.
cargo nextest run -p mail-store -E 'test(search_excluding)'
# Test: a hidden "alpha beta" message leaves the response for `alpha beta` identical; newest returns `limit` visible results.
cargo nextest run -p mail-mcp -E 'test(hidden_messages_do_not_shape_search)'
# The app's own search is unchanged.
cargo nextest run -p mail-store -E 'test(search) & !test(perf_)'
