#!/usr/bin/env bash
set -euo pipefail
export CARGO_BUILD_JOBS=2

# KeyringConnect caches only OAuth access tokens, keyed on host and username; a password is read from the keyring on each connect, and an account switched between password and OAuth never reuses the old credential variant. Test: change the stored password while the MCP server runs; the next connect uses the new one and the old one is never sent.
cargo nextest run -p mail-mcp -E 'test(keyring_connect)'

# The OAuth wait in setup has a Cancel action on first run too; cancelling (or closing the window) stops the loopback listener and frees its port at once (test).
cargo nextest run -p engine -E 'test(a_cancelled_sign_in_frees_its_port_at_once) | test(a_dropped_sign_in_canceller_frees_nothing_early)'
cargo nextest run -p app -E 'test(cancelling_the_oauth_wait_on_first_run_frees_the_port)'

# The revoked-token test drives the sync path (Error::Auth from invalid_grant reaching LoginRefused through the worker), not set_status by hand.
cargo nextest run -p app -E 'test(a_revoked_oauth_sign_in_asks_to_sign_in_again_and_keeps_the_mail)'
! grep -n "set_status(id, Status::LoginRefused)" crates/app/src/mail.rs

# engine::oauth's public API follows ADR-0005: no generic Grant::keeping, no public &'static fields on Client, and no Instant in Tokens (use a plain timestamp).
cargo nextest run -p engine -E 'test(a_rotated_refresh_token_is_kept) | test(an_access_token_is_reused_until_close_to_expiry) | test(the_expiry_is_a_unix_timestamp)'
! grep -nE "pub fn keeping|impl Fn|&'static \[|redirect_host: &'static|pub expires_at: Instant" crates/engine/src/oauth.rs
