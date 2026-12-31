# Roadmap and feature parity

Goal for 1.0: a clean, beautiful, minimal desktop client that syncs reliably, encrypts end to end with OpenPGP, uses far less memory than Thunderbird, and lets agents help under the user's control. Mobile next, then web (which needs a server-side IMAP/SMTP relay, since browsers can't open IMAP connections).

Compared with: Apple Mail, Thunderbird, Spark, Superhuman, Mimestream, Proton Mail, Fastmail web. ✓ = we plan it for that milestone; — = deliberately not doing.

## M0 — Foundations (epic #2)
Engine types, local IMAP/SMTP fixture, io-imap spike, encrypted store + FTS5, MIME + sanitising, sync engine, SMTP send, OpenPGP, GPUI Kit shell spike, HTML rendering spike, three-pane UI, built-in MCP.

## M1 — Daily driver (epic: M1)

Protocol scope (owner, 2026-12-10): IMAP, POP3 and SMTP, with initial OpenPGP. JMAP, CalDAV, Gmail/Graph APIs and the rest come later. Contacts sync over CardDAV came forward with the address book (#162, owner, 2026-12-15).

| Feature | Seen in | Plan |
|---|---|---|
| Design system per `docs/DESIGN.md` (theme, type, spacing, light/dark) | all | ✓ |
| Threaded conversations, unified inbox, multiple accounts | Apple Mail, Spark, Mimestream | ✓ |
| Compose: reply/reply-all/forward, quoting, autosaved drafts, attachments | all | ✓ |
| Undo archive/delete/move; undo send (5–30 s delay) | Gmail, Superhuman, Spark | ✓ |
| Desktop notifications, tray icon, unread badge | all | ✓ |
| Snooze and scheduled send (local, survives restarts) | Spark, Superhuman, Gmail | ✓ |
| Attachments: inline images, save/open, image preview | all | ✓ |
| Signatures and sending identities/aliases | all | ✓ |
| POP3 accounts (UIDL, leave on server) into the same store and inbox | Thunderbird, Apple Mail, Flectar | ✓ |
| Contact autocomplete from mail history | all | ✓ |
| Settings: accounts, appearance, density, PGP keys, MCP permissions | all | ✓ |
| MCP send with in-app approval; agent activity log view | — (our differentiator) | ✓ |
| Memory and speed benchmarks vs Thunderbird, published | — | ✓ |

## M2 — Polish and reach

| Feature | Seen in | Plan |
|---|---|---|
| OAuth2 (XOAUTH2, OAUTHBEARER) for Gmail and Outlook | all major | ✓ (#165); release builds need the owner's OAuth client IDs, and Google's verification for the mail scope |
| Rich-text compose (bold, lists, links, inline images) | all | ✓ |
| Rules/filters (local, simple conditions → actions) | Thunderbird, Apple Mail | ✓ (#163: per account, on new Inbox mail and on a folder when asked) |
| Junk / Not junk, and a local filter that learns from them (per account; can follow the server's `X-Spam-*` verdict) | Thunderbird, Apple Mail | ✓ (#164) |
| Templates / snippets | Superhuman, Spark | ✓ |
| Read later / pin / mute thread | Spark, Gmail | ✓ |
| Address book: contacts with notes, vCard import and export, CardDAV sync per account | Thunderbird, Apple Mail | ✓ (#162) |
| Split inbox (people vs newsletters vs notifications) | Superhuman, Spark, Hey | ✓ (#175: five local categories, no cloud) |
| Unsubscribe button (List-Unsubscribe, RFC 8058 one-click) | Gmail, Apple Mail | ✓ |
| Calendar invite (iCalendar) display + accept/decline | all | ✓ (#825) |
| Calendar: day, week, month, agenda, reminders, CalDAV sync (owner, 31 Dec 2026) | Thunderbird, Outlook, Spark | ✓ (#967 to #976; before the full launch) |
| Autocrypt headers and key gossip | Thunderbird, Delta Chat | ✓ |
| S/MIME: verify, decrypt, sign, encrypt; PKCS#12 import; correspondents' certificates (owner, 15 Dec 2026: Thunderbird parity) | Thunderbird, Apple Mail, Outlook | ✓ |
| Find recipients' keys (WKD, then keys.openpgp.org) and key acceptance | Thunderbird | ✓ (#160; Thunderbird parity, owner 2026-12-15) |
| Import from Thunderbird/Apple Mail accounts | Thunderbird | ✓ (#830, mail files: mbox, Maildir, .eml; before the full launch) |
| Spell check while writing | all | ✓ (#827; before the full launch) |
| Print a message or save it as a PDF | all | ✓ (#828; before the full launch) |
| Packaging: Flatpak, AppImage; macOS .app; Windows MSI; auto-update | all | ✓ |
| Localisation: German, French, Spanish, Portuguese (Brazil), Hindi, Danish | all | ✓ (#829, #831, #832, #966; right to left waits for #143) |

## M3 — Mobile and web
- Mobile: native apps, SwiftUI for iPhone and Jetpack Compose for Android, over the engine through UniFFI (#393, ADR-0005).
- Web: GPUI's WASM target plus a small self-hostable relay that speaks IMAP/SMTP for the browser. Encryption stays client-side.

## Deliberately not doing
Cloud-side processing of mail (Spark/Superhuman-style servers reading your inbox), tracking pixels / read receipts on outgoing mail, ads, AI features that send mail content to a third party without explicit per-use consent, Exchange/EWS, POP3.
