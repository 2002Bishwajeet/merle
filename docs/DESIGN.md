# Design direction

rust-mail should feel calm, fast and quiet: a reading tool, not a dashboard. It should look familiar to anyone who has used Gmail, with the restraint of Apple Mail and Mimestream and the keyboard speed of Superhuman, on GPUI Kit's shadcn-like base.

**Direction B, "Familiar" (owner, 21 Dec 2026).** The design session chose a Gmail-like layout on shadcn-shaped components, in the taste skill's *framed sheet* style. The tinted frame holds the top bar and sidebar. The work sits on one sheet. This replaces the "function first" rule of 10 Dec 2026: UI work now builds to this file.

**Style: Material You colour on shadcn-shaped components (owner, 21 Dec 2026).** Colour comes from Material You (M3 dynamic colour) roles, generated from one seed (see Colour). Everything else stays shadcn, quiet and content-first, built from GPUI Kit's own components: shapes, radii, spacing, type, components and states. This replaces the 10 Dec 2026 "not Material" rule for colour only. The rest of that rule still holds: no Material shapes, elevation, ripples or Material 3 Expressive motion.

This file sets the product-level choices. Everything else follows GPUI Kit's Design Guides (`.claude/skills/gpui-kit-design-guides/`), which every UI change must read. Where they differ, this file wins. The taste skill (`~/.claude/skills/design-taste-frontend`, `references/app-screens.md`) is the bar against a template look.

## Principles

1. **Content first.** Mail text is the loudest thing on screen. Chrome (toolbars, borders, badges) is low contrast and sparse. No gradients, glows, glass or emoji. Shadows only on what floats (menus, popovers, dialogs, toasts).
2. **Colour by role, used sparingly.** Every colour is an M3 role from one seed, and nothing sets a colour outside the scheme.
   - `primary` marks the unread dot, links, the active tab and the focus ring.
   - `secondaryContainer` marks the selected row and the active nav pill.
   - `primaryContainer` is Compose's alone.
   - Never violet or indigo.
   - `error` is used only for errors, failed signatures and confirmed destruction.
3. **Unread is read at a glance.** Unread rows set the sender and subject at 600 in `onSurface`, and read rows at 400 in `onSurfaceVariant`. The dot is a third cue, not the only one.
4. **Keyboard everything.** Every action has a key and shows it in its tooltip and in the command palette (Ctrl/Cmd-K). The mouse is optional.
5. **Instant.** Every interaction responds within one frame from local state, and the network catches up in the background. No spinners for local actions. Sync shows real counts, never a bare "Syncing…".
6. **Trust is visible when it means something.** Encrypted or signed mail shows a trust line in the reader header ("Encrypted · Signed by Alice"). A failed or unverified signature shows in `error` or `warning` with its action. Plain mail shows no trust line at all, because a line that is always there teaches people to ignore it. Blocked remote content shows a quiet one-line bar, not a warning.
7. **Agents are visible too.** Drafts or actions made through MCP carry a small "via agent" marker, and the activity log is one click away.
8. **Placed space, not leftover space.** Content columns have a maximum width (reader body ~680 px, settings panel ~700 px). Controls sit next to their labels, never 1,000 px away.

## Shell

