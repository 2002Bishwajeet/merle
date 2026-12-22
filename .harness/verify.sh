#!/usr/bin/env bash
set -euo pipefail

# A user-managed recipient allowlist lives in the store, empty by default, edited only in the app (no MCP tool reads or writes it).
cargo nextest run -p engine -E 'test(recipient_allowlist)'
cargo nextest run -p mail-store -E 'test(recipient_allowlist)'
cargo nextest run -p mail-mcp -E 'test(no_tool_reads_or_writes_the_recipient_allowlist)'

# `create_draft`, `revise_draft` and `send_email` refuse any To, Cc or Bcc address not on the list, with a fixed error naming the address, before anything is stored or appended to IMAP.
cargo nextest run -p mail-mcp -E 'test(off_the_allowlist)'

# A known-sender badge or a contact never adds an address to the list (ADR-0008).
cargo nextest run -p mail-store -E 'test(a_contact_never_joins_the_recipient_allowlist)'
cargo nextest run -p mail-mcp -E 'test(a_known_contact_off_the_allowlist_is_refused)'

# Tests (would have caught it): `create_draft` with `forward:` to an address off the list is refused and leaves no draft locally or on the fixture's Drafts folder; the same for `revise_draft` adding a Bcc, and for `send_email`; an address on the list succeeds.
cargo nextest run -p mail-mcp -E 'test(forward_off_the_allowlist_leaves_no_draft_on_the_server) | test(forward_off_the_allowlist_is_refused) | test(revise_adding_a_bcc_off_the_allowlist_is_refused) | test(send_email_off_the_allowlist_is_refused) | test(an_address_on_the_allowlist_is_drafted_and_sent)'

# docs/MCP.md describes the list.
grep -qi 'recipient allowlist' docs/MCP.md
