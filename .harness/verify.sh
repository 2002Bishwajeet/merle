#!/usr/bin/env bash
set -euo pipefail

# "One function in crates/imap opens and signs in a session from an &Account, a password, a TLS
# config and a timeout, rejecting a TLS mode it doesn't support with a typed error."
grep -q 'pub async fn sign_in(' crates/imap/src/lib.rs
cargo nextest run -p imap --test fixture_imap -E 'test(sign_in_refuses_a_tls_mode_it_does_not_support)'

# "Fixture tests for it: success, refused login (Error::Auth), unsupported TLS mode, and a timeout
# against a listener that never answers."
cargo nextest run -p imap --test fixture_imap -E 'test(sign_in_opens_a_session_signed_in_as_the_account) | test(sign_in_with_a_wrong_password_is_an_auth_error) | test(sign_in_refuses_a_tls_mode_it_does_not_support) | test(sign_in_to_a_server_that_never_answers_times_out)'

# "Both the app's Login and the MCP's KeyringConnect call it; `rg 'Session::connect\(' crates/app
# crates/mcp` finds nothing."
if rg 'Session::connect\(' crates/app crates/mcp; then exit 1; fi
rg -q 'imap::sign_in\(' crates/app/src/mail.rs
rg -q 'imap::sign_in\(' crates/mcp/src/run.rs
cargo nextest run -p mail-mcp -E 'test(keyring_connect)'

# "Behaviour-preserving apart from the bug named; existing tests and scripts/ui flows still pass."
cargo nextest run -p imap -p mail-mcp -p mail-store -E 'not test(perf_)'
cargo nextest run -p app --lib -E 'test(mail_sent_while_the_server_is_out_of_reach_waits_with_its_recipients_suggested) | test(a_download_with_no_answer_fails_as_a_network_error)'
cargo nextest run -p app --test fixture_agent_send
