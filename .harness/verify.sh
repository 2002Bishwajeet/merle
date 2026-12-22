#!/usr/bin/env bash
# Acceptance contract for #165: OAuth2 sign-in for Gmail and Outlook (XOAUTH2/OAUTHBEARER).
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"

# "SASL XOAUTH2 and OAUTHBEARER for IMAP AUTHENTICATE and SMTP AUTH."
# Scripted IMAP and SMTP servers check the bytes each mechanism sends, which one is chosen, and a
# refused token's retry.
cargo nextest run -p imap --lib -E 'test(/oauth/)'
cargo nextest run -p mail-smtp --lib -E 'test(/oauth/)'

# "Authorization code with PKCE in the system browser, received on a loopback redirect. No embedded
# web view."
# PKCE matches RFC 7636's example, the authorization URL carries the challenge, state and loopback
# redirect, and the loopback listener takes only the redirect with the request's state. The app opens
# the URL in the system browser.
cargo nextest run -p engine --lib -E 'test(/^oauth::tests::pkce/) | test(/^oauth::tests::the_authorization_url/) | test(/^oauth::tests::the_loopback/)'
cargo nextest run -p app --lib -E 'test(/oauth_sign_in_opens_the_system_browser/)'

# "Providers: Google (imap.gmail.com / smtp.gmail.com, scope https://mail.google.com/) and Microsoft
# (outlook.office365.com / smtp.office365.com, IMAP.AccessAsUser.All and SMTP.Send, plus
# offline_access). Autoconfig (#26) chooses OAuth2 for these domains."
cargo nextest run -p engine --lib -E 'test(/^oauth::tests::providers/) | test(/^autoconfig::tests::.*oauth/)'
cargo nextest run -p app --lib -E 'test(/oauth_server_offers_browser_sign_in/)'

# "Refresh tokens are stored in the OS keyring, never in the store or logs. Access tokens refresh
# before expiry and after an auth failure. A revoked token asks to sign in again without losing local
# mail."
cargo nextest run -p engine --lib -E 'test(/^oauth::tests::an_access_token/) | test(/^oauth::tests::a_refused_access_token/) | test(/^oauth::tests::a_revoked_grant/) | test(/^oauth::tests::a_rotated_refresh_token/) | test(/^oauth::tests::secrets_stay_out/)'
cargo nextest run -p mail-store -E 'test(the_store_keeps_how_an_account_signs_in)'
cargo nextest run -p app --lib -E 'test(/oauth_account_keeps_its_refresh_token_in_the_keyring/) | test(/revoked_oauth_sign_in/)'

# "Client IDs come from build-time config (env vars). Builds without them hide the option."
cargo nextest run -p engine --lib -E 'test(/^oauth::tests::a_build_without_a_client_id/)'
cargo nextest run -p app --lib -E 'test(/without_an_oauth_client/)'

# "Tests: SASL encoding unit tests, and a flow test against the Stalwart fixture's OAuth/OIDC provider,
# or a local mock token endpoint, with no real Google or Microsoft."
# The SASL tests are above; the flow test runs the browser sign-in against a local token endpoint.
cargo nextest run -p engine --lib -E 'test(/^oauth::tests::the_browser_sign_in/)'
