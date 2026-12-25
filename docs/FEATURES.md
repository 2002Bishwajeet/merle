# Feature map

Where each user-facing feature lives, so you can go straight to the code instead of searching. Update this file in the same PR whenever a feature is added, moved or renamed.

Format: **Feature** — what it does — key files and types — main tests — UI flow (`scripts/ui/`, run by `scripts/ui-check.sh`). Paths are relative to the repo root; `fixture/` flows run against the local mail server in `scripts/fixture/`.

## Accounts & setup

- **Account setup** — add an IMAP/SMTP or POP3/SMTP account, or edit one, login checked before saving — `crates/app/src/account_page.rs` `AccountPage` (the pages on the sheet), `crates/app/src/setup.rs` `AccountSetup` `AccountForm`, `crates/app/src/setup/sheet.rs`, `crates/app/src/mail.rs` `NewAccount` — `account_page/tests.rs`, `setup.rs` unit tests (`pop3_setup_*`), `crates/app/tests/fixture_setup.rs` — `accounts.txt`, `accounts-empty.txt`, `inbox.txt` (first screen), `fixture/alice.txt`
- **Account menu and trouble** — the account button, its dot and menu, and what stops an account's mail, since when, with the fix for it — `crates/app/src/account_menu.rs`, `crates/app/src/account_trouble.rs` `Trouble` `Fix` — `account_page/tests.rs` `the_account_button_*` `a_trouble_rows_fix_*` — `accounts.txt`
- **Account photos** — a picture dropped, chosen or found on Gravatar, moved and zoomed in a circle and kept small in the store, in place of the account's initial — `crates/app/src/photo_dialog.rs` `PhotoDialog`, `crates/app/src/photo.rs` `Picture` `Placement` `Photo`, `crates/app/src/gravatar.rs` `Gravatar`, `crates/app/src/mail.rs` `choose_photo`, `crates/store/src/accounts.rs` — unit tests in those three, `crates/store/tests/accounts.rs`, `crates/app/tests/ui.rs` `an_account_shows_the_photo_*` — `account-photos.txt`
- **Server autoconfig** — finds IMAP/SMTP servers from the address (domain config, provider database, MX) — `crates/engine/src/autoconfig.rs` `lookup` `Found` `Source`, `crates/service/src/autoconfig.rs` `HttpNet` — `autoconfig.rs` unit tests — `settings.txt`
- **Passwords in the keyring** — app passwords stored per login in the OS keyring — `crates/store/src/key.rs` `Passwords` `PasswordError`, used by `crates/app/src/profile.rs` `Profile` — `key.rs` unit tests
- **Multiple accounts, unified inbox** — several accounts side by side and an "All inboxes" view — `crates/app/src/inbox.rs` `Place::Unified`, `crates/app/src/mail.rs` `AccountState` — `crates/store/tests/listing.rs` `threads_of_several_mailboxes_*` — `fixture/unified.txt`
- **Sending identities** — each account's addresses, once each, with a name and a signature: added, edited, made the default and removed in Settings › Compose, and picked as From in compose, which swaps the signature shown under the text; a reply goes out as the identity it was addressed to — `crates/engine/src/identity.rs` `Identities` `Identity`, `crates/store/migrations/0046_identity_addresses.sql`, `crates/mime/src/build.rs` `signature`, `crates/app/src/settings/identities.rs`, `crates/app/src/compose.rs` `render_from` `render_signature` — `identity.rs` unit tests, `crates/mime/src/build.rs` `reply_is_sent_as_the_identity_*`, `crates/app/tests/ui.rs` `identities_are_*` `from_is_picked_*` — `identities.txt`

## Sync

