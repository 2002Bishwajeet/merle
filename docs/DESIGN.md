# Design direction

The product is called **Merle** (owner, 21 Dec 2026; the repo keeps its name). Merle should feel calm, fast and quiet: a reading tool, not a dashboard. It should look familiar to anyone who has used Gmail, with the restraint of Apple Mail and Mimestream and the keyboard speed of Superhuman, on GPUI Kit's shadcn-like base.

**Direction B, "Familiar" (owner, 21 Dec 2026).** The design session chose a Gmail-like layout on shadcn-shaped components, in the taste skill's *framed sheet* style. The tinted frame holds the top bar, the sidebar and the message list. The open message sits on one sheet (owner, 24 Dec 2026: the list moved off the sheet). This replaces the "function first" rule of 10 Dec 2026: UI work now builds to this file.

**Style: shadcn (owner, 10 Dec 2026).** Quiet and content-first, built from GPUI Kit's own shadcn-style components. Not Material UI and not Material 3 Expressive: no Material shapes, elevation or ripples on desktop. **Colour (owner, 21 Dec 2026):** the Merle palette, a role table (see Colour).

This file sets the product-level choices. Everything else follows GPUI Kit's Design Guides (`.claude/skills/gpui-kit-design-guides/`), which every UI change must read. Where they differ, this file wins. The pictures in `docs/design/` are reference mock-ups with demo data; where a picture and the text differ, the text wins. The taste skill (`~/.claude/skills/design-taste-frontend`, `references/app-screens.md`) is the bar against a template look.

## Principles

1. **Content first.** Mail text is the loudest thing on screen. Chrome (toolbars, borders, badges) is low contrast and sparse. No gradients, glows, glass or emoji. Shadows only on what floats (menus, popovers, dialogs, toasts, the compose panel).
2. **Colour by role, monotone.** Every colour is a role from the Colour table, and nothing sets a colour outside it.
   - Hue appears in one accent, `cta` and `unread-dot`: the dot, the focus edge, the icon of the shown folder and of Compose. Avatars are the only other tints.
   - Selection uses `selected`.
   - Never violet or indigo.
   - `error` is used only for errors, failed signatures and confirmed destruction.
3. **Unread is read at a glance.** Unread rows set the sender and subject at 600 in `ink`, and read rows at 400. The dot is a second cue, not the only one.
4. **Keyboard everything, quietly.** Every action has a key, and the mouse is optional. Keys are shown in three places only: the command palette (Ctrl/Cmd-K), menus, and the keyboard sheet that `?` opens. Buttons, fields, tooltips, toasts and empty pages don't show them, unless `Show keys on buttons` is on in Settings › Appearance; it is off by default (owner, 25 Dec 2026). See Keys.
5. **Instant.** Every interaction responds within one frame from local state, and the network catches up in the background. No spinners for local actions. Sync shows real counts, never a bare "Syncing…".
6. **Trust is visible when it means something.** Encrypted or signed mail shows a trust line in the reader header ("Encrypted · Signed by Alice"). Hovering over it says whether encrypted mail is protected against future quantum computers. A failed or unverified signature shows in `error`, or with a warning glyph, plus its action. Mail whose sender was checked shows who they are ("Known sender · alice@example.org · Signed by example.org"), and in `error` when it isn't as the user knows them. Plain mail nobody checked shows no line at all, because a line that is always there teaches people to ignore it. Blocked remote content shows a quiet one-line bar, not a warning.
7. **Agents are visible too.** Drafts or actions made through MCP carry a small "via agent" marker, and the activity log is one click away.
8. **Placed space, not leftover space.** Content columns have a maximum width (reader body 640 px, settings column 720 px). Controls sit next to their labels, never 1,000 px away.

## Shell

```
┌ frame ───────────────────────────────────────────────────────────┐
│ [mark] merle  [ Search mail     ]                         [acct] │ 48 px top bar, no rule
│ ┌ sidebar ─┐ ┌ list ───────────┐ ┌ sheet (1 px line, 16 px) ───┐ │
│ │ Compose  │ │ Inbox         ⋯ │ │ reader toolbar              │ │
│ │ Inbox  5 │ │ 5 unread, …     │ │                             │ │
│ │ Snoozed 2│ │ Today           │ │ subject / sender / body     │ │
│ │ …        │ │ rows…           │ │                             │ │
│ │ Settings │ │ [toast]         │ │ Reply  Reply all  Forward   │ │
│ └──────────┘ └─────────────────┘ └─────────────────────────────┘ │
└──────────────────────────────────────────────────────────────── 8 px inset right and bottom
```

- **Frame.** The top bar, the sidebar and the list share one `frame` with no rule between them. The sheet holds the reader, 8 px from the list and from the window's right and bottom edges, with a 1 px `line` edge, 16 px radius and no shadow. Its edge turns `cta` while the reader has the focus.
- **Top bar (48 px).** On the left, the mark (24 px) and the wordmark, the mark alone over the rail. The search field (32 px, 10 px radius) stands over the list and follows its width, at most 560 px where one pane is shown; it is `field` without an edge until focused. On the right, only while do not disturb is on, a ghost button with a crossed-out bell and "Do not disturb is on" (the bell alone beside the rail); a click or `Shift D` turns it off. While notifications are paused it says until when ("Notifications paused until Tomorrow, 08:00"), and a click resumes them. Last, the account button: the shown account's avatar (32 px) in a 40 px hit area, whose ring is `active` on hover. An 8 px `error` dot in a `frame` ring sits on it while that account needs the user (a refused password, sign-in or certificate, no password, sync stopped), never for a server out of reach; the tooltip says the address, what is wrong and since when. An account without a photo has a 16 px plus badge there instead (see Photos); trouble comes before it. Its menu (320 px) starts with that account: a 56 px avatar, the name at 16/24, the address (alone at 14/500 on one line when there is no name), and any trouble in two or three words, without its time, with the button that ends it. The other accounts follow in 52 px rows with a 32 px avatar, their trouble in place of the address, and `Add account` comes last: the only place in the mail that adds one. Picking an account shows its Inbox. A long address is shortened before the @, never in its domain. Settings is not in the menu: the sidebar has it.
- **Sidebar (232 px).**
  - A `Compose` button (40 px, 10 px radius) at the top: `sheet` with a `line` edge, a `cta` icon and its label at 500.
  - The folders, in this order: Inbox, Starred (flagged, once that view exists), Snoozed, Scheduled, Sent, Drafts, Archive, then the account's other folders, with a `+` for New folder in the group header.
  - Scheduled also lists mail waiting to go out, before what is scheduled. In place of a time its row says "When online", and beside it "Goes out once the server is reachable" with `Edit` and `Delete`. Once the sender has it, it says "Sending" and has neither button.
  - Then Labels when they exist. Contacts and Settings are two rows at the sidebar's foot, 12 px from the bottom, however few folders there are. When the folders don't fit, they scroll above it. The icon rail does the same.
  - Rows are 32 px, with 16 px outline icons in `mute` and 14/400 labels. The active row is a `selected` pill with a `cta` icon, its label at 600 and its count in `ink`. Group labels are 12/500 `mute`, in sentence case.
  - **Counts.** Inbox and user folders show their unread count, Drafts its total, and Archive, Sent and Trash none. The count is `mute`, tabular and right-aligned.
  - **Sync state** is one quiet 12 px line under the account's name only while something is happening ("Fetching Inbox · 3,120 of 5,040", or "Checking for new mail…" from the user's check until it is done), or a glyph beside the name, with a tooltip, only while its mail can't sync. A first sync keeps the line in every folder until all older mail is here, and names there what stopped it (see First sync). There is no footer paragraph.
