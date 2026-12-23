#!/usr/bin/env bash
set -euo pipefail

# "The kept copy is written from the bytes streamed during the download (or before Saved is
# reported), so changing the saved file afterwards does not change the cached part (test)"
cargo nextest run -p app --lib -E 'test(a_download_is_finished_without_waiting_for_the_kept_copy_of_what_it_streamed)'

# "The download-finishes test runs the real keep step and fails if keeping blocks the download
# (test)"
cargo nextest run -p app --lib -E 'test(a_download_is_finished_without_waiting_for_the_kept_copy_of_what_it_streamed) | test(an_attachment_streams_decoded_to_its_file_and_is_kept_for_the_next_time)'

# "The lock test fails with an assertion within a bounded time when the body store lock is held
# (test)"
cargo nextest run -p app --lib -E 'test(a_kept_attachment_is_written_without_holding_the_body_store)'

# "A refused or failed ask_to_send or save_version removes the files it kept before returning; no
# attachment chunks remain in the store (test)"
cargo nextest run -p mail-mcp --test attachments -E 'test(a_refused_send_forgets_the_files_it_kept) | test(a_draft_that_fails_to_save_forgets_the_files_it_kept)'

# "MCP attachment reads (read and forward) use one cache-or-fetch-and-decode function, and a
# stored attachment is streamed by byte range, never by loading the whole raw message (test)"
cargo nextest run -p mail-mcp --test attachments -E 'test(a_stored_attachment_is_read_and_forwarded_as_the_same_bytes) | test(a_part_fetched_to_forward_is_kept_for_the_next_read) | test(an_attachment_left_on_the_server_is_fetched_for_the_draft)'

# "A test sends a draft with an agent-kept attachment through the app's outgoing path and checks
# the attachment bytes in the sent message (test)"
cargo nextest run -p app --lib -E 'test(an_agent_kept_attachment_is_sent_byte_for_byte)'
