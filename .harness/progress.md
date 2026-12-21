# #262 progress

Done (commits on this branch):
- `.harness/verify.sh`: the acceptance contract.
- compose.rs: title row with Close alone at the top right; collapsed header line ("To Ada, Bob · subject",
  also its accessible label); expanded rows borderless with a rule that turns `ink` on focus; Cc and Bcc
  as text toggles at the right of To; borderless body (Textarea appearance off); bottom bar with
  Send + Send later split (ButtonGroup, primary = cta / cta-ink), attach, formatting toggle (shows the
  format row), Encrypt and Sign icon toggles with state and reason in the tooltip, Discard far right.
- recipients.rs: suggestions as a deferred popover under the field (popover_style), fields no longer move.
- inbox.rs: render_compose keeps the reader above the pane for a reply or forward of the shown message,
  and tells the pane to leave out its quote then.
- theme: compose_row_height (40 px control height).
- tests/ui.rs: six UI tests named in verify.sh.
- scripts/ui/compose.txt: new, suggestions, reply, written, attachments, closed, resumed, checks; light and dark.

Last gate result: none. ci-gate's local verify was terminated (SIGTERM, not this lane) mid-build after a
60 min wait for the machine-wide build lock; the retry was still queued behind four lanes at the run
deadline. CI never ran, and the code has not been compiled yet: expect compile or clippy fixes first.

Next:
- Get `ci-gate.sh` green.
- Run scripts/ui/compose.txt under xvfb with the driver build, save to evidence/262/, open every shot.

Open questions: none.
