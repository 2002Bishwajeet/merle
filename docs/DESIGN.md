# Design direction

The product is called **Merle** (owner, 21 Dec 2026; the repo keeps its name). Merle should feel calm, fast and quiet: a reading tool, not a dashboard. It should look familiar to anyone who has used Gmail, with the restraint of Apple Mail and Mimestream and the keyboard speed of Superhuman, on GPUI Kit's shadcn-like base.

**Direction B, "Familiar" (owner, 21 Dec 2026).** The design session chose a Gmail-like layout on shadcn-shaped components, in the taste skill's *framed sheet* style. The tinted frame holds the top bar and sidebar. The work sits on one sheet. This replaces the "function first" rule of 10 Dec 2026: UI work now builds to this file.

**Style: shadcn (owner, 10 Dec 2026).** Quiet and content-first, built from GPUI Kit's own shadcn-style components. Not Material UI and not Material 3 Expressive: no Material shapes, elevation or ripples on desktop. **Colour (owner, 21 Dec 2026):** the Merle palette, a role table (see Colour).

This file sets the product-level choices. Everything else follows GPUI Kit's Design Guides (`.claude/skills/gpui-kit-design-guides/`), which every UI change must read. Where they differ, this file wins. The taste skill (`~/.claude/skills/design-taste-frontend`, `references/app-screens.md`) is the bar against a template look.

## Principles

1. **Content first.** Mail text is the loudest thing on screen. Chrome (toolbars, borders, badges) is low contrast and sparse. No gradients, glows, glass or emoji. Shadows only on what floats (menus, popovers, dialogs, toasts).
2. **Colour by role, monotone.** Every colour is a role from the Colour table, and nothing sets a colour outside it.
   - Hue appears in at most one accent, in `unread-dot` (and `cta` if the owner wants it there).
   - Selection uses `selected`.
   - Never violet or indigo.
   - `error` is used only for errors, failed signatures and confirmed destruction.
3. **Unread is read at a glance.** Unread rows set the sender and subject at 600 in `ink`, and read rows at 400 in `mute`. The dot is a third cue, not the only one.
4. **Keyboard everything.** Every action has a key and shows it in its tooltip and in the command palette (Ctrl/Cmd-K). The mouse is optional.
5. **Instant.** Every interaction responds within one frame from local state, and the network catches up in the background. No spinners for local actions. Sync shows real counts, never a bare "Syncing…".
6. **Trust is visible when it means something.** Encrypted or signed mail shows a trust line in the reader header ("Encrypted · Signed by Alice"). A failed or unverified signature shows in `error`, or with a warning glyph, plus its action. Plain mail shows no trust line at all, because a line that is always there teaches people to ignore it. Blocked remote content shows a quiet one-line bar, not a warning.
7. **Agents are visible too.** Drafts or actions made through MCP carry a small "via agent" marker, and the activity log is one click away.
8. **Placed space, not leftover space.** Content columns have a maximum width (reader body ~660 px, settings panel ~640 px). Controls sit next to their labels, never 1,000 px away.

## Shell

```
┌ frame ───────────────────────────────────────────────────────────┐
│ [mark]        [ Search mail                         / ]   [acct] │ 48 px top bar, no rule
│ ┌ sidebar ─┐ ┌ sheet (sheet, 1 px line, 16 px radius) ─────────┐ │
│ │ Compose  │ │ list header │ reader toolbar                   │ │
│ │ Inbox  5 │ │ tabs        │                                  │ │
│ │ Snoozed 2│ │ rows…       │ subject / sender / body / reply  │ │
│ │ …        │ │             │                                  │ │
│ │ Settings │ │             │                                  │ │
│ └──────────┘ └─────────────────────────────────────────────────┘ │
└──────────────────────────────────────────────────────────────── 8 px inset right and bottom
```

