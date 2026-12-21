# Architecture and quality audit — 21 Dec 2026

Read-only audit of `main` at `8ad4966`, in four parts: crate architecture, the UI crate, tests, and the development process. Every finding below has file:line evidence in the auditors' notes; the key claims were re-checked by hand. Findings name a cost, not a style preference.

## Verdict

The foundations are sound: crate edges are enforced by `scripts/harness/boundaries.sh`, one gate runs everywhere, dependencies and licences are audited with written reasons, colours can only come from the theme table, hostile HTML is sanitised and remote content is off by default, and about 1,800 tests mostly assert real outcomes against a real IMAP/SMTP fixture.

What is not yet professional:

1. **Logic lives in two places.** The app and the MCP server each connect to IMAP, build drafts, read the keyring and word errors themselves, and the copies have already drifted. About 700 lines of sync, send and download policy sit inside the UI crate.
2. **The UI crate is four files of 2,400–4,200 lines,** with repeated buttons, dialogs, forms and key tables, and database and key work on the UI thread.
3. **The end-to-end UI flows assert nothing,** encryption is never tested through the server, and the sanitiser's property tests skip the inputs that matter.
4. **There is no release, security-intake or logging path** for a public 0.1.

## Bugs found

| # | Bug | Evidence |
|---|---|---|
| B1 | Adding or editing an account ignores autoconfig's SMTP server and re-guesses `smtp.<domain>`; editing also wipes a stored custom server. Wrong for providers whose SMTP host isn't derived from the IMAP host (Outlook/Office 365). | `crates/app/src/mail.rs:1232,1274`; `setup.rs` never reads `Found.smtp` |
| B2 | The same refused action is worded differently depending on the path: the app discards the engine's `SyncEvent::Refused.summary` and writes its own. | `mail.rs:1515,1612` vs `engine/src/actions.rs:124` |
| B3 | Drafts the MCP saves drop attachments, rich text, quoted HTML and inline images. | `mcp/src/server.rs:1175` vs `app/src/mail.rs:2302` |
| B4 | The MCP's IMAP connect has no timeout. | `mcp/src/run.rs:57–100` |
| B5 | The approve-send shortcut works while the approval card is hidden (ADR-0008); merged as a follow-up. | #292 |
| B6 | "its 1 messages" when deleting a one-message folder. | `inbox.rs:1918` |
| B7 | Selected recipient suggestion draws the hover fill, not `selected` (wrong theme role). | `recipients.rs:276` |
| B8 | No logger is installed: every `log::error!` and `detach_and_log_err` is dropped. | `crates/app/src/main.rs` |

## Architecture

- **No engine service.** The engine is stateless generic functions, so each binary assembles its own sessions, outbox, body fetching and keyring access (A1, A4, A5, A7). `boundaries.sh` allows app and MCP to use `imap`, `mail-smtp` and `mail-store` directly, so CLAUDE.md's "through the engine" rule isn't enforced (A8).
- **Connection fan-out:** up to six IMAP sessions and five SQLCipher connections (8 MB page cache each) per account, against ADR-0002's "one for IDLE, one for commands" (A6). Servers cap connections per user, and idle memory grows.
- **ADR-0005 is out of date:** about 15 public engine functions are generic and `ImapSession` uses `impl Future`, so the UniFFI boundary has to be a concrete service, not the engine traits (A9).
- **Errors:** library crates use `thiserror`; app and MCP use `Result<_, String>` at 70 sites. CLAUDE.md's unwrap/expect and truncating-cast rules have no lint (A10).

## UI crate

| File | Lines (code / tests) | Mixes |
|---|---|---|
| `mail.rs` | 4,208 (2,447 / 1,760) | model API, keys, drafts, accounts, error text, IMAP worker, downloads, SMTP retry |
| `reader.rs` | 3,869 (2,196 / 1,672) | body model, tiled page engine, remote content, find, attachments, render |
| `inbox.rs` | 3,576 (2,748 / 828) | keymap, listing, search, bulk actions, flags, folders, palette, 620 lines of render |
| `compose.rs` | 2,376 (1,464 / 912) | keys, pure draft logic, actions, render |
| `settings.rs` | 1,756 (1,736 / 20) | settings global, account, OpenPGP and S/MIME actions, pages, form builders |

Repetition, by count: 14 hand-built toolbar buttons beside `ToolbarButton`; 8 confirm dialogs; 3 identical 60-line settings forms; 8 settings switch rows; 16 copies of the macOS key constant; palette labels repeated from the toolbar; 27 `(String, bool)` note tuples drawn 6 ways; plurals, recipients and sizes formatted by hand in 4–5 places each.

On the UI thread, against CLAUDE.md: full-text search on every search change (`inbox.rs:530`), thread-row paging during render (`thread_list.rs:247`), secret-key parsing on every recipient change (`compose.rs:482`), and a SQLite draft write every 3 s (`compose.rs:691`). No unbounded caches were found.

## Tests

| Feature | End to end | Gap |
|---|---|---|
| Sync, IMAP, SMTP, drafts, search, MCP tools | real fixture tests with assertions | small |
| OpenPGP | screenshots only | never sent and opened through the server |
| S/MIME | none | no corpus message, flow or fixture test |
| Snooze, remote blocking, approval rejection, settings | screenshots only | nothing checked |