```
┌ frame (surfaceContainer) ───────────────────────────────────────────────────────────────┐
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

- **Frame.** The top bar and sidebar share one `surfaceContainer` with no rule between them. The sheet butts against both and is inset 8 px from the window's right and bottom edges, with a 1 px `outlineVariant` edge, 16 px radius and no shadow.
- **Top bar (48 px).** On the left, the product mark. In the centre, the search field (32 px, about 560 px wide), with a `/` key hint; `/` focuses it. On the right, the account button. **Mark:** a drawn monogram placeholder (24 px, `primary` fill, 6 px radius, one envelope-flap stroke in `onPrimary`), with no wordmark until the product is named.
- **Sidebar (232 px).**
  - A `Compose` button (40 px, `C`) in `primaryContainer` with `onPrimaryContainer` at the top.
  - The folders, in this order: Inbox, Starred (flagged, once that view exists), Snoozed, Sent, Drafts, Archive, then the account's other folders, with a `+` for New folder in the group header.
  - Then the Accounts group, Labels when they exist, and Settings as one left-aligned row at the bottom.
  - Rows are 32 px on a 34 px pitch, with 16 px outline icons in `onSurfaceVariant` and 14/400 labels. The active row is a `secondaryContainer` pill (8 px radius) with its label at 600 in `onSecondaryContainer`. Group labels are 12/500 `onSurfaceVariant`, in sentence case.
  - **Counts.** Inbox and user folders show their unread count, Drafts its total, and Archive, Sent and Trash none. The count is `onSurfaceVariant`, tabular and right-aligned.
  - **Sync state** is one quiet 12 px line under the account's name only while something is happening ("Fetching Inbox · 3,120 of 5,040"), or a status glyph with a tooltip. There is no footer paragraph.
- **List column.**
  - A 48 px header holds the title (16/600) with its count in `onSurfaceVariant` after an en space, and the list actions on the right.
  - Tabs over the list (Primary / Updates / Newsletters) follow once local categories exist (#175): 14/500 labels, with the active tab at 600 in `primary` over a 2 px `primary` underline.
  - Width: preferred 28 rem, min 22 rem, max 36 rem, resizable and persisted.
- **Reader** fills the rest of the sheet (see Reader).
- **Narrow rule.** Below 1000 px of window width, one pane is shown at a time. The list fills the sheet; Enter or a click pushes the reader over it, and Esc returns to the list at the same scroll position. The sidebar becomes a 56 px icon rail below 1120 px, with the mark at its top and a tooltip on every icon.

## List row

| | Comfortable (default) | Compact |
|---|---|---|
| Height | 72 px | 36 px |
| Leading lane | 32 px avatar (initial on its tint) | 8 px unread dot lane |
| Lines | ① sender · time ② subject ③ snippet + label chip | sender (fixed 12 rem) · subject — snippet · time |

- **Avatar.** The sender's initial at 13/600 in `onAvatar-n` on `avatar-n`. `n` is a stable hash of the address over the eight avatar tints. Saturated discs are not allowed.
- **Unread.** The sender and subject are at 600 in `onSurface`, and the time is in `onSurface`. A 6 px `primary` dot sits in the avatar lane's corner (comfortable) or in the dot lane (compact).
- **Read.** The sender and subject are at 400 in `onSurfaceVariant`, and the time is in `onSurfaceVariant`.
- **The snippet** is 13/400 `onSurfaceVariant` on one line with an ellipsis.
- **The time** is 12 px with tabular figures, right-aligned in a fixed slot; the flag sits in its own slot and never moves it.
- **Label chip.** 11/500, 20 px tall, 4 px radius, `secondaryContainer` with `onSecondaryContainer`.
- **The thread count** is an `onSurfaceVariant` "· 3" after the sender, never "(3)" in `onSurface`.
- **States**, each distinct:
  - hover: `surfaceContainerHigh` fill;
  - selected (the cursor): `secondaryContainer` fill (text in `onSecondaryContainer`) plus a 2 px `primary` bar inside the left edge;
  - checked (multi-select): `surfaceContainerHighest` fill, with a check replacing the avatar in the same lane so the text never moves;
  - keyboard focus: the focus ring.

## Reader

- **Toolbar (48 px)** over the reader, with labelled 32 px ghost buttons in groups split by 1 px rules: `Archive` `Delete` | `Snooze` `Move` | `Label` `Mark unread`. Each tooltip shows the key (`Archive  E`). Below 1200 px the groups collapse to icons, keeping their tooltips. A disabled button says why in its tooltip.
- **Header.**
  - The subject at 22/600, with its folder as an `onSurfaceVariant` chip after it.
  - Below the subject:
    - a 40 px avatar;
    - the sender name at 14/600 and the address in `onSurfaceVariant`;
    - "to me" or the recipients in `onSurfaceVariant` below the name;
    - the date right-aligned in `onSurfaceVariant`.
  - Unsubscribe is a quiet text button next to the sender.
  - Original / Simplified is a two-option segmented control.
- **Trust line**, only for encrypted or signed mail, under the sender. It reads "Encrypted · Signed by Alice", with a `positive` seal glyph. A failed signature is in `error`, and a "key not verified" state is in `warning` with a `Review key` button on the same line.
- **Body.** 15 px, 1.65 line height, max ~680 px (about 72 characters), centred in the pane, with 24 px from the header.
- **Remote-content bar.** One 28 px line aligned to the body column: "Images blocked · Load · Always for this sender", in `onSurfaceVariant` on `surfaceContainerLow`.
- **Reply.** Under the body: `Reply` (outline, `R`), `Reply all` (`A`) and `Forward` (`F`).
- **Attachments** below the body: one row of equal chips, previews inside, risky files flagged.

## Compose

- Opens as a pane over the reader, with the original visible above a reply, never as a separate window.
- **Fields.** From (when there are several identities, #92), then To, with `Cc Bcc` as text toggles at its right, then Subject. The fields collapse to one line ("To Ada, Bob · Q1 roadmap") until focused.
- **Body.** Borderless on the sheet, with the caret as the only focus cue: no ring around the whole body.
- **Bottom bar.** `Send` (filled `primary`, `Ctrl-Enter`, with a split arrow for Send later), then attach, formatting, and the encryption toggle with its state in the tooltip. Discard sits at the far right. Close and minimise sit alone at the pane's top right.
- **Send.** One toast at bottom centre: "Sending in 9 s · Undo  Ctrl Z", which becomes "Sent" or "Queued, will send when online". Never two toasts for one action.

## Settings

- It opens in the sheet, with the shell kept and the sidebar replaced by the settings areas, as **one view per area**: Accounts, Appearance, Notifications, Compose, Encryption, Agents, About. The area's name is the view's title at 24/600, and Esc returns to the mail.
- **Layout.** Each section is a row with a label column (~320 px; 16/500 title, 14 px `onSurfaceVariant` description) beside a panel (~640 px; `surfaceContainerLow` fill, 16 px radius, 16 px padding, no border). Sections are split by a 1 px `outlineVariant` rule with 32 px above and below.
- **Fields.** Labels at 14/500, 8 px above 40 px inputs, 16 px between fields. Choices among 2–4 options use a segmented control, not radios. Toggles are 28×16 with `primary` when on, centred on their title line, 16 px from the panel edge.
- **One save model per view.** Every control saves itself and shows a quiet "Saved" stamp. Account edits are the exception: a dialog with one Save.
- **Destruction** (Remove account) comes last, in an outline `error` button inside the account's `⋯` menu. It is confirmed by a dialog that names the object, with a solid `error` button.
- Fingerprints and keys are in monospace.

## Onboarding

The first launch is a centred 440 px card on `surfaceContainer`. It has a progress line of four dots from step 2 on. Steps:

1. **Welcome.** The mark, "Your mail, fast and private." at 24/600, one `onSurfaceVariant` sentence (all accounts in one inbox, encrypted on this device, OpenPGP built in, agents only where you let them), `Add an account` (primary) and `Import from Thunderbird` (outline, once import exists).
2. **Add an account.** Email and app password only, both 40 px. Autoconfig's answer appears as one line: "Found settings for example.com · IMAP 993 TLS · SMTP 465 TLS · Edit". Edit reveals the IMAP **and** SMTP fields. Errors sit under the field they concern, in one sentence, with OS detail behind "Details". `Back` / `Sign in`. While it connects the form is disabled and the button shows a spinner.
3. **Getting your mail.** A progress bar at the true ratio, "Inbox · 3,120 of 5,040 headers". While it runs, Appearance (Light / Dark / System swatches) and Density (Comfortable / Compact), applied live.
4. **Agent access.** One switch per account, off by default. The note "Agents can search, read and draft. Sending always waits for your approval." The MCP command line to copy (`claude mcp add mail -- rust-mail-mcp`).
5. **You're set.** Six keys (E Archive, R Reply, C Compose, J K Next/previous, / Search, H Snooze), a note that Ctrl-K shows them all, and `Open inbox`.

## Colour: Material You roles

Colour is **Material You (M3 dynamic colour)**: every colour is a role in a scheme generated from one seed. Shapes, spacing and components stay shadcn / GPUI Kit.

- **Generation.** Material's colour utilities, scheme variant **TonalSpot**, standard contrast, light and dark from the same seed.
- **Seed: pending owner pick (Dec 2026).** Provisional seed `#00696e` (teal). The values below are TonalSpot from that seed, generated with material-color-utilities.
- **No violet or indigo.** Reject any seed whose HCT hue falls in 265–330°, and any scheme whose `tertiary` lands there. The provisional tertiary is at 262°, a slate blue. A test checks the bundled scheme.
- **In Rust,** either generate the scheme at build time or ship the generated hex tables per seed. A crate dependency needs a check against docs/LICENSING.md first. material-color-utilities itself is Apache-2.0, which is allowed.

