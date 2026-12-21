# Design direction

rust-mail should feel calm, fast and quiet: a reading tool, not a dashboard. It should look familiar to anyone who has used Gmail, with the restraint of Apple Mail and Mimestream and the keyboard speed of Superhuman, on GPUI Kit's shadcn-like base.

**Direction B, "Familiar" (owner, 21 Dec 2026).** The design session chose a Gmail-like layout on shadcn neutrals, in the taste skill's *framed sheet* style. The tinted frame holds the top bar and sidebar. The work sits on one white sheet. This replaces the "function first" rule of 10 Dec 2026: UI work now builds to this file.

**Style: shadcn (owner, 10 Dec 2026).** Neutral, quiet, content-first, using GPUI Kit's own shadcn-style components and tokens. Not Material UI and not Material 3 Expressive: no Material shapes, elevation, ripples or tonal colour roles on desktop.

This file sets the product-level choices. Everything else follows GPUI Kit's Design Guides (`.claude/skills/gpui-kit-design-guides/`), which every UI change must read. Where they differ, this file wins. The taste skill (`~/.claude/skills/design-taste-frontend`, `references/app-screens.md`) is the bar against a template look.

## Principles

1. **Content first.** Mail text is the loudest thing on screen. Chrome (toolbars, borders, badges) is low contrast and sparse. No gradients, glows, glass or emoji. Shadows only on what floats (menus, popovers, dialogs, toasts).
2. **One accent, used sparingly.** The accent appears in four places only: the unread dot, the selected row, the focus ring and the active tab underline. The primary button is near-black (white on dark), not the accent. Never violet or indigo. Red only for errors, failed signatures and confirmed destruction.
3. **Unread is read at a glance.** Unread rows set the sender and subject at 600 in `ink`, and read rows at 400 in `muted`. The dot is a third cue, not the only one.
4. **Keyboard everything.** Every action has a key and shows it in its tooltip and in the command palette (Ctrl/Cmd-K). The mouse is optional.
5. **Instant.** Every interaction responds within one frame from local state, and the network catches up in the background. No spinners for local actions. Sync shows real counts, never a bare "Syncing…".
6. **Trust is visible when it means something.** Encrypted or signed mail shows a trust line in the reader header ("Encrypted · Signed by Alice"). A failed or unverified signature shows in `negative` or `warning` with its action. Plain mail shows no trust line at all, because a line that is always there teaches people to ignore it. Blocked remote content shows a quiet one-line bar, not a warning.
7. **Agents are visible too.** Drafts or actions made through MCP carry a small "via agent" marker, and the activity log is one click away.
8. **Placed space, not leftover space.** Content columns have a maximum width (reader body ~680 px, settings panel ~700 px). Controls sit next to their labels, never 1,000 px away.

## Shell

```
┌ frame (ground) ──────────────────────────────────────────────────┐
│ [mark]        [ Search mail                         / ]   [acct] │ 48 px top bar, no rule
│ ┌ sidebar ─┐ ┌ sheet (surface, 1 px border, 16 px radius) ─────┐ │
│ │ Compose  │ │ list header │ reader toolbar                   │ │
│ │ Inbox  5 │ │ tabs        │                                  │ │
│ │ Snoozed 2│ │ rows…       │ subject / sender / body / reply  │ │
│ │ …        │ │             │                                  │ │
│ │ Accounts │ │             │                                  │ │
│ │ Settings │ │             │                                  │ │
│ └──────────┘ └─────────────────────────────────────────────────┘ │
└──────────────────────────────────────────────────────────────── 8 px inset right and bottom
```

