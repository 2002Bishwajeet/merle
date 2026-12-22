# #252 progress

Done (committed on this branch):
- `.harness/verify.sh` acceptance contract.
- Store: migration 0023 adds `messages.snippet`, filled in `write_body` (one line, quotes dropped, at most `SNIPPET_CHARS`); `ThreadRow.snippet`. Store tests pass locally.
- App: `components/avatar.rs` (FNV-1a tint over label-1..4, initial at 13/600 ink); `MessageRow` rebuilt per docs/DESIGN.md "List row" (avatar or dot lane with the check in the same lane, fixed flag and time slots, mute "· n" count, label chip, `selected` fill plus 2 px ink bar, focus ring, `active` for checked); theme tokens for row heights and slots, `TextRole::Chip`; thread list passes snippet, count, address, keyboard focus; gallery shows each state; gallery.txt and inbox.txt take hover, multi-select and compact screenshots.

Next:
- Get `ergane ci-gate` green (local verify was blocked by the machine-wide lock queue and a slot-1 build-dir collision with another workflow; this worktree now uses slot 7).
- Run gallery.txt and inbox.txt under the driver, save to evidence/252/, open every screenshot and check against DESIGN.md.

Open questions: search and server-hit rows carry no snippet (StoredMessage/ServerHit have none).

Last gate result: no pass yet. Run 1 stopped at the migrations check (fixed: renumbered to 0023). Run 2's local verify failed to build because the slot-1 build dir was shared with another workflow's worktree (errors came from that worktree's engine/store). Run 3 (slot 7, fresh build dir) was still building the app lib tests in the shared slot when the deadline came; CI never started. Before the contamination hit the store step, run 2 had passed the avatar lib tests and the first components block.
