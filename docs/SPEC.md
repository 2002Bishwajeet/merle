# rust-mail — product spec

## 1. Product

A desktop email client written entirely in Rust. Two promises:

1. **Lowest memory of any real desktop mail client.** Targets, with a 10,000-message mailbox on a computer with a GPU: under 100 MB idle with the window open, under 50 MB in the background with the window closed, and almost no CPU in both. Memory is PSS (memory shared with other programs is divided between them), given together with private memory and measured by `scripts/rss.sh`. Thunderbird is the comparison.
2. **Better to use than Thunderbird.** Instant local search, fully keyboard-driven (command palette, single-key actions), works offline, and encryption that doesn't get in the way.

It is built for humans and agents: a built-in MCP server lets an agent search, read and draft mail through the same engine the UI uses, under permissions the user grants.

Not Homebase-specific: any standards-compliant IMAP/SMTP provider works. Homebase mail is the first provider tested.

## 2. Platforms

Desktop: Linux (X11 + Wayland) first, then macOS and Windows. Mobile is later and undecided (ADR-0005); the engine must stay UI-free so it can be reused. No web or WASM build.

## 3. MVP features

### 3.1 Accounts
- Add an IMAP/SMTP or POP3/SMTP account with host, port, TLS mode, username and app password. Password stored in the OS keyring, never in the database or config.
- Multiple accounts. OAuth2 (XOAUTH2) for Gmail/Outlook is post-MVP but the account model must allow it.

### 3.2 Sync
- Mailbox list with special-use roles (Inbox, Sent, Drafts, Trash, Archive, Junk).
- Headers synced into the local store first; bodies fetched on open and cached.
- Incremental sync with CONDSTORE/QRESYNC when the server offers them, falling back to UID + flags comparison. UIDVALIDITY change → resync that mailbox.
- IDLE on the Inbox for push. Reconnect with backoff.
- Offline: everything already synced is readable and searchable without a network. Actions taken offline (flag, move, delete, send) are queued and replayed.

### 3.2a POP3 (owner, 2026-12-10)
- POP3 accounts download into the same local store and show in the same inbox as IMAP mail. One folder (Inbox) on the server; Sent, Drafts, Archive and Trash are local.
- New mail is found by UIDL, so nothing downloads twice. Option: leave messages on the server (default on), optionally delete from the server after N days.
- TLS (995) and STARTTLS (STLS), USER/PASS and APOP where offered; password in the keyring as for IMAP. Poll on an interval and on demand.
- Flags, moves and deletes stay local; the server copy is deleted only by the leave-on-server rule.

### 3.3 Read
- Three-pane layout: sidebar (accounts, mailboxes, unread counts), virtualised message list (threads), reader.
- Plain text and HTML. HTML is sanitised; remote content (images, CSS, fonts) is blocked by default with a per-message "load remote content" action. Rendering per ADR-0004.
- Attachments listed with name, type and size; save to disk on demand.

### 3.4 Act
- Mark read/unread, flag, archive, move, delete (to Trash), with keyboard shortcuts.
- Compose, reply, reply-all, forward. Plain-text compose is MVP; rich text is post-MVP. Drafts saved to the server's Drafts mailbox.
- Send via SMTP; the sent copy is appended to Sent unless the server does it.
- Rules (#163), per account and in order: conditions on From, To or Cc, Subject, a header, size and attachments lead to move, copy, mark read, flag, tag, delete (to Trash) or stop. They run on this computer, once on each new Inbox message after sync, and on a folder on demand. What they do syncs to the server like any other action, and a run on demand can be undone. Server-side Sieve is later.

### 3.5 Search
- Local full-text search (FTS5) over from, to, subject and body text, results as you type (< 50 ms on 10,000 messages).

### 3.6 OpenPGP
- Import a secret key (armored), or generate one. Import public keys; look up recipients via WKD.
- Decrypt and verify PGP/MIME (RFC 3156) and inline PGP on read, with clear "encrypted" and "signed by X / signature invalid" indicators.
- Encrypt and/or sign outgoing mail. Auto-encrypt when every recipient's key is known (setting).
- Private keys stay on the device, inside the encrypted store.

### 3.7 MCP server (ADR-0006)
- `rust-mail-mcp` (its own binary; the app never links the MCP server) serves MCP over stdio; optional localhost HTTP.
- Tools: `list_mailboxes`, `search`, `read_message`, `read_thread`, `create_draft`; `send` only for the accounts where the user enables it, and then only after approval in the app.
- Email content returned to the agent is wrapped in untrusted-content tags.
- Decrypted content is exposed only for accounts/folders where the user allowed it.
- Every agent action is logged and visible in the app.

### 3.8 Local store
- One SQLite database per profile, encrypted with SQLCipher. The key lives in the OS keyring.
- FTS5 index inside the same database.

## 4. Non-goals (for now)

JMAP, Gmail/Graph APIs, Exchange/EWS, a calendar (views, CalDAV, reminders), contacts sync, web or WASM builds, mobile apps, rich-text compose, plugins. Answering meeting invitations (#825) comes after the Core milestone, before the full launch (owner, 28 Dec 2026). Inbox tabs with rules of the user's own are not mail rules (3.4): they sort what the Inbox shows and do nothing else to the mail (owner, 25 Dec 2026).

## 5. Quality bars

- With 10k messages: idle PSS < 100 MB, < 50 MB in the background; idle CPU < 0.2% of one core, < 0.1% in the background; cold start to usable inbox < 500 ms from cache.
- Scrolling a 10k list never drops below 60 fps on the G14.
- Every feature has automated tests; UI features have a driver script with screenshots.
- Accessible: keyboard reachable everything, AccessKit roles and labels.
