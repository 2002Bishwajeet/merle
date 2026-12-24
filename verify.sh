#!/usr/bin/env bash
# Acceptance contract of #378 (security audit and threat model for merle serve).
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
doc=docs/SECURITY-SERVER.md
has() { for text in "$@"; do grep -qF -- "$text" "$doc" || { echo "$doc lacks: $text"; exit 1; }; done; }

# "docs/SECURITY-SERVER.md lists the attack surface: the MCP HTTP endpoint, the client API, OAuth callbacks and
# sign-in flows, the gateway hop, the secrets store, the outbound IMAP/SMTP connections, and the agent itself as a
# prompt-injection channel (ADR-0008)." Scope: "links from docs/SERVER.md and docs/MCP.md".
has '## Attack surface' '| MCP HTTP endpoint |' '| Client API |' '| OAuth callbacks and sign-in |' '| Gateway hop |' \
  '| Secrets store |' '| Outbound IMAP, SMTP and POP3 |' '| The agent itself |' 'ADR-0008'
grep -qF SECURITY-SERVER.md docs/SERVER.md
grep -qF SECURITY-SERVER.md docs/MCP.md

# "Authentication requirements: MCP authorization as the current MCP spec defines it (OAuth 2.1 with PKCE, resource
# indicators, audience-bound tokens, no token passthrough) behind the gateway; passkeys (WebAuthn) for the web client;
# no static shared token on the public path. TLS only on the public path; the server binds localhost behind the gateway."
has '## Authentication' '2026-07-28' 'OAuth 2.1' 'S256' 'RFC 8707' 'RFC 9728' 'passthrough' 'WebAuthn' \
  'static shared token' 'TLS' '127.0.0.1'

# "Request-level requirements: rate limits and lockout after repeated failed auth (numbers stated); CSRF protection for
# cookie sessions; CORS closed by default; Origin checks on MCP and the client API; session lifetime, rotation and
# revocation."
has '## Requests' 'Lockout' '429' 'CSRF' 'CORS' 'enforce_origin_validation' 'Idle' 'Absolute' 'rotat' 'Revo'

# "systemd sandbox requirements: a dedicated user, ProtectSystem=strict, ProtectHome=yes, NoNewPrivileges=yes,
# PrivateTmp=yes, RestrictAddressFamilies=, SystemCallFilter=, an empty CapabilityBoundingSet=, with the
# systemd-analyze security target score stated."
has '## Sandbox' 'User=merle' 'ProtectSystem=strict' 'ProtectHome=yes' 'NoNewPrivileges=yes' 'PrivateTmp=yes' \
  'RestrictAddressFamilies=' 'SystemCallFilter=' 'systemd-analyze security'
grep -qx 'CapabilityBoundingSet=' "$doc"

# "Dependency audit: confirm `cargo deny check` in scripts/gate.sh fails on RustSec advisories (a test PR or a dry run
# with a known-vulnerable version shows it), and document a scheduled cargo-deny/cargo-audit run for the owner to add
# to CI (workflows are protected)."
grep -qE '^check deny cargo deny .*check$' scripts/gate.sh
command -v cargo-deny > /dev/null || scripts/ci-tools.sh cargo-deny
dry=$(mktemp -d)
mkdir "$dry/src"
touch "$dry/src/lib.rs"
printf '[package]\nname = "dry-run"\nversion = "0.0.0"\nedition = "2024"\nlicense = "MIT"\n[dependencies]\ntime = "=0.1.43"\n[workspace]\n' > "$dry/Cargo.toml"
if cargo deny --manifest-path "$dry/Cargo.toml" --log-level error check --config "$PWD/deny.toml" > "$dry/log" 2>&1; then
  echo "cargo deny passed a crate with a known vulnerability"; exit 1
fi
grep -qF RUSTSEC-2020-0071 "$dry/log" || { cat "$dry/log"; exit 1; }
has '## Dependencies' 'RUSTSEC-2020-0071' 'schedule:' 'cargo-deny'

# "Fuzzing of the parsers that face untrusted input is in place (#377)."
for target in imap mime sanitize; do test -f "fuzz/fuzz_targets/$target.rs"; grep -qF "$target)" scripts/fuzz.sh; done
has '## Fuzzing' '#377'

# "Prompt injection: MCP output keeps the untrusted-content fencing and the ADR-0008 boundaries over HTTP; the doc
# lists which boundary protects each tool."
has '## Agents' 'Fencing'
cargo nextest run -p mail-mcp --locked -E 'test(=the_server_threat_model_names_the_boundary_of_every_tool) | test(=a_refused_attachment_of_a_message_is_named_inside_the_fence) | test(=a_new_server_follows_the_agent_settings)'

# "Audit log: every agent call and every client action (sign-in, read, change, send, approval) is recorded where neither
# agents nor clients can edit it; the doc says where and how long it is kept."
has '## Audit log' 'agent_log' 'client_log' '365 days'
cargo nextest run -p mail-store --locked -E 'test(=a_logged_call_cannot_be_changed_or_deleted) | test(=a_call_logged_over_a_year_ago_can_be_deleted)'
cargo nextest run -p mail-mcp --locked -E 'test(=a_read_that_cannot_be_logged_returns_no_mail)'

# "Secrets: requirement and test pattern for "no secret in logs": every exposing issue has a test that seeds a known
# secret and greps the logs and crash output for it."
has '## Secrets' 'RUST_LOG' 'seed' 'crash'
cargo nextest run -p mail-store --locked -E 'test(=a_store_whose_key_is_gone_is_refused_and_no_new_key_is_made)'

# "An external-style penetration test checklist (unauthenticated access to every endpoint, wrong and expired tokens,
# Origin and CORS, CSRF, rate limits and lockout, session fixation, oversized and malformed requests, path traversal on
# attachment endpoints, TLS settings at the gateway), to be run before cut-over in the deployment issue."
has '## Penetration test checklist' '**Unauthenticated access.**' '**Wrong and expired tokens.**' '**Origin and CORS.**' \
  '**CSRF.**' '**Rate limits and lockout.**' '**Session fixation.**' '**Oversized and malformed requests.**' \
  '**Path traversal.**' '**TLS at the gateway.**' '#382'

# "Each exposing issue in the epic links the requirements it must meet; the owner signs off on the doc and closes this
# issue." The doc maps the requirements to the issues; the comments on them and the sign-off are GitHub's and the owner's.
has '## Who must meet what' '| #375 |' '| #379 |' '| #380 |' '| #381 |' '| #382 |' '| #388 |' '| #389 |' '## Sign-off'