- **Frame.** The top bar and sidebar share one `frame` with no rule between them. The sheet butts against both and is inset 8 px from the window's right and bottom edges, with a 1 px `line` edge, 16 px radius and no shadow.
- **Top bar (48 px).** On the left, the product mark. In the centre, the search field (32 px, about 560 px wide), with a `/` key hint; `/` focuses it. On the right, the account button: the shown account's avatar (32 px) in a 40 px hit area, whose ring is `active` on hover. An 8 px `error` dot in a `frame` ring sits on it while that account needs the user (a refused password, sign-in or certificate, no password, sync stopped), never for a server out of reach; the tooltip says the address and what is wrong. Its menu (320 px) starts with that account: a 56 px avatar, the name at 16/24, the address, and any trouble in words with the button that ends it. The other accounts follow in 52 px rows with a 32 px avatar, their trouble in place of the address, and `Add account` comes last: the only place in the mail that adds one. Picking an account shows its Inbox. A long address is shortened before the @, never in its domain. Settings is not in the menu: the sidebar has it. **Mark:** a drawn monogram placeholder (24 px, `cta` fill, 6 px radius, one envelope-flap stroke in `cta-ink`), with no wordmark until the product is named.
- **Sidebar (232 px).**
  - A `Compose` button (40 px, `C`) in `cta` with `cta-ink` at the top.
  - The folders, in this order: Inbox, Starred (flagged, once that view exists), Snoozed, Scheduled, Sent, Drafts, Archive, then the account's other folders, with a `+` for New folder in the group header.
  - Then Labels when they exist, and Settings as one left-aligned row at the bottom.
  - Rows are 36 px (generous spacing), with 16 px outline icons in `mute` and 14/400 labels. The active row is a `selected` pill with its label at 600 in `ink`. Group labels are 12/500 `mute`, in sentence case.
  - **Counts.** Inbox and user folders show their unread count, Drafts its total, and Archive, Sent and Trash none. The count is `mute`, tabular and right-aligned.
  - **Sync state** is one quiet 12 px line under the account's name only while something is happening ("Fetching Inbox · 3,120 of 5,040"), or a glyph beside the name, with a tooltip, only while its mail can't sync. There is no footer paragraph.
- **List column.**
  - A 48 px header holds the title (16/600) with its count in `mute` after an en space (nothing when there is nothing unread), and the list actions on the right.
  - Tabs over an Inbox's list, one per category (#175): Primary / Updates / Promotions / Social / Forums, or what the user calls them. 14/500 labels, with the active tab at 600 in `ink` over the kit's 2 px `cta` underline. A category turned off has no tab, and with only Primary left there are none.
  - Width: preferred 392 px, min 308 px, max 504 px (a rem is 16 px), resizable and persisted.
- **Reader** fills the rest of the sheet (see Reader).
- **Narrow rule.** Below 1000 px of window width, one pane is shown at a time. The list fills the sheet; Enter or a click pushes the reader over it, and Esc returns to the list at the same scroll position. The sidebar becomes a 56 px icon rail below 1120 px, with the mark at its top and a tooltip on every icon.

## List row

| | Comfortable (default) | Compact |
|---|---|---|
| Height | ~84 px, 12 px padding | 36 px |
| Leading lane | 32 px avatar (initial on its tint, 1 px `line` edge) | 8 px unread dot lane |
| Lines | ① sender · time ② subject — snippet, label chip at the end | sender (fixed 168 px) · subject — snippet · time |

- **Avatar.** The sender's initial at 13/600 in `ink` on `label-n`. `n` is a stable hash of the address over the four label tints. Saturated discs are not allowed.
- **Sent and Drafts** name who the message went to in place of the sender, with their avatar. Search results keep the sender.
- **Unread.** The sender and subject are at 600 in `ink`, and the time is in `ink`. A 6 px `unread-dot` sits in the gutter before the avatar (comfortable) or in the dot lane (compact).
- **Read.** The sender and subject are at 400 in `mute`, and the time is in `mute`.
- **The snippet** is 13/400 `mute` on one line with an ellipsis.
- **The time** is 12 px with tabular figures, right-aligned in a fixed slot; the flag sits in its own slot and never moves it.
- **Label chip.** 11/500, 20 px tall, 4 px radius, on `chip` (or `label-n` for user labels) in `ink`.
- **The thread count** is a `mute` "· 3" after the sender, never "(3)" in `ink`.
- **States**, each distinct:
  - hover: `active` fill;
  - selected (the cursor): `selected` fill plus a 2 px `ink` bar inside the left edge;
  - checked (multi-select): `active` fill, with a check replacing the avatar in the same lane so the text never moves;
  - keyboard focus: the focus ring.

