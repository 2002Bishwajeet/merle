#!/usr/bin/env bash
set -euo pipefail

# Every signature state names the signer by the address bound in the key or certificate, never the display name.
cargo nextest run -p app -E 'test(signer_named_by_address_in_every_state)'

# Tests: a PGP-signed and an S/MIME-signed message with From: "Trusted Name" <signer@example.org> produce a trust line containing the address and not the name.
cargo nextest run -p app -E 'test(trust_line_omits_display_name)'
