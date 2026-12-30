# Third-party notices

Code adapted from other projects is listed here with its licence and source.

| Our file | Source | Licence |
|---|---|---|
| `crates/imap/src/lib.rs` (`Connection::drive`) | [io-imap](https://github.com/pimalaya/io-imap) 0.12.0, `ImapClientStd::run` and `examples/tokio_coroutine.rs` | MIT OR Apache-2.0 |
| `crates/render/src/lib.rs` (`lay_out`, `paint_tile`, `MAIL_CSS`) | [Aviary](https://github.com/Catvert/aviary) at 3e42bd6, Copyright 2026 Arno Dupont: `src/ui/blitz_body/paint.rs` (`paint_tiles`, `paint_tile_band`) and `theme.rs` (`MAIL_UA_CSS`) | Apache-2.0 |
| `crates/render/src/document.rs` (`Document`, `open`) | Aviary at 3e42bd6: `src/ui/blitz_body/actor.rs` (the document kept on its own thread and driven over a channel) and `selection.rs`/`events.rs` (press and drag forwarded into Blitz's text selection) | Apache-2.0 |
| `crates/mime/src/unsubscribe.rs` | Spool at 4d74a01: `crates/core/src/unsubscribe.rs` (List-Unsubscribe parsing, RFC 8058 one-click before mailto before a web page) | MIT |
| `crates/app/src/reader.rs` (the width and tile probes, `render_image`) | Aviary at 3e42bd6: `src/ui/blitz_body/element.rs` (the `canvas` width probe, painting the tiles the viewport reaches) and `paint.rs` (`tile_image`) | Apache-2.0 |
| `crates/engine/src/sync.rs` (`update`) | [Overlook](https://github.com/last-refuge/overlook) at 638f2bf, Copyright (c) 2026 Last Refuge: `crates/overlook-provider/src/imap/mod.rs` (the unchanged-mailbox skip, QRESYNC `VANISHED` versus a UID diff, the UIDVALIDITY reset), rewritten on our `ImapSession` | MIT |
| `crates/engine/src/bodies.rs` (`plan`, `readable`, `without_mime_fields`) | Overlook at 638f2bf: `crates/overlook-provider/src/imap/structure.rs` (text parts of a message over 2 MiB fetched by section with their MIME headers and put back together for the MIME parser, the framing fields left out of the header, a boundary that can't be spoofed), rewritten on our `BodyPart` and keeping the multipart nesting | MIT |
| `crates/engine/src/autoconfig.rs` (`parse`, `elements`) | Overlook at 638f2bf: `crates/overlook-provider/src/autoconfig.rs` (the ISPDB URL, the tag scanner for its XML, `%EMAILLOCALPART%`, never suggesting a server without encryption), choosing TLS over STARTTLS and reading the domain's own autoconfig documents too | MIT |
| `crates/engine/src/sync.rs` (`watch_inbox`) | [Spool](https://github.com/wes/spool) at 4d74a01, Copyright (c) 2026 Wes Edling: `crates/net/src/idle.rs` (its own connection, re-IDLE every 25 minutes, doubling backoff, stop on a refused login) | MIT |
| `crates/store/src/outbox.rs`, `crates/engine/src/actions.rs` | Spool at 4d74a01: `crates/store/src/outbox.rs` and `crates/net/src/outbox.rs` (the local edit and the queued action in one transaction, server coordinates, replay in order) | MIT |
| `crates/app/src/desktop/linux.rs` (`Tray`, `show`) | Aviary at 3e42bd6: `src/tray.rs` (the ksni tray, its Open and Quit items) and `src/notify.rs` (the declared `default` action that makes a click open the message, a thread waiting per notification) | Apache-2.0 |
| `crates/app/src/memory.rs` (`limit_kept_memory`) | Aviary at 3e42bd6: `src/main.rs` (`tune_allocator`) | Apache-2.0 |
| `crates/app/src/recipients.rs` (`RecipientInput`) | Aviary at 3e42bd6: `src/ui/addresses.rs` (`RecipientInput`: chips before the input, an address finished at a comma, a semicolon, Enter or blur, a chip clicked back into the input, Backspace in the empty input editing the last chip, the suggestions moved through with Up and Down, taken with Enter and closed with Escape), on our contact store | Apache-2.0 |
| `crates/app/src/spelling/words.rs` (`words`, `is_checked`) | Aviary at 3e42bd6: `src/ui/spellcheck.rs` (`should_skip_token`: the addresses, links, abbreviations and words with digits left unchecked) | Apache-2.0 |
| `crates/app/src/mail.rs` (`content_type`), `crates/app/src/format.rs` (`format_size`) | Aviary at 3e42bd6: `src/ui/attachments.rs` (`inferred_mime`, `format_size`) | Apache-2.0 |
| `crates/mime/src/files.rs` (`sanitize_filename`, `is_executable`), `crates/app/src/attachments.rs` (`staged`) | Aviary at 3e42bd6: `src/ui/attachments.rs` (`sanitize_filename_for`, `EXECUTABLE_EXTENSIONS`, `EXECUTABLE_MIMES`, `is_executable_attachment`, `stage_temporary_attachment`), staged in a `tempfile` directory instead of a shared root | Apache-2.0 |
| `crates/engine/src/oauth.rs` (`Loopback`, `redirected_values`, `callback_values`, `bind`) | Overlook at 638f2bf: `crates/overlook-provider/src/oauth.rs` and `crates/overlook-app/src/loopback.rs` (the listener on an ephemeral port of 127.0.0.1, and of ::1 too for a `localhost` redirect; only a `GET` of the redirect with one `Host` naming the listener and the request's `state` taken; a declined consent; the page that says to close the tab), on our engine errors | MIT |
| `crates/imap/src/convert.rs` (`mailboxes`), `crates/engine/src/types.rs` (`MailboxRole::usual_names`) | Overlook at 638f2bf: `crates/overlook-provider/src/imap/folders.rs` (special-use attributes before the usual folder names, one folder to a role, the names), on whole-list rows and for top-level folders only | MIT |
| `crates/engine/src/category.rs` (`category_by_rules`), `crates/store/src/categories.rs` (`judge`) | Overlook at 638f2bf: `crates/overlook-core/src/focus.rs` (`classify_focus`: the message's own override, then the sender's rule, then people the user wrote to, then the automated senders); Spool at 4d74a01: `crates/app/src/clients.rs` (`is_automated`: senders told from people by their address), for five categories instead of two | MIT |
| `crates/mime/src/invitation.rs` (`Property::read`, `unescaped`, `Property::moment`) | Overlook at 638f2bf: `crates/overlook-core/src/ics.rs` (unfolding, the first `VEVENT`'s properties with their parameters, text escapes, dates by `VALUE`, `TZID` and `Z`), moved from chrono to jiff | MIT |
| `crates/smtp/src/lib.rs` (`Smtp::connect`, `submit`) | [lettre](https://github.com/lettre/lettre) 0.11.26, Copyright (c) 2014-2024 Alexis Mousset, (c) 2019-2025 Paolo Barbolini, (c) 2018 K.: `AsyncSmtpConnection::send` and `AsyncSmtpTransport::connection` (the SMTPUTF8 and 8BITMIME checks, MAIL, RCPT and DATA in turn), split so a hook runs before the end-of-data marker | MIT |
| `crates/homebase/src/crypto.rs`, `sign_in.rs`, `login.rs`, `drive.rs`, `mailbox.rs` | [Homebase Filesync](https://github.com/homebase-id/filesync) at 1095c18: `crates/hbsync-homebase/src/crypto.rs`, `youauth.rs` with `app.rs`, `client.rs` with `multipart.rs`, and `drive/sealed.rs` with `drive/mod.rs` and `drive/wire.rs` (the P-384 key exchange, the sealed and locked values with their test vectors, the browser sign-in, the envelope of requests, a file's key header, the query and the upload of files), on our loopback listener, errors and `ureq` | AGPL-3.0 (Homebase licence), with the grant in `docs/LICENSING.md` |

## Patched dependencies

Published crates we build from a changed copy. `third_party/README.md` lists the changes.

| Our copy | Source | Licence |
|---|---|---|
| `third_party/gpui-pre-apple` | [gpui-pre-apple](https://crates.io/crates/gpui-pre-apple) 0.3.16, a snapshot of [Zed](https://github.com/zed-industries/zed)'s `gpui_apple`, Copyright 2022 - 2025 Zed Industries, Inc. | Apache-2.0, `third_party/gpui-pre-apple/LICENSE-APACHE` |
| `third_party/gpui-pre-d3d11` | [gpui-pre-d3d11](https://crates.io/crates/gpui-pre-d3d11) 0.3.16, a snapshot of [Zed](https://github.com/zed-industries/zed)'s `gpui_d3d11`, Copyright 2022 - 2025 Zed Industries, Inc. | Apache-2.0, `third_party/gpui-pre-d3d11/LICENSE-APACHE` |
| `third_party/gpui-pre-linux` | [gpui-pre-linux](https://crates.io/crates/gpui-pre-linux) 0.3.16, a snapshot of [Zed](https://github.com/zed-industries/zed)'s `gpui_linux`, Copyright 2022 - 2025 Zed Industries, Inc. | Apache-2.0, `third_party/gpui-pre-linux/LICENSE-APACHE` |
| `third_party/gpui-pre-wgpu` | [gpui-pre-wgpu](https://crates.io/crates/gpui-pre-wgpu) 0.3.16, a snapshot of [Zed](https://github.com/zed-industries/zed)'s `gpui_wgpu`, Copyright 2022 - 2025 Zed Industries, Inc. | Apache-2.0, `third_party/gpui-pre-wgpu/LICENSE-APACHE` |

## Bundled assets

Fonts and other files shipped inside the app, with their licence text next to them.

| Our file | Source | Licence |
|---|---|---|
| `crates/app/assets/fonts/Inter-Regular.ttf`, `Inter-Medium.ttf`, `Inter-SemiBold.ttf` | [Inter](https://github.com/rsms/inter) 4.1, Copyright (c) 2016 The Inter Project Authors: the static TrueType faces from `Inter-4.1.zip` (`extras/ttf/`), unmodified | SIL Open Font License 1.1 (OFL-1.1), `crates/app/assets/fonts/OFL.txt` |
| `crates/app/assets/signin/google@1x.png`, `google@2x.png`, `google@4x.png` | Google's "G" logo, from the [sign-in assets](https://developers.google.com/static/identity/images/signin-assets.zip) of its [branding guidelines](https://developers.google.com/identity/branding-guidelines): the logo in `Android + Web/SVG/Light`, without the button around it, drawn at 20, 40 and 80 px | A trademark of Google LLC, used under those guidelines; not under this repository's licence |
| `crates/app/assets/signin/microsoft.svg` | Microsoft's symbol, [`ms-symbollockup_mssymbol_19.svg`](https://learn.microsoft.com/en-us/entra/identity-platform/media/howto-add-branding-in-apps/ms-symbollockup_mssymbol_19.svg) of its [branding guidelines](https://learn.microsoft.com/en-us/entra/identity-platform/howto-add-branding-in-apps), unmodified | A trademark of Microsoft Corporation, used under those guidelines; not under this repository's licence |
| `mobile/android/gradlew`, `gradlew.bat`, `gradle/wrapper/gradle-wrapper.jar` | [Gradle](https://github.com/gradle/gradle) 9.9.4's wrapper, which `gradle wrapper` writes, unmodified. It builds the Android app and isn't in it | Apache-2.0 |
