#!/usr/bin/env bash
set -euo pipefail

# Autocrypt never overwrites a key whose acceptance is `accepted`, `verified` or `rejected`; a different offered key is kept as a pending change the user can review.
cargo nextest run -p mail-store -E 'test(a_decided_key_keeps_a_different_autocrypt_key_pending) | test(a_rejected_found_key_keeps_an_autocrypt_key_pending) | test(a_pending_key_can_be_used_or_dismissed)'

# While a pending change exists, compose shows a warning for that recipient; mail keeps encrypting to the accepted key.
CARGO_BUILD_JOBS=2 cargo nextest run -p app -E 'test(a_pending_key_change_warns_and_keeps_encrypting_to_the_accepted_key) | test(a_draft_to_a_recipient_with_a_pending_key_warns)'

# Undecided Autocrypt keys keep today's newest-wins behaviour.
cargo nextest run -p mail-store -E 'test(an_autocrypt_key_from_newer_mail_replaces_one_from_older_mail) | test(an_autocrypt_key_replaces_an_undecided_found_one)'

# Tests (would have caught it): after accepting (and separately verifying, and rejecting) an Autocrypt key, a later message offering a different key leaves the stored key and acceptance unchanged and records a pending change.
cargo nextest run -p mail-store -E 'test(a_decided_key_keeps_a_different_autocrypt_key_pending)'
