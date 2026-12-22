# #252 progress

Done (committed on this branch):
- `.harness/verify.sh` acceptance contract.
- Store: migration 0027 adds `messages.snippet`, filled in `write_body` (one line, quotes, bracket-only image/link lines and heading markers dropped, at most `SNIPPET_CHARS`); `ThreadRow.snippet`. Store tests pass locally.
- App: `components/avatar.rs` (FNV-1a tint over label-1..4, initial at 13/600 ink); `MessageRow` rebuilt per docs/DESIGN.md "List row" (avatar or dot lane with the check in the same lane, fixed flag and time slots, mute "· n" count, label chip, `selected` fill plus 2 px ink bar, focus ring, `active` for checked); theme tokens for row heights and slots, `TextRole::Chip`; thread list passes snippet, count, address, keyboard focus; gallery shows each state; gallery.txt and inbox.txt take hover, multi-select and compact screenshots.
- Driver flows gallery.txt and inbox.txt run locally (ui profile); all 14 screenshots opened and checked against DESIGN.md.

Next:
- Get `ergane ci-gate` green; then the PR stage.

Open questions / notes for the PR:
- Search and server-hit rows carry no snippet (StoredMessage/ServerHit have none).
- Dark label tints read saturated because theme/palette.rs still holds the placeholder palette (#249 left it pending the owner's pick); DESIGN.md's Merle values are not applied yet. Out of scope here.

Last gate result: ci-gate started at efb5f6c+ (see .harness/gate.json).
