#!/usr/bin/env bash
set -euo pipefail
export CARGO_BUILD_JOBS=2

# Whole-message trust (signed, encrypted) is given only when the protected part is the message root, or in the positions RFC 3156 and RFC 8551 allow.
cargo nextest run -p mail-mime -E 'test(pgp_mime_signed_nested_in_mixed_is_not_the_message_s_protection) | test(pgp_mime_encrypted_nested_in_mixed_is_not_the_message_s_protection) | test(smime_signed_nested_in_mixed_is_not_the_message_s_protection) | test(detects_pgp_mime_encrypted) | test(smime_signed_payload_is_the_first_part_and_the_decoded_signature)'
cargo nextest run -p mail-pgp -E 'test(signed_and_encrypted_message_verifies_after_decryption) | test(signed_message_verifies)'
cargo nextest run -p mail-smime -E 'test(signed_and_encrypted_mail_opens_with_the_recipient_s_certificate) | test(opaque_signed_data_is_verified)'

# A protected part found deeper is shown as a part with its own label, and the message is not marked signed or encrypted as a whole.
cargo nextest run -p mail-mime -E 'test(nested_in_mixed)'
cargo nextest run -p app -E 'test(a_nested_signed_part_is_labelled_on_its_own) | test(a_nested_encrypted_part_is_labelled_on_its_own)'

# The trust line says the Subject is not covered by the signature unless protected headers (RFC 9788) are present and match.
cargo nextest run -p mail-mime -E 'test(protected_headers)'
cargo nextest run -p mail-pgp -E 'test(subject)'
cargo nextest run -p mail-smime -E 'test(subject)'
cargo nextest run -p app -E 'test(the_subject_is_said_not_to_be_signed) | test(a_signed_subject_is_not_flagged)'

# Tests (would have caught it): a signed part nested inside multipart/mixed under a new Subject is not shown as a signed message; an encrypted part nested in a new message from another sender is not shown as an encrypted message from that sender.
cargo nextest run -p mail-pgp -E 'test(a_signed_body_resent_under_a_new_subject_is_not_signed) | test(a_ciphertext_wrapped_in_a_message_from_another_sender_is_not_opened)'
cargo nextest run -p mail-smime -E 'test(a_signed_body_resent_under_a_new_subject_is_not_signed) | test(a_ciphertext_wrapped_in_a_message_from_another_sender_is_not_opened)'
