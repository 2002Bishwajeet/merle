# #257 progress

## Done
- `.harness/verify.sh` acceptance contract (unchanged).
- `crates/app/src/mail.rs`: `AccountError { field, message, detail }`; `AccountField` is `Email`, `Password`, `ImapHost`, `ImapPort`, `ImapSecurity`, `SmtpPort`, `Trust`, `Form`. Unreachable and odd answers go under the IMAP server field with the OS text in `detail`.
- `crates/app/src/setup.rs`: Email + App password only by default (40 px); one lookup line with Edit revealing IMAP and SMTP; one untrusted notice with an "I trust <hosts>" checkbox, whose refusal sits inside the notice; every error renders under its own field (IMAP host, IMAP port, IMAP security, SMTP port) with Details; spinner and disabled inputs while connecting; the page is on `frame`, top-anchored and horizontally centred with the space.xl (32 px) padding (the invented 96 px `setup_top_margin` is gone).
- `crates/app/src/inbox.rs`: Settings' Add and Edit account open the form in a dialog with its own Save.
- Driver flows: `scripts/ui/onboarding.txt` (empty, found, edited, connecting; light and dark), `scripts/ui/fixture/alice.txt` (auth error).
- Local driver run (1280x800 and 900x700) of onboarding.txt: every shot opened; no clipping or overlap; page on `frame`.

## Open questions (owner)
- Top offset: DESIGN.md gives "a centred 440 px card" and no top offset; the issue asks for a top-anchored form. Taken as horizontally centred, top-anchored at the page's existing 32 px (space.xl) padding.
- The filled button and mark draw GPUI Kit's primary blue, which looks brighter than `cta` #1f5fa6 in the shots; that is the theme mapping, outside this issue.

## Next
- Read the CI ui job's setup-* and setup-auth-error-* shots, then open the PR with the Review checklist.
