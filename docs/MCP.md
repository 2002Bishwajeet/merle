# Using rust-mail from an agent (MCP)

`rust-mail-mcp` (or `app mcp`, the same server inside the app binary until packaging renames it) serves the built-in MCP server (ADR-0006, SPEC 3.7) over stdio. It opens the
same encrypted store as the app (`$RUST_MAIL_HOME`, else `rust-mail` in the platform's data
directory, file `mail.db`) with the key from the OS keyring, and exits when the client closes
stdin. Start the app and add an account first: the server refuses to create a store.

Agent access is off until you turn it on in the app's Settings. Until then every tool answers
that access is off. Settings also hide accounts and mailboxes from agents (Junk and Trash are
hidden by default); the server reads them on every call.

Tools: `list_mailboxes`, `search`, `read_message`, `read_thread`, `create_draft`. Everything that
came from an email is fenced in `<untrusted-email-content id="...">` tags. A message whose body
is not downloaded yet is fetched on demand, with attachments left out when it has text parts. One
is not downloaded when the text it must fetch is over 8 MiB: a signed or encrypted one, or one
of unreadable structure, over 8 MiB whole, and any other over 8 MiB of text parts. It, one gone
from the server and one whose mailbox was rebuilt come back with an empty body and a
`body_skipped` reason. So does every message without a body when the download itself fails
(server unreachable, sign-in refused, timeout), in `read_thread` too. A refused sign-in is remembered until the server
exits, so a stale password is tried once. `create_draft` signs in with the
account's password from the keyring and saves to the Drafts mailbox; nothing is ever sent.

Encrypted (OpenPGP) messages are shown as a placeholder. To let agents read an account's, turn
on agent access and that account's decryption switch in the app's Settings; the server
follows the change on the next call, with no restart. It also needs the account's OpenPGP secret keys in the store.

## Claude Code

```sh
claude mcp add rust-mail -- rust-mail-mcp
```

## Claude Desktop

In `claude_desktop_config.json`:

```json
{
  "mcpServers": {
    "rust-mail": { "command": "rust-mail-mcp" }
  }
}
```

Use the full path to the binary as `command` when `rust-mail-mcp` is not on `PATH`.
