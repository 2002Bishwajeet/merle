# Prior art: what to copy, what to avoid

Reviewed on 2026-12-10. Local clones live in `~/agent-work/prior-art/` on the G14; run `git pull` first. Copy code and port it to **our** versions: the latest GPUI Kit, io-imap, SQLCipher. Never take their pinned or vendored dependencies. Credit every source in `THIRD_PARTY_NOTICES.md`. Never copy from meli (GPL).

**Clean room: [flectar/mail](https://github.com/flectar/mail)** (AGPL-3.0-only, Slint, Blitz, about 566k lines; studied 2026-12-10). The owner wants its good ideas, but its licence would end our dual licensing, so we use a clean room. Only the study agent reads its source, and it writes what it learned, in its own words and without code, to `docs/prior-art/flectar.md`. Implementers read those notes, **never Flectar's source**, and write our own code for our stack (GPUI Kit, io-imap, SQLCipher, rPGP). Take no code, tests, assets or translated snippets from it.

None of the three is a full model for us. All of them store mail unencrypted, two of the three mix sync code into the UI crate, and two of the three hold whole mailboxes in RAM. Copy pieces only.

## Copy (ranked)

| What | From | Files | Use in |
|---|---|---|---|
| Send reconciliation: mark Sent only after the provider accepts; an `Uncertain` state; `SendOutcome::{Delivered, NotDelivered, Unknown}` | Overlook (MIT) | `crates/overlook-provider/src/lib.rs`, `overlook-app/src/sync.rs` ~871-1020, `provider/src/imap/mod.rs` header | #8, #21 |
| CONDSTORE/QRESYNC per folder, `STATUS` skip, `CHANGEDSINCE … VANISHED`, UIDVALIDITY reset | Overlook | `provider/src/imap/mod.rs` (1-45, 166, 1239-1275) | #8. Rewrite on io-imap; keep cursors in tables, not JSON |
| IDLE watcher: own connection, re-IDLE every 25 min, backoff, pause after an auth failure; shared folder queue over 4 connections | Spool (MIT) | `crates/net/src/idle.rs`, `net/src/imap.rs` (`fetch_ranges`, `fill_backwards`) | #8 |
| Offline op queue: enqueue in the same transaction as the local edit, merge adjacent ops, count attempts on claim, cap each drain | Spool | `crates/store/src/outbox.rs`, `crates/net/src/outbox.rs` | #8 |
| Outbox ordering and retry: undo-send as a deferred deadline, no resend after a dropped connection, retry on SMTP 4xx, detached drains | Aviary (Apache-2.0) | `src/runtime/operation_store.rs`, `operations.rs`, `retry.rs` | #8, #21 |
| Two-way drafts sync: baseline to tell local and remote edits apart, stable Message-ID, keep both on conflict | Overlook | `overlook-app/src/draft_sync.rs`, `provider/src/imap/drafts.rs` | #20 |
| Bounded iCalendar reader for invitations: unfolding, parameters, time zones, no recurrence expanded | Overlook | `overlook-core/src/ics.rs` | #825. On jiff, not chrono |
| Large messages fetched part by part from BODYSTRUCTURE (over 2 MiB) | Overlook | `provider/src/imap/structure.rs` | #8, #24 |
| Scripted fake IMAP server (CONDSTORE, QRESYNC, IDLE, APPENDUID, dropped connections) | Overlook | `provider/src/imap/fake.rs` | #8 tests, alongside our Stalwart fixture |
| FTS5: contentless with `contentless_delete=1`, `remove_diacritics 2`, guarded triggers, 64 KB body cap; search-operator parser | Overlook V23 / Aviary | `overlook-store/src/schema.rs`; Aviary `runtime/mail_cache.rs`, `search_query.rs` | #6 |
| Migrations tied to `user_version`, one transaction each; separate read-only WAL connection | Overlook, Spool | `overlook-store/src/schema.rs`; Spool `store/src/lib.rs` ~2087 | #6 |
| Threading by References/In-Reply-To (Overlook); incremental JWZ with union-find (Spool) | Overlook, Spool | `overlook-core/src/threading.rs`; Spool `core/src/thread.rs` (don't load every message to build its maps) | #6, #55 |
| HTML reader via Blitz: document on its own thread, band rasteriser around the viewport, `cid:` images, gated remote fetch, Outlook HTML fixes, 74 tests | Aviary | `src/ui/blitz_body.rs`, `blitz_body/{bands,paint,net,outlook}.rs` | #12, #55. Use much smaller budgets (≈32 MB, 2 live docs) |
| Virtual message list with cached row sizes | Aviary | `src/ui/inbox/messages.rs` | #13 |
| Tray and notifications | Aviary | `src/tray.rs`, `src/notify.rs` | #22 |
| Spell check: which words to leave out, the system's Hunspell dictionaries | Aviary | `src/ui/spellcheck.rs`, `src/ui/block_editor/proofreading.rs` | #827. Checked with `spellbook`; the system's checker on macOS and Windows |
| Keyring: oo7 on Linux, Security.framework on macOS, no plain-file fallback, audit log | Overlook | `overlook-app/src/credentials.rs` | #26, #53 |
| Account autoconfig: presets, then Thunderbird ISPDB, then guesses. Add the domain's own autoconfig URL, SRV (RFC 6186) and MX, which Overlook lacks | Overlook | `overlook-app/src/autoconfig.rs` | #26 |
| MCP: scopes per grant, a token per grant, `if_revision` on writes, receipts and undo | Overlook | `overlook-app/src/mcp/` | #14. Not its send approval (the agent passes `confirmed: true` itself). We need human approval (#27) and fenced untrusted content (mcp-gateway) |
| Memory: `mallopt` thresholds to return freed buffers to the OS; an in-app RSS report | Aviary | `src/main.rs` 112-140, `src/ui/memory.rs` | #28 |
| Benchmarks: headless regression harness (median, tail, noise-aware delta); external comparison method against Thunderbird and Apple Mail | Spool | `crates/bench/`, `bench/README.md` | #28. Add RSS, and don't trust their published memory numbers |

## Avoid

- **Overlook:**
  - HTML through sandboxed Chromium;
  - the whole account index held in memory and rebuilt after every sync;
  - syncing only a 100-message window;
  - the engine living in the app crate;
  - blocking `imap` alpha behind an async trait;
  - a vendored GPUI fork.
- **Aviary:**
  - IMAP sync (no IDLE, CONDSTORE or deletion detection; flags only for the visible page);
  - an unencrypted cache that is dropped on schema change;
  - the Notion-style composer (one entity per block);
  - error handling by string matching;
  - a 256 MB raster budget.
- **Spool:**
  - full-body download and a full flag rescan on every sync;
  - no raw message source kept (we need it for PGP verification);
  - up to 200k list rows held in RAM;
  - sync orchestration in the UI crate;
  - async-std mixed with smol;
  - no CI.

## Photos inside OpenPGP keys (#697)

Tried with rPGP 0.22.1, GnuPG 2.4.9 and the fixture: `crates/pgp/tests/{photo,gnupg}.rs` keep what Merle has to hold to.

**rPGP and gpg.** A photo made by rPGP passes `gpg --check-signatures`, and gpg hands the same JPEG to a viewer; a photo gpg added reads back in Merle, from the public and the secret key. Merle's exported key keeps it, and a key with it removed is valid. Removal reaches nobody who already has the key, because gpg merges what it imports.

**Reading others' photos.**

| Photo | What happens to the key |
| --- | --- |
| Broken or non-JPEG bytes | Usable; rPGP hands the bytes on unchecked |
| Unsigned | Usable; the photo is dropped |
| 5 MB | Usable in rPGP; `gpg` refuses the whole key ("keyblock too large"), and a lookup over 1 MiB finds nothing |
| Bad signature by the key itself | **Merle refuses the whole key** |
| Signed only by another key | Usable; the photo is dropped |
| Revoked | Usable, and the photo is still listed: a reader has to check for the revocation |

rPGP's `verify_bindings` checks every certification against the key's own primary key, so Merle first drops those that name another issuer (#752): a key someone else signed is read as the key without that signature.

**Size.** With Merle's own key the `Autocrypt` header is 597 bytes without a photo. A photo makes it 6,483 bytes at 4 KiB, 12,171 at 8 KiB and 17,863 at 12 KiB; 96 px and 128 px weigh the same for the same bytes. The fixture's server delivered the 12 KiB one.

**How it would travel.**

- **Autocrypt:** [Level 1](https://autocrypt.org/level1.html) says the key data holds exactly five packets, none of them a photo, and that a header over 10 KiB must not be sent and should be treated as invalid. An 8 KiB photo is over that, so a receiver that follows it loses the key as well. Read, not tried against other clients.
- **keys.openpgp.org:** [strips image attributes](https://keys.openpgp.org/about/privacy) on upload. Read; no test key was uploaded.
- **WKD:** GnuPG's publishing tools export with a [`keep-uid` filter](https://github.com/gpg/gnupg/blob/master/tools/wks-util.c), which dropped the photo when the same filter was tried with `gpg --export`. A domain that publishes a plain export by hand keeps it, and Merle's lookup reads it up to 1 MiB. The [draft](https://datatracker.ietf.org/doc/draft-koch-openpgp-webkey-service/) asks to remove other user IDs.
- **A hand-sent file** (`Copy public key`): kept.

**Other programs.**

- **gpg** keeps it (also with `export-clean`, `export-minimal` and `export-dane`) and shows it only with [`show-photos`](https://www.gnupg.org/documentation/manuals/gnupg/GPG-Configuration-Options.html).
- **Thunderbird** does not show it: [its key reader](https://github.com/thunderbird/thunderbird-desktop/blob/main/mail/extensions/openpgp/content/modules/RNP.sys.mjs) skips the `(photo)` entry. Its library, RNP, only [recently gained a call to read one](https://github.com/rnpgp/rnp/pull/2430). Read, not installed.
- **Sequoia** [parses JPEG attributes](https://gitlab.com/sequoia-pgp/sequoia/-/blob/main/openpgp/src/packet/user_attribute.rs), but the source of its command line, [`sq` 1.5.1](https://crates.io/crates/sequoia-sq), has no command that shows or adds one. Read, not installed.

**Advice:** don't build #698. Autocrypt is how Merle's key reaches people and it has no room for a photo, the public directories strip it, and Thunderbird and `sq` would not show it: it would reach only someone who is handed the key file. #699 can still read photos from keys, if it decodes them as untrusted bytes and checks for revocation; `People with your key` leaves DESIGN.md.