## Reader

- **Toolbar (48 px)** over the reader, with labelled 32 px ghost buttons in groups split by 1 px rules: `Archive` `Delete` `Junk` | `Snooze` `Move` | `Label` `Mark unread`. Each tooltip shows the key (`Archive  E`). `Junk` is always an icon, so the labels fit at 1200 px, and becomes `Not junk` in the Junk mailbox. In Trash, `Delete` becomes `Delete forever` and the list header has `Empty Trash`; both ask first, since neither can be undone. Below 1200 px the groups collapse to icons, keeping their tooltips. A disabled button says why in its tooltip.
- **Header.**
  - The subject at 22/600, with its folder as a `chip` after it.
  - Below the subject:
    - a 40 px avatar;
    - the sender name at 14/600 and the address in `mute`;
    - "to me" or the recipients in `mute` below the name;
    - the date right-aligned in `mute`.
  - Unsubscribe is a quiet text button next to the sender.
  - Original / Simplified is a two-option segmented control.
- **Trust line**, only for encrypted or signed mail, under the sender. It reads "Encrypted · Signed by Alice", with an `ok` seal glyph. A failed signature is in `error`, and a "key not verified" state is in `mute` with a warning glyph and a `Review key` button on the same line.
- **Body.** 15 px, 1.7 line height, max ~660 px (about 70 characters), centred in the pane. The reader has 36–48 px of padding.
- **Remote-content bar.** One 28 px line aligned to the body column: "Images blocked · Load · Always for this sender", in `mute` on `field`. It shows only when there is something to see: tracking pixels are dropped, never offered.
- **Junk banner.** One line above the attachments of mail in Junk or marked junk, in the remote-content bar's shape but in `ink`: "This looks like junk · Not junk". Its images never load.
- **Reply.** Under the body: `Reply` (outline, `R`), `Reply all` (`A`) and `Forward` (`F`). Mail in Drafts has `Edit draft` (outline, `Shift E`) instead, and opening it with Return or a click goes straight to compose.
- **Attachments** below the body: one row of equal chips, previews inside, risky files flagged.

## Compose

