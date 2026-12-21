# #77 progress

## Done
- Merged origin/main (two merges, up to 02b7527) into the branch and ported the POP3 work:
  - `watch_pop3` takes `&mut Pacing` (main's pacing module) instead of its own backoff; LOGIN-DELAY still bounds every wait.
  - POP3 `-ERR` replies map through `engine::server_busy` (Busy / TooManyConnections); `[AUTH]` stays Auth.
  - Store: migration renumbered to `0023_pop3.sql`; `Account` has `name`, `protocol` and `smtp`; local actions of a POP3 account go through main's `queue_in` (no outbox row, `Undo.queued` 0, moved copies numbered by `number_local_copies`), so Trash/Archive/undo work locally.
  - `Outbox::send`/`flush` take `&mut impl SentMailbox` (any `ImapSession`, or `LocalSent`).
  - App: one `SyncEvent::TooLarge` arm and `protocol: Imap` on Account literals (forced by the type change; no POP3 UI, that is #119).
  - `scripts/harness/boundaries.sh`: `mail-pop3` may use `engine`.
- `.harness/verify.sh` (acceptance contract) committed; ci-gate ran it locally and it passed (before the clippy fix).
- New store tests: trash/archive on a POP3 account stay local; undo of a local move.
- The brief's open review finding (resume test doc comment) was already correct; no change.

## Last gate result
- CI run 50888238787 @ 785c049: test, ui, platforms green; gate failed on clippy (needless_pass_by_value in mail-pop3 `network`, unwrap_in_result in an engine test fake) and diff-guard (unguarded `#[allow]`). Both fixed in 9740068 (+ `style: cargo fmt` 9ffd4a3).
- ci-gate for 9ffd4a3 was still waiting on the machine-wide lock to run verify.sh when this run hit its deadline.

## Next
- Run `ergane/bin/ci-gate.sh` again; if clippy finds more in crates that did not compile under clippy before (mail-store, mail-mcp, app), fix them.
- Then the PR: "Part of #77", `## Assumptions`; note the boundary rule and the `guard:` allow on `watch_pop3`.