- **List column.**
  - A 64 px header holds the title (16/600) over one `mute` 13 px line: "10 unread, updated 08:52", "All read", or how many a search found. On the right, `⋯` opens the row density, `Inbox tabs…` (over an Inbox), `Select all`, `Mark all as read` and `Check for new mail`. `Check for new mail` looks in every mailbox of every account; it is also in the palette and the macOS File menu, on Ctrl/Cmd-Shift-N. Opening a folder has that folder synced at once, without a line, so the sidebar stays still. A 1 px `line` shows under it only while the list is scrolled.
  - With rows checked the line reads "3 selected, Esc clears" and an ✕ takes the place of `⋯`. Where one pane is shown, the toolbar's buttons sit beside it.
  - Tabs over an Inbox's list (see Inbox tabs).
  - Width: preferred 392 px, min 308 px, max 504 px, resizable at its right edge, with no rule there, and persisted.
- **Reader** fills the rest of the sheet (see Reader).
- **Narrow rule.** Below 1000 px of window width, one pane is shown at a time. The list fills the frame; Enter or a click puts the sheet with the reader in its place, with a button back that names the list, and Esc returns to the list at the same scroll position. The sidebar becomes a 56 px icon rail below 1120 px, with the mark at its top and a tooltip on every icon.

## List row

| | Comfortable (default) | Compact |
|---|---|---|
| Height | 68 px | 36 px |
| Leading lane | 24 px dot lane, then a 36 px avatar | 24 px dot lane |
| Lines | ① sender, thread count, time ② subject, snippet, label chip at the end | sender (fixed 122 px), subject, snippet, time |

- **Days.** A mailbox lists its rows under a 28 px heading for each local day, 12/500 in `mute`: "Today", "Yesterday", "Tuesday 8 December", with the year once it isn't this one. The rows then show the time alone. Searches and the other lists have no headings and show the date.
- **Avatar.** A disc with the sender's initial at 13/600, in one of four pairs of tint and a deep ink of the same hue, picked by a stable hash of the address. Light: `#d3e5dc`/`#2e5e4e`, `#f1d9dc`/`#7a1f2b`, `#dfe6cf`/`#4f552d`, `#d2e2f3`/`#1b558f`. Dark: `#1f3b31`/`#a6d8c4`, `#46242c`/`#efb9c0`, `#323a20`/`#d0d7a4`, `#203a57`/`#b9d6f5`. No edge. Saturated discs are not allowed. The user's own accounts can have a photo in its place, cropped to a centred square, wherever the account is drawn. A sender's photo or a company's logo takes its place only as Photos allows; by default nothing is looked up online.
- **Sent and Drafts** name who the message went to in place of the sender, with their avatar. Search results keep the sender.
- **Drafts kept only on this computer** (the server has no copy of them: those to be encrypted, and the others until their save gets there or when the server refused it) stand among the others in Drafts by when they were saved. A comfortable row ends with the chip `On this computer`; a compact one has a `mute` monitor glyph before its time. An account with no Drafts mailbox has them under `Local drafts`, after Scheduled, with its total; the row shows only while there are some or it is open.
- **Unread.** The sender and subject are at 600 in `ink`, and the time is in `ink`. An 8 px `unread-dot` sits in the dot lane.
- **Read.** The sender and subject are at 400 in `ink`, and the time is in `mute`.
- **The snippet** is 13/400 `mute` on one line with an ellipsis, in the room the subject leaves; under 56 px of it, it is left out.
- **The time** is 12 px with tabular figures, right-aligned in a fixed slot; the star of a flagged thread sits before it and never moves it.
- **Label chip.** 11/500, 20 px tall, 4 px radius, on `chip` (or `label-n` for user labels) in `ink`.
- **The thread count** is a `mute` "3" at 12 px after the sender, never "(3)" in `ink`.
- **States**, each distinct:
  - hover: `active` fill, and three 28 px buttons over the time (Archive, Delete and Snooze, or what fits the folder), which act on that row alone;
  - open (the cursor): `sheet` fill with a 1 px `line` edge, `cta` while the list has the focus;
  - keyboard focus: the open row's edge at 2 px in `cta` once a key was pressed, drawn over the row so nothing moves;
  - checked (multi-select): `selected` fill, with a check replacing the avatar, or in the dot lane of a compact row. Neighbouring checked rows join into one block, rounded at its ends. The pointer over an avatar shows an empty check to click.
- **Rows are 12 px round**, 8 px from the column's sides, with no rules between them.

## Reader

- **Toolbar (48 px)** over the reader, with labelled 32 px ghost buttons in groups split by 1 px rules: `Archive` `Delete` `Junk` | `Snooze` `Move` | `Label` `Mark unread`, then `⋯` ("More") with what is done less often: `Print…`, `Print conversation…` in a thread, `Save as PDF…`. A button that shows its label has no tooltip while it is enabled. `Junk` is always an icon, so the labels fit at 1280 px, and becomes `Not junk` in the Junk mailbox. In Trash, `Delete` becomes `Delete forever` and the list header has `Empty Trash`; both ask first, since neither can be undone. Below 1280 px the groups collapse to icons, keeping their tooltips; where one pane is shown, only below 808 px. Both widths grow with the text size, and in another language than English by what its labels need beyond the room they have at these widths, so `⋯` always shows. A disabled button says why in its tooltip.
- **Header.**
  - The subject at 22/600, with the star at the end of its line. Its folder follows as a `chip` only where the list doesn't say it, as in a search.
  - Below the subject:
    - a 40 px avatar; a click on it opens the sender's card, which says where a photo came from (see Photos);
    - the sender name at 14/600 and the address in `mute`;
    - "to me" or the recipients in `mute` below the name;
    - the date right-aligned in `mute`: "Today, 08:49".
  - Unsubscribe is a quiet text button next to the sender.
- **Sender line**, once who the mail is from was checked, under the sender: how far the sender is known, the whole address, and the domain that signed for it. "Verified key" and "Known sender" are in `ok` with a seal glyph; "Domain confirmed", "Sent automatically" and "Domain not confirmed" in `mute` with an info glyph; "Not as you know this sender" and "Probably forged" in `error` at 500. Its tooltip says what DKIM came to, and that SPF isn't checked locally. The user's own mail has none, unless it is forged.
- **Trust line**, only for encrypted or signed mail, under that. It reads "Encrypted · Signed by Alice", in `ok` with a seal glyph. A failed signature is in `error` at 500, and a "key not verified" state is in `mute` with a warning glyph and a `Review key` button on the same line. When none of the user's keys opens a message to a Homebase account, the small outline button `Get the new key from Homebase` is under the line; it reads "Asking Homebase…" meanwhile, and a second click starts over.
- **Column.** Everything in the reader starts at one left edge, 36 px in, under the toolbar's first icon. The column is at most 836 px wide, its sides included, and stays at the left of a wide window.
- **Body.** 15 px, 1.7 line height, max 640 px (about 70 characters). Mail that sets its own colours sits on a white card, 12 px round with a 1 px `line` edge, which reaches 12 px past the column so its text keeps the column's edge.
- **Thread.** The other messages of a thread fold to 56 px lines, split by 1 px `line` rules: avatar, sender at 500 (600 unread), how it starts, and when. Earlier ones come between the subject and the sender, later ones under the body. Over four messages, only the first and the last two are listed, around "3 more messages".
- **Several checked.** Beside the list, the checked rows take the reader's place: "3 messages selected" in the subject's style over one 52 px line each, with an ✕ that unchecks it. The toolbar stays and acts on all of them.
- **Note bar.** One 28 px line over the body, without a fill. On the right, for HTML mail, Original / Simplified as a two-option segmented control, and before it the toggle for quoted text.
- **Remote-content bar.** At the left of the note bar: "Images blocked · Load · Always for this sender", in `mute`. It shows only when there is something to see: tracking pixels are dropped, never offered. Beside the toggle for quoted text the last is `Always`. A settings glyph at its end, "Choose for all mail in Settings", opens Settings › Inbox. With `Always load` there, remote content loads without the bar, which comes back for a message whose images were blocked with `i` or failed. Junk and encrypted mail load nothing with either choice.
- **Junk banner.** One line above the attachments of mail in Junk or marked junk, 28 px on `field` in `ink`: "This looks like junk · Not junk". Its images never load.
- **Reply.** A fixed 60 px bar at the foot of the reader, with a 1 px `line` over it only while more of the message is beneath: `Reply` (outline), `Reply all` and `Forward`. Mail in Drafts has `Edit draft` (outline) instead, and opening it with Return or a click goes straight to compose.
- **Attachments** below the body: one row of equal chips, previews inside, risky files flagged.
- **Invitation.** A meeting invitation shows as a card over the note bar, 12 px round with a 1 px `line` edge and no fill, at most 640 px wide.
  - On the left a 48 px calendar leaf: the month in `mute` on `field`, the day at 22/600. Beside it the title at 16/600, when it is in the reader's time zone in `ink`, then how it repeats, the place and "Organised by Marek Dvořák, 3 guests" in `mute`.
  - What needs care stands in one line each, with a glyph: "This meeting is cancelled." (its time struck through), "The meeting changed after this message. Answer the newest invitation to it.", a sender who isn't the organiser. None of it is in `error`.
  - "Your answer goes to marek@choir.example" stands over the answers, before one is given: `Accept` `Maybe` `Decline`, all outline, as no answer is suggested. The one given has a tick and an `active` fill, and the line reads "You accepted. A new answer goes to …". `Open in calendar` follows as a ghost button. An answer gets the undo-send toast.
  - A message a newer one replaced, a cancelled meeting, and one the user isn't a guest of or organises have no answers. The calendar file isn't listed among the attachments while the card shows.

