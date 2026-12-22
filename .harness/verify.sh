#!/usr/bin/env bash
set -euo pipefail

# "Draft and send take `sign` and `encrypt` booleans; Merle uses the account's key and the
# recipients' known keys (pgp crate), never anything the agent supplies."
cargo nextest run -p mail-mcp --test server -E 'test(draft_and_send_carry_the_sign_and_encrypt_requests) | test(revise_draft_changes_the_sign_and_encrypt_requests)'

# "If a recipient has no known key, encrypt is refused with which recipients lack keys; the agent
# can't import keys (test)."
cargo nextest run -p mail-mcp --test server -E 'test(encrypt_is_refused_naming_the_recipients_without_keys) | test(encrypt_is_refused_with_a_bcc_recipient) | test(sign_is_refused_without_a_key_for_the_account) | test(a_key_argument_is_refused)'

# "The approval card shows signed/encrypted state and the key fingerprints used; the sent message
# verifies and decrypts against the fixture keys (test)."
cargo nextest run -p app --lib -E 'test(the_approval_card_shows_protection_and_fingerprints) | test(an_agents_protected_send_verifies_and_decrypts)'

# "Read tools report each message's signature and encryption state (verified, unknown key, bad,
# encrypted-not-decrypted) without exposing key material."
cargo nextest run -p mail-mcp --test server -E 'test(read_message_reports_signature_and_encryption_state)'