- **Frame.** The top bar and sidebar share one `ground` with no rule between them. The sheet butts against both and is inset 8 px from the window's right and bottom edges, with a 1 px `border`, 16 px radius and no shadow.
- **Top bar (48 px).** On the left, the product mark. In the centre, the search field (32 px, about 560 px wide), with a `/` key hint; `/` focuses it. On the right, the account button. **Mark:** a drawn monogram placeholder (24 px, `primary` fill, 6 px radius, one envelope-flap stroke in `primary-ink`), with no wordmark until the product is named.
- **Sidebar (232 px).**
  - A `Compose` primary button (40 px, `C`) at the top.
  - The folders, in this order: Inbox, Starred (flagged, once that view exists), Snoozed, Sent, Drafts, Archive, then the account's other folders, with a `+` for New folder in the group header.
  - Then the Accounts group, Labels when they exist, and Settings as one left-aligned row at the bottom.
  - Rows are 32 px on a 34 px pitch, with 16 px outline icons in `muted` and 14/400 labels. The active row is a neutral `active` pill (8 px radius) with its label at 600. Group labels are 12/500 `muted`, in sentence case.
  - **Counts.** Inbox and user folders show their unread count, Drafts its total, and Archive, Sent and Trash none. The count is `muted`, tabular and right-aligned.
  - **Sync state** is one quiet 12 px line under the account's name only while something is happening ("Fetching Inbox · 3,120 of 5,040"), or a status glyph with a tooltip. There is no footer paragraph.
