# #257 progress

## Done
- `.harness/verify.sh` acceptance contract (block 1 also runs the 40 px test and the ported #303 SMTP test).
- `crates/app/src/mail.rs`: `AccountError { field, message, detail }` and `AccountField`; `add_account` / `edit_account` return it; `explain` puts auth under the password, unreachable/other under the server with the OS text in `detail`. `NewAccount.smtp` stays `Option<SmtpServer>` (from #303, merged from main).
- `crates/app/src/setup.rs`: Email + App password only by default (40 px inputs via `theme::form_control_height`); one lookup line "Found settings for <domain> · IMAP … · SMTP …" with Edit revealing IMAP and SMTP fields (security as a segmented `ButtonGroup`); one untrusted notice with an "I trust <host>" checkbox; errors under their field with a Details toggle; Sign in shows a spinner (`loading`) and the inputs are disabled while connecting; the page is top-anchored (`theme::setup_top_margin`).
- `crates/app/src/inbox.rs`: Settings' Add and Edit account open the form in a gpui-kit dialog (`in_dialog`), with its own Save; the driver idle check covers the dialog's form.
- Driver flows: `scripts/ui/onboarding.txt` (empty, found, edited, connecting; light and dark), `scripts/ui/fixture/alice.txt` (auth error), other flows submit with Enter where Sign in is below the fold, and wait for the dialog's fade.

## Last CI results
- Merged origin/main (#394): every untrusted IMAP and SMTP host still in the form must be ticked before connecting; the single inline notice's checkbox names them ("I trust imap.example.com and smtp.office365.com").
- The edit-dialog UI test allows parking (the silent login woke the foreground task from the mail-sync thread, which the test scheduler rejected). Locally: both dialog UI tests and all setup:: lib tests pass.

## Next
- CI ui job: open the setup-* screenshots (onboarding.txt, fixture/alice.txt) and check them against docs/DESIGN.md's Review checklist; say so in the PR body.