| Role | Use | Light | Dark |
|---|---|---|---|
| `surfaceContainer` | frame: top bar, sidebar, onboarding page | `#e9efef` | `#1a2121` |
| `surface` | the mail sheet, inputs | `#f4fafa` | `#0e1415` |
| `surfaceContainerLow` | settings panels, the remote-content bar | `#eff5f5` | `#161d1d` |
| `surfaceContainerHigh` | row and button hover, loading bars, popovers | `#e3e9e9` | `#252b2b` |
| `surfaceContainerHighest` | checked rows (multi-select), pressed | `#dde4e4` | `#303636` |
| `onSurface` | primary text, unread rows | `#161d1d` | `#dde4e4` |
| `onSurfaceVariant` | secondary text: read rows, snippets, meta, labels, icons | `#3f4949` | `#bec8c9` |
| `outline` | input and outline-button borders (never text) | `#6f7979` | `#899393` |
| `outlineVariant` | dividers, row rules, the sheet edge | `#bec8c9` | `#3f4949` |
| `primary` / `onPrimary` | unread dot, links, active tab, focus ring, toggles on, the one filled button, the mark | `#00696e` / `#ffffff` | `#80d4d9` / `#003739` |
| `primaryContainer` / `onPrimaryContainer` | Compose | `#9cf0f6` / `#004f53` | `#004f53` / `#9cf0f6` |
| `secondaryContainer` / `onSecondaryContainer` | selected row, active nav pill, label chips | `#cce8e9` / `#324b4d` | `#324b4d` / `#cce8e9` |
| `tertiary` / `tertiaryContainer` | the agent marker ("via agent") only | `#4e5f7d` / `#d6e3ff` | `#b6c7e9` / `#364764` |
| `error` / `errorContainer` | errors, failed signature, destruction | `#ba1a1a` / `#ffdad6` | `#ffb4ab` / `#93000a` |
| `positive` | valid signature, "Saved" (M3 custom colour from `#15803d`, harmonised) | `#006c4c` | `#6cdbac` |
| `warning` | unverified key, guessed server (custom colour from `#b45309`, harmonised) | `#8c5000` | `#ffb874` |
| `avatar-n` / `onAvatar-n` | sender tints: red, orange, amber, lime, emerald, teal, sky, pink, as M3 custom colours (not harmonised) | the colour's container / onContainer | the same roles in dark |

