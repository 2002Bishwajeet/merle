# Using Merle from an agent (MCP)

`merle-mcp` serves the built-in MCP server (ADR-0006, SPEC 3.7) over stdio. It opens the
same encrypted store as the app (`$RUST_MAIL_HOME`, else `rust-mail` in the platform's data
directory, file `mail.db`) with the key from the OS keyring, and exits when the client closes
stdin. Start the app and add an account first: the server refuses to create a store.

`merle-mcp` has no network endpoint. On a server, `merle-server serve` offers the same tools over
HTTP to agents on that machine ([On a server](#on-a-server-over-http)) and, once you set up a gateway, to
agents elsewhere ([From elsewhere](#from-elsewhere-through-a-gateway)). What it must do, and which
boundary protects each tool, is in [SECURITY-SERVER.md](SECURITY-SERVER.md).

Agent access is off until you turn it on in the app's Settings. Until then no tool is listed, and
each answers that access is off. Turning it on opens no account: what agents may do is set per
account (What agents may do, below). Settings also hide mailboxes from agents (Junk and Trash are
hidden by default). The server reads all of it on every call, so a change applies to the next one.

Tools: `list_mailboxes`, `search`, `read_message`, `read_thread`, `read_attachment`,
`create_draft`, `revise_draft`, `discard_draft`, `send_email`, and the change tools the user
switched on (Changing mail, below). A tool that no account allows is not listed. Everything that came
from an email is fenced in `<untrusted-email-content id="...">` tags, and one-line fields
(subjects, names, mailbox and attachment names) come back as one line, without control or
format characters. A message is shown only when every mailbox it is in is allowed. A message whose body
is not downloaded yet is fetched on demand, with attachments left out when it has text parts. One
is not downloaded when the text it must fetch is over 8 MiB: a signed or encrypted one, or one
of unreadable structure, over 8 MiB whole, and any other over 8 MiB of text parts. It, one gone
from the server and one whose mailbox was rebuilt come back with an empty body and a
`body_skipped` reason. So does every message without a body when the download itself fails
(server unreachable, sign-in refused, timeout), in `read_thread` too. A refused sign-in is remembered until the server
exits, so a stale password is tried once.

A body, in replies, search and snippets, is the text of the HTML part without what a person can't
see: what inline styles hide by `display:none`, `visibility:hidden`, `opacity:0` or `font-size:0`,
and text in the colour of its own background. That is an inline `color`, or a `<font color>`,
with a contrast below 1.1 to 1 against the nearest `bgcolor`, `background-color` or plain
`background` around it (white when there is none), links and captions included. Text over a
background image or gradient, and in a colour that can't be read, is kept, and so is a child with
a readable colour of its own. `<style>` blocks are not applied: what only they hide gets through,
and white text on a background that only they paint is left out. Like the fence, this is a signal
and not a boundary. What you see in the app does not change.

## What agents may do

Each account has one of four levels, which you choose in Settings, Agents. An account starts at
Nothing, also one added while agents are on. A lower level counts at once; a higher one says what it
adds and counts only once you press Allow. The first time an account leaves Nothing, the app also
names what agents will be able to see and asks you to confirm. Turning agents on asks nothing and
opens nothing. `merle-server agents show`, below, does not ask.

| Level | In Settings | What agents may do with the account |
|---|---|---|
| Nothing | Nothing | Nothing. No answer, count or error names the account. |
| Read | Read only, or Read once a change tool is on | List, search and read its mail, in the mailboxes shown to them. |
| Draft | Read and draft | Also create, revise and discard drafts, to addresses on the allowlist. |
| Send | Ask before sending | Also ask to send, which you approve each time: in the app, or on a server on Merle's own page. |

A call that needs a higher level than the account has is refused. Reading encrypted mail, the
mailboxes shown and the change tools are set apart. They are off (Junk and Trash hidden) at every
level until you change them, and count only at Read or above; the change tools don't need Draft.
Lowering an account below Draft switches its change tools off, and Nothing also takes back its
encrypted mail and the mailboxes you showed, such as Junk. Raising it again brings none of them
back. A mailbox you hid stays hidden at every level. An email that waits for your approval when
you lower the level still waits, and you can still send or reject it.

`merle-server agents show` prints the level of each account. `agents show <id>` takes an account from
Nothing to Read and leaves a higher level alone, `agents allow <id> <read|draft|send>` sets the level, and
`agents hide <id>` takes it to Nothing.

An upgrade from a version without levels gives each account the narrower of what both allow:

| Before | After |
|---|---|
| Agents off | Nothing, for every account |
| Account hidden | Nothing |
| Visible, nobody on the allowlist | Read |
| Visible, somebody on the allowlist, sending off | Draft |
| Visible, somebody on the allowlist, sending on | Send |

An account at Nothing after it also lost its change tools, its encrypted mail and the mailboxes shown
to agents; those you hid stay hidden. The allowlist, the switch for programs, the switch for agents
and the log are as they were. An older version that opens the store afterwards finds agents off, or
fails to read what they may do.

## The tools

`read_message` lists attachments with an `index`, name, type, size and whether each is
`downloaded`: one that isn't is on the mail server only, and its size is what the server says.
`read_attachment` takes the message `id` and the `attachments` to read, by index, and
returns each in the same fence as
bodies: text files (`text/*`, CSV, calendars, converted from their charset), PDF, DOCX and ODT
as extracted plain text, and
PNG, JPEG, GIF and WebP images as MCP image content, decoded, downscaled to at most 1600 px on
the long side and encoded again (PNG when the image has transparency, else JPEG). SVG is never
returned (by its type, its `.svg` or `.svgz` name, or text naming the SVG namespace, holding an
`svg` element under any prefix, or declaring entities), nor is text holding NUL, nor any other
type or an encrypted file (`.pgp`, `.gpg`, `.p7m`, S/MIME, a PDF with a password): each refused
attachment comes back with a typed `refused` reason (`unsupported_type`, `encrypted`,
`too_large`, `text_limit`, `image_limit`, `timed_out`, `unreadable`, `unavailable`,
`no_such_attachment`) instead. Hard limits: 25 MB per attachment fetched (and per file unpacked
from a DOCX or ODT, or in all unpacked from a PDF, counting a stream as often as its pages show
it and a font's ToUnicode CMap twice for each name a page gives it; a page names at most 256
fonts), 200 000 characters of text, 5 images and 60 seconds per call; an attachment over one is
refused. A call names at most 20 attachments (an index named twice counts once). An attachment
the store holds, in the message or as a copy kept when it was last downloaded, is read offline;
otherwise only that part is streamed from the server and kept. An OpenPGP message's attachments
are read only when the account's decryption switch below lets agents read its encrypted mail;
until then they are refused as `encrypted`. A message in a hidden mailbox is not found, as with
`read_message`.

`create_draft` keeps the draft in the store and queues it for the account's Drafts mailbox, so
it works offline; the app's outbox saves it on the server once it is online. A draft to be
encrypted is never queued or saved on the server: it stays on this computer, listed under Drafts,
and revising a draft to encrypt it deletes its earlier server copies. `create_draft` takes
Bcc, and a reply (`in_reply_to`) or forward (`forward`) gets "Re:" or "Fwd:" and the original
quoted below the body. It returns the `draft` and its `message_id`, which `revise_draft` and
`discard_draft` take: they change only drafts that agent wrote, until the user edits, sends or
discards them, so "make it shorter" replaces the copy in Drafts instead of adding one.

`send_email` takes the whole message (to, cc, bcc, subject, body, `in_reply_to` or `forward`)
and never a from, reply-to or sender: mail comes from the account's own address. Every
recipient must be a plain address, at most 20 in all, and Bcc goes only into the envelope. The
app shows the whole message in an approval card; the call waits for the user. Approve sends it
through the outbox with the usual undo window; Reject answers the agent that it was rejected.
One send waits at a time, and agents may ask for 10 an hour and 50 a day (a rejected one, or an
approved one that is undone or not sent, is given back). Agents may make 60 calls a minute, 10 of
them drafts or sends; calls still running count too. On a server `send_email` doesn't wait
([Sending from a server](#sending-from-a-server)).

Drafts and sends go only to addresses on the recipient allowlist (ADR-0008), "People agents may
write to" in Settings, Agents. It starts empty, so agents can write to no one until you add an
address there. Only you edit it, in the app or with `merle-ctl agents recipient add <address>` on
a server: no tool reads or changes it, and a contact or known sender is never added for you.
`create_draft`, `revise_draft` and `send_email` refuse a To, Cc or Bcc address that is not on it
(case is ignored) before anything is saved or queued for the server, and the error names the
address.

`create_draft`, `revise_draft` and `send_email` take `attachments`, each either
`{filename, content_type, data_base64}` or `{from_message, index}`: attachment `index` (from 0,
as `read_message` lists them) of a message the agent may read, read out of the stored message on
its own (never the whole message) or downloaded from the server if the store doesn't hold it, so
a PDF is forwarded without the agent holding its bytes. A forward's own
attachments are not carried over unless listed. `revise_draft` replaces the draft's attachments
with the ones given; `[]` removes them. Each file is decoded, checked and kept in the encrypted
store one at a time, and the draft or send refers to it there; a draft's files go with it. A
draft's message for the Drafts mailbox is written into the outbox reading one file at a time, so
the server never holds its attachments together (a POP3 account's local Drafts copy is built
whole, as it is parsed to be stored). The
call is refused, with nothing saved, past 10 attachments or 20 MB in all, for data that is not
base64, a content type that is not a plain `type/subtype` or that the file's first bytes
contradict (a PNG that is a PDF), an attachment index a message lacks, or an encrypted message.
Names lose folders and control characters. Programs and scripts (.exe, .bat, .js, .scr, .app,
.sh and the like, by name, declared type or bytes) are refused unless you turn on "Agents may
attach programs and scripts" in Settings, Agents. The approval card lists every attachment with
its name, type, size and a thumbnail of each image, read from the files the message is sent
from. The log records each attachment's name and type and the length of its base64, never the
data.

`create_draft`, `revise_draft` and `send_email` take `format`: `text` (the default) sends `body` as
plain text, and `markdown` sends it as HTML with a plain-text part made from that HTML, so neither
part says what the other doesn't. A body whose HTML, given or made from Markdown, is over
128 KiB, or that shows an image by a `cid:` the message doesn't hold, is refused. Instead of
`body` they take `html`, a small subset: headings, paragraphs, lists, tables, links, bold, italic,
code, blockquotes and images by `cid:`, with `style` kept only for alignment and emphasis: no
colours, sizes or offsets, so no style can hide text from the approval card. A `style`, a list's
`start` and a cell's `colspan` and `rowspan` keep only known keywords and small numbers, never text
the card would not show. Both are sanitised with an allowlist (ammonia): scripts, forms, frames,
event handlers, remote images (so tracking pixels), other styles and links that are not web or mail
addresses are removed, and a link whose text isn't its address is followed by the address. The HTML
goes out as multipart/alternative with a plain-text part made from it, and a reply quotes the
original below in both, cleaned and with its inline images as the app's own replies quote it.
`revise_draft` reads a new `body` as its `format` says (`text` when left out). An attachment with a
`content_id` (a PNG, JPEG, GIF or WebP) is shown inline where the HTML or Markdown names it as
`cid:<content_id>`; it goes through the attachment checks above and counts toward the 10 files and
20 MB, and one the body doesn't show is refused. An image left without a source, such as a remote
one, is its `alt` text. The approval card shows the HTML as it is sent, laid out by the reader's
renderer, with the plain-text part on a second tab. An image's `alt` text is listed at the top of
the card. Approve waits until that HTML is laid out and shown to its end. Long lines of code wrap
there. HTML still wider than the card, such as a table of many columns or a large image, is cut off
at its side, and HTML too long to lay out is cut off at its end: the card says so, and is approved
from the plain-text tab, once the HTML is shown to where it is cut off. The log records `html` as
its length, as it does `body`.

A draft written as Markdown or HTML opens in the compose pane as its plain-text part, and goes
out with the agent's HTML and inline images as long as that text is unchanged. Changing it drops
them, and the pane says so.

`create_draft`, `revise_draft` and `send_email` take `sign` and `encrypt` booleans. Merle signs
with the user's key for the account's address and encrypts to that key and to the keys the user
kept for every To and Cc recipient (a key found online counts once the user accepted it). The
agent supplies no key and no tool imports one: the arguments are closed, so a key argument is
refused. A request is refused, before anything is saved, when the user has no key for the
account, or, for `encrypt`, when a recipient has no usable key (the error names those
recipients) or the message has Bcc recipients, who could not read it. The approval card shows
whether the message is signed and encrypted, and the fingerprints used. Only the message that
goes out is encrypted, so a draft to be encrypted is not saved in Drafts on the server.

`read_message` and `read_thread` report, for each message, `encryption` (`none`, `decrypted`,
`not_decrypted`) and `signature` (`none`, `verified`, `unknown_key`, `bad`, `unchecked` for an
encrypted message that was not decrypted, or a signature that no longer counts: its key was revoked or
had expired, or it uses MD5, SHA-1 or RIPEMD-160). A signature is `verified` only by one of the user's
own keys or a sender key the user accepted. No key material is returned.

Every call is logged with the client's name from `initialize`, and the account, draft,
Message-ID and send it wrote; Settings, Agents shows the log, with each draft and send linked.
Nothing in Merle changes an entry, or deletes one before it is a year old. When the log can't be
written, a read returns no mail, and a write says that its entry is missing.

Encrypted (OpenPGP) messages are shown as a placeholder. To let agents read an account's, let them
read the account and turn on its decryption switch in the app's Settings, or on a server with
`merle-ctl agents decrypt <id> on`; the server follows the change on the next call, with no restart. It also
needs the account's OpenPGP secret keys in the store. On a server, [`merle-ctl pgp import`](SERVER.md#encrypted-mail)
puts them there.

S/MIME encrypted messages are always a placeholder, with `encryption` `not_decrypted`,
whatever that switch says. Replying to or forwarding one takes none of its text or files.

## Changing mail

`mark_read`, `mark_unread`, `flag`, `unflag`, `add_keyword`, `remove_keyword`, `move` and `trash`
change messages by the ids `search` returned, at most 50 a call. Each is off until the user
switches it on for an account in the app's Settings, Agents. `merle-mcp` has no such switch and
takes no arguments: an agent with a shell can run it, and must not grant itself a tool. A tool is
listed only while it is on for an account agents see, and a call that names a message of an account
where it is off is refused, changing nothing.

They go through the same queue as the app's own actions: the store shows the change at once, and
the app makes it on the IMAP server once it is online. A POP3 account's mailboxes are local, so
only the local copy changes. `move` takes a mailbox of each message's own account by name, as
`list_mailboxes` shows it, or `archive` for the account's Archive mailbox; it moves only to
mailboxes agents see, and never into Junk, Trash or Sent, whose mail counts as the user's own. `trash` moves messages to the account's
Trash, even where agents don't see it, and a message already there stays. Agents never delete: no tool expunges or sets
`\Deleted`. Only `\Seen`, `\Flagged` and user keywords change; a keyword is an IMAP atom of at most
64 characters, and system flags, junk keywords (`$Junk`, `$NotJunk`, `Junk`, `NonJunk`,
`NotJunk`, `$Phishing`), `$Snoozed` and the categories' keywords (`$RM-Promotions` and the like) are
refused.

Each agent (by the client's name) may make 20 changes a minute and 500 a day, apart from the
draft and send limits. Every change is kept in the action log with each message's mailbox, read
and flagged state and keywords before and after, and returns its `change` id. `undo_action`
takes that id and takes the change back: before the app has made it, by dropping it from the
queue; after, by queuing the opposite flag change or moving the messages back, found by their
Message-ID. When a moved message has none, or its mailbox was rebuilt on the server, it says the
change can't be undone and changes nothing. An agent undoes only its own changes, each once, and
`undo_action` is not limited. It follows the same switches as the change: once the user switched the
tool off for the account, or took the account to Nothing or hid a mailbox the messages came from or were moved to,
it is refused (`tool_off`) and changes nothing.

A refused change answers with JSON: `refused` is one of `tool_off`, `agents_off`,
`too_many_messages`, `no_such_message`, `not_synced`, `no_visible_mailbox`, `junk`, `sent`, `use_trash`,
`system_flag`, `bad_keyword`, `reserved_keyword`, `rate_limited`, `no_such_change`,
`already_undone` or `cannot_undo`, and `message` says why. Over a limit it also has `retry_at`
and `retry_after_seconds`.

## Connect an agent

Any agent that can start a local MCP server over stdio can use `merle-mcp`. Most take a
configuration like this one:

```json
{
  "mcpServers": {
    "merle": { "command": "merle-mcp" }
  }
}
```

Use the full path to the binary as `command` when `merle-mcp` is not on `PATH`. On macOS that is
`/Applications/Merle.app/Contents/MacOS/merle-mcp`, inside the app.

Some agents have a command for it. In Claude Code:

```sh
# macOS
claude mcp add merle -- /Applications/Merle.app/Contents/MacOS/merle-mcp

# Linux, installed from the .deb
claude mcp add merle -- merle-mcp
```

Claude Desktop reads the configuration above from `claude_desktop_config.json`.

## On a server, over HTTP

`merle-server serve` can answer agents that run on the same machine, at `http://127.0.0.1:<port>/mcp`
(MCP's Streamable HTTP). It is off until you name a port and make a token.

**Never forward this endpoint through a gateway**, a tunnel, a proxy or a published container port. It
is for programs on the server's own machine, it has no TLS, and its tokens never expire. It listens on
127.0.0.1 only, and no setting changes that. It refuses a request that a gateway marked as forwarded,
but not every gateway marks them. A gateway gets a port of its own, with a sign-in
([below](#from-elsewhere-through-a-gateway)).

1. Put a port of your choice in `merle.conf` in the profile, `/var/lib/merle/merle.conf` for the packaged
   server, and restart the server:

   ```
   mcp-port = 8025
   ```

2. Turn agent access on, open each account that agents may read, and make a token for each agent. For drafts, use
   `agents allow <id> draft` in place of `agents show <id>`, and let agents write to somebody with
   `agents recipient add <address>`. As root:

   ```sh
   merle-ctl agents on
   merle-ctl account list
   merle-ctl agents show <id>
   merle-ctl token create notes
   ```

   Every account starts closed to agents, also one added later. Until `agents show <id>` opens one, with its id
   from the list, an agent with a valid token is offered no tools.

   The last command prints `token`, the token's id and the token itself, this once. Merle keeps only its HMAC. The server
   opens the port within 10 seconds of the first token, and closes it after the last one is revoked.

3. Give the agent the address and the token, as the header `Authorization: Bearer <token>`. Most agents
   take a configuration like this one:

   ```json
   {
     "mcpServers": {
       "merle": {
         "type": "http",
         "url": "http://127.0.0.1:8025/mcp",
         "headers": { "Authorization": "Bearer <token>" }
       }
     }
   }
   ```

   Some have a command for it. In Claude Code:

   ```sh
   claude mcp add --transport http merle http://127.0.0.1:8025/mcp --header "Authorization: Bearer <token>"
   ```

   Whoever has the token has what it opens, so keep it where only the agent's user can read it.

**What a token opens.** `--scopes` names it, with commas between:

| Scope | Tools |
|---|---|
| `read` (the default) | `list_mailboxes`, `search`, `read_message`, `read_thread`, `read_attachment` |
| `draft` | `create_draft`, `revise_draft`, `discard_draft` |
| `send` | `send_email`, `send_status`. Only with a page to approve on ([below](#sending-from-a-server)) |
| `mark_read`, `mark_unread`, `flag`, `unflag`, `add_keyword`, `remove_keyword`, `move`, `trash`, `undo_action` | The tool of that name |

An agent neither sees nor can call a tool outside its token's scopes. A scope adds to the agent settings and
never replaces them: for drafts the account also has to be at Draft, for sends at Send, and a tool that changes
mail has to be switched on for it. No token sends mail by itself: `send` lets an agent ask, and you approve each
one.

**The tools that change mail are of no use on a server yet.** `merle-ctl` has no command to switch one on. Until it
has, no agent is offered them, whatever its scopes.

**Which agent is which.** Over HTTP the token says who an agent is, not the name the agent gives. Its drafts,
the changes it can undo and the limits above go by the token, and the log names both. A new token
inherits nothing from an old one, even with the same label. All tokens together may do twice what one may.

`merle-ctl token list` prints each token's id, label, scopes, when it was made and when it was last used.
`merle-ctl token revoke <id>` ends one, and `merle-ctl token revoke all` every one: its next request is
refused, and what it has open is closed within a second or two. Replacing the root key ends all tokens.

**Limits of the endpoint.** A request has at most 32 MiB, two larger than 1 MiB at a time, and a minute to
arrive. 64 connections with a token may be open. The protocol revision 2026-07-28 has no sessions; an agent that speaks an
older one gets a session, which its token alone can use and which ends when the agent ends it or after
5 minutes without a request. At most 32 sessions exist, and one more gets 503. A session keeps no answer it
has sent. After 10 wrong tokens in a minute the next gets 429, and 20 in ten minutes lock wrong tokens out for
an hour. A valid token keeps working through that. A page in a browser can't use the endpoint: a request with
an `Origin`, or for another host, is refused.

A message encrypted to an RSA key is not decrypted over HTTP, whatever the settings say: the server still uses a
library for S/MIME whose RSA takes a time that could tell a caller about the key. OpenPGP keys on Curve25519,
with or without the quantum-safe subkey that Merle's have, and on P-256, P-384 and P-521 are decrypted. Keys of any other kind are not.

## From elsewhere, through a gateway

`merle-server serve` can also answer agents that don't run on the server: those on your other computers, and
remote connectors, which run in someone else's cloud. They reach it at an address like
`https://mail.example.com/mcp`, through a gateway of yours that has the certificate. You give no agent a token
by hand. It sends you to a page of Merle's, where you sign in with a passkey and choose what the agent gets.

**First read [when to open the server](SERVER.md)**, and start with a gateway that only your own private
network reaches. An agent on your devices needs no more than that. Only a remote connector needs an address on
the internet.

1. Name the address, a second port and the gateway in `merle.conf` in the profile,
   `/var/lib/merle/merle.conf` for the packaged server, and restart the server:

   ```
   public-host = mail.example.com
   public-port = 8026
   gateway = 127.0.0.1
   ```

   `public-host` is the name agents use, with its port unless that is 443. A passkey works for this name alone.
   `gateway` is the address the gateway connects from. The three go together. Merle listens on 127.0.0.1 only,
   so the gateway runs on the same machine.

2. Point the gateway at that port, never at `mcp-port`. With Caddy:

   ```
   mail.example.com {
     header Strict-Transport-Security "max-age=31536000"
     reverse_proxy 127.0.0.1:8026
   }
   ```

   Any gateway will do that serves HTTPS, hands on every header as it came, `Host` and `Authorization` too, adds
   the caller's address to `X-Forwarded-For`, and neither caches nor holds back answers. It must not ask for a
   sign-in of its own: an agent could not complete it, and Merle takes nobody's word but its own for who calls.

3. Turn agent access on, open each account that agents may read, and add your passkey. As root:

   ```sh
   merle-ctl agents on
   merle-ctl agents show <id>
   merle-ctl passkey add
   ```

   The last command prints a link. Open it within 10 minutes in the browser you want to sign in with. It adds one
   passkey and then stops working. Whoever opens it first can give agents your mail, so don't send it to anyone.
   The server opens the port within 10 seconds of the link, and keeps it open while there is a passkey or a grant.

4. Give the agent the address `https://mail.example.com/mcp`, where it asks for a remote or custom connector.
   Leave a client id and a secret empty. On the claude.ai website that is Settings, Connectors, Add custom
   connector. Claude Code has a command, and then signs in from `/mcp`:

   ```sh
   claude mcp add --transport http merle https://mail.example.com/mcp
   ```

5. Your browser opens Merle's page. Sign in with the passkey. The page names the agent, the site that vouches for
   that name and the site the access goes to. Choose the accounts and what it may do, and allow it.

The agent has to speak OAuth 2.1 with PKCE and describe itself with a client ID metadata document, as the MCP
revision of 28 July 2026 asks. Merle registers no clients, so an agent that can only register itself can't connect.

**What a grant opens.** Each time you allow an agent it gets a grant of its own, with the name you gave it, for
the accounts you ticked and no others. It has what you ticked of `read`, `draft` and `send`, as in the table above.
`send` is never ticked for you, and only lets the agent ask. A grant never opens the tools that change mail,
whatever the settings say. A call that needs a scope the grant hasn't got is refused with 403, so the agent can ask
you again.

**See and end grants.**

```sh
merle-ctl grant list
merle-ctl grant revoke <id>
merle-ctl passkey list
merle-ctl passkey remove <id>
```

`grant list` prints each grant's id, name, scopes, accounts, the address of the agent's document, when you gave it,
when it was last used and when it ends. A grant ends after 30 days without use and after 90 days at the latest.
`grant revoke <id>` ends one, and `grant revoke all` every one: the next request is refused, and what it has open
is closed within a second or two. Removing a passkey ends no grant. Replacing the root key ends them all.

**Limits.** Everything under Limits of the endpoint above holds here too, by the caller's address that the gateway
names. The sign-in and token pages take 10 requests a minute from one address. An access token lasts an hour, and the
agent renews it by itself. If a refresh token or a code is used a second time, Merle takes it for stolen and ends the
grant: connect the agent again.

## Sending from a server

An agent on a server can ask to send an email. It goes out only after you read it on Merle's own page and approve
it there with your passkey. A yes in the agent's chat, a form in its app, its token and a link in a mail approve
nothing.

1. Set up [the gateway and your passkey](#from-elsewhere-through-a-gateway), also when your agents run on the server
   itself. The page is at `https://<public-host>/approve`, and without `public-host` no agent is offered `send_email`.

2. Let agents ask to send from an account, and to whom. As root:

   ```sh
   merle-ctl agents allow <id> send
   merle-ctl agents recipient add grace@example.com
   ```

3. Give the agent the scope `send`: tick "Ask to send email" on the page where you connect it, or name it for a token
   with `merle-ctl token create notes --scopes read,draft,send`.

**What the agent gets.** `send_email` queues the email and returns its `send` id at once. `send_status` takes that id
and says what became of it: `waiting`, `approved`, `sent`, `rejected`, `expired`, `not_sent` (you approved it, but it
could not be sent and is in your drafts) or `maybe_sent` (the mail server didn't confirm it). An agent sees only its
own sends. If its app can open links for you (MCP's URL elicitation), it is offered the page's address, which comes
from `merle.conf` and never from a request.

**What you see.** Open the page and sign in with your passkey. It shows one email at a time, the oldest first: the
account it leaves from, every recipient with Bcc, the subject, the `alt` text of each picture, the email as it goes
out and its plain text, the attachments and every picture in it, however small it is drawn, which agent asked, from
which address, and when. A domain that isn't plain ASCII is shown as punycode (`bob @ xn--...`), so that a look-alike
can't pass for one you know. An email it quotes is shown in a frame of its own, below what the agent wrote, since its
sender chose how it looks and could otherwise cover the agent's words. The email is shown without pictures from the web, without those that aren't PNG, JPEG,
GIF or WebP, and without the same picture over and over; every picture it carries is still in the list of files.
Reject it, or approve it with your passkey once more. That signature is for this one email as you read it: if
anything in it changes, it isn't sent. Signing in lasts 10 minutes. An approved email leaves within 10 seconds or so,
and has no undo.

**An email you don't answer within 24 hours counts as rejected**, and the agent is told so. Ten emails of one agent can
wait at a time. It may ask for 10 an hour and 50 a day. All agents together may do twice that.

The log of agents' calls has each email that was asked for. Approvals, rejections, expiries and sends are in the log of
your own actions and in the journal, with ids only. The log also has each time the page showed an email or gave out a
file of it, and each sign-out.