- **List column.**
  - A 48 px header holds the title (16/600) with its count in `muted` after an en space, and the list actions on the right.
  - Tabs over the list (Primary / Updates / Newsletters) follow once local categories exist (#175): 14/500 labels, with the active tab at 600 in `ink` over a 2 px `accent` underline.
  - Width: preferred 28 rem, min 22 rem, max 36 rem, resizable and persisted.
- **Reader** fills the rest of the sheet (see Reader).
- **Narrow rule.** Below 1000 px of window width, one pane is shown at a time. The list fills the sheet; Enter or a click pushes the reader over it, and Esc returns to the list at the same scroll position. The sidebar becomes a 56 px icon rail below 1120 px, with the mark at its top and a tooltip on every icon.

## List row

| | Comfortable (default) | Compact |
|---|---|---|
| Height | 72 px | 36 px |
| Leading lane | 32 px avatar (initial on its tint) | 8 px unread dot lane |
| Lines | ① sender · time ② subject ③ snippet + label chip | sender (fixed 12 rem) · subject — snippet · time |

- **Avatar.** The sender's initial at 13/600 in `avatar-ink-n` on `avatar-n`. `n` is a stable hash of the address over the eight avatar tints. Saturated discs are not allowed.
- **Unread.** The sender and subject are at 600 in `ink`, and the time is in `ink`. A 6 px `accent` dot sits in the avatar lane's corner (comfortable) or in the dot lane (compact).
- **Read.** The sender and subject are at 400 in `muted`, and the time is in `muted`.
- **The snippet** is 13/400 `muted` on one line with an ellipsis.
- **The time** is 12 px with tabular figures, right-aligned in a fixed slot; the flag sits in its own slot and never moves it.
- **Label chip.** 11/500, 20 px tall, 4 px radius, on a pale tint with dark ink of the same hue.
- **The thread count** is a `muted` "· 3" after the sender, never "(3)" in ink.
- **States**, each distinct:
  - hover: `hover` fill;
  - selected (the cursor): `accent-soft` fill plus a 2 px `accent` bar inside the left edge;
  - checked (multi-select): `active` fill, with a check replacing the avatar in the same lane so the text never moves;
  - keyboard focus: the focus ring.

## Reader

- **Toolbar (48 px)** over the reader, with labelled 32 px ghost buttons in groups split by 1 px rules: `Archive` `Delete` | `Snooze` `Move` | `Label` `Mark unread`. Each tooltip shows the key (`Archive  E`). Below 1200 px the groups collapse to icons, keeping their tooltips. A disabled button says why in its tooltip.
- **Header.**
  - The subject at 22/600, with its folder as a `muted` chip after it.
  - Below the subject:
    - a 40 px avatar;
    - the sender name at 14/600 and the address in `muted`;
    - "to me" or the recipients in `muted` below the name;
    - the date right-aligned in `muted`.
  - Unsubscribe is a quiet text button next to the sender.
  - Original / Simplified is a two-option segmented control.
- **Trust line**, only for encrypted or signed mail, under the sender. It reads "Encrypted · Signed by Alice", with a `positive` seal glyph. A failed signature is in `negative`, and a "key not verified" state is in `warning` with a `Review key` button on the same line.
- **Body.** 15 px, 1.65 line height, max ~680 px (about 72 characters), centred in the pane, with 24 px from the header.
- **Remote-content bar.** One 28 px line aligned to the body column: "Images blocked · Load · Always for this sender", in `muted` on `raised`.
- **Reply.** Under the body: `Reply` (outline, `R`), `Reply all` (`A`) and `Forward` (`F`).
- **Attachments** below the body: one row of equal chips, previews inside, risky files flagged.

## Compose

- Opens as a pane over the reader, with the original visible above a reply, never as a separate window.
- **Fields.** From (when there are several identities, #92), then To, with `Cc Bcc` as text toggles at its right, then Subject. The fields collapse to one line ("To Ada, Bob · Q1 roadmap") until focused.
- **Body.** Borderless on the sheet, with the caret as the only focus cue: no ring around the whole body.
- **Bottom bar.** `Send` (primary near-black, `Ctrl-Enter`, with a split arrow for Send later), then attach, formatting, and the encryption toggle with its state in the tooltip. Discard sits at the far right. Close and minimise sit alone at the pane's top right.
- **Send.** One toast at bottom centre: "Sending in 9 s · Undo  Ctrl Z", which becomes "Sent" or "Queued, will send when online". Never two toasts for one action.

## Settings

- It opens in the sheet, with the shell kept and the sidebar replaced by the settings areas, as **one view per area**: Accounts, Appearance, Notifications, Compose, Encryption, Agents, About. The area's name is the view's title at 24/600, and Esc returns to the mail.
- **Layout.** Each section is a row with a label column (~320 px; 16/500 title, 14 px `muted` description) beside a panel (~640 px; `raised` fill, 16 px radius, 16 px padding, no border). Sections are split by a 1 px `rule` with 32 px above and below.
- **Fields.** Labels at 14/500, 8 px above 40 px inputs, 16 px between fields. Choices among 2–4 options use a segmented control, not radios. Toggles are 28×16 with `primary` when on, centred on their title line, 16 px from the panel edge.
- **One save model per view.** Every control saves itself and shows a quiet "Saved" stamp. Account edits are the exception: a dialog with one Save.
- **Destruction** (Remove account) comes last, in an outline `negative` button inside the account's `⋯` menu. It is confirmed by a dialog that names the object, with a solid `negative` button.
- Fingerprints and keys are in monospace.

## Onboarding

The first launch is a centred 440 px card on `ground`. It has a progress line of four dots from step 2 on. Steps:

1. **Welcome.** The mark, "Your mail, fast and private." at 24/600, one `muted` sentence (all accounts in one inbox, encrypted on this device, OpenPGP built in, agents only where you let them), `Add an account` (primary) and `Import from Thunderbird` (outline, once import exists).
2. **Add an account.** Email and app password only, both 40 px. Autoconfig's answer appears as one line: "Found settings for example.com · IMAP 993 TLS · SMTP 465 TLS · Edit". Edit reveals the IMAP **and** SMTP fields. Errors sit under the field they concern, in one sentence, with OS detail behind "Details". `Back` / `Sign in`. While it connects the form is disabled and the button shows a spinner.
3. **Getting your mail.** A progress bar at the true ratio, "Inbox · 3,120 of 5,040 headers". While it runs, Appearance (Light / Dark / System swatches) and Density (Comfortable / Compact), applied live.
4. **Agent access.** One switch per account, off by default. The note "Agents can search, read and draft. Sending always waits for your approval." The MCP command line to copy (`claude mcp add mail -- rust-mail-mcp`).
5. **You're set.** Six keys (E Archive, R Reply, C Compose, J K Next/previous, / Search, H Snooze), a note that Ctrl-K shows them all, and `Open inbox`.

## Tokens

The neutral base is **shadcn zinc**. The accent is one named token set, so the owner's pick changes this table only.

**Accent: pending owner pick (palette study, Dec 2026).** Provisional value: shadcn blue-600 / blue-500.

| Role | Use | Light | Dark |
|---|---|---|---|
| `ground` | frame: top bar, sidebar, onboarding page | `#fafafa` zinc-50 | `#09090b` zinc-950 |
| `surface` | the sheet, popovers, inputs | `#ffffff` | `#18181b` zinc-900 |
| `raised` | settings panels, bars, code | `#fafafa` zinc-50 | `#27272a` zinc-800 |
| `hover` | row and button hover | `#f4f4f5` zinc-100 | `#27272a` zinc-800 |
| `active` | nav pill, checked rows, pressed | `#e4e4e7` zinc-200 | `#323238` (between zinc-800 and 700, for 4.5:1 `muted`) |
| `border` | sheet edge, cards | `#e4e4e7` zinc-200 | `#27272a` zinc-800 |
| `rule` | row and section rules | `#f4f4f5` zinc-100 | `#1f1f23` |
| `control` | input and outline-button borders | `#d4d4d8` zinc-300 | `#3f3f46` zinc-700 |
| `ink` | primary text, unread rows | `#09090b` zinc-950 | `#fafafa` zinc-50 |
| `muted` | read rows, snippets, meta, labels | `#52525b` zinc-600 | `#a1a1aa` zinc-400 |
| `faint` | meta on `surface`/`ground` only, never on a fill | `#71717a` zinc-500 | `#a1a1aa` (= `muted`) |
| `primary` / `primary-ink` | the one filled button, toggles on, the mark | `#18181b` / `#fafafa` | `#fafafa` / `#18181b` |
| `accent` | unread dot, selection bar, focus ring, tab underline | `#2563eb` *pending* | `#3b82f6` *pending* |
| `accent-ink` | accent as text or icon on a surface | `#1d4ed8` *pending* | `#60a5fa` *pending* |
| `accent-soft` | selected row fill | `#eef3fd` *pending* | `#1e2b42` *pending* |
| `positive` | valid signature, saved | `#15803d` | `#4ade80` |
| `warning` | unverified key, guessed server | `#92400e` | `#fbbf24` |
| `negative` | errors, failed signature, destruction | `#b91c1c` | `#f87171` |
| `avatar-1…8` / `avatar-ink-1…8` | sender tints: red, orange, amber, lime, emerald, teal, sky, pink | the hue's 100 / 800 | the hue's 950 / 300 |

- **Contrast.** Every text token reaches 4.5:1 on the surfaces it is used on, and a theme test enforces it. `faint` fails on fills, hence its rule. Text never sits on an `accent` fill.
- **Dark** is true neutral (zinc), never navy or slate. It uses two text greys, not three.

**Type.** Inter, bundled (Regular 400, Medium 500, Semibold 600; OFL-1.1), with the system face as fallback for other scripts (Noto: CJK, Arabic, Hebrew, Devanagari, Thai). The base size is 14. Tabular figures are used for times, counts and sizes. Sentence case throughout, with no tracked capitals.

| Size | Line | Weight | Role |
|---|---|---|---|
| 12 | 16 | 400 / 500 | meta: times, counts, group labels, chips (11 for chips only) |
| 13 | 18 | 400 | chrome: snippets, notices, the trust line, descriptions |
| 14 | 20 | 400 / 500 / 600 | body: list rows, nav, controls, field labels (500) |
| 15 | 1.65 | 400 | reader body |
| 16 | 24 | 600 | pane titles, settings section titles (500) |
| 22 | 28 | 600 | reader subject |
| 24 | 32 | 600 | onboarding step titles, settings view title |

**Shape and space.**

| Token | Value |
|---|---|
| Radius | chip 4, control 6, card / popover 8, sheet 16, avatar full |
| Spacing | 4 px base: 4, 8, 12, 16, 24, 32 |
| Pane inset | 16 (list, reader header); 24 inside settings; sheet inset 8 |
| Control height | 32 (toolbar, top bar, chrome), 40 (forms, onboarding, Compose) |
| Header height | 48 for the top bar and every pane header, so titles share a baseline |
| Rows | list 72 comfortable / 36 compact; nav 32 on a 34 pitch |
| Widths | sidebar 232 (rail 56); list 28 rem (22–36); reader body ~680; settings panel ~640 |

**Where tokens live in code.**
- Colours: `crates/app/src/theme/rust-mail.json`, mapped onto GPUI Kit's theme keys.
- Type roles, geometry and accent swapping: `crates/app/src/theme/mod.rs` (`TextRole`, `message_list_width`, `accent_colours`).
- The no-literals test: `crates/app/src/theme/literals.rs`.
- Bundled fonts and icons: `crates/app/src/assets.rs`.
- The reader's page colours: `crates/render/src/lib.rs` (#246).
- The stored accent setting: `crates/engine/src/settings.rs` `Accent`.
- No colour or pixel literal appears outside the theme layer: use `cx.theme()` tokens and the spacing scale.

## States

- **Empty folder.** One sentence centred on the pane ("No drafts"), with no second empty state in the reader.
- **No selection.** The reader is blank apart from a `muted` key hint ("J K to move · Enter to open").
- **Inbox zero.** "You're all caught up" at 16/500 and one `muted` line ("Archived mail is in Archive"). No illustration, no confetti.
- **First sync.** The frame, titles and mailboxes appear at once. The list shows loading rows, and under the list header a progress line shows true counts ("Fetching Inbox · 3,120 of 5,040"). It is never "No messages here." while syncing.
- **Loading.** The final layout, with each value replaced by a flat `hover`-grey bar at its real size and rows at their real pitch. No shimmer, and no shift when the data lands.
- **Error.** Inside the block that failed, never full-screen: one sentence saying what failed and when it was last good, and a `Retry` text button. `negative` only on a small icon.
- **Offline.** A thin, neutral strip under the list header ("Offline · changes will sync when mail.example.com is back · Retry") and a glyph on the account. Never red.
- **Login refused.** The same strip, with `Update password` opening the account dialog.

## Motion

Short and functional: 120–180 ms ease-out, and only where it explains a change. Reduced motion turns all of it off.

Allowed:
- **Archive, delete, snooze.** The row collapses its height (~140 ms) while the next row moves up into the cursor. Then one bottom-centre toast for 5 s: "Archived · Undo  Ctrl Z".
- **Selection move.** The cursor fill moves at once, and the reader content cross-fades for ~100 ms.
- **Pane slide** at narrow widths. The reader slides in 24 px with a fade (160 ms), and Esc reverses it.
- **Toggle.** The switch knob slides (120 ms).
- **Overlays.** The palette, pickers and menus use a 100 ms fade and scale from 98%.

Banned:
- animated counters or badges;
- skeleton shimmer;
- confetti;
- bounce or spring;
- ripples or elevation changes on press;
- animating list scroll, typing or theme switches;
- hover-only toolbars;
- two toasts for one action.

## Copy

Plain, short, sentence case. "Archive", not "Move to archive folder". Errors say what happened and what to do ("Can't reach mail.example.com. Working offline; changes will sync when it's back."). Toasts follow "Verb · object · Undo · key". A dialog names the object and the verb: `Remove "Work"?` with `Remove`, not "Are you sure?" with OK.

## Review checklist for UI PRs

- Screenshots in light **and** dark at 1280×800 and 900×700, opened and checked against this file.
- The keyboard path works without the mouse.
- No hard-coded colours or gaps.
- Text is never clipped or overlapping, and every text token passes 4.5:1.
- Focus is visible.
- Reduced motion is respected.
- Idle RSS is within budget.
