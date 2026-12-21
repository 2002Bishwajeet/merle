#!/usr/bin/env bash
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
# Summary fetches in history backfill and new-mail sync use `Isolating`. A UID that fails on its own is skipped (logged, with `history_below` lowered past it) and the rest of the batch is stored. Engine test with a FakeServer message that always fails.
scripts/harness/serial.sh cargo nextest run -p mail-store --test sync -E 'test(history_skips_a_message_whose_summary_cannot_be_read) | test(history_moves_past_a_message_whose_summary_cannot_be_read) | test(new_mail_skips_a_message_whose_summary_cannot_be_read) | test(new_mail_without_qresync_skips_a_message_whose_summary_cannot_be_read)'
# An empty or NIL full-body section, or one far shorter than RFC822.SIZE, is recorded with `body_failed`, not saved as complete. Engine test.
scripts/harness/serial.sh cargo nextest run -p mail-store --test bodies -E 'test(empty_body_is_recorded_as_failed) | test(body_far_shorter_than_its_size_is_recorded_as_failed) | test(body_a_little_shorter_than_its_size_is_saved)'
# `Fetched::sections` tells NIL apart from an empty literal. imap unit test.
scripts/harness/serial.sh cargo nextest run -p imap --lib -E 'test(nil_section_is_told_apart_from_an_empty_literal) | test(message_with_a_nil_section_is_left_out)'
