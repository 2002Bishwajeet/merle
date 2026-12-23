#!/usr/bin/env bash
set -euo pipefail

# "A tool `read_attachment` takes a message id and an attachment index from read_message, and
# fetches only that part (streamed, not the whole message), offline from the store when cached."
cargo nextest run -p mail-mcp --test read_attachment -E 'test(read_message_numbers_its_attachments) | test(read_attachment_fetches_only_the_part_from_the_server) | test(read_attachment_reads_a_cached_part_offline)'

# "Text types (text/*, PDF, DOCX, ODT, CSV, calendar) come back as extracted plain text inside the
# same untrusted-email fence as bodies; PDF/DOCX extraction uses permissively licensed pure-Rust
# crates checked by cargo-deny."
cargo nextest run -p mail-mcp --lib -E 'test(pdf_text_is_extracted) | test(docx_text_is_extracted) | test(odt_text_is_extracted) | test(text_types_come_back_as_text)'
cargo nextest run -p mail-mcp --test read_attachment -E 'test(read_attachment_returns_document_text_inside_the_fence)'
cargo deny --log-level error check licenses bans sources

# "Images (PNG, JPEG, GIF, WebP) come back as MCP image content, re-encoded and downscaled to at
# most 1600 px on the long side; SVG is never returned as markup (rasterised or refused)."
cargo nextest run -p mail-mcp --lib -E 'test(each_image_type_is_reencoded) | test(large_image_is_downscaled_to_1600_px_on_the_long_side) | test(svg_is_refused_not_returned_as_markup)'
cargo nextest run -p mail-mcp --test read_attachment -E 'test(read_attachment_returns_an_image_as_mcp_image_content)'

# "Other types and encrypted parts are refused with a typed reason; a PGP/MIME or S/MIME message's
# attachments are returned only after it was decrypted for the owner in the app, never by the
# agent holding keys."
cargo nextest run -p mail-mcp --lib -E 'test(other_types_are_refused_with_a_typed_reason) | test(encrypted_parts_are_refused_with_a_typed_reason)'
cargo nextest run -p mail-mcp --test read_attachment -E 'test(encrypted_message_attachments_are_refused_until_decryption_is_allowed)'

# "Hard limits: 25 MB per attachment fetched, 200 000 characters of text and 5 images per call,
# stated in docs/MCP.md; over a limit returns a typed refusal (tests)."
cargo nextest run -p mail-mcp --lib -E 'test(text_over_200000_characters_is_refused)'
cargo nextest run -p mail-mcp --test read_attachment -E 'test(attachment_over_25_mb_is_refused) | test(more_than_5_images_in_a_call_are_refused) | test(text_over_200000_characters_in_a_call_is_refused)'
grep -q '25 MB' docs/MCP.md
grep -q '200 000 characters' docs/MCP.md
grep -q '5 images' docs/MCP.md

# "Mailboxes hidden from agents stay hidden: an attachment in one is refused as not found (test).
# Every call is in the audit log."
cargo nextest run -p mail-mcp --test read_attachment -E 'test(attachment_in_a_hidden_mailbox_is_not_found) | test(read_attachment_calls_are_logged)'

# "Fixture tests for each type, including a malicious PDF and a zip bomb disguised as DOCX, which
# must fail closed within the limits."
cargo nextest run -p mail-mcp --lib -E 'test(zip_bomb_disguised_as_docx_fails_closed) | test(malicious_pdf_fails_closed)'