- **On paper** ([pages](design/print-pages.webp)). `Print…` (Ctrl/Cmd-P) opens the system's own dialog, `Save as PDF…` asks for a file. Dark text on white whatever the theme, on A4 or Letter as the system has it: the subject, then From, To, Cc and Date, the body as the reader shows it, scaled down when it is wider than the page, and the names of the attachments. No line and no picture is cut between two pages. A conversation prints its messages in order from every mailbox, the user's own replies too, but no drafts and nothing deleted or in Junk that isn't in the open mailbox; the history a message quotes at its end is left out only when the message it answers is printed above it, and never under an Outlook header or an "Original Message" line, where answers can stand between the quoted lines. Remote images stay off the paper. Encrypted mail asks first: "This message was encrypted. The paper won't be: anyone who finds it can read it."

## Inbox tabs

![The tab strip over the list](design/tabs.webp)

One strip of 36 px over an Inbox's list, one tab per category: Primary, Updates, Promotions, Social and Forums, and the user's own (owner, 25 Dec 2026). Every tab can be renamed; every one but Primary can be moved and hidden; the user's own can be deleted.

- **Strip.** 14/500 labels, the active tab at 600 in `ink` over a 2 px `cta` underline. A 28 px `+` ("New tab" as its tooltip) stands at the right end. Tabs that don't fit go into "n more" before it: a menu of them with their unread counts, then `Edit tabs…`. The active tab is always in the strip; picked from the menu, it takes the place of the last one shown. With only Primary left there is no strip and no `+`, and `Inbox tabs…` in the list's `⋯` menu is the way back.
- **Right click** on a tab, or the context-menu key on it: `Rename and rules…`, `Hide`, `All tabs…`. Primary has no `Hide`.
- **Which tab.** The first tab that takes a message wins, from top to bottom, and what none takes stays in Primary. A new tab starts right under Primary, so its rules come before the built-in ones. A message the user moved stays where they put it.
- **Editor** ([picture](design/tabs-editor.webp)). `+`, `Rename and rules…` and `Inbox tabs…` open it in the reader's place, titled "Inbox tabs" at 22/28, with `Done` at the top right; Esc is `Done` too. Every change saves itself. Rows are 48 px over 1 px `line` rules: a grip, the name with a `mute` 13 px line of what it takes, its count, an eye to hide it, a chevron. One row is open at a time.
  - Open, the name is a field, and under "A message comes here when any of these is true." are three fields that take chips: `From` (a person, an address or a domain), `Subject has` (words) and `Mailing list` (its list address). An empty tab with no rules says "Add a rule, or drag a message onto the tab."
  - `Learn from what I drag here`: "Merle learns from the messages you move here and sorts the next ones like them. This stays on this computer." It is on for a new tab.
  - `Delete tab…` in `error` is there only for the user's own, with "Its messages go back to Primary." beside it, and asks first in a dialog that names the tab.
  - Order: drag the grip, or Alt-↑ and Alt-↓ on a focused row. Primary has no grip and stays first.
  - While a row is open the list beside it is the live preview: the messages of the Inbox that tab takes now, each with a `chip` naming the rule that caught it ("list", "Théo", "rehearsal"), under "5 messages in your Inbox belong here". None: "Nothing in your Inbox matches yet." Where one pane is shown there is no preview, only the count.
  - A name already used, or an empty one, is refused under the field and the old name is kept.
- **Moving a message** ([picture](design/tabs-drag.webp)). A row dragged over the strip gives the tab under it a 2 px `cta` edge and an `active` fill; dropped, that thread moves, and the toast says "Moved to Choir" with `Undo` and `Always from Marek Dvořák`. The same is in the row's menu and the palette (`Move to Choir`). "n more" opens while a row is held over it.

## Photos

**The user's own** (owner, 25 Dec 2026).

![The photo dialog](design/photo-dialog.webp)

- **Asking once.** An account without a photo has a 16 px plus badge on its circle in the top bar, and its menu has one line under the account ([picture](design/photo-nudge.webp)): "People you write to see a “B”. You can give them a photo." with `Add a photo` and `No thanks`. `No thanks` removes the line and the badge for that account for good. Setup's last page offers `Add a photo` too, under everything else.
- **Dialog** "Your photo", 480 px wide, the same one from the badge, the account menu, Settings › Accounts and setup. A 168 px circle is the drop target ("Drop a picture here"), over `Use my Gravatar` and `Choose a file…`. A picture picked can be dragged in the circle and zoomed with a slider under it (arrow keys do both), then `Use this photo`. The two problems are said under the circle: "That file isn't a picture Merle can open." and "There is no Gravatar for bea@example.org." with `Try again` when the site couldn't be reached.
- Gravatar is asked only on that click, with "Looking for a Gravatar sends a code made from bea@example.org to gravatar.com." under the button before it.
- **A Google account's photo** (owner, 25 Dec 2026) shows by itself after the sign-in. It comes from Google, asked with the permission for name and photo that the sign-in page asks for beside mail: once after the sign-in, then at most once a day. The name fills the account's empty name with the first sign-in Google answers; one the user emptied after that stays empty. Google learns nothing new by it: it has the photo already and sees the same app sign in for mail. Without that permission, or without an answer, mail works, the letter shows and nothing is said.
  - A photo the user chose, or removed, stays that way, whatever Google has.
  - The dialog of a Google account has `Use my Google photo` before `Use my Gravatar`. It replaces what the user chose, and opens Google's page when the permission is missing, as it is for an account signed in before Merle asked; the button reads "Waiting for Google…" meanwhile.
  - With a photo from Google the same button is `Change it on Google`. It opens the account's personal info page in the browser, because Google lets no app change the photo, and Merle asks for it again when the user comes back.
- Merle never uploads a photo. Where others see it is said in Settings › Accounts.

**Senders'** (owner, 25 Dec 2026).

![Photos of senders in the list and the reader](design/senders-photos.webp)

- **Off by default.** As Merle comes, only a photo inside a key the user has shows, and nobody is asked. Settings › Inbox has two wider choices that ask Gravatar, each with what Gravatar learns, and a separate switch for company logos.
- **Asked once** (owner, 25 Dec 2026). After the first account is added, and once for a profile that already has accounts, a 480 px dialog asks "Show photos of people who write to you?": the three choices of Settings › Inbox with what Gravatar learns from each, `Only from their keys` preselected, and `Use this choice`, which has the focus. Esc counts as `Only from their keys`, and it never comes back. A profile that already chose a wider one isn't asked.
- Junk is never looked up, in the Junk mailbox or marked as junk, whatever the choice.
- One lookup per address per month at most, kept in the encrypted store with a size limit; an address without a photo is remembered as such. A photo comes in where the letter was, at the same size, with no fade; a failed lookup says nothing.
- A company's logo is a 36 px rounded square (8 px), never a circle, so it isn't taken for a person.
- The order is: the user's own account photo, the photo in the key, Gravatar, the letter.
- **Sender's card.** A click on the avatar in the reader opens a 320 px popover: the photo at 56 px, name, address, and one `mute` line, "Photo from gravatar.com" or "Photo from their key". A photo never proves who wrote, and nothing in the app says so or places it in the trust line. Last comes `Add to contacts`, or "In your contacts"; junk has neither.