- **Contrast.** Each text role reaches 4.5:1 on the roles it sits on, and a theme test enforces it. For the provisional seed, `onSurfaceVariant` on `secondaryContainer` is 7.2:1, and `primary` on `surface` is 6.1:1. `outline` is 4.3:1, so it never carries text.
- **Grounds.** The neutrals carry a trace of the seed's hue, as M3 intends. Dark is the neutral palette at tone 6–12, never navy or slate; reject a seed that makes it read as navy.

## Type, shape and space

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
- Colours: `crates/app/src/theme/rust-mail.json`, the generated M3 roles mapped onto GPUI Kit's theme keys.
- Type roles, geometry and today's accent swapping: `crates/app/src/theme/mod.rs` (`TextRole`, `message_list_width`, `accent_colours`, which the seed replaces).
- The no-literals test: `crates/app/src/theme/literals.rs`.
- Bundled fonts and icons: `crates/app/src/assets.rs`.
- The reader's page colours: `crates/render/src/lib.rs` (#246).
- The stored accent setting: `crates/engine/src/settings.rs` `Accent`. Its Violet default goes, and it becomes the seed choice once the owner picks.
- No colour or pixel literal appears outside the theme layer: use `cx.theme()` tokens and the spacing scale.

## States

- **Empty folder.** One sentence centred on the pane ("No drafts"), with no second empty state in the reader.
- **No selection.** The reader is blank apart from an `onSurfaceVariant` key hint ("J K to move · Enter to open").
- **Inbox zero.** "You're all caught up" at 16/500 and one `onSurfaceVariant` line ("Archived mail is in Archive"). No illustration, no confetti.
- **First sync.** The frame, titles and mailboxes appear at once. The list shows loading rows, and under the list header a progress line shows true counts ("Fetching Inbox · 3,120 of 5,040"). It is never "No messages here." while syncing.
- **Loading.** The final layout, with each value replaced by a flat `surfaceContainerHigh` bar at its real size and rows at their real pitch. No shimmer, and no shift when the data lands.
- **Error.** Inside the block that failed, never full-screen: one sentence saying what failed and when it was last good, and a `Retry` text button. `error` only on a small icon.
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
- Text is never clipped or overlapping, and every text role passes 4.5:1 on the role it sits on.
- Focus is visible.
- Reduced motion is respected.
- Idle RSS is within budget.
