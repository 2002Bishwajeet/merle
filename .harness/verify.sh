#!/usr/bin/env bash
set -euo pipefail

# A message whose trust says it was decrypted (PGP or S/MIME) never loads remote content automatically, whatever the per-sender setting.
cargo nextest run -p app -E 'test(a_decrypted_message_from_an_always_load_sender_opens_with_remote_content_blocked)'

# The per-message "load remote content" action on a decrypted message is refused, or asks with a warning that names the risk.
cargo nextest run -p app -E 'test(remote_content_actions_are_refused_on_a_decrypted_message)'

# Tests: an S/MIME-encrypted message from a sender set to always load remote content opens with remote content blocked and no network request made; the same for PGP.
cargo nextest run -p app -E 'test(a_decrypted_message_makes_no_network_request)'