## Contacts

The address book stands in the place of the mail, with the sidebar kept and its row `active`.
- **List.** The header says "Contacts" over the count ("10 people", or "Syncing…"), with `+` for a new one and `⋯` for `Import from a file…`, `Export all…` and, where an account syncs them, `Sync now`. Under it a search field, which `/` focuses. Rows are those of the mail: the avatar, the name, and the first address in `mute`, or the phone or organisation without one.
- **Sheet.** The photo circle at 88 px, the name at 22/600 over the organisation, and `Export…`, `Delete` and `Edit`. Then the addresses, each with `Write` and one line about its key when Merle keeps one ("Encryption key: Checked"), the phone, the notes, and where the contact is kept.
- **Form.** In the same place: 40 px fields, one for each address with `Add another address`, then `Save` and `Cancel`, which stay in view while the fields scroll. An address that isn't one is said over the buttons, with its field edged in `error`.
- `Delete` asks in a dialog that says whether the contact goes from the server too. Esc goes one step back: out of the form, to the list, out of the search, to the mail.
- Without contacts the sheet is a quiet page, "Nobody here yet.", with Archive's towers, `New contact` and `Import from a file…`. A sync that stopped is a strip under the header with `Try again`.

## Compose

![The compose panel beside the message](design/compose-panel.webp)

A new message opens in a panel over the window, so the message beside it stays readable (owner, 25 Dec 2026). Not a system window.

- **Place.** Bottom left, over the sidebar and the list: 600×472 px, 16 px from the left and 8 px from the bottom, `sheet` with a 1 px `line` edge, 16 px radius and the shadow of what floats. Its top strip drags it to the bottom right corner (540 px wide, 16 px in), and back; dropped, it goes to the nearer corner and stays there next time. The keyboard does the same from the palette (`Move compose to the other corner`). Where one pane is shown it is always bottom right, at most 560×440 px ([picture](design/compose-panel-900.webp)).
- **Large** ([picture](design/compose-large.webp)). 880×700 px in the middle over the scrim, its text column 640 px; 16 px in from the edges of a smaller window. Esc goes back to the panel, not further.
- **Top strip (44 px, `field`).** The subject, or "New message" until there is one. On the right: minimise, large and close, 32 px ghost icons with tooltips. Close keeps the draft, as Esc keeps it.
- **Several drafts** ([picture](design/compose-drafts.webp)) are tabs in the strip, 36 px high, each with its subject and a ✕ on the active one; one panel, never two. What doesn't fit is "n more". The same draft opened again goes to its tab. Ctrl Tab and Ctrl Shift Tab go through them, with Ctrl on macOS too.
- **Minimised** ([picture](design/compose-minimised.webp)). Esc in the panel, or its button, folds it to a 44 px strip under the list, 8 px from the bottom and at most 376 px wide, with up to two drafts and "n more". The list ends above it, so it covers no mail, and a toast stands above it. A click on a draft opens it, and F6 goes to it. Focus goes back to the list, or the reader if it was there.
- **Reply** ([picture](design/compose-reply.webp)). Reply, Reply all and Forward open under the message shown, 300 px high at least, with the original above it. A pop-out icon at its top right moves it to the panel, and ✕ keeps the draft. Going to another message takes the reply to the minimised strip.
- **Fields.** Rows of 44 px: From, To with `Cc Bcc` as text toggles at its right, Subject. From shows once there are several accounts, or several addresses to send from: then it is a ghost button (`Ctrl Shift F`) with a menu of the account's addresses. A reply shows them as one line ("To Inès Laurent") until focused.
- **Body.** Borderless on the sheet, 15 px, with the caret as the only focus cue: no ring around the whole body. The signature the message goes out with stands under it in `mute`, read only. Bold, italic, links, lists, quotes and images show as they will be sent, never as markers. A list's marks hang in `mute`, with its text 24 px in.
- **Bottom bar (56 px).** `Send` (filled `cta`, with a split arrow for Send later), attach, formatting, then the encryption state in words beside its lock, "Encrypted" in `ok` or "Not encrypted" in `mute`; it is the toggle, and its tooltip says why when it can't be turned on. On the right, "Saved 08:52" in `mute` and Discard. Formatting opens as a row over the bar.
- **Spelling.** A misspelt word in the subject or the text gets a 1 px wave in `error`, a straight line being a link's, once the caret has left it. Its menu (right-click, the menu key or Shift F10) has up to five corrections, then `Add to dictionary` and `Ignore`, then the usual Cut, Copy and Paste. The formatting bar has `Spelling: English (US)` before `Plain text`, for this message alone. It offers the dictionaries installed, and says `Spelling: Off` when the language set has none; with none installed it isn't there.
- **Where it opens** is a choice in Settings › Compose: beside the message, in the right corner, large, or in the reader. "In the reader" is a pane over the reader with the same fields and bar.
- **Focus.** The panel isn't modal: Tab stays in it, F6 goes to the list and the reader and back, and the list's keys don't act while its fields have the focus. Large is modal.
- **Send.** The panel closes, and one toast at bottom centre says "Sending in 9 s" with `Undo`, which becomes "Sent" or "Queued, will send when online". Undo opens the draft where it was. Never two toasts for one action.
- **Problems** are said over the bottom bar, in the panel: one line and its button. A refused recipient is marked in its field. When a save failed, the bar says "Not saved" in `error` in place of the time, and close asks first.

## Calendar

