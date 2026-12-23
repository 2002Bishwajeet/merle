# #386 progress

## Done
All code criteria are met on this branch and CI was green at f46f674 (gate.json: every check exit 0).
Tests for each criterion are in `crates/mcp/tests/changes.rs`, `crates/mcp/tests/binary.rs`,
`crates/store/tests/agents.rs`, `crates/store/tests/settings.rs` and `crates/engine/src/settings.rs`.

## Next
Only the PR remains. The last criterion asks for the proposed ADR-0008 section in the PR body,
because `docs/adr` is protected. The publisher pastes the section below into the PR body
verbatim, under the heading `## Proposed ADR-0008 section (for the owner to apply)`, after
`## Assumptions`, and adds this owner-only box:

- [ ] Owner: apply or reject the proposed section "What agents may change without asking" in `docs/adr/0008-agent-threat-model.md`

This file is a run file: the publisher drops it before the PR opens, so nothing here merges.

## Open questions
The owner may reject the section. That is the issue's STOP condition.

## Last gate result
pass at f46f674 (fmt, clippy, test, ui, migrations, migrations-test, deny, boundaries,
pinned-actions, main-sync, diff-guard, platforms macos-15 and windows-2025).

## Proposed section

### What agents may change without asking
Proposed in #386. ADR-0006 kept move and delete tools out of the MVP; this section adds moves after it and still no delete. Sending still waits for the user's approval (ADR-0006). The changes below need no approval: the user switches each tool on per account beforehand, and every change is limited, logged and can be undone.

Agents may change, only on messages agents may see:
- the read state, `\Seen`: `mark_read`, `mark_unread`;
- the flag, `\Flagged`: `flag`, `unflag`;
- user keywords: `add_keyword`, `remove_keyword`;
- the mailbox, within one account: `move` to a mailbox agents see or to the account's Archive mailbox, and `trash` to the account's Trash.

Agents never, whatever the settings:
- delete: no tool expunges, sets `\Deleted` or empties Trash, and a message already in Trash stays there;
- set or clear any other system flag, a junk keyword (`$Junk`, `$NotJunk`, `Junk`, `NonJunk`, `NotJunk`, `$Phishing`) or the snooze keyword;
- move mail into Junk, into Trash other than with `trash`, into a mailbox hidden from agents, or to another account;
- change a message's content, Settings, the tool switches, the recipient allowlist or the audit log.

| Control | Kind | What it guarantees |
|---|---|---|
| Per-account tool switches | Boundary | Each change tool is off until the user switches it on for an account, in Settings or with `merle-mcp tools`. A tool is listed only while it is on for an account agents see. A call that names a message of an account where the tool is off is refused with `tool_off`, and nothing changes. No tool changes the switches. |
| Visible messages and mailboxes | Boundary | A change takes the ids of messages agents may see. Any other id is refused as `no_such_message`, the same answer as for an id that doesn't exist. A move's target must be a mailbox agents see under Settings. |
| Fixed set of changes | Boundary | Only `\Seen`, `\Flagged`, user keywords (IMAP atoms of at most 64 characters) and moves within the message's account. A refusal names its reason from a fixed set, so typed output spaces cover it. |
| No deletion | Boundary | No tool expunges, sets `\Deleted` or empties Trash. `trash` is a move. |
| Change limits | Boundary | At most 50 messages a call. Each agent may make 20 changes a minute and 500 a day, apart from the draft and send limits. Over a limit the call is refused with `retry_at`. All agents together still make at most 60 calls a minute. |
| Change log and undo | Boundary | Every change is kept with each message's mailbox, read and flagged state and keywords before and after. `undo_action` takes back the caller's own change, once: from the queue before the app has made it, or with the opposite change after. It moves messages back by Message-ID. When a moved message has none, or its mailbox was rebuilt on the server, it answers `cannot_undo` and changes nothing. The change limits don't apply to it. No tool lists the change log or removes an entry from it: `undo_action` reads only the caller's own change and marks it undone, keeping the entry. |

The changes go through the engine's action queue, the one the app's own actions use. The MCP server only writes them to the store, and the app's worker makes them on the IMAP server, so the no-network-egress boundary holds. A POP3 account's mailboxes are local, so only the local copy changes. The audit log boundary is unchanged: every change and every `undo_action` is a call in it.

Until ADR-0009's grants replace it, "each agent" and "the caller's own change" rest on the self-reported `clientInfo.name`. An agent that renames itself gets a fresh change allowance and can't undo changes made under its old name. The 60-call limit holds across names.

Residual risks, after the nine above:

10. **Hiding mail from the user.** Injected text can steer an agent to mark mail read, archive it or trash it, so the user misses it. Every change is logged and can be undone, and nothing is deleted. A server that empties Trash on a schedule (Gmail does after 30 days) still deletes whatever nobody took back in time.
11. **Keywords that other systems act on.** A server rule or another client may act on a user keyword, such as a Sieve rule that forwards tagged mail. Junk and snooze keywords are refused, and the user's own rules are out of our sight.
12. **Undo that can't find the message.** `undo_action` can't move back a message the server moved if the message has no Message-ID or its mailbox was rebuilt since. The log says where the message went, and the user moves it back by hand.

Owner decision: **Trash, 22 Dec 2026.** Agents may move mail to Trash with a `trash` tool, off by default like the others, logged and undoable. They never delete permanently.
