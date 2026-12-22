#!/usr/bin/env bash
set -euo pipefail

# Recipients with Unicode format characters (category Cf) are refused by the tool; non-ASCII domains are shown in the card as punycode, with the domain visibly separated.
cargo nextest run -p mail-mcp -E 'test(plain_email_rejects_format_characters) | test(check_recipients_refuses_a_reversed_address)'
CARGO_BUILD_JOBS=2 cargo nextest run -p app -E 'test(the_approval_card_shows_an_idn_domain_as_punycode)'

# Format characters are refused or stripped from the subject.
cargo nextest run -p mail-mcp -E 'test(check_subject_rejects_format_characters)'

# The card labels the client name as reported by the agent, not verified.
CARGO_BUILD_JOBS=2 cargo nextest run -p app -E 'test(the_approval_card_labels_the_client_as_unverified)'

# The card shows the body length and the approve action is only enabled once the whole body has been shown (or the body is shown in full without scrolling past the button).
CARGO_BUILD_JOBS=2 cargo nextest run -p app -E 'test(the_approval_card_counts_the_body) | test(the_whole_body_is_seen_at_the_end_of_the_scroll)'
