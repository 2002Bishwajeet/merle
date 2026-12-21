#!/usr/bin/env bash
set -euo pipefail

# - [ ] Per-minute caps count in-flight calls, with a concurrent-caller test.
cargo nextest run -p mail-mcp --test server -E 'test(concurrent_calls_over_the_per_minute_cap_are_refused)'

# - [ ] Approved sends that are undone or fail are given back to the send limits.
cargo nextest run -p mail-store --test agents -E 'test(an_undone_send_is_given_back) | test(a_failed_send_is_given_back)'
cargo nextest run -p app --lib -E 'test(a_send_that_fails_is_given_back)'

# - [ ] Approve shortcut only works when the approval card is visible.
cargo nextest run -p app --lib -E 'test(the_approve_shortcut_needs_the_card_shown)'

# - [ ] Agent watcher runs off the UI thread and does not load pending bodies each tick.
cargo nextest run -p app --lib -E 'test(the_agent_watch_loads_the_pending_message_only_when_it_changes)'

# - [ ] mime_draft is shared between MCP and app; docs/MCP.md offline claim is either tested or corrected.
cargo nextest run -p mail-mime --lib -E 'test(a_local_draft_is_built_as_the_identity_it_is_sent_as)'
cargo nextest run -p mail-mcp --test server -E 'test(create_draft_works_offline_through_the_outbox)'