- **Account sync** — mailbox list with roles, headers first, CONDSTORE/QRESYNC or UID+flags fallback, UIDVALIDITY resync — `crates/engine/src/sync.rs` `sync_account` `sync_mailbox` `LocalStore`, `crates/imap/src/lib.rs` `Session`, `crates/imap/src/convert.rs` — `crates/store/tests/sync.rs`, `crates/store/tests/fixture_sync.rs`, `crates/imap/tests/fixture_imap.rs`
- **POP3 accounts** — polled every 5 minutes and on "Check for new mail" into a local Inbox by UIDL; Sent, Drafts, Archive and Trash are local; new mail notifies, a mailbox another app holds is said and tried again, and mail too large to download is named once — `crates/engine/src/pop3.rs` `watch_pop3` `poll_pop3` `Pop3Store`, `crates/pop3/src/lib.rs` `Session`, `crates/store/src/pop3.rs`, `crates/service/src/worker.rs` `next_check` `Status::InUse`, `crates/service/src/outbox.rs` `SentHere` — `crates/store/tests/fixture_pop3.rs`, `crates/service/tests/fixture_pop3.rs`, `pop3_*` in the app's `inbox.rs`, `mail.rs` and `account_trouble.rs` — `accounts.txt`
- **Push (IDLE)** — watches the Inbox and keeps other folders fresh — `crates/engine/src/sync.rs` `watch_inbox` `SyncEvent`, `crates/imap/src/updates.rs` — `crates/imap/src/updates.rs` tests, `idle_*` in `crates/imap/src/lib.rs`
- **Reconnect and backoff** — paced retries for network, busy-server and refused-password failures — `crates/engine/src/pacing.rs` `Pacing` `Check` — `pacing.rs` unit tests
- **Sync workers** — one background worker per account for sync, bodies, attachments and sending — `crates/service/src/worker.rs` `Worker` `Report` `Status`, `crates/service/src/outbox.rs`, `crates/app/src/mail.rs` `Mail` `MailEvent` — `crates/service/src/tests`, `mail.rs` unit tests
- **Body download** — small messages whole, large ones text-first with attachments left on the server — `crates/engine/src/bodies.rs` `fetch_body` `fetch_bodies` `ByteBudget` — `bodies.rs` unit tests, `crates/store/tests/bodies.rs`

## Local store

- **Encrypted store** — one SQLCipher database per profile, key in the keyring, migrations — `crates/store/src/lib.rs` `Store`, `crates/store/src/key.rs` `KeyringKey` — `crates/store/tests/store.rs`, `crates/store/src/lib.rs` tests
- **Secrets without a keyring** — a server's store key, passwords and refresh tokens sealed under a root key that systemd decrypts with the TPM2; the backend is chosen at startup — `crates/store/src/key.rs` `Backend` `open_profile`, `crates/store/src/sealed.rs` `RootKey` `KeyFile` `Sealed` — `crates/store/src/sealed/tests.rs`
- **Threading** — groups messages by In-Reply-To/References, then by subject — `crates/store/src/thread.rs`, `crates/store/src/messages.rs` `thread` — `crates/store/tests/threading.rs`
- **Kept parts** — attachment parts cached with an LRU limit — `crates/store/src/parts.rs` — `parts.rs` unit tests

## Mailbox list & threads