- **The 24 UI flows have no assertion verbs** (`driver.rs:122–196`: 243 screenshots, 0 checks). A flow fails only on a crash or an unknown id.
- **Sanitiser:** the idempotence property skips any input with a table, form, svg or image (`prop_sanitize.rs:120,181`), which is most newsletters; no property says no fetchable URL survives; removing the `image-set` check (`sanitize.rs:611`) fails no test.
- **Hand-written attacker-facing parsers** (S/MIME BER, IMAP IDLE scanner, MCP fence) have example tests only. There is no fuzzing or mutation testing anywhere.
- **Fixture tests pass when podman is missing** (`fixture/src/lib.rs:72`), so the macOS and Windows jobs report 44 sync tests green without running them. Fixture and corpus changes on a PR run no fixture tests (`affected.sh`).
- **Weak assertions:** e.g. PGP round-trip tests assert only `open(..).is_ok()`, which also passes for plaintext (`pgp/tests/roundtrip.rs:116`). Wall-clock checks in tests not named `perf_*`.

## Process (SDLC)

| Area | State |
|---|---|
| Gate, ruleset, required checks, deny/licences, signed commits, traceability (`Closes #n`) | good |
| CI | good; runs each agent commit twice (PR and dispatch), actions pinned by tag |
| Releases, versions, CHANGELOG, release profile, SBOM | missing |
| SECURITY.md, private vulnerability reporting, secret scanning, push protection, Dependabot | missing or disabled |
| Logging and crash files | missing |
| Spec, ADRs and CLAUDE.md against the code | drifting (binary names, S/MIME, rich text, POP3, RSS targets, layout) |
| Conventional commits | 50 of 145 conform |
| Flaky-test detection | files bogus issues (#295, #296, #274): regex captures nextest's counter |
| README, CONTRIBUTING, CoC, PR and bug templates | thin or missing |

## Plan

Ordered so that nothing collides with the UI redesign (epic #248), whose issues rewrite the render code of `inbox`, `reader`, `compose`, `settings` and `setup`.

### Phase 0 — now (bugs and security, small)
1. Turn on private vulnerability reporting, secret scanning, push protection and Dependabot alerts (owner settings); add `SECURITY.md` and `.github/dependabot.yml`.
2. Fix B1 (keep autoconfig's and the stored SMTP server).
3. Fix B5 (#292) and make security-relevant review findings blockers, not follow-ups.
4. Fix B2 (one refusal text) and B6.
5. Sanitiser: test that no fetchable URL survives, including `image-set`.

### Phase 1 — alongside the UI epic (no render code)
6. One IMAP connect for app and MCP, honouring TLS mode and a timeout (fixes B4).
7. One `LocalDraft` → MIME draft conversion in `mail-mime` (fixes B3).
8. Account passwords through `mail-store` only; one profile-opening function.
9. A `commands.rs` table for keys, labels and icons (before #259 needs it).
10. A `format` module (sizes, counts, recipients) and `confirm`/`ask_text` dialog helpers.
11. Driver assertion verbs (`expect`, `expect-absent`, `expect-text`) and real checks in the OpenPGP, agents, snooze, reader and settings flows.
12. PGP and S/MIME sent and opened through the fixture; an S/MIME corpus message.
13. Property tests for BER, the IDLE scanner, the MCP fence, threading order and PGP/MIME scoping.
14. Fixture hygiene: fail instead of skip on CI, test fixture changes on PRs, JUnit and timings, faster seeding.
15. Tighten the weak assertions; rename timing tests `perf_*`; share duplicated test helpers.
16. Local logging and crash files (no network), `--version`.
17. Workspace version, CHANGELOG, release profile.

### Phase 2 — after the UI epic lands
18. A GPUI-free `mail-service` crate for the account worker and outbox, used by app and MCP; then one command session and store connection per account (A5, A6).
19. Move search, paging, key checks and draft saves off the UI thread.
20. Shared controls: extended `ToolbarButton`, `NoteLine`, `InlineForm`, `setting_switch`; merge `BodyNotice` into `EmptyState`.
21. Split `inbox`, `reader`, `compose`, `settings` and the rest of `mail.rs` by job; pull logic out of render into tested functions. Target: no file over 1,200 lines, no non-test file over 900.
22. Theme role names in views (lint), pane insets as tokens (fixes B7).
23. Enforce the layering (drop `imap`/`mail-smtp` from app and MCP in `boundaries.sh`), add the missing Clippy lints, `cargo machete`, `rust-version`; amend ADR-0005.
24. `cargo-mutants` on hosted runners: advisory per PR on the diff, weekly per crate.

### Phase 3 — release
25. Tag-triggered Linux release with checksums, SBOM and provenance (installers and auto-update stay with #269–#273).
26. Spec, ADR and CLAUDE.md refresh, with a docs-consistency gate check.
27. Contributor docs and templates; CI hygiene (one run per commit, SHA-pinned actions, weekly advisories and fuzz smoke).

Protected-path items (`.github/workflows/**`, `.harness/config.toml`, `docs/SPEC.md`, `docs/adr/`) land as owner PRs, not agent issues: 1 (dependabot), 3 (review focus), 14 (CI parts), 23 (CI tool), 24, 25, 26, 27.

### Guardrails so it doesn't come back
- Gate checks: file-size limit, duplicate-code detection, the new lints, `cargo machete`, docs consistency.
- Review: security findings block merge.
- Issues: every refactor is behaviour-preserving with the existing tests and UI flows as the net; no "or" in acceptance criteria; L issues split.
