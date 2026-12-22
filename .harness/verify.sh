#!/usr/bin/env bash
set -euo pipefail

# "Draft and send arguments take `attachments`: each is either {filename, content_type,
# data_base64} or {from_message, index} reusing an attachment of a visible message (forwarding a
# PDF without the agent holding its bytes)."
cargo nextest run -p mail-mcp --test attachments -E 'test(a_draft_carries_the_attachments_the_agent_supplies) | test(a_draft_forwards_an_attachment_of_a_visible_message) | test(an_attachment_left_on_the_server_is_fetched_for_the_draft) | test(revise_draft_replaces_the_attachments) | test(send_email_takes_attachments) | test(an_attachment_of_a_hidden_message_is_refused) | test(an_attachment_index_out_of_range_is_refused)'

# "Limits: 10 attachments and 20 MB total per message, filename sanitised (no paths, no control
# characters), content type checked against the bytes' magic; over a limit is a typed refusal
# (tests)."
cargo nextest run -p mail-mcp --test attachments -E 'test(more_than_ten_attachments_are_refused) | test(attachments_over_twenty_mb_are_refused) | test(attachment_names_lose_paths_and_control_characters) | test(a_content_type_the_bytes_contradict_is_refused) | test(data_that_is_not_base64_is_refused)'
cargo nextest run -p mail-mcp --lib -E 'test(refusals_)'
cargo nextest run -p mail-mime -E 'test(sniffed_) | test(declared_type_) | test(portable_filename_)'

# "Executable and script types (.exe, .bat, .js, .scr, .app, .sh and their MIME types) are
# refused unless the owner turned it on in Settings (test)."
cargo nextest run -p mail-mcp --test attachments -E 'test(executable_attachments_are_refused_unless_the_user_allows_them) | test(an_executable_disguised_as_a_pdf_is_refused)'
cargo nextest run -p mail-mime -E 'test(is_executable_)'
cargo nextest run -p mail-store --test settings -E 'test(settings_survive_reopening_the_store)'

# "The approval card in the app lists every attachment with name, type, size and an image
# thumbnail, and the sent MIME matches what was approved byte for byte (test)."
cargo nextest run -p mail-mcp --test attachments -E 'test(the_sent_message_carries_the_approved_attachments_byte_for_byte)'
cargo nextest run -p app --lib -E 'test(the_approval_card_lists_every_attachment)'

# "Attachments are stored and streamed from the store, never held whole in the MCP process
# beyond one attachment at a time; the PR states peak RSS for a 20 MB send."
cargo nextest run -p mail-store -E 'test(kept_file) | test(a_drafts_kept_files_go_with_it)'
cargo nextest run -p mail-mime -E 'test(a_message_built_reading_one_file_at_a_time_is_the_message_built_whole)'
cargo nextest run -p mail-mcp --test attachments -E 'test(attachments_are_kept_in_the_store)'