- **Sidebar** — accounts, mailboxes by role, unread counts — `crates/app/src/inbox.rs` `Inbox`, `crates/app/src/components/mailbox_row.rs` `MailboxRow`, `crates/store/src/listing.rs` `mailboxes_with_unread` — `crates/app/tests/ui.rs` `the_sidebar_*` `clicking_a_mailbox_*` — `inbox.txt`
- **Thread list** — virtualised, paged from the store, newest first — `crates/app/src/thread_list.rs`, `crates/app/src/components/message_row.rs` `MessageRow`, `crates/store/src/listing.rs` `ThreadRow` `thread_rows` — `crates/store/tests/listing.rs` (incl. `perf_lists_*`), `ui.rs` `pressing_j_*` `pressing_k_*` — `inbox.txt`
- **Quiet states** — what an empty folder says, with its etching; a search without a match; the offline and refused-password strips; the first fetch — `crates/app/src/quiet.rs` `Quiet` `QuietPage` `NoMatch`, `crates/app/src/components/sync_strip.rs` `SyncStrip` `FetchLine` — `quiet.rs` tests, `ui.rs` `an_empty_*` `a_folder_never_fetched_*` — `quiet.txt`, `states.txt`
- **Message actions** — archive (e), delete (#; for good in Trash, and Empty Trash), flag (s), read/unread (u) — `crates/app/src/inbox.rs` `actions!`, `crates/engine/src/actions.rs` `Action` — `ui.rs` `pressing_e_*` `pressing_hash_*` `hash_in_trash_*` `empty_trash_*` `pressing_s_*` `pressing_u_*` — `fixture/alice.txt`
- **Junk mail** — Junk (!) and Not junk (Shift-J) in the list's context menu, the reader and the palette move mail to or from Junk with `$Junk`/`$NotJunk`; a Bayesian filter per account learns from them and moves new junk out of the Inbox, or follows the server's `X-Spam-*` headers where trusted; mail of POP3 accounts is not filtered — `crates/engine/src/junk.rs` `filter_junk` `junk_score` `server_verdict`, `crates/store/src/junk.rs`, `crates/app/src/inbox.rs` `mark_junk`, `crates/app/src/reader.rs` `render_junk_bar`, `crates/service/src/inbox.rs` `filter_inbox`, `crates/app/src/settings/inbox.rs` `junk` — `junk.rs` tests in engine, `crates/store/tests/junk.rs`, `crates/store/tests/fixture_junk.rs`, `junk_*` in `inbox.rs`, `reader.rs` and `settings.rs` — `junk.txt`
- **Categories** — Inbox mail is sorted on this computer into Primary, Updates, Promotions, Social and Forums, each a tab over the list: by the user's rule for the sender, else by its headers and schema.org markup, else by a model per account that learns from moves (V, the context menu). A move can be undone and offers "Always do this for mail from …". Categories can be renamed or turned off, and written to the server as `$RM-*` keywords if the user opts in — `crates/engine/src/category.rs` `category_by_rules` `category_by_model` `file_lacking`, `crates/engine/src/types.rs` `HeaderMarks`, `crates/engine/src/settings.rs` `Categories`, `crates/store/src/categories.rs`, `crates/store/src/listing.rs` `threads_filed`, `crates/app/src/inbox.rs` `render_categories` `file_under`, `crates/service/src/inbox.rs` `file_inbox`, `crates/app/src/settings/inbox.rs` `categories` — `rule_*` in `category.rs`, `crates/engine/tests/categories.rs` (labelled corpus), `crates/store/tests/categories.rs` (incl. `perf_filing_*`), `crates/store/tests/fixture_categories.rs`, `inbox.rs` and `settings.rs` tests — `categories.txt`
- **Bulk actions and folders** — multi-select (x, shift/ctrl-click, a click on the avatar, Ctrl/Cmd-A), the checked rows listed in the reader, buttons on the row under the pointer, move (v, drag), mark all read, create/rename/delete folders — `crates/app/src/bulk.rs`, `crates/app/src/inbox.rs` — `bulk.rs` unit tests, `ui.rs` `x_marks_*` `v_picks_*` `dragging_*` `a_folder_*` — `folders.txt`
- **Command palette** — Ctrl-K: every action with its key, and jump to any mailbox — `crates/app/src/palette.rs` — `ui.rs` `the_command_palette_*`
- **Dates and labels** — list dates and sender/subject fallbacks — `crates/app/src/dates.rs`, `crates/app/src/labels.rs` — unit tests in each

## Reader

- **HTML rendering** — Blitz lays out sanitised HTML as tiles with clickable links — `crates/render/src/lib.rs` `Session` `Page` `Tile` `Link`, `crates/app/src/reader.rs` `Reader` `BodyView` — `crates/render/src/lib.rs` tests, `ui.rs` `the_selected_newsletter_*` — `reader.txt`, `fixture/scripts.txt`
- **HTML sanitising** — strips scripts, forms, iframes; caps hostile nesting — `crates/mime/src/sanitize.rs` `sanitize_html` `html_to_text` — `sanitize.rs` unit tests, `crates/mime/tests/corpus.rs`
- **Remote content blocking** — remote images/CSS blocked by default, per-message load, per-sender allow; tracking pixels never load and never count — `crates/mime/src/unpainted.rs` `drop_tracking_pixels`, `crates/render/src/net.rs`, `crates/app/src/components/body_notice.rs` `BodyNotice`, `crates/store/src/contacts.rs` `loads_remote_content` — `crates/render/src/net.rs` tests, `components.rs` `the_blocked_content_bar_*` — `fixture/reader.txt`
- **Simplified text** — Markdown view of HTML (v), fallback when Blitz fails — `crates/render/src/markdown.rs` `to_markdown` — `markdown.rs` tests, `ui.rs` `pressing_v_*` — `reader.txt`
- **Plain-text bodies** — shown a slice of lines at a time — `crates/app/src/reader.rs` `Body` — `reader.rs` unit tests, `ui.rs` `a_plain_text_message_*`
- **Conversation view** — thread messages in the reader, p/n to step, quoted text folded — `crates/app/src/reader.rs` `ThreadEntry`, `crates/mime/src/quote.rs` — `quote.rs` tests, `ui.rs` `pressing_p_and_n_*` `opening_a_thread_*`
- **Reader keyboard** — Enter into the reader, arrows/Space scroll, Home/End jump, j/k and Space at the bottom read on, Enter opens the newest message of the thread, Tab through links, Escape back — `crates/app/src/reader.rs` — `ui.rs` `enter_moves_the_focus_*` `tab_and_shift_tab_*` `the_arrow_keys_*` `home_and_end_*` `a_reply_to_the_selected_thread_*`, `reader.rs` unit tests `home_returns_*` `space_reads_a_plain_text_body_*` `space_leaves_*` — `reader-keyboard.txt`
- **Find in message** — Ctrl-F find bar over the laid-out page — `crates/app/src/reader.rs` `FindBar`, `crates/render/src/document.rs` `Document` `Found` — `fixture/reader.txt`
- **Unsubscribe** — List-Unsubscribe with RFC 8058 one-click, confirmed by the user — `crates/mime/src/unsubscribe.rs` `Unsubscribe`, `crates/app/src/unsubscribe.rs`, `crates/render/src/net.rs` `unsubscribe_one_click` — `unsubscribe.rs` tests in mime and app — `fixture/reader.txt`
- **MIME parsing** — envelopes, alternatives, attachments, PGP detection, transfer decoding — `crates/mime/src/parse.rs` `parse` `ParsedMessage`, `crates/mime/src/decode.rs` — `parse.rs` `decode.rs` tests, `crates/mime/tests/corpus.rs`

## Compose & send

- **Compose pane** — new, reply, reply-all, forward; collapsed headers; pre-send checks (no subject, missing attachment) — `crates/app/src/compose.rs` `Compose`, `crates/engine/src/compose.rs` `LocalDraft` `mentions_attachment` — `compose.rs` tests in app and engine — `compose.txt`, `fixture/compose.txt`
- **Building messages** — threading headers, quoting, signatures, forward — `crates/mime/src/build.rs` `build_message` `Draft` `references` — `build.rs` unit tests
- **Drafts** — kept locally every few seconds, saved to the server's Drafts — `crates/engine/src/drafts.rs` `save_draft` `delete_draft`, `crates/store/src/drafts.rs` — `drafts.rs` tests in engine and store, `crates/smtp/tests/fixture_send.rs` `fixture_draft_*` — `compose.txt`
- **SMTP send** — submits, appends to Sent unless the server does — `crates/smtp/src/lib.rs` `Smtp` `SmtpServer` `server_saves_sent`, `crates/engine/src/send.rs` `Outbox` `Transport` `Delivery` — `crates/smtp/src/lib.rs` and `send.rs` tests, `crates/smtp/tests/fixture_send.rs` — `fixture/compose.txt`

## Contacts

- **Recipient autocomplete** — suggestions from mail history, sent-to ranked first — `crates/store/src/contacts.rs` `suggest` `record_sent`, `crates/app/src/recipients.rs` `RecipientInput` — `contacts.rs` unit tests — `compose.txt`

## Search

- **Local search** — FTS5 as you type, with operators (from:, to:, subject:, has:attachment, is:, before:/after:, OR, -) and any-word fallback — `crates/engine/src/search.rs` `Query` `Term`, `crates/store/src/search.rs` `search` `widen` — `search.rs` tests in engine, `crates/store/tests/search.rs`, `ui.rs` `searching_*` `a_search_*` — `search.txt`
- **Search on server** — Ctrl-Enter, IMAP SEARCH 25 messages at a time — `crates/engine/src/server_search.rs` `ServerSearch` — `server_search.rs` tests, `crates/store/tests/fixture_sync.rs` `server_search_*`, `ui.rs` `search_on_server_*` — `search.txt`

## Attachments

- **Attachment list, save, open** — chips with type and size, streamed to disk, risky files flagged — `crates/app/src/attachments.rs` `Attachments` `File` `sanitize_filename`, `crates/engine/src/bodies.rs` `fetch_part`, `crates/service/src/download.rs` `Download` — `attachments.rs` and `mail.rs` unit tests, `crates/service/src/tests/download.rs` — `attachments.txt`
- **Inline images and previews** — cid: images in the body, thumbnails decoded at preview size — `crates/app/src/thumbnail.rs` `thumbnail`, `crates/app/src/attachments.rs` `previews` — `thumbnail.rs` tests (incl. memory limits) — `attachments.txt`
- **Attaching files** — drop or pick files in compose, 20 MB warning — `crates/app/src/compose.rs`, `crates/engine/src/compose.rs` `AttachedFile`, `crates/mime/src/build.rs` `NewAttachment` — `compose.rs` `attachments_over_20_mb_*` — `compose.txt`

## Encryption (OpenPGP)

- **Key generation and import** — generate or import an armored secret key, list public keys — `crates/pgp/src/keys.rs` `generate_key` `import_secret_key` `public_keys`, `crates/app/src/settings/encryption.rs` — `crates/pgp/tests/roundtrip.rs`, `crates/pgp/tests/gnupg.rs` `imports_*` — `settings.txt`
- **Decrypt and verify on read** — PGP/MIME and inline; lock and signature status in the reader header — `crates/pgp/src/open.rs` `open` `SignatureStatus`, `crates/app/src/components/reader_header.rs` `ReaderHeader` `Trust` — `crates/pgp/tests/gnupg.rs`, `reader_header.rs` tests
- **Sign and encrypt (engine)** — protects outgoing mail, never encrypting to a contact's key that is expired, revoked or without a usable encryption subkey; no compose UI yet — `crates/pgp/src/protect.rs` `protect` `Protection`, `crates/pgp/src/keys.rs` `check_encrypts_for`, `crates/mime/src/build.rs` `build_signed` `build_encrypted` — `crates/pgp/tests/roundtrip.rs`, `crates/pgp/tests/contact_key.rs`
- **WKD lookup** — finds recipient keys over HTTPS — `crates/pgp/src/wkd.rs` `wkd_lookup` `HttpsWkd` — `wkd.rs` unit tests

## Encryption (S/MIME)

- **Verify and decrypt on read** — `multipart/signed` and opaque `application/pkcs7-mime` signed data (RSA, or ECDSA on P-256 and P-384, for signers and chains alike), enveloped data (AES-CBC, 3DES; RSA key transport, PKCS#1 v1.5 or OAEP with SHA-1 to SHA-512) with the user's certificate; chains checked, at the time the signature says it was made, against the roots the OS trusts for email (p11-kit's email bundle on Linux, else its TLS roots; Windows roots marked for email), expired, revoked (CRLs in the message) and self-signed shown as unverified, as are chains through an authority with name constraints, another critical extension it doesn't understand, or an extended key usage that isn't for email, and signers whose key usage forbids signing — `crates/smime/src/open.rs` `open`, `crates/smime/src/cert.rs` `validate` `system_roots`, `crates/app/src/smime.rs` `read` — `crates/smime/tests/smime.rs`, `crates/app/src/smime.rs` tests, `reader_header.rs` `an_untrusted_certificate_*`
- **Sign and encrypt** — compose's Sign and Encrypt use S/MIME when the sending identity has a certificate valid now that may sign and no OpenPGP key usable now, signing with it and encrypting the sender's copy to their certificate that may encrypt; Encrypt is offered only when every recipient has a certificate — `crates/smime/src/protect.rs` `protect`, `crates/mime/src/build.rs` `build_smime_signed` `build_smime_enveloped`, `crates/app/src/compose.rs` `encrypt_offered` — `crates/smime/tests/smime.rs`, `compose.rs` `smime_encrypt_*`
- **Certificates** — import a PKCS#12 file into the encrypted store, every key in it with its certificate (separate signing and encryption keys included), view and remove them; correspondents' certificates that may encrypt collected from their trusted signed mail, the signer's own or another the message carries for their address, preferring the one SMIMEEncryptionKeyPreference names (an older one never replaces a newer one, an expired one isn't encrypted to), listed and removable in Settings — `crates/smime/src/cert.rs` `Identity::from_pkcs12`, `crates/store/src/settings.rs` `save_smime_identity` `save_smime_certificate`, `crates/app/src/settings/encryption.rs` `smime_sections` — `crates/store/tests/settings.rs` `an_smime_*` `an_older_smime_*`, `crates/app/src/smime.rs` tests, `ui.rs` `settings_*_certificate*`

## Offline & outbox

- **Queued actions** — flag/move/delete taken offline are queued and replayed — `crates/engine/src/actions.rs` `replay` `Queued`, `crates/store/src/outbox.rs` — `crates/store/tests/sync.rs`, `actions.rs` tests
- **Offline send queue** — mail sent offline waits and goes out on reconnect; until then it is listed in Scheduled, to edit or delete — `crates/engine/src/send.rs` `Outbox`, `crates/service/src/outbox.rs` `Sender`, `crates/store/src/drafts.rs` `scheduled_drafts` `leave_waiting` — `send.rs` `sending_offline_*` `flush_*`, `crates/smtp/tests/fixture_send.rs` `fixture_mail_queued_offline_*`, `crates/service/src/tests/outbox.rs` `waiting_mail_*`, `crates/app/src/inbox.rs` `waiting_mail_*`

## Undo

- **Undo archive/delete/move/flag** — toast with Undo and Ctrl-Z — `crates/engine/src/actions.rs` `Undo` `Reverse`, `crates/store/src/outbox.rs` `undo`, `crates/app/src/components/undo_toast.rs` — `components.rs` `undo_*` `the_undo_toast_*`, `crates/store/tests/fixture_sync.rs` `archive_undone_*` `flag_undone_*` — `undo.txt`
- **Undo send** — held for a window (10 s default) and pulled back into compose — `crates/store/src/drafts.rs` `unsend` `undo_send_seconds`, `crates/app/src/mail.rs` `set_undo_send` — `crates/store/src/drafts.rs` tests, `crates/store/tests/settings.rs` — `undo.txt`, `fixture/undo-send.txt`

## Notifications & desktop

- **New-mail notifications** — per message or a summary, silent for automated mail, withdrawn once read — `crates/engine/src/notifications.rs` `Notifier` `Alert` `NewMail`, `crates/app/src/desktop.rs` — `notifications.rs` and `desktop.rs` tests, `ui.rs` `a_notification_click_*`, `inbox.rs` `a_click_on_a_*` — `notifications.txt`
- **Do not disturb** — no notifications while it is on, then one summary of the mail that came meanwhile; on `Shift D`, in the palette, the tray and Settings, and shown in the top bar — `crates/engine/src/notifications.rs` `set_quiet`, `crates/app/src/desktop.rs` `set_notifies`, `crates/app/src/inbox.rs` `ToggleDoNotDisturb` — `notifications.rs` `do_not_disturb_*`, `inbox.rs` `do_not_disturb_*` — `notifications.txt`
- **Tray icon and keep running** — unread count in the tray, on the Dock icon on macOS, app keeps running when the window closes — `crates/app/src/desktop.rs` `set_unread` `set_keep_running` `dock_badge`, `crates/app/src/desktop/linux.rs`, `crates/app/src/desktop/macos.rs` — `desktop.rs` `keep_running_*` `the_dock_badge_*`, `linux.rs` tests
- **macOS menu bar** — the app menu, File (New Message ⌘N, Close Window ⌘W) and Window (Minimize ⌘M, Zoom); ⌘N also works while typing, in Settings and with the window closed — `crates/app/src/menu.rs`, `crates/app/src/keys.rs` — `menu.rs` tests

## Settings & appearance

- **Settings screen** — accounts, appearance, notifications, keys, agents, about; changes apply at once — `crates/app/src/settings.rs` `SettingsScreen`, `crates/app/src/settings/accounts.rs`, `crates/engine/src/settings.rs` `Settings`, `crates/store/src/settings.rs` — `crates/store/tests/settings.rs`, `crates/engine/src/settings.rs` tests — `settings.txt`, `fixture/settings.txt`
- **Theme, density, accent** — light/dark, comfortable/compact rows, accent colour — `crates/app/src/theme/mod.rs`, `crates/engine/src/settings.rs` `Appearance` `Density` `Accent` — `crates/app/src/theme/mod.rs` tests (WCAG), `ui.rs` `compact_rows_*` — `settings.txt`
- **Updates** — checks its channel's manifest on GitHub (`latest.json` for Stable, `latest-beta.json` too for Beta, `latest-alpha.json` as well for Alpha; the build's own channel unless chosen in Settings → About), refusing a version of a less stable channel, trusting its version only once its own signature checks out, at start and daily (Settings → About can turn it off, or Check now) and when asked from the macOS app menu, which answers in a dialog, downloads the package in the background, verifies its minisign signature against the compiled-in key on download and again before installing, and installs on Restart to update; a .deb is told to use its package manager — `crates/app/src/update.rs` `start` `Install` `State` `released_on` `check_and_tell`, `crates/app/src/settings/about.rs` `updates`, `packaging/updater.pub`, `scripts/release/manifest.sh`, `scripts/release/alpha-channel.sh` — `update.rs` tests — `settings.txt`
- **Component gallery** — every shared component in every state — `crates/app/src/gallery.rs` `Gallery`, `crates/app/src/components/` — `crates/app/tests/components.rs` — `gallery.txt`

## Agents (MCP)

- **MCP server (library)** — tools `list_mailboxes`, `search`, `read_message`, `read_thread`, `create_draft` over stdio — `crates/mcp/src/server.rs` `MailServer`, `crates/mcp/src/lib.rs` `serve_stdio` — `crates/mcp/tests/server.rs`, `crates/mcp/tests/fixture_mcp.rs`
- **Untrusted-content fence** — email content wrapped in tags with a fresh id, lookalike closing tags removed — `crates/mcp/src/fence.rs` — `fence.rs` unit tests
- **Agent text reduction** — hidden text and invisible characters dropped from `read_message`/`read_thread` as surface reduction, never a security boundary; `parts_diverge` is informational — `crates/mime/src/agent.rs` `AgentText` — `crates/mime/src/sanitize.rs` `visible_text_*` tests
- **Agent permissions** — agents see nothing until enabled; per-mailbox and per-account decryption access — `crates/engine/src/settings.rs` `Agents` `MailboxAccess`, `crates/app/src/settings/agents.rs` — `crates/engine/src/settings.rs` `agents_*` `decryption_*` — `settings.txt`
- **Agent call log** — every call stored with its outcome (no in-app view yet) — `crates/store/src/agent_log.rs` `AgentCall` `log_agent_call` — `crates/mcp/tests/server.rs` `every_call_is_logged_*`

## Dev and test tools

- **Log and crash reports** — the app and `merle-mcp` log warnings (or what `RUST_LOG` sets) to `logs/merle.log` in the profile, three files of 5 MB at most, and keep the ten newest panics in its `crashes`, with version, system and backtrace but never the panic's message; nothing is sent. `merle --version` and `merle-mcp --version` — `crates/service/src/diagnostics.rs` `start`, `crates/app/src/diagnostics.rs` — `diagnostics.rs` tests, `crates/mcp/tests/binary.rs`, `crates/app/tests/version.rs`
- **Server without a window** — `merle-server serve` syncs every account of a profile and sends its mail under systemd, with the secrets sealed to the machine's TPM (ADR-0009, docs/SECURITY-SERVER.md) — `crates/server/src/serve.rs` `serve`, `crates/server/src/logger.rs`, `crates/service/src/diagnostics.rs` `log_to_stderr`, `packaging/linux/merle-server.service` — `crates/server/tests/serve.rs`, `crates/server/tests/fixture_serve.rs`
- **Server accounts and agent settings from the command line** — `merle-server account add|list|remove` and `agents on|off|hide|show` set up a server that has no Settings window, also while it runs; `merle-ctl` runs them as root with the unit's root key; what they change is in the append-only `client_log` — `crates/server/src/admin.rs`, `crates/server/src/serve.rs` `look_for_accounts`, `crates/store/src/client_log.rs`, `packaging/linux/merle-ctl` — `crates/server/tests/cli.rs`, `crates/server/tests/fixture_cli.rs`, `crates/store/tests/client_log.rs`
- **Server root key: export, restore, replace, or a passphrase** — `merle-server key export|import|rotate` keep the root key under a passphrase away from the machine, seal it to new hardware and replace it, safe to cut short at any step; with `unlock = device-unlock` in the profile's `merle.conf` the server has no key on its disk and asks for the passphrase at a terminal or through `systemd-ask-password` (ADR-0009, docs/SERVER.md) — `crates/server/src/keys.rs`, `crates/store/src/sealed.rs` `Sealed::rotate`, `crates/store/src/passphrase.rs`, `packaging/linux/merle-server.service.d/device-unlock.conf` — `crates/server/tests/keys.rs`, `crates/store/src/sealed/tests.rs`
- **Demo account** — seeds N generated messages plus the corpus newsletters — `crates/app/src/demo.rs` `seed` `deliver` — `demo.rs` tests
- **UI driver** — plays `scripts/ui/*.txt` flows headless and takes screenshots — `crates/app/src/driver.rs` `run` — `driver.rs` tests
- **Release channels** — starts an alpha of the newest green commit by itself, promotes an alpha to beta and a beta to stable, picks versions from the tags and writes the notes (docs/RELEASING.md) — `scripts/release/alpha.sh`, `promote.sh`, `versions.sh`, `notes.sh`, `set-version.sh` — `scripts/release/channels-test.sh`
- **Mail fixture** — local IMAP/SMTP server and seeded corpus for tests — `crates/fixture/src/lib.rs`, `scripts/fixture/` — `crates/imap/tests/fixture_imap.rs`, `crates/smtp/tests/fixture_send.rs`

## In progress

- Snooze and scheduled send (#23)
- OpenPGP compose UI: sign/encrypt toggles, auto-encrypt (#52)
- `merle-mcp` binary as the MCP entry point; approved send (#102)
