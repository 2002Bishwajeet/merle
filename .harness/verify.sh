#!/usr/bin/env bash
set -euo pipefail

# mail_mime has one conversion from (&LocalDraft, identities, attachments) to Draft, with a unit test covering every LocalDraft field including quoted_html, inline and rich.
cargo nextest run -p mail-mime -E 'test(from_local)'

# content_type moves to mail-mime with it.
cargo nextest run -p mail-mime -E 'test(read_attachments)'

# rg 'fn mime_draft' crates finds nothing; app and MCP both call the shared conversion.
! rg 'fn mime_draft' crates
rg -q 'Draft::from_local' crates/app/src/mail.rs crates/mcp/src/server.rs

# Test: a draft with an attachment saved through the MCP server keeps the attachment.
cargo nextest run -p mail-mcp -E 'test(revise_draft_keeps_the_drafts_attachment)'

# Behaviour-preserving apart from the bug named; existing tests still pass.
cargo nextest run -p mail-mcp -E 'test(revise_draft)'
