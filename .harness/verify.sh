#!/usr/bin/env bash
set -euo pipefail
export CARGO_BUILD_JOBS=2

# The SMTP host, port and security are shown wherever the IMAP server is shown in setup and account Settings, and can be edited.
cargo nextest run -p app -E 'test(the_server_lookup_fills_the_smtp_fields) | test(the_edit_form_shows_the_saved_smtp_server) | test(the_smtp_fields_go_with_the_account) | test(an_edit_submits_the_smtp_server_in_the_form) | test(an_accounts_servers_read_with_their_security)'

# For an answer from an untrusted source (!found.trusted()), "I checked this server" names and covers the SMTP server too; submitting without it is refused, as for IMAP today.
cargo nextest run -p app -E 'test(an_untrusted_smtp_server_on_another_domain_is_never_saved_unconfirmed) | test(a_server_guessed_from_dns_is_never_connected_to_unchecked)'

# The plain-HTTP autoconfig answer no longer outranks the HTTPS ISPDB (rank it after the ISPDB, or drop it).
cargo nextest run -p engine -E 'test(the_database_outranks_the_domains_configuration_over_plain_http) | test(a_configuration_over_plain_http_is_not_trusted)'

# The plain-HTTP agent in crates/app/src/autoconfig.rs follows no redirects.
cargo nextest run -p app -E 'test(the_plain_http_agent_follows_no_redirects)'

# Test (would have caught it): an untrusted answer with the real IMAP host and an SMTP host on another domain cannot be saved unless the confirmation shown included that SMTP host; and a lookup where both the plain-HTTP candidate and the ISPDB answer picks the ISPDB.
cargo nextest run -p app -E 'test(an_untrusted_smtp_server_on_another_domain_is_never_saved_unconfirmed)'
cargo nextest run -p engine -E 'test(the_database_outranks_the_domains_configuration_over_plain_http)'
