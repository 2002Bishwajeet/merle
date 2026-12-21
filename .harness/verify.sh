#!/usr/bin/env bash
set -euo pipefail

# - [ ] `rg -n 'fn refusal' crates/app` finds nothing; the Refused handler shows the engine's summary unchanged.
if rg -n 'fn refusal' crates/app; then exit 1; fi
cargo nextest run -p app -E 'test(a_refused_change_and_each_mailbox_that_does_not_sync_are_announced_once)'

# - [ ] The app tests that asserted the app's own wording now assert engine::Action::refusal's text.
cargo nextest run -p app -E 'test(a_refused_flag_change_says_what_it_would_have_done)'

# - [ ] Test: the delete-folder confirmation for a folder with 1 message says '1 message', and with 2 says '2 messages'.
cargo nextest run -p app -E 'test(deleting_a_folder_counts_its_messages_in_the_singular_or_plural)'
