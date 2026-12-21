#!/usr/bin/env bash
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"

# "Account carries an SMTP server, an owned plain type (ADR-0005), and an existing account migrates
# to exactly what submission_server returns today (migration test via scripts/harness/migrations.sh)."
scripts/harness/migrations.sh
scripts/harness/boundaries.sh
grep -q 'pub smtp: SmtpServer' crates/engine/src/types.rs
scripts/harness/serial.sh cargo nextest run -p mail-store -E 'test(an_account_from_before_smtp_servers_submits_where_it_did) | test(an_accounts_smtp_server_is_kept)'

# "Autoconfig returns the SMTP server from the domain config and ISPDB answers, and the guess
# otherwise (autoconfig.rs unit tests with fixture XML)."
scripts/harness/serial.sh cargo nextest run -p engine -E 'test(/^autoconfig::tests::.*smtp/)'

# "Sending uses the account's stored SMTP server (mail.rs test with a non-guessable host). The
# fixture send tests still pass."
scripts/harness/serial.sh cargo nextest run -p app -E 'test(mail_goes_to_the_accounts_stored_smtp_server)'
scripts/harness/serial.sh cargo nextest run -p mail-smtp --test fixture_send
