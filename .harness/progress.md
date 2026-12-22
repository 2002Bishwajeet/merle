# #262 progress

Done (commits on this branch):
- `.harness/verify.sh`: the acceptance contract.
- compose.rs: title row with Close alone at the top right; collapsed header line ("To Ada, Bob · subject",
  also its accessible label); expanded rows borderless with a rule that turns `ink` on focus; Cc and Bcc
  as text toggles at the right of To; borderless body (Textarea appearance off); bottom bar with
  Send + Send later split (ButtonGroup, primary = cta / cta-ink), attach, formatting toggle (shows the
  format row), Encrypt and Sign icon toggles with state and reason in the tooltip, Discard far right.
  The headers follow focus on every frame (`follow_focus`): text focused sums them up, a field opens them.
- recipients.rs: suggestions as a deferred popover under the field (popover_style), fields no longer move.
- inbox.rs: render_compose keeps the reader above the pane for a reply or forward of the shown message,
  and tells the pane to leave out its quote then.
- theme: compose_row_height (40 px control height).
- tests/ui.rs: six UI tests named in verify.sh; compose.rs unit test for collapse on text focus.
- scripts/ui/compose.txt: new, suggestions, reply, written, attachments, closed, resumed, checks; light and
  dark. Run under xvfb with the driver build; all 18 shots opened (evidence/262/, not committed).

Gate: verify passed locally at d5e5a3c; CI at d5e5a3c failed only on the new compose unit test (it was
order-dependent and got quarantined as a flip, issue #357). 756cb79 makes the collapse deterministic.

Next: confirm ci-gate green on 756cb79.

Open questions: none.