- Opens as a pane over the reader, with the original visible above a reply, never as a separate window.
- **Fields.** From (when there are several identities, #92), then To, with `Cc Bcc` as text toggles at its right, then Subject. The fields collapse to one line ("To Ada, Bob · Q1 roadmap") until focused.
- **Body.** Borderless on the sheet, with the caret as the only focus cue: no ring around the whole body.
- **Bottom bar.** `Send` (filled `cta`, `Ctrl-Enter`, with a split arrow for Send later), then attach, formatting, and the encryption toggle with its state in the tooltip. Discard sits at the far right. Close and minimise sit alone at the pane's top right.
- **Send.** One toast at bottom centre: "Sending in 9 s · Undo  Ctrl Z", which becomes "Sent" or "Queued, will send when online". Never two toasts for one action.

## Settings

- It opens in the sheet, with the shell kept and the sidebar replaced by the settings areas, as **one view per area**: Accounts, Appearance, Notifications, Compose, Encryption, Agents, About. The area's name is the view's title at 24/600, and Esc returns to the mail.
- **Layout.** Each section is a row with a label column (~320 px; 16/500 title, 14 px `mute` description) beside a panel (~640 px; `field` fill, 16 px radius, 16 px padding, no border). Sections are split by a 1 px `line` rule with 32 px above and below. Below 1000 px of window width the label sits over its panel, 12 px apart.
- **Fields.** Labels at 14/500, 8 px above 40 px inputs, 16 px between fields. Choices among 2–4 options use a segmented control, not radios. Toggles are 28×16 with `cta` when on, centred on their title line, 16 px from the panel edge.
- **One save model per view.** Every control saves itself and shows a quiet "Saved" stamp. Account edits are the exception: a page with one Save.
- **Accounts** has no label column: one column of at most 720 px, inset 56 px. Each account is a row of at least 72 px over a 1 px `line` rule: a 40 px avatar, the name and address, and under them when it was last updated, or what stops it in words with its fix as a small outline button on the same row (`Update password`, `Sign in again`, `Try again`). The `⋯` menu tests the connection, opens the account's form, renames it in its row (Return saves, Esc keeps the old name) and removes it. `Add account` is the last row. Then Downloads, Inbox categories (a row for each with its name to type over and a switch, then the one that writes them to the server), and Junk mail: two switches, or a table of them once there are several accounts.
- **Destruction** (Remove account) comes last in the account's `⋯` menu, apart and in `error`. It is confirmed by a dialog that names the object, with a solid `error` button.
- Fingerprints and keys are in monospace.
- **macOS app menu.** About Merle opens the system's About panel (icon, name, version, tagline, licence), never Settings. Check for Updates… answers in a system dialog. Both leave the window's screen as it is, so neither skips the onboarding (owner, 24 Dec 2026).

## Adding another account

Adding an account to those there is a page on the sheet, with the top bar and the sidebar kept, not a dialog (owner, 24 Dec 2026). It is a 440 px column, 56 px from the sheet's left and 80 px from its top, under a quiet way back that names where it leads ("Mail", "Accounts", "Address"); Esc goes the same way. Each page asks one thing, its title in `view title`. Beside it, from 1200 px wide, sits one small etching: the arches of Meryon's *Le Petit Pont* in `cta` ink, with no caption. A page with the server fields has no etching. Text fields are `field` with a 10 px radius and a 2 px edge, `cta` while typed in and `error` when wrong: 52 px where the page has one, 40 px in a form. Buttons are 40 px, 24 px below; a busy one turns `field` with `mute` text ("Looking up…").

1. **Which address?** The field, "Merle looks up only the part after the @.", `Continue`. An address without an @ stays as typed, with what is missing under it.
2. **Sign in to example.org.** The address with its avatar, the servers found and `Change`, which opens their fields; then the app password and `Sign in`. A refused password is kept and stays selected for typing over, with the server's name in the error. A server that can't be reached, or whose certificate doesn't pass the check, is said in a card above the password with `Details`, and the button becomes `Try again`; nothing skips the certificate check. Servers found over plain HTTP or guessed from DNS are listed in such a card with a checkbox to tick before anything is sent. When nothing was found, the page is a form: IMAP beside SMTP, an error under both columns.
3. **Sign in with Google** (or Microsoft, in a build with its client). One paragraph and `Continue to Google`; while the browser is open, `Cancel` too.
4. **ada@example.org is in Merle.** The first sync at its true ratio and `Open inbox`, focused. Under a rule, encrypted mail: `Create a key`, or `Use my own…` in Settings › Encryption.

`Edit account` and `Update the password` are the same pages without the etching. They belong to Settings › Accounts and lead back there. A page can't be left while a password is being checked, only while the browser is open.

## Onboarding

The first launch is an onboarding, not a form (owner, 23 Dec 2026). It sits on `frame`, with etchings by Charles Meryon of Paris (public domain; credits in `docs/brand/BRAND.md` and Settings › About): a night print in Dark and Dusk, an Aegean-ink print in Light. The night prints have warm lights in their real windows, lamps and reflections only; that amber is never a UI colour. On macOS the etchings run under the transparent title bar, so content keeps at least 64 px from the top and nothing interactive sits in the top-left 80×48 (the traffic lights). It works down to 900×700.

1. **Welcome.** The Pont-au-Change etching fills the window (cropped to cover, anchored at the bottom and 60% across). Over its sky, 96 px from the left and 112 px from the top, at most 560 px wide: the mark (52 px) beside the wordmark; "Open code. / Sealed letters." on two lines at 56/600 (`display`); one 18 px line, "All your mail in one fast inbox, encrypted on this Mac. Agents read it only where you let them." ("this computer" off macOS); one pill button, `Get started` (48 px, `cta`), focused so Return goes on, with a `mute` "or press Return" key hint. The picture carries no caption (owner, 24 Dec 2026). Below 1000 px wide the crop moves to halfway across, so the towers stay clear of the text.
2. **The step shell** holds the next four steps: a 600 px left column (padding 64 top, 96 left, 72 right) and an art panel filling the rest, inset 8 px with a 16 px radius, one print per step that cross-fades (450 ms) into the next. Below 1000 px wide the panel hides. The column's top row has a ghost `Back` (chevron and label) on the left and a progress of four 28×4 segments on the right (`cta` up to the current step, `line` after; accessible as "Step n of 4"). The step's content is centred vertically, at most 432 px wide, and fades in rising 12 px (200 ms, ease-out).
3. **Address.** "What's your email address?" at 32/600 (`step title`), a `mute` 16 px note ("Merle looks up your provider's settings, so you won't need server names."), the 52 px address field, `Continue` (Return too), and a `mute` line on how the next step signs in: it says Gmail and Outlook open their own sign-in page only in a build that has their OAuth clients. Continue looks the provider up (autoconfig) and goes on once it answers.
4. **Sign in.** With a password: "Sign in to example.com", then a `field` card with an `ok` check, "Found your servers" and the IMAP and SMTP hosts with port and security, and `Change` to reveal their fields, two to a row; when nothing was found the fields show open under one line saying so. A server found over plain HTTP or by DNS shows a `mute` warning glyph instead of the check, and keeps its notice and trust checkbox, before a password or a browser sign-in alike. Then the 52 px app password with its eye, a `mute` note that Merle keeps it in the system keychain (the macOS Keychain on macOS), and `Sign in`, which reads "Signing in…" while a `mute` "Checking with imap.example.com" shows. Errors sit under the field they concern. With Google or Microsoft: "Sign in with Google", a note that the address signs in on Google's own page in the browser, `Continue to Google`, and a `mute` note that Merle asks only for mail access.
5. **Seal your letters.** A `mute` paragraph on what an OpenPGP key does, then three radio cards (↑ ↓ move, the chosen one `selected` with a 1 px `cta` edge, the others `field`): "Create a key for me" (recommended), "Use a key I already have" (an .asc file and its passphrase) and "Not now". The button follows the choice: `Create my key`, `Choose key file…`, `Skip for now`. A key made or imported shows "Your key is ready" with its fingerprint in monospace groups of four on a `field` card, and where to back it up; an imported key for another address says so. An imported key that has expired, was revoked or can't encrypt says so in `error` above the button, which goes back to `Create my key`; the key is kept, and the text says whether it still signs or only opens old mail. An address the store already has a key that can encrypt for (its account was removed before) goes straight there, saying so. Back is not offered here: the account is already added.
6. **Getting your mail.** A 6 px progress bar at the true ratio, "Inbox · 3,120 of 5,040 · you can start reading now" in tabular figures, Appearance (Light / Dark / System, 72 px swatches) and Density (Comfortable / Compact), applied live, and `Open inbox`.

Agent access stays in Settings › Agents and the keys in the palette (Ctrl-K); the earlier plan's "Agent access" and "You're set" steps are dropped.

## Brand

**Name.** Merle, French for blackbird. The wordmark is lowercase `merle`. Copy says Merle; crates and binaries keep their names until a rename issue says otherwise.

**Mark.** `docs/brand/merle-mark.svg`: the Phoenician letter mem, the ancestor of M, which began as the Egyptian sign for water, drawn as one white wave stroke with a small wave beneath, on an Aegean (`cta`) rounded square. It must read at 16 px. It is the app icon, the top-bar mark, the welcome mark and the rail mark; nothing else is drawn as a logo.

**Palette.** From Paris and the Aegean: wrought-iron ink, zinc grey, an off-white frame around a white sheet, and one Aegean blue that is the only accent. Every neutral carries a trace of the Aegean hue (owner, 21 Dec 2026, over the earlier warm greys), so all greys are one colour family. Métro green, café-awning burgundy and olive are label colours. Never yellow, violet or indigo.

## Colour: roles

Code and issues use **role names only**. A palette is one table of values for these roles. The light and dark sets swap as one table.

| Role | Use | Light | Dark |
|---|---|---|---|
| `frame` | top bar, sidebar, onboarding page | `#f5f7fa` | `#0b0c0e` |
| `sheet` | the mail sheet, popovers, dialogs | `#ffffff` | `#131417` |
| `field` | inputs, the search field, settings panels, the remote-content bar, loading bars | `#edf1f6` | `#1a1c20` |
| `line` | dividers, row rules, the sheet edge, input and outline-button borders | `#e2e7ee` | `#24262b` |
| `ink` | primary text, unread rows, the focus ring | `#19202a` | `#ececee` |
| `mute` | secondary text: read rows, snippets, meta, group labels, icons | `#57616e` | `#9a9ca3` |
| `selected` | the selected row (the cursor), the active nav pill | `#e3ecf6` | `#1a1e25` |
| `active` | hover, pressed, checked rows (multi-select) | `#eff2f6` | `#1b1d21` |
| `kbd` | key-hint chips in tooltips, the palette, the search field and onboarding; equals `field`, whose GPUI Kit key it shares | `#edf1f6` | `#1a1c20` |
| `chip` | label chips, the folder chip, the thread count | `#eaeef4` | `#202227` |
| `cta` / `cta-ink` | Compose, the one filled button per screen (Send, Sign in), toggles on, the active tab underline, the mark | `#1f5fa6` / `#ffffff` | `#9cc3ee` / `#0b1726` |
| `unread-dot` | the unread dot, the only accent in the list | `#1f5fa6` | `#9cc3ee` |
| `ok` | valid signature, "Saved" | `#2e5e4e` | `#6fb39a` |
| `label-1…4` | user label colours, and sender avatar tints (stable hash of the address) | `#dfece6` `#f3e0e3` `#e9ebdc` `#dce7f3` | `#16211d` `#25171b` `#1f2118` `#1c2533` |
| `error` | errors, failed signature, confirmed destruction (added: the owner's list has no red role, but DESIGN needs one) | `#a8202a` | `#f2a7a7` |

**Rules:**
- Every text role reaches 4.5:1 on each role it is drawn on (`ink`, `mute` and `cta-ink`; label text on `label-n` and `chip`), and a theme test enforces it.
- Never violet or indigo, and no gradients or glows.
- Dark is near-black with only a hint of blue (owner, 21 Dec 2026), never navy: Aegean appears only as the accent (`cta`, `unread-dot`, `selected`, the mark).
- **Dusk**, an alternative dark set for people who want more separation between surfaces, is offered in Settings → Appearance next to Light, Dark and System. It is the earlier blue-tinted dark: frame `#0f1318`, sheet `#151a21`, field `#1b2129`, line `#29303a`, ink `#eff2f6`, mute `#a0a8b3`, selected `#1e3350`, active `#1f252e`, kbd as `field`, chip `#252b34`, cta `#8db8e8` / `#0e1a2b`; the other roles as in Dark. It passes the same 4.5:1 rule.
- One accent, Aegean blue, in `cta`, `unread-dot` and `selected`.
- Body text in the reader is `ink` on `sheet`; HTML mail follows #246.

## Type, shape and space

**Type.** Inter, bundled (Regular 400, Medium 500, Semibold 600; OFL-1.1), with the system face as fallback for other scripts (Noto: CJK, Arabic, Hebrew, Devanagari, Thai). The base size is 14. Tabular figures are used for times, counts and sizes. Sentence case throughout, with no tracked capitals. No serif in the app: the Fraunces wordmark ships as the drawn mark's companion in brand assets only.

| Size | Line | Weight | Role |
|---|---|---|---|
| 12 | 16 | 400 / 500 | meta: times, counts, group labels, chips (11 for chips only) |
| 13 | 18 | 400 | chrome: snippets, notices, the trust line, descriptions |
| 14 | 20 | 400 / 500 / 600 | body: list rows, nav, controls, field labels (500) |
| 15 | 1.7 | 400 | reader body |
| 16 | 24 | 600 | pane titles, settings section titles (500) |
| 22 | 28 | 600 | reader subject |
| 24 | 32 | 600 | settings view title |
| 16 | 24 | 400 | onboarding step notes |
| 18 | 28 | 400 | the welcome's lead line |
| 32 | 40 | 600 | onboarding step titles (`step title`) |
| 56 | 60 | 600 | the welcome headline (`display`), onboarding only |

**Shape and space.** The intent is generous spacing: room around rows and the reader, never cramped.

| Token | Value |
|---|---|
| Radius | 8 / 12 / 16, tight or soft: to be decided with the palette (chip, control, card / sheet); avatar full |
| Spacing | 4 px base: 4, 8, 12, 16, 24, 32 |
| Pane inset | 16 in the list; 36–48 in the reader; 24 inside settings; sheet inset 8 |
| Control height | 32 (toolbar, top bar, chrome), 40 (forms, Compose); onboarding's fields 52 and its pill button 48 |
| Header height | 48 for the top bar and every pane header, so titles share a baseline |
| Rows | list ~84 comfortable (two lines, 12 px padding) / 36 compact; sidebar 36 |
| Widths | sidebar 232 (rail 56); list 392 (308–504); reader body ~660; settings panel ~640 |

**Where tokens live in code.**
- Colours: the role table, `PALETTE` in `crates/app/src/theme/palette.rs`, mapped onto GPUI Kit's theme keys by `colors` in `crates/app/src/theme/mod.rs`.
- Type roles, geometry and today's accent swapping: `crates/app/src/theme/mod.rs` (`TextRole`, `message_list_width`, `accented`).
- The no-literals test: `crates/app/src/theme/literals.rs`.
- Bundled fonts and icons: `crates/app/src/assets.rs`.
- The reader's page colours: `crates/render/src/lib.rs` (#246).
- The stored accent setting: `crates/engine/src/settings.rs` `Accent`, Blue by default. What the setting offers is decided with the palette.
- No colour or pixel literal appears outside the theme layer: use `cx.theme()` tokens and the spacing scale.

## States

- **Empty folder** (owner, 24 Dec 2026). The page takes the whole sheet, without list, header or toolbar, since there is no mail to act on.
  - The headline is `ViewTitle` at 56 px from the left and 64 px from the top ("Nothing half-written."). One `mute` line 8 px below says what lands there or how to put it there, at most 340 px wide and broken by hand.
  - One object cut out of an etching by Meryon stands at the right, in `cta`: its middle 266 px from the right and 346 px from the top. Below 1000 px wide it draws at 85%, 206 and 350 px in. Snoozed and Scheduled share the clock tower; Sent has the bridge's arch, Drafts the unfinished tracery, Archive two towers, Junk the chimera, Trash the smoke (sources in `docs/brand/BRAND.md`).
  - One of the user's own folders says "Nothing in Receipts." and has no line and no picture. So does a server folder called Outbox: it is not Merle's own send queue.
  - A folder never fetched says "Not fetched yet.", not that it is empty.
  - The words live in `crates/app/src/quiet.rs`. Each must stay true of what the app does.
- **No selection.** The reader is blank apart from a `mute` key hint ("J and K move, Enter opens.").
- **Empty Inbox.** The sidebar, list and reader stay as they are, as mail is about to land in them. "No mail waiting." sits where a subject would be in the reader, over "What you kept is in Archive." when Archive holds mail, with a small flock of birds below. With one pane the same goes under the list header. No confetti.
  - A category without mail, while others in the Inbox hold some, says "Nothing in Promotions." in the same place, with no line and no picture. Its tabs stay.
- **Search without a match.** In place of the rows: "Nothing for “query”", where the search has looked, then `Search on server` and `Clear`.
- **First sync.** The frame, titles and mailboxes appear at once. The list shows loading rows, and under the list header a progress line over a 2 px `cta` bar shows true counts ("Fetching Inbox · 3,120 of 5,040"). Once there are rows it says "3,120 of 5,040, you can start reading". Later syncs, which fetch a few letters, don't show it. It is never "No messages here." while syncing.
- **Loading.** The final layout, with each value replaced by a flat `field` bar at its real size and rows at their real pitch. No shimmer, and no shift when the data lands.
- **Error.** Inside the block that failed, never full-screen: one sentence saying what failed and when it was last good, and a `Retry` text button. `error` only on a small icon.
- **Offline.** A neutral strip under the list header, 36 px high on `field` with a 10 px radius ("Offline. Your changes are kept."), a `Retry` that says "Trying…" while it tries, and a glyph on the account. The strip's tooltip names the server; where several accounts are listed together the strip names the account. Over an empty folder it sits above the headline. Never red.
- **Certificate refused.** The offline strip, saying "imap.example.com can't prove who it is", with `Retry`. Nothing is sent to such a server.
- **Login refused.** The same strip with an `error` key, and `Update password` opening the page that asks for a new one.

## Motion

Short and functional: 120–180 ms ease-out, and only where it explains a change. Reduced motion turns all of it off.

Allowed:
- **Archive, delete, snooze.** The row collapses its height (~140 ms) while the next row moves up into the cursor. Then one bottom-centre toast for 5 s: "Archived · Undo  Ctrl Z".
- **Selection move.** The cursor fill moves at once, and the reader content cross-fades for ~100 ms.
- **Pane slide** at narrow widths. The reader slides in 24 px with a fade (160 ms), and Esc reverses it.
- **Toggle.** The switch knob slides (120 ms).
- **Overlays.** The palette, pickers and menus use a 100 ms fade and scale from 98%.
- **The last letter leaving.** The empty folder's etching fades in (200 ms). A folder that was already empty shows it at once.
- **Onboarding.** A step's content fades in rising 12 px (200 ms, ease-out); the art panel's print cross-fades into the next step's (450 ms).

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
- Polish (owner, 21 Dec 2026):
  - Few alignment edges: elements share left edges and baselines instead of each starting somewhere new.
  - Neutrals stay in the palette's hue; no stray flat or blue-black greys.
  - No thin or small text: nothing under 12 px, and nothing under 14 px lighter than 400.
  - Labels and buttons never wrap onto a second line; shorten the label or collapse to an icon with a tooltip.
  - The focus ring is never removed or hidden behind a hover style.
  - Nothing scrolls sideways at 900 px or wider, except a message body wider than the reader, and then only that body.
  - The selection (`selected`) and the cursor bar stand out clearly from hover (`active`).
  - Elements that overlap while animating (a toast over a row, a popover over the list) fade as one group, not one by one.
  - Motion is eased and runs at the display's frame rate; nothing steps or stutters below 24 fps.
  - Urgency is said in words ("The server refused the password"), never only by a red colour.
  - Shadows appear only on what floats (menus, popovers, dialogs) and are tinted with `ink`, never pure black.
  - Code, fingerprints, key IDs and ports use a monospace face with a slashed or dotted zero.
  - Quoted text hangs its opening quote mark outside the text edge.
