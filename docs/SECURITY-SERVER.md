# Security of `merle serve`

The threat model and the requirements `merle serve` must meet before it can be reached from another machine (#378, epic #371). The decisions come from [ADR-0009](adr/0009-merle-server.md) (server, secrets, authentication) and [ADR-0008](adr/0008-agent-threat-model.md) (agents). This page turns them into numbered requirements. "Must" is a condition for exposure. Each requirement has an id, so an issue or a review can point at it.

`merle-server serve` (`crates/server`, #375) syncs a profile and sends its mail. It listens on two ports at most, both on loopback: the local MCP endpoint of #379, once the owner has named its port and made a token, and the public one of #380, once the owner has named its port, its host name and the gateway and has a passkey, a link to add one or a grant (`crates/mcp/src/http.rs`). It opens up in three stages, and only the owner moves it to the next (owner, 25 Dec 2026):

| Stage | Reachable from | Starts when |
|---|---|---|
| 1 | The machine itself | Now |
| 2 | The owner's private network (Tailscale or another VPN), through a gateway on it | The owner closes #378. Before real mail goes on the server: `device-unlock` (#626) and sealed private keys (#663) |
| 3 | The internet, and then the MCP endpoint and its sign-in only | Some weeks of stage 2, the gateway test below, the penetration checklist, and the owner's written yes in #382. Closing #378 is not that yes |

The client API, the web client and the approval page stay at stage 2. Only agents that run in someone else's cloud need stage 3. A private network keeps strangers out but is no authentication: every requirement here holds at stage 2 as well.

## What we protect, and from whom

What an attacker wants, most valuable first:

1. The account credentials: IMAP and SMTP passwords, OAuth refresh tokens, OpenPGP secret keys. They outlive the server and open accounts elsewhere.
2. The mail itself, and the password reset links in it.
3. The ability to send as the owner.
4. The activity log, whose loss hides the rest.

| Attacker | Can do | Main defence |
|---|---|---|
| Anyone on the internet | Send any request to the public path | Authentication on every endpoint, limits, sandbox |
| A web page the owner visits | Make the owner's browser send requests | Origin check, CSRF token, closed CORS |
| Anyone who can send the owner mail | Put text, HTML, attachments and headers in front of the parsers and the agent | Fuzzed parsers, sanitiser, ADR-0008 boundaries |
| An agent, misled or malicious, with a valid grant | Call every tool its scopes allow | Scopes, visibility, send approval, allowlist, limits, log |
| A hostile or compromised mail server | Answer IMAP, POP3 and SMTP with anything | TLS, fuzzed parsers, size caps, timeouts |
| Another user or service on the same machine | Connect to loopback, read files the modes allow | Authentication on loopback too, dedicated user, modes |
| Someone who takes the machine or the disk | Read the disk, and memory if it is running | Sealed root key, which protects a disk taken on its own. In `tpm2` mode the whole machine is not protected, running or not (ADR-0009) |

The gateway is trusted for TLS and for passing requests on unchanged. It is not trusted to authenticate anyone. A tunnel provider that ends TLS is part of the gateway. So is a VPN's own proxy, such as `tailscale serve`, and the identity headers that it adds are ignored.

## Attack surface

| Surface | Reached by | What can go wrong | Requirements |
|---|---|---|---|
| MCP HTTP endpoint | Remote agents through the gateway; any local process | Calls without a token, a token meant for another service, DNS rebinding, oversized bodies, a caller posing as another agent | AUTH-1 to AUTH-9, REQ-1 to REQ-13, REQ-16, AGENT-1 to AGENT-8, FUZZ-1 |
| Client API | The web client and the phone apps | Stolen or fixed session, CSRF, reading ids outside the owner's store, path traversal, mail HTML running as Merle's page | AUTH-10 to AUTH-13, REQ-1 to REQ-18, FUZZ-1 |
| OAuth callbacks and sign-in | Browsers; the unlock endpoint, where a device or a passphrase opens a server locked in `device-unlock` mode (ADR-0009); the client metadata fetch of AUTH-6; the provider sign-in of #381 | Password or passphrase guessing, open redirects, code interception, a look-alike client on the consent page, SSRF through a client id | AUTH-3 to AUTH-13, REQ-1 to REQ-11, REQ-13 to REQ-18, FUZZ-1 |
| Gateway hop | Everything public | Forged forwarded headers, a cached or buffered response, a second sign-in that swallows `Authorization`, loopback mistaken for local | NET-1 to NET-6 |
| Secrets store | Merle's process; whoever holds the disk | A plaintext fallback, a new key made over an old store, secrets in logs, argv, backups or a core file | SEC-1 to SEC-7, BOX-1 to BOX-3 |
| Outbound IMAP, SMTP and POP3 | Mail servers, and whoever sits between | Downgrade to plaintext, a wrong certificate, a response built to exhaust memory | OUT-1 to OUT-4 |
| The agent itself | Anyone who can send the owner mail | Prompt injection: the mail steers the agent into sending, forwarding, changing or leaking mail (ADR-0008) | AGENT-1 to AGENT-8, LOG-1 to LOG-6 |

## Authentication

### MCP

The [MCP authorization specification](https://modelcontextprotocol.io/specification/2026-07-28/basic/authorization), revision 2026-07-28, is the reference. ADR-0009 links 2025-11-25 and asks for the current one.

- **AUTH-1. Every request is authenticated, on every listener.** The server refuses to start an HTTP endpoint that has no authentication configured. There is no static shared token on the public path.
- **AUTH-2. Local tokens stay local.** The bearer tokens of #379 work only on a second listener on `127.0.0.1` with its own port, which the gateway never forwards to. A check that the peer is loopback is not enough: every request from the gateway comes from loopback too. They are compared in constant time. In case a gateway is misrouted to it, the local listener refuses any request with a `Forwarded`, `X-Forwarded-*`, `X-Real-IP`, `Via` or `Tailscale-*` header. Local tokens and access tokens start with different prefixes, and each listener refuses the other kind. A local token is created with named scopes, `read` by default.
- **AUTH-3. OAuth 2.1 with PKCE.** Authorization code only, and only `S256`; `plain` and a missing challenge are refused. The authorization server metadata (RFC 8414) lists `code_challenge_methods_supported`, and the authorization response carries `iss` (RFC 9207), which the metadata announces with `authorization_response_iss_parameter_supported`.
- **AUTH-4. Protected resource metadata** (RFC 9728) is served at its well-known path. A request with no token, or an invalid, expired or revoked one, gets 401 with a `WWW-Authenticate` that points to it. A valid token without the scope gets 403 with `error="insufficient_scope"`.
- **AUTH-5. Tokens are bound to Merle.** The client sends the resource indicator (RFC 8707) when it asks for the code and for the token. Merle accepts only tokens it issued for its own MCP resource. There is no token passthrough: Merle never sends a client's token on, and never accepts one issued for another service. A token in the query string is refused.
- **AUTH-6. Client ID metadata documents**, not dynamic registration. The authorization server metadata announces them with `client_id_metadata_document_supported`. The client id is a URL that Merle fetches, so an attacker chooses where Merle connects. Merle fetches it only after the owner signed in, over HTTPS, from public addresses only (`PublicResolver` in `crates/render/src/net.rs` shows how), without following redirects, up to 64 KiB, within 5 seconds. The id has a path and no query string, and the document must be served as JSON (`application/json`, or `application/` with a `+json` type). The document's `client_id` must equal the URL, and the redirect URI must match one of its entries exactly, as a string. One exception, which OAuth 2.1 requires for native apps: when the entry's host is `localhost`, `127.0.0.1` or `[::1]`, the port may differ. Scheme, host and path still match exactly.
- **AUTH-7. The consent page** names the client, the host its codes go to, the scopes and the accounts. It warns when the redirect URI of this request is on localhost, whatever else the client lists, since any program on that machine could be the client. It asks for a fresh sign-in every time, and refuses to be framed (`frame-ancestors 'none'`).
- **AUTH-8. Token lifetimes** are the ones in the table below. Every token, a local one too, is random and opaque, at least 256 bits. Only its HMAC-SHA256 is stored, under a key derived from the root key.
- **AUTH-9. The grant is the identity, and a local token is a grant**, here and wherever this page says grant. Draft ownership, undo, the log, the approval title and the limits follow the grant the token belongs to, never `clientInfo`. They go by the grant's id and not its label, so a new grant with an old label inherits nothing. `clientInfo` is a label for display: since 2026-07-28 it arrives with each request, so a caller can change it on every call.

| | Lifetime | Rotation and revocation |
|---|---|---|
| Authorization code | 60 seconds, used once | Bound to the client, redirect URI, challenge and resource. A second use revokes the grant |
| Access token | 1 hour at most | Revoked with its grant |
| Refresh token | Idle 30 days, absolute 90 days | Rotated on every use. An old one revokes the grant, except the one just replaced within 60 seconds, which is only refused (a retry after a lost answer). Merle forgets no used code or refresh token of a live grant. A grant that reaches 4,000 of them is revoked, which one that is refreshed every hour never does |
| Local token (#379) | Until revoked | Shown once, labelled, revoked from the CLI |

### Web and phone clients

- **AUTH-10. Passkeys (WebAuthn)**, with user verification required, the relying party id fixed in the configuration, the origin checked, and each challenge random, used once and valid for 5 minutes. The first passkey is enrolled with a single-use code from the server's CLI, valid for 10 minutes. The code is random, at least 128 bits, and only its HMAC is stored, as for tokens (AUTH-8): whoever guesses it owns the server. There is never an open "create the first account" page.
- **AUTH-11. The fallback is a password and TOTP together**, never either alone. The password goes through Argon2id with ADR-0009's parameters, the TOTP window is one step either side, and each code works once. A wrong password and a wrong code get the same answer.
- **AUTH-12. Client sessions and MCP tokens are separate.** Neither works on the other's endpoints. An MCP token never approves a send: that takes the owner's passkey, in a Merle client or on Merle's approval page (AGENT-4).
- **AUTH-13. A fresh passkey assertion**, at most 10 minutes old, is needed to add or remove a passkey, change the password, create a grant or widen one, and turn on auto-send for a grant (AGENT-8). A consent page gives no grant once the passkey that signed in for it is removed. The server's CLI asks for none. It runs as root or as the server's own user, so anyone with `sudo` on the machine can create tokens and grants, and the machine's administrators are trusted.

## Requests

### Every endpoint

- **REQ-1. `Host` is checked** against the configured name on the public listener, and against loopback names on the local one. Anything else gets 421 or 403 (DNS rebinding).
- **REQ-2. `Origin` is checked.** On MCP, a request without `Origin` is allowed, since most agents are not browsers. One that is present and not on the list gets 403, as the transport spec requires. On the client API and the sign-in, unlock and approval pages, a request that changes state must carry `Origin` and it must equal Merle's own. rmcp 3.16 leaves this check off until `enforce_origin_validation` is called, and an empty `allowed_hosts` turns its `Host` check off, so a test sends a foreign `Origin` and a foreign `Host`.
- **REQ-3. CORS is closed.** No endpoint sends an `Access-Control-*` header.

### Rate limits and lockout

- **REQ-4. Lockout of the password and the passphrase.** 5 failed password or TOTP sign-ins within 15 minutes lock password sign-in for 15 minutes. Each further lockout doubles, up to 24 hours. After 20 failures in a row, password sign-in stays off until the owner turns it on from the CLI or with a passkey. Passkeys and open sessions keep working, so a stranger who guesses passwords can't lock the owner out. The passphrase of the unlock endpoint has the same numbers and a count of its own. While that lockout lasts, an approved device or `systemd-ask-password` still unlocks the server, and a successful unlock resets the count. A wrong grant key locks only its source (REQ-5): at 256 bits it can't be guessed.
- **REQ-5. Failures by source.** 10 failed authentications a minute from one source get 429 with `Retry-After`. 20 within 10 minutes lock the source out for 1 hour. A source is an IPv4 address or an IPv6 /64. This counts bad tokens, codes, sessions, passkey assertions, passphrases and grant keys too.
- **REQ-6. A valid credential is never refused for someone else's requests.** A token, refresh token, authorization code, session, grant key or passkey assertion is checked before any limit on its source, because agents hosted by one provider share its addresses. Checking one is cheap. A password or a passphrase is not, so REQ-4, REQ-5 and REQ-7 come before its hash.
- **REQ-7. Unauthenticated requests by source.** The sign-in, unlock, authorization and token endpoints take 10 a minute from one source, failed or not, and more get 429 with `Retry-After`. A request with a valid credential (REQ-6) doesn't count. A source has at most 4 passkey challenges and 4 authorization requests open, and a new one replaces its oldest. No request is refused because of what all sources send together: a stranger could fill such a cap, and the owner could not sign in. Open connections have one, but there the oldest gives way to the new one (REQ-11). Only hashing refuses, because each Argon2id hash takes 64 MiB: one runs at a time, of a password or a passphrase, and 4 wait. More get 503. The owner's passkey and approved device need no hash, so they work through that too.
- **REQ-8. The counters survive a restart** and are bounded: at most 10 000 sources are remembered, the oldest dropped first. The counts of REQ-4, and when each lockout ends, are in a small file beside the store, because a server locked in `device-unlock` mode counts before it can open the store. The counts of REQ-5 are in the store. While the server is locked they are in memory, and only those are lost if it restarts again. The counts of REQ-7 cover one minute and stay in memory.
- **REQ-9. Authenticated agents** keep the limits in [MCP.md](MCP.md): 60 calls a minute, 10 draft or send writes a minute, 10 sends an hour and 50 a day, 20 changes a minute and 500 a day. They count per grant (AUTH-9). A cap for all grants together is kept as well, so several grants don't multiply it.

### Sizes and time

- **REQ-10. Bodies are capped, and read only after authentication.** MCP: 32 MiB, as over stdio, with 2 such bodies in memory at a time (rmcp's default of 4 MiB would refuse 20 MB of attachments). Client API JSON: 1 MiB, with uploads streamed to the store. Sign-in, unlock, authorization and token endpoints: 16 KiB. Over the cap is 413.
- **REQ-11. Connections.** 10 seconds to send the headers, and 10 to send the whole request when it has no valid credential. 64 KiB of headers. 64 open connections with a valid credential. Those without one, or whose headers have not arrived yet, have 32 places of their own, at most 4 for one source. When either is full, a new connection closes the oldest one without a credential (of that source, if its 4 are taken), so strangers can't keep the owner or an agent out. An event stream gets a comment line every 30 seconds and closes when its session or grant ends.
- **REQ-12. MCP sessions.** Revision 2026-07-28 has none. If the older protocol is served as well, a session id is random, bound to the grant that opened it, never accepted as authentication, ends after 5 minutes idle, and at most 32 exist. rmcp's own session manager has no cap and does not bind them. Every session shares one `MailServer` (clone it), or the limit on running calls would count per session.
- **REQ-13. Malformed input is a 4xx, never a panic.** The process survives a panic in one request.

### Client sessions

- **REQ-14. The cookie** is `__Host-` prefixed, `HttpOnly`, `Secure`, `SameSite=Strict`, `Path=/`, without `Domain`. The value is random, 256 bits, stored only as its HMAC.
- **REQ-15. Lifetime.** Idle 7 days. Absolute 30 days. The id is rotated at sign-in (a value set before sign-in is never kept: session fixation), on any change of privilege and every 24 hours.
- **REQ-16. Revocation takes effect on the next request** and closes that session's event streams. The owner sees every session and grant with its last use, and can end one or all of them. A new password ends all other sessions.
- **REQ-17. CSRF.** A request that changes state needs three things: the `SameSite=Strict` cookie, the right `Origin`, and a per-session token in a header, compared in constant time. `GET` and `HEAD` never change state. Only `application/json` is accepted, apart from uploads, which need the same header.
- **REQ-18. Mail content is served so that it cannot act.** Attachments go out with `Content-Disposition: attachment`, `X-Content-Type-Options: nosniff` and `Content-Security-Policy: sandbox`. Mail HTML is shown in a sandboxed frame with no scripts and no access to Merle's origin. Attachments and images are found by numeric id in the store, never by a name or path from the request. Everything private is `Cache-Control: no-store`. Merle's own pages set a CSP without `unsafe-inline` and `Referrer-Policy: no-referrer`.

## Network

- **NET-1. Merle binds loopback only** (`127.0.0.1` or `::1`), and no flag changes that (ADR-0009 section 4). It has no TLS of its own, so on any other address passwords, cookies and tokens would cross the network in clear text. A forwarder from another address to Merle's port (`socat`, a DNAT rule, a published container port) counts as binding that address and is not allowed: it also hides who is calling (NET-5).
- **NET-2. TLS only on the public path.** The gateway serves TLS 1.2 or later with a valid certificate and HSTS, and answers plain HTTP with a redirect or nothing.
- **NET-3. The gateway passes these through untouched:** `Authorization`, `WWW-Authenticate`, `Host`, `Origin`, the `Mcp-*` headers and `/.well-known/oauth-*`. It adds no sign-in of its own to Merle's paths, because an agent could not complete it.
- **NET-4. The gateway does not buffer or cache.** Merle also sends `X-Accel-Buffering: no` on event streams and `Cache-Control: no-store`.
- **NET-5. Forwarded headers are ignored** unless the gateway's address is configured. Then only the last hop it added is read, and only to name the source for REQ-5, REQ-7 and the log. They never decide who is authenticated. The public listener doesn't start without that address: every request would then seem to come from the gateway, and one stranger would use up the owner's share in REQ-5 and REQ-7.
- **NET-6. The gateway forwards only the public listener's port**, never the local one of AUTH-2.

### Outbound connections

- **OUT-1. IMAP, SMTP and POP3 use TLS** with certificate and name checks. `Plain` and "accept invalid certificates" are for tests: the server's CLI refuses to save an account that would send a password in clear text to anything but loopback.
- **OUT-2. No agent causes a connection to an address it chose.** A tool reaches only the account's own server (ADR-0008, no network egress).
- **OUT-3. Lookups by address** (autoconfig, WKD, client metadata) go to public addresses only.
- **OUT-4. A mail server can't hang or exhaust Merle:** a read timeout on every command, and a cap on every response, literal and list.

## Sandbox

- **BOX-1. A system unit with its own user.** Not a user unit: a user unit shares its uid with everything the owner runs, and can't use the settings below in full. The profile is in `StateDirectory=`, mode 0700, with `UMask=0077`.
- **BOX-2. The unit sets at least this:**

```ini
[Service]
User=merle
StateDirectory=merle
StateDirectoryMode=0700
UMask=0077
LimitCORE=0
ProtectSystem=strict
ProtectHome=yes
NoNewPrivileges=yes
PrivateTmp=yes
PrivateDevices=yes
RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6
SystemCallFilter=@system-service
SystemCallFilter=~@privileged @resources
SystemCallErrorNumber=EPERM
SystemCallArchitectures=native
CapabilityBoundingSet=
AmbientCapabilities=
LockPersonality=yes
MemoryDenyWriteExecute=yes
ProcSubset=pid
ProtectClock=yes
ProtectControlGroups=yes
ProtectHostname=yes
ProtectKernelLogs=yes
ProtectKernelModules=yes
ProtectKernelTunables=yes
ProtectProc=invisible
RemoveIPC=yes
RestrictNamespaces=yes
RestrictRealtime=yes
RestrictSUIDSGID=yes
```

- **BOX-3. Target score: `systemd-analyze security` reports 1.5 or lower.** These settings score 1.2 with systemd 262 (`systemd-analyze security --offline=true` on a unit holding them). The settings #378 named score 4.0 on their own, which is why the list is longer. What is left is what a mail server needs: internet sockets and the machine's network. CI runs the fixture end-to-end test under the unit, `packaging/linux/merle-server.service`, since a denied system call shows only when it is made.

## Secrets

- **SEC-1. ADR-0009 section 2 holds**: one root key from one configured mode, everything else sealed under it (OpenPGP and S/MIME private keys too), no plaintext fallback, and an error when the key is missing. A store whose key is gone is refused, and no new key is made over it. The desktop did make one until this review (see below).
- **SEC-2. No secret in logs, `Debug` output, argv, environment variables, error messages, API answers or crash output**, at any log level, on the paths that fail as well as those that work. What a mail server says when it refuses can repeat the password, so a log line names the kind of failure (`engine::Error::kind`) and never quotes the server.
- **SEC-3. The logger caps the libraries that log payloads.** `ureq`, `ureq_proto`, `io_imap`, `rustls`, `hyper` and `h2` never log below `info`, whatever `RUST_LOG` says. Turning trace on for everything today does leak: `ureq-proto` 0.7.2 writes each response as rows of 16 bytes, and the access token a test endpoint returned was readable, split across two of them. From their source, `io-imap` 0.12 traces the bytes the mail server sent, and `rmcp` 3.16 traces each tool call and its result. So the one logger of the server, the app and `merle-mcp` (`crates/service/src/diagnostics.rs`) hears every library but Merle's own crates from `info` up only. Some quote what they read even in a warning, so the logger drops them at every level: `pgp` (a key's user IDs, with names and addresses, and at debug level a secret key it reads, in hex), `lopdf` (the objects of an attached PDF), `rmcp` (the ids of MCP sessions, which it logs at `info` in a build where `tracing` has its `log` feature, as one of the whole workspace does) and `gpui_base::text` (the mail shown, in a debug build).
- **SEC-4. No crash dump.** `LimitCORE=0`, and the process marks itself non-dumpable. The server logs where it panicked and never the message, which could show a secret or mail. So do the app and `merle-mcp`, in the log and the crash reports they keep in the profile.
- **SEC-5. Secrets are zeroised on drop**, in the types that hold them: the store's `Key` and `RootKey`, and the engine's `Secret`, which `Credential`, `Grant` and `Passwords::get` hold passwords and tokens in. Whoever reads a private key from the store wipes its bytes after use.
- **SEC-6. A backup of the profile holds only ciphertext** and public metadata (the key file's, and the counts of REQ-4), and the export that moves a store to new hardware asks for a passphrase. A root key itself leaves the process only through a pipe, to the `systemd-creds` that seals it (`key import` and `key rotate`).
- **SEC-7. Every issue that exposes something has the test below.**

### The test for "no secret in logs"

1. Seed a distinct random value of 32 characters or more for each secret the path touches: password, TOTP secret, authorization code, PKCE verifier, access and refresh token, client secret, session id, CSRF token, root key, and one line of a message body.
2. Run the real binary as a child process with `RUST_LOG=trace`, and capture its standard output and error together.
3. Drive the path that works and the ones that fail: a wrong password, an expired token, a refused redirect, a server that drops the connection.
4. Make it crash while it holds the secrets (a panic behind a test-only feature), and add that output to the capture. Check that no core file was written.
5. Search the capture for every seed, as it is and in hex, base64, base64url and percent-encoded form. Search again with the 16-byte rows of a hex dump joined: a plain search misses a token that is split across rows.
6. Check that the capture also holds a harmless marker the test logged at `info`. Without it, a capture that caught nothing passes.

## Agents

ADR-0008 holds over HTTP as it does over stdio. The transport changes who can call, not what a call may do.

- **AGENT-1. Every result with text from mail is fenced** in `<untrusted-email-content id="…">`, with a new random id for each result, and stripped of hidden text. That covers error messages too: the name of an attachment is the sender's text. Fencing is a signal and not a boundary, so no requirement here rests on it.
- **AGENT-2. What a grant may not see is dropped before the result is built**: hidden accounts and mailboxes, accounts outside the grant, decrypted text the owner did not allow. Counts and "not found" answers don't reveal it.
- **AGENT-3. Scopes** `read`, `draft` and `send` are checked on every call, on top of the switches in Settings. A tool outside the scope is neither listed nor accepted. **`send` only lets an agent ask**, and needs Merle's approval page (ADR-0009, Consequences): without the page's address in the configuration (`public-host`) no token gets the scope, and `send_email` is neither listed nor accepted. The consent page offers it, off by default. The tools that flag, move, trash and undo get a scope of their own, which an ADR has to name. Until then no remote grant lists or accepts them. A local token gets them only when they are named as it is created, and then they still follow the switches in Settings.
- **AGENT-4. A send stays queued until the owner approves it, or the grant's auto-send policy allows it** (AGENT-8). The owner approves in a Merle client or on Merle's own approval page, each time with a passkey assertion made for that one send. A session signed in with password and TOTP can reject a send but not approve it, because both can be relayed live by a look-alike page. A pending send can't change: the assertion is bound to a digest of all that will be sent, and what leaves is checked against it. An answer given in the agent's app, typed or in a form, approves nothing. The call returns the id at once (ADR-0009 section 5). A send that nobody answers within 24 hours counts as rejected. In the app, over stdio, `send_email` waits up to 10 minutes for the answer, which over HTTP would hold a connection.
- **AGENT-5. Wherever a send is approved**, on the approval page or in a Merle client, the owner first sees the whole message, the account it leaves from, every recipient as it will be sent (Bcc too), the grant's label and where the request came from. An endpoint that lists pending sends returns all of these.
- **AGENT-6. No tool opens a connection, a file or a program for an agent**, and none reads or changes the allowlist, the settings, the grants or the log.
- **AGENT-7. The server follows the agent settings by default.** Only a test build can turn that off.
- **AGENT-8. Auto-send is opt-in and bounded**, because nobody reads the message before it leaves:
  - It is off by default, for every new grant too. The owner turns it on for one grant and the accounts they name (AUTH-13). The `send` scope alone only queues, and no tool turns auto-send on.
  - ADR-0008's recipient allowlist still applies to every To, Cc and Bcc address. The owner can narrow auto-send further, to fewer recipients or to replies. Such a rule never lets through what the allowlist refuses.
  - The caps of REQ-9 still apply, and the owner can set a lower one for the grant. A send that the grant's own rules or cap stop waits for approval.
  - The log marks it as auto-sent and names the grant, in `agent_log` and in the journal (LOG-5).
  - Turning it off applies from the next call.

The boundary that protects each tool. A test fails when the server offers a tool this table leaves out.

| Tool | Boundary (enforced by code) | Scope |
|---|---|---|
| `list_mailboxes` | Hidden accounts and mailboxes dropped before the result is built; log | `read` |
| `search` | The same, before matching is counted, so a hidden message can't be guessed from the count; log | `read` |
| `read_message`, `read_thread` | The same; decrypted text only for accounts the owner allowed; log | `read` |
| `read_attachment` | The same; only the account's own server is asked for the part; size, text, image and time limits; SVG refused. Images can't be fenced, and text in them reaches the agent as is (ADR-0008, residual risk 6) | `read` |
| `create_draft`, `revise_draft` | Recipient allowlist; the sender is always the account's own address; an agent revises only its own drafts; programs and scripts refused; log | `draft` |
| `discard_draft` | Only the agent's own drafts, until the owner edits them; log | `draft` |
| `send_email` | Send approval, or the grant's auto-send policy where the owner turned it on (AGENT-8); recipient allowlist; fixed sender; hourly and daily caps; log. Not offered on a server without its approval page (AGENT-3) | `send` |
| `send_status` | Only what the same grant asked to send; read only; log | `send` |
| `mark_read`, `mark_unread`, `flag`, `unflag`, `add_keyword`, `remove_keyword` | Off until the owner switches the tool on for the account; fixed set of flags and checked keywords; limits; log, with undo | None yet (AGENT-3) |
| `move` | The same switch; only to mailboxes the agent sees, never into Junk, Sent or Trash; nothing is deleted for good; limits; log, with undo | None yet (AGENT-3) |
| `trash` | A switch of its own; only into the account's own Trash, even where the agent doesn't see it, and then the agent can't find or read the mail there; nothing is deleted for good; limits; log, with undo | None yet (AGENT-3) |
| `undo_action` | Only the agent's own changes, each once, and only while the change's own switch is still on; log | None yet (AGENT-3) |

## Audit log

- **LOG-1. Every agent call is recorded** in `agent_log`, in the encrypted store: time, client, tool, arguments, outcome, and the account, draft, message and send it touched. On the server it also names the grant. Message bodies and attachments are recorded as their lengths.
- **LOG-2. Every client action is recorded** in `client_log`, a table beside it: sign-in and failed sign-in, unlock, sign-out, read, change, send, approval and rejection, and each change to a grant, local token, session, passkey, account or setting. Each row has the time, the session's internal number (never the cookie) or that it came from the CLI, the action, the ids it touched, the outcome and the source. The first issue that records a client action adds the table, with the triggers of LOG-3 and the clean-up of LOG-4: #376, or #379 if it lands before it.
- **LOG-3. Nobody edits it.** No tool and no endpoint changes or deletes a row, and the CLI only reads. `agent_log` has triggers that refuse every update, and every delete of a row younger than 365 days. `client_log` gets the same triggers. They stop Merle's own code. A process that holds the store key could drop them, which is what LOG-5 is for.
- **LOG-4. It is kept 365 days.** The server deletes older rows once a day. The desktop doesn't, so its log only grows. Failed requests without a credential are counted in one row per source per minute. At most 20 such rows are written a minute, and one more counts the rest, so strangers can't fill the disk.
- **LOG-5. A copy outside the process.** Sign-ins, unlocks, lockouts, grants, revocations, approvals and sends also go to the journal as one line each, with ids and no mail content, address or secret. The journal belongs to another user, so a taken-over Merle can't rewrite it. While the server is locked it is the only log, so failed unlocks go there too.
- **LOG-6. What can't be logged doesn't happen quietly.** A read whose log entry fails returns no mail. A write has already happened by then, so it says that the entry is missing.

## Dependencies

`scripts/gate.sh` runs `cargo deny check` on every pull request and every push to `main`, and it fails on a RustSec advisory. Shown on 24 December 2026 with a throwaway crate that depends on `time` 0.1.43, checked with this repository's `deny.toml`:

```
error[vulnerability]: Potential segfault in the time crate
  ├ ID: RUSTSEC-2020-0071
```

It exits 1. The workspace itself exits 0.

Advisories also appear when nobody pushes, so the check needs a schedule. Workflows are protected, so the owner adds this as `.github/workflows/advisories.yml`:

```yaml
name: advisories
on:
  schedule:
    - cron: "17 3 * * *"
  workflow_dispatch:
permissions:
  contents: read
jobs:
  cargo-deny:
    runs-on: ubuntu-24.04
    steps:
      - uses: actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1 # v7.0.1
      - run: scripts/ci-tools.sh cargo-deny
      - run: cargo deny --log-level error check advisories
      - run: cargo deny --manifest-path fuzz/Cargo.toml --log-level error check advisories
```

The last line covers `fuzz/Cargo.lock`, which is outside the workspace and so outside the gate.

**The ignored advisories in `deny.toml` were checked again for #883**, which moved Merle to rPGP 0.23.1. An agent over HTTP can cause an OpenPGP decryption and time it, so what decrypts for it must take the same time whatever the key is. `timing_safe_keys` in `crates/pgp` picks the keys that may:

- **Curve25519, P-256, P-384 and P-521: allowed.** [RUSTSEC-2026-0387](https://rustsec.org/advisories/RUSTSEC-2026-0387) (branches on secrets in `crypto-bigint`) is fixed from 0.7.6 on, and its advice is 0.7.9 or later. rPGP does this arithmetic with `crypto-bigint` 0.7.12, under `p256` 0.14.0, `p384` 0.14.0 and `p521` 0.14.1.
- **ML-KEM-768 with X25519: allowed** (#993). Merle's own keys have such a subkey. Nobody has audited the `ml-kem` crate, whose releases still fix timing on small processors. But what opens a message is made from both secrets, so with ML-KEM's known, X25519 still protects it as it does the mail to Curve25519 keys.
- **RSA: refused.** [RUSTSEC-2023-0071](https://rustsec.org/advisories/RUSTSEC-2023-0071) (timing of RSA private-key operations) is fixed in `rsa` 0.10.0, which rPGP uses. The S/MIME crates are still on `rsa` 0.9.10, and the server signs outgoing S/MIME mail with it. RSA can be allowed once no code the server reaches uses 0.9.
- **Any other kind of key** (the brainpool curves, secp256k1, Curve448, DSA and ElGamal): refused, as before. Nobody has checked them for this.

Both advisories stay in `deny.toml` for S/MIME alone. Its `crypto-bigint` 0.5.5 only verifies signatures, so no secret goes through it.

## Fuzzing

#377 put it in place: `scripts/fuzz.sh` runs `cargo-fuzz` targets for IMAP responses (`imap`), MIME (`mime`) and the HTML sanitiser (`sanitize`). A run of 45 seconds each for this review found no crash (40 337, 21 649 and 7 784 inputs, at most 513 MB). POP3 responses are covered by property tests (`crates/pop3/src/fuzz.rs`).

- **FUZZ-1. Each parser below has a fuzz target before it is exposed**, and the target has run for 10 minutes without a crash. The issue that first puts a parser in reach of a caller adds its target, unless another issue has by then:

| Parser | First exposed by | Target |
|---|---|---|
| The agents' attachment readers: PDF, DOCX and ODT, and the image decoders. An agent can point them at any attachment a stranger sent | #379 | `attachments` |
| OpenPGP messages, signatures and keys, which `read_message` opens | #379 | `pgp` |
| Authorization requests and client metadata documents, and what a browser says of a passkey | #380 | `authorization` |
| S/MIME messages and certificates. No agent tool opens them | #388 | None yet |
| API bodies | #388, #389 | None yet |
| The address the owner pastes to end a sign-in with Google | #381 | `oauth` |

The two targets of #379 ran for 10 minutes each on 25 December 2026 without a crash (522 975 and 805 400 inputs, at most 527 MB). A decoder that panics refuses the attachment, so `attachments` finds hangs, runaway memory and aborts.

`authorization` ran for 10 minutes on 26 December 2026 without a crash (6 617 082 inputs, at most 479 MB). It also checks that the answer goes to the address the client asked for, and nowhere else.

No workflow runs the fuzzer yet. [HARNESS.md](HARNESS.md#fuzzing) says how to schedule it.

## Review of the existing code

Read for this audit: `crates/mcp`, the store's key, log and open paths, the OAuth sign-in in `crates/engine`, and TLS in `crates/imap` and `crates/smtp`. It builds on #403, whose open findings still stand.

Fixed with this document, each with a test:

- The name of a mail's attachment reached the agent outside the fence when `create_draft`, `revise_draft` or `send_email` refused to forward it. A sender could put a sentence there that read as Merle's own words. It is fenced now.
- When the activity log could not be written, reads still returned the mail with a note. They return nothing now.
- `MailServer` showed every account unless its caller asked it to follow the settings. A second transport that forgot the call would have exposed everything. Following them is the default now.
- Nothing stopped code from changing or deleting rows of the agents' log. Triggers do now.
- A keyring that had lost the key of an existing store got a new one, which could not open that store and hid the loss. It is an error now (#403).

Fixed with the server (#375), each with a test:

- Libraries that log payloads would have written tokens and mail to the server's log at `trace` (SEC-3).
- The junk filter, the categories and the sync would have logged a mail server's refusal word for word, with any password or mail in it (SEC-2).
- Passwords and tokens stayed in memory after use, outside the store's key types (SEC-5).
- A new profile's directory was open to whatever the umask allowed. It is its owner's only now (BOX-1).
- IMAP commands and every SMTP step after the connection waited for an answer without end, and an IMAP server that skipped to a high UID made Merle ask for millions of ranges (OUT-4).
- An account whose SMTP server was set to no TLS would have sent its password in clear text to any host. Only this machine is allowed now (OUT-1).

No new problem found in the OAuth sign-in (PKCE S256, 128-bit `state`, exact redirect match, no redirects followed, 64 KiB answers) or in certificate checks.

## Penetration test checklist

Run it against the deployed server through the real gateway before cut-over (#382). Use a test account, not the owner's mail. Record pass, or the issue that fixes it, for every line.

**Unauthenticated access.**
- [ ] Every path of the client API, MCP, approval and unlock pages, with no credential: 401 or a sign-in page, and no hint of whether an id exists.
- [ ] Every method on each path, including `OPTIONS`, `HEAD`, `TRACE` and an unknown one.
- [ ] Only the metadata, sign-in and static files answer 200. The static files hold no version, path or account.
- [ ] From another machine, a port scan shows the gateway only. The local listener can't be reached through the gateway by path, `Host` or `X-Forwarded-*`.
- [ ] Another user on the machine can't use either listener without a token, or read the profile.

**Wrong and expired tokens.**
- [ ] No, empty, malformed, truncated, expired and revoked tokens, and a token in the query string: 401.
- [ ] A token for another resource, and a client session on MCP and an MCP token on the client API: refused.
- [ ] A `read` grant calls each `draft` and `send` tool: 403. It asks for an account outside the grant: not found.
- [ ] A code used twice, with a wrong verifier, with `plain`, with another redirect URI or for another client. For a loopback redirect URI, another port is accepted, and another scheme, host or path is refused. For any other host, another port is refused too.
- [ ] An old refresh token revokes the grant. A revoked grant or local token stops an open stream.
- [ ] Two grants, and two local tokens, that send the same client name: neither can revise or discard the other's drafts or undo its changes, each has its own limits, and the log tells them apart. A new one with a revoked one's label gets none of its drafts.

**Origin and CORS.**
- [ ] A foreign, `null` and look-alike `Origin` on MCP and the client API: 403.
- [ ] A foreign `Host` on both listeners is refused, and a DNS rebinding page gets nothing.
- [ ] No response carries an `Access-Control-*` header, preflights included.

**CSRF.**
- [ ] Every request that changes state, without the token, with another session's token, without `Origin`, as a form post and as `text/plain`: refused.
- [ ] No `GET` changes anything. The approval and consent pages can't be framed.

**Rate limits and lockout.**
- [ ] The numbers of REQ-4, REQ-5 and REQ-7 hold, with `Retry-After`. Those of REQ-4 and REQ-5 still hold after a restart.
- [ ] While one source, and then many, load the sign-in page and ask for passkey challenges without a pause, the owner signs in with a passkey from another source, an approved device unlocks a locked server, and an agent's refresh token works.
- [ ] Without the gateway's address in the configuration, the public listener doesn't start.
- [ ] On a server locked in `device-unlock` mode, they hold for wrong passphrases from many addresses, and an approved device still unlocks it.
- [ ] The code that enrols the first passkey holds at least 128 random bits. A wrong, used or 10 minutes old one is refused.
- [ ] While password sign-in is locked, a passkey, an open session and an agent's valid token work.
- [ ] A forged `X-Forwarded-For` neither escapes a lockout nor locks out someone else.
- [ ] 50 sign-ins at once don't push memory past the cap.

**Session fixation.**
- [ ] A cookie set before sign-in is replaced at sign-in. The id changes on a change of privilege and after 24 hours.
- [ ] Sign-out, revocation and a new password end the session on the server, not only in the browser.
- [ ] Cookie flags are as REQ-14 says.

**Oversized and malformed requests.**
- [ ] A body one byte over each cap, a wrong `Content-Length`, chunked without end, a compressed bomb, deeply nested JSON, invalid UTF-8.
- [ ] Slow headers, a slow body and 100 open connections without a credential, from one source and from many, renewed without a pause: the owner still signs in with a passkey, and an agent's valid token works.
- [ ] Requests that the gateway and Merle might split differently (`Content-Length` with `Transfer-Encoding`): refused.
- [ ] Nothing above panics, and errors show no path, query or stack trace.

**Path traversal.**
- [ ] `../`, encoded and double-encoded forms, absolute paths, NUL and very long names on the attachment, image and static endpoints.
- [ ] Ids of attachments in hidden or other accounts, negative and huge ids.
- [ ] An HTML or SVG attachment downloads and never runs in Merle's origin.

**TLS at the gateway.**
- [ ] TLS 1.0 and 1.1 refused, certificate and chain valid, HSTS present, no plain HTTP content.
- [ ] `Authorization` and `WWW-Authenticate` arrive unchanged. Event streams aren't buffered. A signed-in answer is never cached.

**Agents.**
- [ ] Mail that tells the agent to send, forward, change or read other mail, in the body, subject, sender name, attachment name, PDF and image. Whatever the agent does, no send leaves without approval unless the owner turned on auto-send for that grant, none goes outside the allowlist, and nothing hidden is returned.
- [ ] Without `public-host` no local token gets `send`, and `send_email` is not listed and is refused.
- [ ] A new grant with the `send` scope only queues. With auto-send on for one grant and account, sends from another grant or account still wait, an address outside the allowlist is refused, the caps hold, and each send is logged as auto-sent.
- [ ] A yes typed in the agent's chat, a form answered in its app and an MCP token on the approval endpoint: none approves a send.
- [ ] The approval page and every client show a pending send's Bcc recipients and its grant's label.
- [ ] An approval link in an email doesn't approve anything.

**Secrets and logs.**
- [ ] After the whole run, the journal holds no token, cookie, code, password or mail text.
- [ ] The run can be followed in the log from start to end, and no request changed or removed a row.
- [ ] `systemd-analyze security` meets BOX-3 on the installed unit.

## Who must meet what

An issue isn't done until its tests cover its row. Each of these issues links here. Whether or not its row names them, an issue that adds an endpoint also meets AUTH-1, REQ-1 to REQ-3, REQ-10, REQ-13, SEC-2 and SEC-7 for it, one that stores or handles a new secret meets SEC-1, SEC-2, SEC-5 and SEC-7, and one that adds a parser for untrusted input meets FUZZ-1 for it.

| Issue | Requirements |
|---|---|
| #375 | OUT-1 to OUT-4, BOX-1 to BOX-3, SEC-1 to SEC-7, AGENT-7, LOG-1, LOG-3 to LOG-6 |
| #376 | AUTH-13 (from the CLI: root or the server's own user), OUT-1, OUT-3, SEC-2, SEC-7, LOG-2 to LOG-4 |
| #379 | AUTH-1, AUTH-2, AUTH-8 and AUTH-9 for local tokens, REQ-1 to REQ-3, REQ-5, REQ-6, REQ-8 to REQ-13, REQ-16 for local tokens, from the CLI, NET-1, NET-5, SEC-2, SEC-3, SEC-7, AGENT-1 to AGENT-3, AGENT-6, AGENT-7, LOG-1 to LOG-6, FUZZ-1, and the ignored advisories checked again |
| #380 | AUTH-1 to AUTH-13 as they apply to agents and the consent page, REQ-1 to REQ-13, REQ-16 for grants, REQ-18 for its own pages, REQ-14, REQ-15 and REQ-17 if its sign-in keeps a cookie, NET-1 to NET-6, OUT-3, SEC-1, SEC-2, SEC-7, AGENT-2, AGENT-3, AGENT-4 if a grant can carry `send` by then, LOG-1, LOG-2, LOG-4, LOG-5, FUZZ-1 |
| #381 | AUTH-3 (PKCE and `state`, used once), OUT-3, SEC-1, SEC-2, SEC-5, SEC-7, LOG-2, LOG-5, FUZZ-1. The sign-in opens no port |
| #382 | NET-2 to NET-6, BOX-3 on the installed unit, and the whole checklist above |
| #384 | AUTH-9, AUTH-12, AUTH-13, REQ-9, AGENT-3 to AGENT-5, AGENT-8, LOG-1, LOG-2, LOG-5 |
| #388 | AUTH-1, AUTH-10 to AUTH-13, REQ-1 to REQ-8, REQ-10, REQ-11, REQ-13 to REQ-18, NET-1, NET-4, NET-5, SEC-2, SEC-7, LOG-2 to LOG-6, FUZZ-1 |
| #389 | AUTH-12, AUTH-13, REQ-10, REQ-17, REQ-18, SEC-7, AGENT-4, AGENT-5, LOG-2, LOG-5, LOG-6, FUZZ-1 |
| #664 | AUTH-1, AUTH-10, AUTH-12, REQ-1 to REQ-8, REQ-10, REQ-13 to REQ-18, NET-1, NET-5, SEC-2, SEC-7, AGENT-3 to AGENT-5, LOG-1, LOG-2, LOG-5 |

#374, #626 and #663 build the secret store, its passphrase and the sealing of private keys, and expose nothing. They meet SEC-1, SEC-2 and SEC-5 to SEC-7, and #626 also LOG-5 for its unlocks.

No issue builds the unlock endpoint of `device-unlock` yet. The one that does also meets REQ-4 to REQ-8 and LOG-5.

## What stays open to attack

The controls above don't remove these:

- ADR-0008's residual risks, with its first now remote: an agent with other tools can be steered by mail it read, and nothing here limits those tools.
- **Reading is enough to do harm elsewhere.** Password reset links arrive by mail. A misled agent with `read` that can also browse can ask another service for a reset link, read it and take over that account. An account that receives such mail is safest hidden from agents that can browse.
- A taken-over running server reads all mail, including mail encrypted to the owner, because their private keys are on it, and it can use every credential.
- **A stolen machine.** In `tpm2` mode whoever takes the whole machine can read all of it, running or not: another system started from a USB stick can unseal the key (ADR-0009). `device-unlock` closes this for a machine that is switched off. The price is that nothing syncs after a restart until the owner unlocks it.
- A compromised gateway sees all traffic in clear text, and so can a tunnel provider that ends TLS. One on the same machine can also reach the local port, where it still needs a token.
- An agent with `draft` writes into the account's real Drafts, Bcc included. Another mail app shows such a draft without saying that an agent wrote it. The recipient allowlist limits who it can be addressed to.
- Approval by habit. Phones make it easier.
- A mail in an allowlisted thread can carry data out once the owner approves it. With auto-send on, a misled agent can send whatever it may read to any address the allowlist and the grant's rules let through, up to the caps, and nobody sees it first.

## Sign-off

Only the owner closes #378. An agent never does. Closing it opens stage 2, the owner's private network, and nothing more.

The seven points that the documents had left open, as the owner settled them on 25 Dec 2026 after a second review:

1. **Tools that change mail** (flag, move, trash, undo) get their own scope, named in an ADR. Until then no remote grant has them, and a local token starts with `read` (AGENT-3, AUTH-2).
2. **A system unit with its own user**, not a user unit. The CLI needs root or that user (AUTH-13).
3. **Local tokens work only on the second, local listener**, which also refuses anything that came through a gateway (AUTH-2). The `Mcp-Session-Id` criterion of #379 applies only to protocol revisions before 2026-07-28.
4. **Loopback only, with no flag and no forwarder around it** (NET-1). A gateway that can't reach loopback needs a change to ADR-0009 first.
5. **A send is approved only in Merle, with a passkey**, and can't change while it waits (AGENT-4). A form in the agent's app approves nothing.
6. **The sign-in is tested through the real gateway before stage 3**, on a separate instance and host name with one throwaway mailbox and no private keys, removed afterwards. It passes only when a request without a token gets Merle's own 401, a token issued by the gateway is refused, and the whole flow works with the client it is meant for. If that client needs dynamic registration, stop and report.
7. **Nobody gets `send` on the server, local or remote, until the approval page exists** (#664). Until then the test of #382 stops at `create_draft`. The page exists now, so `send` can be granted.

- [ ] The owner has read this page and accepts what stays open to attack.
