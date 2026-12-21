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

Run 4 (fresh worktree, slot 0, merged origin/main at 8e44944): local verify was still queued behind four other lanes' gates at the deadline, so CI did not start. The worktree wf_df817aee-36b-10 still has this branch checked out with a pre-merge tree; it committed 44889fa from that tree, reverting main's Dusk theme files, and the next commit restores them. Remove that worktree (no unsaved work: its last commit is on origin) before continuing, then run ci-gate.