The calendar is the same app as the mail: the same frame, sheet, sidebar, type and buttons. A `Mail | Calendar` control at the top of the sidebar, over Compose, switches between them; it comes with the calendar, and Compose is then 36 px high. Its views, colours, states, editor, reminders and the invitation card with the day beside it are in [design/calendar.md](design/calendar.md), with pictures. It is not built yet (#971 and the issues around it).

![The calendar, week](design/calendar/week.webp)

## Settings

It opens in the sheet, with the shell kept and the sidebar replaced by the settings areas, as **one view per area** (owner, 25 Dec 2026): Accounts, Appearance, Inbox, Rules, Notifications, Compose, Encryption, Agents, About. `Back to mail` stands in Compose's place, and Esc goes back too. The area's name is the view's title at 24/600.

**Every view opens on the thing itself**: the mail window, the notification, the key, what agents can do now. Its choices follow, then its switches.

- **Column.** One, at most 720 px, 56 px from the sheet's sides and 36 px from its top (28 and 32 px below 1000 px of window width). Appearance and About are two columns. Sections have a 16/500 title, stand 40 px apart, and have no box around them.
- **Rows** split by 1 px `line` rules, at least 56 px: the name at 14/500 over one 13 px `mute` line at most, the control at the right end. Descriptions say what happens, never what the name already said.
- **Rows that open** (accounts, keys, tabs) have a chevron at the end, and one is open at a time. Return and Space open and close them.
- **Choosing.** Radios (16 px) when each choice needs its own line of explanation; tiles when a picture explains it, the chosen one with a 2 px `cta` ring; otherwise a 32 px button with a menu. ↑ and ↓ move in a radio group and in tiles. Toggles are 28×16, `cta` when on.
- **Text fields** are 40 px with their label at 14/500, 8 px above.
- **One save model.** Every control saves itself and shows "Saved" in `ok` beside the view's title for 2 s. A save that fails puts the control back and says why under it, in `error`. Server and password forms are the exception, a page with one Save, and so is an identity's form, since an address counts once it is whole.
- Fingerprints and keys are in monospace.
- **Widening asks, narrowing doesn't.** A choice that lets an agent do more, or tells another company more, says in words what it adds.

**Accounts** ([picture](design/settings-accounts.webp)). A 72 px row for each: a 40 px avatar, the name and address, when it was last updated. An account with trouble says what stops it and since when on a line of its own ("The server refused the password on Wednesday") with its fix as a small outline button (`Update password`, `Sign in again`, `Try again`), open or not. Open:
- the photo at 88 px, `Name others see`, and `Change photo…`;
- a `field` band, "Email carries no photo, so each person's app looks for one.", with two circles as others see them: `Apps that ask Gravatar`, `Everyone else`. A circle is the photo only where Merle knows it is there, and the letter otherwise;
- `On Gravatar` ("Found for this address. Change it at gravatar.com.", or "Not found." or "Not looked up yet." with `Look now`). Merle puts no photo in the user's key: Autocrypt has no room for one and public key directories strip it (`docs/PRIOR-ART.md`, "Photos inside OpenPGP keys");
- `Contacts` ("Keep your contacts in step with this account's address book." with `Sync contacts`, then "In step with mail.example.org. Last synced 08:52." with `Stop syncing` and `Sync now`). The field for a server of its own shows only once the usual one has no address book. An account signed in with OAuth has no such row;
- `Servers and password…`, `Test the connection` with how it went under it, and at the end `Remove…` in `error`, which asks in a dialog that names the account, with a solid `error` button;
- who tells the user who the account's mail is from, nobody at first: a server that seems to check it, with `Trust it`; and folded behind `How senders are checked`, the switch `Look up signing keys`, which says that the network learns whom they get mail from, and the names of the servers trusted, as chips.

`Add account` and `Import mail…` are the last rows.

- **Dialog** "Import mail", 480 px wide, the same one from Settings, the command palette and files dropped on the window ("Drop to import mail"). It goes through four steps in place: what it reads, with `Choose files…` and `Choose a folder…`; "Looking for mail…" with the count so far; the folders found with their counts, over `Import 1,234 messages`; a bar with "Importing 312 of 1,234". Escape and `Cancel` stop an import, and the dialog stays to say what came in. The end names every message that couldn't be imported, up to 100. It never opens a folder or a message by itself.
- The folders stand in a sidebar group of their own, Imported, after the accounts. Its Archive, Junk and Trash show once they hold mail. The palette says where they are: `Go to Inbox – Imported`. Images in imported mail wait for `Load` in every message: the bar offers no `Always for this sender`.

**Appearance** ([picture](design/settings-appearance.webp)). On the left, 360 px: theme tiles two by two (System, Light, Dark, Dusk; 92 px high, 12 px round, each drawn in its own colours), Colour as three discs with names, Rows as two 56 px tiles (Comfortable, Compact), Text size as a slider of five steps (Smaller, Default, Larger, Large, Largest; it scales the app's text and rows, and mail with it), Language as a button with a menu (System default, then each language by its own name, with "· Beta" after one nobody who speaks it has read; a change shows at once; a beta language in use says so in a line under it, with the link `Correct a text`), and `Show keys on buttons`. On the right, the mail window at about 70% with the settings in force, running off the sheet's right and bottom edges; it is sample mail, can't be clicked and is hidden from screen readers. Below 1000 px it stands over the choices, 236 px high, and the theme tiles go four across ([picture](design/settings-appearance-900.webp)).

**Inbox** ([picture](design/settings-inbox.webp)).
- The tabs, as in the tab editor; opening a row there goes to it.
- `Write tabs to the server`, off: "Adds a keyword to mail Merle sorts from now on, for your other mail apps." The user's own tabs aren't written.
- Photos of people who write to you, as three radios beside three sample rows that follow the choice:
  - `Only from their keys`: "Nobody is asked. This is how Merle comes."
  - `Also ask Gravatar about people you've written to`: "Gravatar can tell that you know them."
  - `Also ask Gravatar about everyone`: "Gravatar can tell who writes to you, and when."
  - Under them: "Merle sends a code made from each address, once a month. Gravatar can match it to addresses it already knows. Junk is never looked up."
- `Pictures in mail`, two radios, for the reader only; agents and `merle serve` never load anything:
  - `Ask for each message`: "Senders can't see that you opened their mail. This is how Merle comes."
  - `Always load`: "Senders can see when you open their mail, and your IP address." It applies at once, to the open message too. Senders allowed before are kept for when the user goes back to asking.
- `Logos of companies`: "Asks the company's own domain, only when its mail proves it came from there." Off by default.
- `Senders you know`, the last first: the address over how the user knows them and since when ("You wrote to them · since 3 December"), with `Remove`, and a field to add one. Five show; the rest scroll.
- Junk mail: the filter on this computer, and trusting the server's; per account once there are several.
- `Wait before downloading`, with its size.

**Rules** (#163). "New Inbox mail goes through these from the top down, while Merle is running." Then a list per account, titled with it once there are several.
- A row for each rule: its name over what it looks for and does ("From contains “invoice” · move to Receipts"), a toggle, and a menu with `Edit`, `Move up`, `Move down` and `Delete…`, which asks in a dialog. A rule whose folder is gone says "Its folder is gone" and does nothing until it is given another.
- `Add rule` stands under the list, and beside it, once a rule is on, `Run now on` with a menu of the account's folders. What a run did is one toast with `Undo`; a run that changed nothing says so.
- `Edit` and `Add rule` open the form in place, with one Save, since a rule counts once it is whole: the name, the account when there are several, `When` (all conditions or any of them) and `Do this`. A condition or action is a line of menus and a field that wraps when it is narrow, with a remove button at its end.

**Notifications** ([picture](design/settings-notifications.webp)).
- `What it shows`, three radios: `Sender and subject` ("An encrypted message shows only its sender"), `Sender only`, `Only that mail came`. Beside them a 372×200 desktop with the notification as it would look and the number on the icon.
- `Which mail`, a row per account: `All new mail`, `Primary only` ("Not Updates, Promotions or other tabs"), `Nothing`.
- `Quiet hours`: a switch, and a 36 px track from noon to noon whose band has two handles, moved by the pointer or in steps of 30 minutes with ← and → ("22:00 to 08:00" stands in it). "Mail keeps arriving. At 08:00 one notification says how much." `All day on Saturday and Sunday` is off by default.
- `Sound` (`For mail from people`, `For all mail`, `Never`), `Number on the icon` (`Unread in Primary`, `All unread`, `No number`), and keeping Merle running when the window closes.
- `Pause until tomorrow` stands beside the title; paused, it is `Resume`, and the title's line says until when.
- When the system is known to block them, a 36 px `field` strip says "This computer doesn't let Merle show notifications." with `Open system settings`. When it can't be known, nothing is claimed.

**Compose** ([picture](design/settings-compose.webp)). `New messages open`, four tiles (`Beside the message`, `In the right corner`, `Large`, `In the reader`); `Replies` (`Under the message`, `In the panel`); `Plain text`; `Spelling`, a menu of the languages the computer has a dictionary for, `System` first and `Off` last, whose note names the package to install when the dictionary is missing; and Identities last: under each account's name, when there are several accounts, a row for each address it sends from (its name and the start of its signature under it, a `Default` chip, a `⋯` menu to edit it, make it the default or remove it) and `Add identity`. The form takes the row's place.

**Encryption** ([picture](design/settings-encryption.webp)).
- A row per account with its state in words: `Backed up on 3 December`, `Not backed up`, `Expired on 1 December`, `No key`. The first one that needs something is open, else the first.
- Open, the key is a `selected` card, 16 px round, padding 20×24: name and address, the fingerprint at 16/26 on two lines of five groups, Created, Expires and Backup, and its state at the top right (`In use` in `ok`, `Expired` or `Can't encrypt` in `error`). Fine `cta` waves run off its right side; they stand for nothing and carry no meaning.
- Under it one line on what to do next and its button: `Back up…` first until there is a backup, `Extend for two years` when it has expired or does within 30 days, then `Copy public key` and `⋯` (`Save public key…`, `Set an expiry…`, `Use another key…`). `Revoke…` joins the menu once Merle can revoke.
- "Backed up" means the backup file was written, on that date. Merle can't know that it is still there and doesn't say so.
- No key ([picture](design/settings-encryption-new-key.webp)): "With a key, people can send you mail only you can read, and check that yours is from you." with `Create a key` and `Use my own key…`.
- `Other people's keys`: a find field (240 px) and a row each with `Checked`, `Not checked`, `Sent a new key` or `Certificate` (S/MIME). Those that need something come first, then six, then "Show all 214". Open, a new key stands beside the old one, fingerprint over fingerprint, with `It matches, use the new key` and `Keep the old one`; "Compare them with Hugo on the phone or in person." Never by mail.
- `Encrypt when everyone has a key`, `Look for missing keys` (with whom it asks), `S/MIME certificates` with `Import…`.

**Agents** ([picture](design/settings-agents.webp)). ADR-0008's rules stand: off by default, sending always asks, an agent writes only to the people listed.
- A `field` card, 16 px round, says at 18/28 what agents can do now, from the settings in force: "Agents can read **both accounts**. They can write drafts to **4 people**. **Nothing is sent without you.**", with the switch at its right. Off, it says "Agents can't see your mail." over `Let agents in`, with a sample of the approval card below. Turning agents on for the first time leaves every account at Nothing, and so does adding an account; switched off and on again, each keeps its level.
- Before the accounts, in plain words: "What an agent reads goes to the company that runs it, under that company's terms. An agent that runs on your own computer keeps it there." `Open encrypted mail` says that the decrypted text goes to the same company.
- The first time the user gives an account a level above Nothing, a dialog names the account and what will be visible, with `Let agents see it` and `Cancel`; it asks once for each account.
- A 60 px row per account under four columns, `Read`, `Draft`, `Ask to send`, `Change`: a `cta` check or a `mute` dash, and the same in words under the address ("Read and draft, 1 kind of change"). Open, four radios:
  - `Nothing`: "Agents don't know this account is here."
  - `Read only`: "Search and read, without Junk and Trash." It is `Read` once a change is ticked.
  - `Read and draft`: "Also write drafts, only to the people you list below."
  - `Ask before sending`: "Also ask to send. You read and approve each message first."
- A lower level applies at once. A higher one waits ([picture](design/settings-agents-widen.webp)): a `selected` strip under it says what it adds, "Agents will also be able to write drafts to 4 people and ask you to send.", with `Allow` and `Cancel`; nothing changes before `Allow`, and leaving the page is `Cancel`.
- `Folders, encrypted mail and changes`, closed: which folders (Junk and Trash hidden until the user shows them), `Open encrypted mail`, and each kind of change with its own checkbox, all off. No level turns any of them on. Going below `Read and draft` clears the changes, and `Nothing` clears encrypted mail and the folders shown against their default too. A folder the user hid from agents stays hidden.
- A message waiting for the user is a strip under the card: "my-agent asks to send a message to Marek Dvořák" with `Read it`, by the name the agent gives. Merle's own text, demo mail and pictures name no agent product: any of them can connect (owner, 25 Dec 2026).
- `People agents may write to`: chips and a field. Empty: "Agents can't write to anyone."
- `Lately`: the last three lines of the activity log and `Show everything`. "The names are what agents call themselves."
- `Let agents attach programs and scripts`, off, and `Connect an agent` with `Show how…`.

**About** ([picture](design/settings-about.webp), [dark](design/settings-about-dark.webp)). Le Pont-au-Change over the sheet's top, 248 px high, day or night as the theme; on its sky the mark (52 px), the wordmark and the tagline at 16/24. Below, on the left: `New in this version` (at most three, a line each) with `All release notes`, `About Merle` (the licence, the source, where the mail is kept) and `Copy details for a report`, which copies the version, system, channel and renderer and never an address, a server or a path. On the right (380 px): the version and what is known of updates with one button (`Check now`, `Restart to update`, `Try again`), which versions you get as radios, `Update by itself`. The prints' credit is last. Without notes for this version, `New in this version` isn't there.

**macOS app menu.** About Merle opens the system's About panel (icon, name, version, tagline, licence), never Settings. Check for Updates… answers in a system dialog. Both leave the window's screen as it is, so neither skips the onboarding (owner, 24 Dec 2026).

## Adding another account

Adding an account to those there is a page on the sheet, with the top bar and the sidebar kept, not a dialog (owner, 24 Dec 2026). It is a 440 px column, 56 px from the sheet's left and 80 px from its top, under a quiet way back that names where it leads ("Mail", "Accounts", "Address"); Esc goes the same way. Each page asks one thing, its title in `view title`. Beside it, from 1200 px wide, sits one small etching: the arches of Meryon's *Le Petit Pont* in `cta` ink, with no caption. A page with the server fields has no etching. Text fields are `field` with a 10 px radius and a 2 px edge, `cta` while typed in and `error` when wrong: 52 px where the page has one, 40 px in a form. Buttons are 40 px, 24 px below; a busy one turns `field` with `mute` text ("Looking up…").

1. **Which address?** The field, "Merle looks up only the part after the @.", `Continue`. An address without an @ stays as typed, with what is missing under it. Under a rule, Homebase: one `mute` line on what it brings, and the small outline button `Use Homebase`.
2. **Sign in to example.org.** The address with its avatar, the servers found and `Change`, which opens their fields; then the app password and `Sign in`. A refused password is kept and stays selected for typing over, with the server's name in the error. A server that can't be reached, or whose certificate doesn't pass the check, is said in a card above the password with `Details`, and the button becomes `Try again`; nothing skips the certificate check. Servers found over plain HTTP or guessed from DNS are listed in such a card with a checkbox to tick before anything is sent. When nothing was found, the page is a form: the incoming server beside SMTP, an error under both columns. Over the incoming server's fields a segmented control picks IMAP or POP3 for an account being added; a saved one only names its protocol. The SMTP server is signed in to as well, sending nothing: what it refuses opens the fields and is said under its own, and one that can't be reached for now also offers `Add anyway` (`Save anyway` for a saved account) while the form stays as it was checked.
3. **Sign in with Google** (or Microsoft, in a build with its client). One paragraph and the provider's own button; while the browser is open it reads "Waiting for Google…" without the logo, with `Cancel` beside it. The answer arrives at this computer, and the tab then opens `https://merle.email/signed-in` or `/sign-in-cancelled`: fixed addresses with nothing of the sign-in in them.
4. **ada@example.org is in Merle.** The first sync at its true ratio (see First sync) and `Open inbox`, focused. Under a rule, encrypted mail: `Create a key`, or `Use my own…` in Settings › Encryption; then the letter circle with `Add a photo`.

**Which Homebase?** follows `Use Homebase` in place of pages 2 and 3, and Esc leads back to the address. It asks one thing, the identity's domain, and `Continue in browser` opens the identity's own page. The button then reads "Waiting for Homebase…" with `Cancel` beside it, and "Setting up…", which can't be left, once Merle is approved. A name that isn't an identity or can't be reached is said under the field; a refusal and email that isn't set up, above the button. Each says what to do next. Page 4 then says under its rule what Homebase set up, whether the mailbox is encrypted and how many keys were imported, in place of `Create a key`.

**The provider's button** is one component wherever a browser sign-in starts, and follows the provider's rules over ours: Google checks them before it verifies the app. It is 40 px high and reads "Sign in with Google" or "Sign in with Microsoft" in Inter 14/500, with the official logo in its own colours at 20 px (Microsoft's 21) on the provider's own fill and edge, never on `cta`. Hover and press tint the fill with the label's colour; the focus ring is ours. The logo appears only with that label. Colours are in `crates/app/src/theme/sign_in.rs`, sources in `THIRD_PARTY_NOTICES.md`.

`Edit account` and `Update the password` are the same pages without the etching. They belong to Settings › Accounts and lead back there. A page can't be left while a password is being checked, only while the browser is open.

## Keys

![The keyboard sheet](design/keys-sheet.webp)

- **The sheet.** `?` anywhere but in a text field, and `Keyboard` in the palette and the menu, open a dialog of three columns, 860 px wide and at least 32 px from the window's edges: Move around and Anywhere; With a message; Write. It lists what the command table holds for this platform (Ctrl or ⌘), so it can't differ from what the keys do. `Show keys on buttons` is at its foot, the same setting as in Appearance. Esc closes it and the focus goes back.
- **Tooltips** name icon-only buttons, say why a button is disabled, or complete a shortened text. A button with its label in view has none.
- **With `Show keys on buttons` on**, tooltips end in the key (`Archive  E`) and labelled buttons have one with it, Compose shows `C`, the search field `/`, and toasts `Ctrl Z` after `Undo`.

## Onboarding

The first launch is an onboarding, not a form (owner, 23 Dec 2026). It sits on `frame`, with etchings by Charles Meryon of Paris (public domain; credits in `docs/brand/BRAND.md` and Settings › About): a night print in Dark and Dusk, an Aegean-ink print in Light. The night prints have warm lights in their real windows, lamps and reflections only; that amber is never a UI colour. On macOS the etchings run under the transparent title bar, so content keeps at least 64 px from the top and nothing interactive sits in the top-left 80×48 (the traffic lights). It works down to 900×700.

1. **Welcome.** The Pont-au-Change etching fills the window (cropped to cover, anchored at the bottom and 60% across). Over its sky, 96 px from the left and 112 px from the top, at most 560 px wide: the mark (52 px) beside the wordmark; "Open code. / Sealed letters." on two lines at 56/600 (`display`); one 18 px line, "All your mail in one fast inbox, encrypted on this Mac. Agents read it only where you let them." ("this computer" off macOS); one pill button, `Get started` (48 px, `cta`), focused so Return goes on, with a `mute` "or press Return" key hint. The picture carries no caption (owner, 24 Dec 2026). Below 1000 px wide the crop moves to halfway across, so the towers stay clear of the text.
2. **The step shell** holds the next four steps: a 600 px left column (padding 64 top, 96 left, 72 right) and an art panel filling the rest, inset 8 px with a 16 px radius, one print per step that cross-fades (450 ms) into the next. Below 1000 px wide the panel hides. The column's top row has a ghost `Back` (chevron and label) on the left and a progress of four 28×4 segments on the right (`cta` up to the current step, `line` after; accessible as "Step n of 4"). The step's content is centred vertically, at most 432 px wide, and fades in rising 12 px (200 ms, ease-out).
3. **Address.** "What's your email address?" at 32/600 (`step title`), a `mute` 16 px note ("Merle looks up your provider's settings, so you won't need server names."), the 52 px address field, `Continue` (Return too), and a `mute` line on how the next step signs in: it says Gmail and Outlook open their own sign-in page only in a build that has their OAuth clients. Continue looks the provider up (autoconfig) and goes on once it answers. Under a rule, `Use Homebase` leads to the Homebase name in place of the sign-in, and then to what Homebase set up in place of the seal step (see Adding another account).
4. **Sign in.** With a password: "Sign in to example.com", then a `field` card with an `ok` check, "Found your servers" and the IMAP and SMTP hosts with port and security, and `Change` to reveal their fields, two to a row, under a choice of IMAP or POP3 for incoming mail; when nothing was found the fields show open under one line saying so. A server found over plain HTTP or by DNS shows a `mute` warning glyph instead of the check, and keeps its notice and trust checkbox, before a password or a browser sign-in alike. Then the 52 px app password with its eye, a `mute` note that Merle keeps it in the system keychain (the macOS Keychain on macOS), and `Sign in`, which reads "Signing in…" while a `mute` "Checking with imap.example.com" shows. Errors sit under the field they concern; an SMTP server that can't be reached for now has `Add anyway` there. With Google or Microsoft: "Sign in with Google", a note that the address signs in on Google's own page in the browser, the provider's own button as a pill, and a `mute` note on what Merle asks for: at Google mail, which it needs, and the name and photo, which can be left out; at Microsoft mail only.
5. **Seal your letters.** A `mute` paragraph on what an OpenPGP key does, then three radio cards (↑ ↓ move, the chosen one `selected` with a 1 px `cta` edge, the others `field`): "Create a key for me" (recommended), "Use a key I already have" (an .asc file and its passphrase) and "Not now". The button follows the choice: `Create my key`, `Choose key file…`, `Skip for now`. A key made or imported shows "Your key is ready" with its fingerprint in monospace groups of four on a `field` card, and where to back it up; an imported key for another address says so. An imported key that has expired, was revoked or can't encrypt says so in `error` above the button, which goes back to `Create my key`; the key is kept, and the text says whether it still signs or only opens old mail. An address the store already has a key that can encrypt for (its account was removed before) goes straight there, saying so. Back is not offered here: the account is already added.
6. **Getting your mail.** A 6 px progress bar at the true ratio (see First sync), "Inbox · 3,120 of 5,040 · you can start reading now" in tabular figures, Appearance (Light / Dark / System, 72 px swatches) and Density (Comfortable / Compact), applied live, a quiet `Add a photo` beside the account's letter, and `Open inbox`.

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
| `field` | inputs, the search field, settings bands and cards, the compose panel's strip, the junk banner, segmented controls, loading bars | `#edf1f6` | `#1a1c20` |
| `line` | dividers, row rules, the sheet edge, input and outline-button borders | `#e2e7ee` | `#24262b` |
| `ink` | primary text, unread rows | `#19202a` | `#ececee` |
| `mute` | secondary text: snippets, meta, group labels, icons | `#57616e` | `#9a9ca3` |
| `selected` | checked rows (multi-select), the active nav pill | `#e3ecf6` | `#1a1e25` |
| `active` | hover, pressed | `#e9eef4` | `#1b1d21` |
| `kbd` | key-hint chips in the palette, the keyboard sheet and onboarding, and on buttons when the user asks for them; equals `field`, whose GPUI Kit key it shares | `#edf1f6` | `#1a1c20` |
| `chip` | label chips, the folder chip, the thread count | `#eaeef4` | `#202227` |
| `cta` / `cta-ink` | the one filled button per screen (Send, Sign in), toggles on, the focus ring and edges, the active tab underline, a chosen tile's ring and a drop target's edge, the icons of Compose and the shown folder, the mark | `#1f5fa6` / `#ffffff` | `#9cc3ee` / `#0b1726` |
| `unread-dot` | the unread dot, the only accent in the list | `#1f5fa6` | `#9cc3ee` |
| `ok` | valid signature, "Saved" | `#2e5e4e` | `#6fb39a` |
| `label-1…4` | user label colours | `#dfece6` `#f3e0e3` `#e9ebdc` `#dce7f3` | `#16211d` `#25171b` `#1f2118` `#1c2533` |
| `error` | errors, failed signature, confirmed destruction (added: the owner's list has no red role, but DESIGN needs one) | `#a8202a` | `#f2a7a7` |

**Rules:**
- Every text role reaches 4.5:1 on each role it is drawn on (`ink`, `mute` and `cta-ink`; label text on `label-n` and `chip`), and a theme test enforces it.
- Never violet or indigo, and no gradients or glows.
- Dark is near-black with only a hint of blue (owner, 21 Dec 2026), never navy: Aegean appears only as the accent (`cta`, `unread-dot`, `selected`, the mark).
- **Dusk**, an alternative dark set for people who want more separation between surfaces, is offered in Settings → Appearance next to Light, Dark and System. It is the earlier blue-tinted dark: frame `#0f1318`, sheet `#151a21`, field `#1b2129`, line `#29303a`, ink `#eff2f6`, mute `#a0a8b3`, selected `#1e3350`, active `#1f252e`, kbd as `field`, chip `#252b34`, cta `#8db8e8` / `#0e1a2b`; the other roles as in Dark. It passes the same 4.5:1 rule.
- One accent, Aegean blue, in `cta`, `unread-dot` and `selected`. The four avatar pairs sit outside the roles, and a theme test holds their initials to 4.5:1.
- Body text in the reader is `ink` on `sheet`; HTML mail follows #246.

## Type, shape and space

**Type.** Inter, bundled (Regular 400, Medium 500, Semibold 600; OFL-1.1), with the system face as fallback for other scripts (Noto: CJK, Arabic, Hebrew, Devanagari, Thai). The base size is 14. Tabular figures are used for times, counts and sizes. Sentence case throughout, with no tracked capitals. No serif in the app: the wordmark is a drawing beside the mark, in the top bar and on the welcome.

| Size | Line | Weight | Role |
|---|---|---|---|
| 12 | 16 | 400 / 500 | meta: times, counts, group labels, chips (11 for chips only) |
| 13 | 18 | 400 | chrome: snippets, notices, the trust line, descriptions |
| 14 | 20 | 400 / 500 / 600 | body: list rows, nav, controls, field labels (500) |
| 15 | 1.7 | 400 | reader body |
| 16 | 24 | 600 | pane titles, settings section titles (500) |
| 22 | 28 | 600 | reader subject |
| 24 | 32 | 600 | settings view title |
| 18 | 28 | 400 / 600 | what agents can do now, in Settings › Agents |
| 16 | 24 | 400 | onboarding step notes |
| 18 | 28 | 400 | the welcome's lead line |
| 32 | 40 | 600 | onboarding step titles (`step title`) |
| 56 | 60 | 600 | the welcome headline (`display`), onboarding only |

**Shape and space.** The intent is generous spacing: room around rows and the reader, never cramped.

| Token | Value |
|---|---|
| Radius | 8 controls, 10 search and Compose, 12 rows, cards, tiles and the toast, 16 the sheet, the compose panel and large settings cards; 4 chips; avatar full |
| Spacing | 4 px base: 4, 8, 12, 16, 24, 32 |
| Pane inset | 8 beside the list's rows, 32 to its text; 36 in the reader; 56 in settings (28 below 1000 px); sheet inset 8 |
| Control height | 32 (toolbar, top bar, chrome), 40 (forms, Compose); onboarding's fields 52 and its pill button 48 |
| Header height | 48 for the top bar and the toolbar, 64 for the list's, 60 for the reader's foot |
| Rows | list 68 comfortable / 36 compact, day headings 28; sidebar 32; settings 56 at least; tab editor 48 |
| Widths | sidebar 232 (rail 56); list 392 (308–504); reader body 640; settings column 720; compose panel 600×472 |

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
  - A folder never fetched, or one without mail here whose older mail is still to come, says "Not fetched yet.", not that it is empty. So do the Inbox and a category of it, whose tabs stay.
  - The words live in `crates/app/src/quiet.rs`. Each must stay true of what the app does, and names the action, not its key ("Archive a letter to keep it here.").
- **No selection.** The reader is blank apart from a `mute` line, "Choose a message to read it here."
- **Empty Inbox.** The sidebar, list and reader stay as they are, as mail is about to land in them. "No mail waiting." sits where a subject would be in the reader, over "What you kept is in Archive." when Archive holds mail, with a small flock of birds below. With one pane the same goes under the list header. No confetti.
  - A category without mail, while others in the Inbox hold some, says "Nothing in Promotions." in the same place, with no line and no picture. Its tabs stay.
- **Search without a match.** In place of the rows: "Nothing for “query”", where the search has looked, then `Search on server` and `Clear`.
- **First sync.** The frame, titles and mailboxes appear at once. The list shows loading rows, and under the list header, or 8 px under its tabs, a progress line over a 2 px `cta` bar shows true counts ("Fetching Inbox · 3,120 of 5,040"). Once there are rows it says "3,120 of 5,040, you can start reading". Later syncs, which fetch a few letters, don't show it. It is never "No messages here." while syncing.
  - Before the first count the page of a new account says "Signed in. Looking for your folders…" under a bar without a ratio, a part of which travels. The list's bar does the same while it connects, and the sidebar says "Looking for your folders…". When the user checks for mail meanwhile, all of them say "Checking for new mail…". A bar never stands empty without words.
  - While older mail of the folder shown is still to come, its line stays at its last true count when another folder is fetched, and says so ("2,000 of 5,040, getting Archive first"). Under the account's name the sidebar says how far the sync is in every folder ("Fetching Archive · 200 of 900") until the last message is here.
  - A folder's bar never moves back: new mail and a fetch taken up again count towards the same total. The page of a new account says that the mail is here only once no older mail is left; while the server makes the sync wait, its bar and count stay.
  - When the sync stops, words take the place of the count: the strip in the list, "Can't reach the server", "Password refused" or "Sync stopped" in the sidebar, and what is wrong on the page of a new account, whose bar goes.
  - With reduced motion a bar without a ratio stands still.
- **Loading.** The final layout, with each value replaced by a flat `field` bar at its real size and rows at their real pitch. No shimmer, and no shift when the data lands.
- **Error.** Inside the block that failed, never full-screen: one sentence saying what failed and when it was last good, and a `Retry` text button. `error` only on a small icon.
- **Offline.** A neutral strip under the list header, 36 px high on `field` with a 10 px radius ("Offline. Your changes are kept."), a `Retry` that says "Trying…" while it tries, and a glyph on the account. The icon is a crossed-out Wi-Fi sign everywhere. The strip's tooltip names the server; where several accounts are listed together the strip names the account. Over an empty folder it sits above the headline. Never red.
- **Certificate refused.** The offline strip, saying "imap.example.com can't prove who it is", with `Retry`. Nothing is sent to such a server.
- **Login refused.** The same strip with an `error` key, and `Update password` opening the page that asks for a new one.
- **No password.** The login-refused strip, saying "No password saved, so nothing syncs.", with `Edit account` opening the account's page.
- **Sync stopped.** The same strip with an `error` alert glyph, saying what failed ("Sync stopped: …"), with `Retry`. Its tooltip also says since when.

## Motion

Short and functional: 120–180 ms ease-out, and only where it explains a change. Reduced motion turns all of it off.

Allowed:
- **Archive, delete, snooze.** A click collapses the row's height (~140 ms) while the next row moves up into the cursor; a key, or the last row of a day, removes it at once. Then one toast at the foot of the list for 5 s: "Archived" with `Undo`.
- **Caret.** Blinks every 500 ms; after 10 s with no key or click it stays visible and still. With reduced motion it never blinks.
- **Selection move.** The cursor fill moves at once, and the reader content cross-fades for ~100 ms.
- **Pane slide** at narrow widths. The reader slides in 24 px with a fade (160 ms), and Esc reverses it.
- **Toggle.** The switch knob slides (120 ms).
- **Overlays.** The palette, pickers and menus use a 100 ms fade and scale from 98%.
- **The last letter leaving.** The empty folder's etching fades in (200 ms). A folder that was already empty shows it at once.
- **Compose panel.** Opened or folded with the pointer, it rises or sinks 12 px with a fade (160 ms). With a key it is just there.
- **Dropping a message on a tab.** The row collapses as in archiving (~140 ms).
- **Onboarding.** A step's content fades in rising 12 px (200 ms, ease-out); the art panel's print cross-fades into the next step's (450 ms).

Banned:
- animated counters or badges;
- skeleton shimmer;
- confetti;
- bounce or spring;
- ripples or elevation changes on press;
- animating list scroll, typing or theme switches;
- anything a key press set off, but overlays and the pane slide;
- toolbars that only show on hover, except the row buttons, whose actions all have a key and a place in the toolbar;
- two toasts for one action.

## Copy

Plain, short, sentence case. "Archive", not "Move to archive folder". Errors say what happened and what to do ("Can't reach mail.example.com. Working offline; changes will sync when it's back."). Toasts follow "Verb · object · Undo". A dialog names the object and the verb: `Remove "Work"?` with `Remove`, not "Are you sure?" with OK.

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
  - The open row (`sheet` with its edge) and checked rows (`selected`) stand out clearly from hover (`active`).
  - Elements that overlap while animating (a toast over a row, a popover over the list) fade as one group, not one by one.
  - Motion is eased and runs at the display's frame rate; nothing steps or stutters below 24 fps.
  - Urgency is said in words ("The server refused the password"), never only by a red colour.
  - Shadows appear only on what floats (menus, popovers, dialogs, the compose panel) and are tinted with `ink`, never pure black.
  - Code, fingerprints, key IDs and ports use a monospace face with a slashed or dotted zero.
  - Quoted text hangs its opening quote mark outside the text edge.
