#!/usr/bin/env bash
set -euo pipefail
# untrusted_hosts removes duplicate host names; a test covers IMAP and SMTP on the same host
cargo nextest run -p app -E 'test(an_untrusted_server_that_serves_imap_and_smtp_is_named_once)'
