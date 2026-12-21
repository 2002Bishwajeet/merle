#!/usr/bin/env bash
set -euo pipefail

# - [ ] NewAccount carries the SMTP server autoconfig found (Option<SmtpServer>), filled from Found.smtp in setup.rs.
cargo nextest run -p app --lib -E 'test(the_smtp_server_found_goes_with_the_account)'

# - [ ] Test: add_account with a Found whose SMTP server is smtp.office365.com:587 saves exactly that server.
cargo nextest run -p app --lib -E 'test(an_added_account_submits_to_the_smtp_server_autoconfig_found)'

# - [ ] Test: edit_account with an unchanged IMAP host keeps the account's stored SMTP server.
cargo nextest run -p app --lib -E 'test(an_edit_on_the_same_imap_server_keeps_its_smtp_server)'

# - [ ] SmtpServer::named_like is used only when neither autoconfig nor the stored account gives a server (test).
cargo nextest run -p app --lib -E 'test(the_smtp_server_is_guessed_only_without_a_found_or_stored_one)'

# - [ ] Behaviour-preserving apart from the bug named; existing tests and scripts/ui flows still pass.
cargo nextest run -p app --lib -E 'test(/account|setup|edit|smtp/)'
cargo nextest run -p engine -E 'test(/autoconfig|smtp/)'
