# #257 progress

## Done
- `.harness/verify.sh` acceptance contract (block 1 also runs the 40 px test and the ported #303 SMTP test).
- `crates/app/src/mail.rs`: `AccountError { field, message, detail }` and `AccountField`; `add_account` / `edit_account` return it; `explain` puts auth under the password, unreachable/other under the server with the OS text in `detail`. `NewAccount.smtp` stays `Option<SmtpServer>` (from #303, merged from main).
- `crates/app/src/setup.rs`: Email + App password only by default (40 px inputs via `theme::form_control_height`); one lookup line "Found settings for <domain> · IMAP … · SMTP …" with Edit revealing IMAP and SMTP fields (security as a segmented `ButtonGroup`); one untrusted notice with an "I trust <host>" checkbox; errors under their field with a Details toggle; Sign in shows a spinner (`loading`) and the inputs are disabled while connecting; the page is top-anchored (`theme::setup_top_margin`).
- `crates/app/src/inbox.rs`: Settings' Add and Edit account open the form in a gpui-kit dialog (`in_dialog`), with its own Save; the driver idle check covers the dialog's form.
- Driver flows: `scripts/ui/onboarding.txt` (empty, found, edited, connecting; light and dark), `scripts/ui/fixture/alice.txt` (auth error), other flows submit with Enter where Sign in is below the fold, and wait for the dialog's fade.

## Last CI results (dispatched with `gh workflow run`, since ci-gate's local verify was stuck behind other lanes' app test builds)
- Run 50983900659: ui job green (screenshots in evidence/257, opened); test job failed only on the 40 px height assertion.
- Run 50985269476: height now compared against the control token in the window's rem; result not seen yet.

## Next
- Check run 50985269476. If `the_address_and_app_password_fields_are_40_px` still fails, read the real input height and fix the input sizing.
- Run `ci-gate.sh` so `.harness/gate.json` is written. Its local verify builds the app tests, which takes a long time on this machine.
- Look at the settings-09/10 and settings-fixture-02 screenshots now that the flows wait 500 ms for the dialog to fade in.
