# ADR-0008: Agent threat model

Status: accepted (2026-12-15)

## Context
ADR-0006 gives agents a tool surface over the user's mail. Email is written by strangers, and an agent reads it as text it may act on. This ADR says what we defend against, which controls the client enforces, and which ones merely rank or badge. Every M2 issue links here.

Decisions come from the owner's goals doc (13 Dec 2026, section 2, principles P1 to P8) and the owner's answers on #1.

## Decision

### Boundaries and signals
A **boundary** is enforced by code the agent cannot influence: it holds whatever the mail says. A **signal** is a heuristic that ranks, badges or filters for convenience: it can be wrong, so nothing safety-critical depends on it.

| Control | Kind | What it guarantees |
|---|---|---|
| Send approval | Boundary | A send is a draft until the user approves it in the app (ADR-0006). |
| Recipient allowlist | Boundary | A separate, user-managed list that this ADR introduces. `create_draft` and `send` to addresses outside it are refused by the tool, not by the model. A known-sender badge never adds an address to it. |
| No network egress | Boundary | The MCP server opens no outbound connections on behalf of an agent. Remote content stays blocked (ADR-0004). |
| Sender identity | Boundary | By default identity rests on the Authentication-Results of the account's configured trusted authserv-id, which is a trust assumption about the mail server. With the opt-in local DNS lookups it rests on DKIM the client verified, or on a pinned PGP key. Never on headers the sender chose. |
| Typed output spaces | Boundary | A tool returns values from a fixed set (enum, bounded number, id). The shape is guaranteed. |
| Tier filtering before results are built | Boundary | A message the caller's tier policy excludes is dropped before any result is assembled, so it never appears in text, counts or snippets. |
| Audit log the agent cannot touch | Boundary | Every call is appended to a log in the app. No tool reads, edits or deletes it. |
| Classifiers | Signal | Rank or badge. A miss or a false hit changes the order, not what is allowed. |
| Fencing (`<untrusted-email-content id="…">`) | Signal | Marks where data starts and ends, with a random id per result. A model may still follow text inside it. |
| Hidden-text stripping | Signal | Reduces what the human cannot see but the agent can (#171). Surface reduction, not a boundary. |
| "Known sender" | Signal | A badge and a ranking input. See Tier semantics. |
| Spam scores | Signal | Ranking input. |

A signal may be used to decide what to show earlier. It must not be the sole barrier between an attacker and an action.

### Tier semantics
A tier describes who sent the mail. It never gives the mail authority. Top-tier mail is still untrusted data: its body is fenced, stripped and handled like any other, and instructions inside it carry no more weight than instructions from a stranger.

Tiers are computed by the client from sender identity (#173): server Authentication-Results from a configured trusted authserv-id by default, DKIM the client verified itself when local lookups are on, or a pinned PGP key. They never come from headers the sender chose or from server keywords. Attached messages and attachments are always excluded from tiering. Mail with List-Id and mail relayed by platforms that forward attacker-written text rank low.

### Limits of typed and classifier models
A restricted output space is guaranteed: a field typed as one of five enum values cannot hold anything else. A correct answer is not guaranteed: the model can pick the wrong value. We use typed outputs to bound the damage of a wrong answer, and never treat a classifier verdict as proof that mail is safe or unsafe.

### Residual risks
In order of how much we expect them to matter.

1. **The host agent's other tools and memory.** The agent may hold a shell, a browser, other mail accounts or long-lived memory. Injected text read through our tools can steer those, and nothing in this client limits them. We can limit what our own tools return and do. We document the risk and suggest running mail access in a session without such tools.
2. **Exfiltration through a body sent to a known sender.** Approval and the allowlist stop sends to strangers. A draft to an allowlisted address can still carry data the agent read, and the user may approve it. The approval view shows the full body and recipients.
3. **Platforms that relay attacker-written text.** Ticketing systems, forms and notification services deliver authenticated mail whose text an outsider wrote. DKIM passes, and the content is hostile. These rank lowest and are treated as untrusted data like everything else.
4. **Compromised trusted server.** A compromised or misconfigured trusted mail server can forge Authentication-Results and break the identity boundary under the default setting.
5. **Hacked trusted senders.** A compromised known account sends mail with valid authentication. The tier is accurate about who sent it and says nothing about whether they were in control.
6. **Visible-text injection.** Instructions a human can read in the message pass every hidden-text filter. Stripping does not help, and the boundaries above alone limit what follows.
7. **Image and PDF payloads.** Text inside images and PDFs can reach an agent that does OCR or has a vision model. Remote content stays blocked. We do not claim to detect these payloads.
8. **DKIM replay.** A valid signed message can be re-sent to a new recipient, because the signature does not cover the envelope. Oversigned headers and the checks in #173 narrow this, and a replayed message may still pass.
9. **Approval fatigue.** A user who sees many approval prompts will start approving without reading. We keep prompts rare and the content visible, and a determined attacker can still exploit habit.

### Owner decisions
- **Q3, no third-party models.** No mail content is sent to a hosted model by the client. A model sees mail through an agent the user runs, outside this client.
- **Q4, server A-R plus cache for DKIM.** DKIM is verified once at fetch using the account's trusted Authentication-Results and cached selectors. Local DNS lookups are opt-in per account (#173).
- **Q5, walker on agent-read mail.** The visible-text walker (G1) runs on mail an agent reads. It does not run on every synced message or on what the human sees.
- **Q8, no decrypted mail by default.** Decrypted PGP content reaches an agent for accounts and folders the user has allowed, and for none by default (ADR-0006).

## Consequences
- Issues that add agent tools state which boundary protects them and link here.
- A new heuristic is documented as a signal. Promoting it to a boundary needs a new ADR.
- Docs and UI copy describe protections by what they enforce. They do not claim the client resists prompt injection outright.
