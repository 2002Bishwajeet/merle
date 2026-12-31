# Calendar

Merle gets a full calendar before its launch (owner, 31 Dec 2026). It is the same app as the mail: the same frame, sheet, sidebar, type and buttons. This file adds to [DESIGN.md](../DESIGN.md) and follows it wherever it is silent. Roles in `code` are the ones in DESIGN.md's Colour table, unless they start with `event-`, which are new.

The pictures in [`calendar/`](calendar) show invented people and events. "Now" is Wednesday 20 January 2027, 11:20. Where a picture and the text differ, the text wins. The parts marked *not drawn* have no picture.

This file covers the look and behaviour, not CalDAV, storage or the server.

## Principles

1. **The week is the calendar.** It opens first, and every other view is one click away.
2. **A time is read from its place.** The grid says when, so an event's text says what and where.
3. **Colour is never alone.** Every calendar has a colour and a mark. Every state has a shape, a fill or a word.
4. **What is over steps back.** It gets a paler fill, never paler text.
5. **Nothing moves when an event opens.** Details float beside it in Week and Month, or fill a pane that is always there in Day and Agenda.

![The week](calendar/week.webp)

## Mail and calendar

*Pictures: [week](calendar/week.webp), [mail-invitation](calendar/mail-invitation.webp), [week-900](calendar/week-900.webp); all cases on one sheet in [switch](calendar/switch.webp).*

- **The switch** is a two-part control at the top of the sidebar, over Compose or New event: `Mail` and `Calendar`, each with its 16 px icon and its name. It is always there, on both sides, in the same place.
- **Size.** 208 × 32 px, as wide as the sidebar's rows. It starts at y = 48, level with the sheet's top edge.
- **Look:** that of Day, Week, Month. A `field` track, 8 px radius, 2 px inset; the shown half `sheet` with a 1 px `line` (`chip` in dark and dusk), 6 px radius. Labels are 14/500, `mute` until shown, then `ink`. The shown half's icon is `cta`. Hover makes the other label `ink`.
- **The halves are equal.** Where a translated name doesn't fit its half, they take their widths from the names instead. Names are never cut.
- **What it costs.** The first folder starts at y = 132 instead of 108: 24 px, less than one row. The rest is won back in the gaps: the sidebar's 8 px at the top goes, Compose and New event are 36 px instead of 40, and the gap under them is 8 instead of 12. This changes DESIGN.md's Shell.

| y | |
|---|---|
| 0 – 48 | top bar, unchanged, with the mark and the wordmark on every system |
| 48 – 80 | the switch |
| 88 – 124 | Compose or New event |
| from 132 | folders, or the small month |

- **Unread.** While the calendar is shown and Primary has unread mail, the mail icon has an 8 px `unread-dot` at its top right, with a 2 px ring in the track's `field`. It has no number. The accessible name says "Mail, unread". Calendar never has a dot.
- **Rail (below 1120 px).** The two icons stand one over the other in a 40 × 68 px track, in the same place: y = 48, over the 40 px button. Tooltips give the names. The names are lost here, as they are for every folder.
- **macOS.** The traffic lights are in the top bar and the switch is under it, so nothing gives way.
- **Without a calendar** the switch still shows both, and Calendar opens the page that sets one up.
- **Settings** has `Back to mail` in Compose's place. Opened from the calendar it reads `Back to calendar`. The switch is not shown there.
- **Each side keeps its state**: folder, message and scroll in the mail; view, date, scroll and open event in the calendar.
- **Search** keeps its place and reads "Search events". Results use the Agenda's rows, with past and coming events together, and open at the next one.
- **Keys.** Ctrl/Cmd-1 and Ctrl/Cmd-2 from anywhere. The switch is a tab list and one stop for Tab, the first in the sidebar; ← and → change sides at once and the focus stays on it.
- **Contacts stays out of the switch.** The address book (PR #962) keeps the mail's sidebar with its folders and stands in the list's place, so it is a part of the mail. Its row stays at the sidebar's foot, over Settings, and Mail stays the shown half while it is open. The calendar's sidebar has no Contacts row. Three names with icons wouldn't fit 208 px either.

### Considered

| | Found without help | Same place on both sides | Space | Contacts | Limits |
|---|---|---|---|---|---|
| **A** Two icons in the top bar | Less sure: two small icons with no names, among the brand and the search | Yes | None | A third icon fits only without the wordmark | On macOS the wordmark has to go |
| **B** A row at the sidebar's foot | Named, but far from where reading starts, among Contacts and Settings | No: it says Calendar here and Mail there, and is one row up in the mail | One row at the foot | Fits best, as one more row | In a short window the calendars scroll right above "Mail", which reads as one of them |
| **C** Mail, Calendar over Compose (chosen) | Yes: named, at the top, and it shows where you are | Yes | 24 px | Stays a row at the foot | Icons only in the rail |
| **D** The names in the top bar | Yes | Yes | None | No room | The wordmark goes everywhere, and on macOS the mark too. "E-Mails" and "Kalender" don't fit beside the traffic lights |

A was the first choice. It lost because its icons have to be learned, and the calendar is new to everyone who uses Merle today.

## Sidebar

*Pictures: [week](calendar/week.webp), [hidden](calendar/hidden.webp), [read-only](calendar/read-only.webp).*

From the top, in the 232 px sidebar, under the switch:

- **`New event`** takes Compose's place and form: 36 px, 10 px radius, `sheet`, 1 px `line`, a `cta` plus icon, label at 500.
- **Small month.** A 32 px header: "January 2027" at 14/600 and two 28 px arrow buttons. Then weekday initials (24 px, 12/500 `mute`) and always six rows of 28 px, so nothing below it moves. Dates are 12 px tabular, and other months' are `mute`.
  - Today is a 24 px `cta` disc with `cta-ink` at 600.
  - Week: the shown week is a `selected` band, 8 px radius. Day: the shown day has a 1.5 px `cta` ring, unless it is today.
  - A click goes to that date in the current view. The arrows turn the small month only.
- **Calendars** are grouped by account. The group label is the address (12/500 `mute`, 28 px, 12 px above) with a `+`, "Add a calendar". The last group is "Subscribed".
  - A row is 32 px: a 10 px mark in the calendar's ink, 13 px in from the row's edge, then the name at 14/400.
  - A click hides or shows the calendar at once, and the role is a checkbox. Shown: filled mark. Hidden: outline mark, `mute` name and a crossed-out eye at the end.
  - Hover shows an eye at the end. A read-only calendar has `pencil-off` there, tooltip "You can’t change this calendar".
  - The context menu has `Show only this one`, `Colour` (the six, with marks and names), `Rename…`, `Share…` where the server allows it, and `Remove…`.
- **Settings** stays at the foot. When the calendars don't fit, they scroll above it.
- **Rail (56 px, below 1120 px):** the switch, New event, a `calendars` icon that opens a popover with the small month and the calendars, and Settings.

## Colours and marks

*Picture: [colours](calendar/colours.webp).*

Six colours. 1, 2, 3 and 5 are the avatar pairs, 4 and 6 are new. There is no yellow and no violet.

| | Mark | `event-n` light | `event-ink-n` light | `event-over-n` light | `event-open-n` light |
|---|---|---|---|---|---|
| 1 Blue | disc | `#d2e2f3` | `#1b558f` | `#e9f0f9` | `#1b558f` |
| 2 Burgundy | square | `#f1d9dc` | `#7a1f2b` | `#f8ecee` | `#7a1f2b` |
| 3 Green | triangle | `#d3e5dc` | `#2e5e4e` | `#e9f2ee` | `#2e5e4e` |
| 4 Terracotta | diamond | `#f5dccd` | `#7d3a17` | `#faeee6` | `#7d3a17` |
| 5 Olive | ring | `#dfe6cf` | `#4f552d` | `#eff3e7` | `#4f552d` |
| 6 Zinc | bar | `#dfe3e9` | `#434d5a` | `#eff1f4` | `#434d5a` |

| | `event-n` dark, dusk | `event-ink-n` dark, dusk | `event-over-n` dark | `event-over-n` dusk | `event-open-n` dark, dusk |
|---|---|---|---|---|---|
| 1 | `#203a57` | `#b9d6f5` | `#192737` | `#1a2a3c` | `#2f5f94` |
| 2 | `#46242c` | `#efb9c0` | `#2c1c21` | `#2d1f26` | `#7d3945` |
| 3 | `#1f3b31` | `#a6d8c4` | `#192724` | `#1a2a29` | `#2f6a57` |
| 4 | `#4a2b1b` | `#f2bf9f` | `#2e1f19` | `#2f221e` | `#8a4a28` |
| 5 | `#323a20` | `#d0d7a4` | `#22271b` | `#232a20` | `#5d6a30` |
| 6 | `#2f333b` | `#c9ced6` | `#212429` | `#22262e` | `#59616d` |

- `event-open-ink` is `#ffffff` in light and `#ececee` in dark and dusk.
- Text on every fill has a contrast of at least 4.5:1. A test should keep it so.
- **Marks** are 8 px in events and 10 px in lists, menus and headers, in `event-ink-n`. No coloured edge down an event's side.
- A server's own colour maps to the nearest of the six. A choice made in Merle wins and is written back only if the server supports it. From the seventh calendar on, colours repeat with a mark that colour doesn't have yet.

### States of an event

| State | Fill | Edge | Mark |
|---|---|---|---|
| Coming up | `event-n` | none | filled |
| Over | `event-over-n` | none | filled |
| Not answered | `sheet` | 1 px solid `event-ink-n` | outline |
| Maybe | `sheet` | 1 px dashed `event-ink-n` | filled |
| Open | `event-open-n`, text `event-open-ink` | none | as before |
| Pointer on it | unchanged | 1 px inner `event-ink-n` | unchanged |
| Keyboard on it | unchanged | 2 px `cta`, 1 px away | unchanged |
| Being moved | `event-n` with the lift shadow; the original stays at 45% | none | filled |
| Declined | not shown; with `Show declined events` on, `mute` struck through, no fill | none | outline |
| Cancelled | `event-over-n`, title struck through | none | filled |
| Not on the server yet | unchanged | unchanged | plus a 12 px `cloud-upload` at the top right |

Lift shadow, light: `0 2px 4px #19202a1a, 0 12px 28px #19202a2e`. Dark and dusk: `0 2px 4px #0006, 0 12px 28px #000a`.

## The sheet's head

The calendar fills the sheet from x = 232 (56 beside the rail). The head is 64 px:

- **Left:** the title at 22/28, 600, tabular, 24 px in (16 at narrow widths). Then "Week 3" at 13 `mute` in Week and Day.
- **Right:** `‹` `Today` (outline) `›`, then Day, Week, Month, Agenda as a segmented control, then `⋯`. The arrows stand on the right so they don't move as the title's length changes.
- **Segmented control:** 32 px, `field` track, 8 px radius, 2 px inset. The chosen segment is `sheet` with a 1 px `line` (`chip` in dark and dusk), 6 px radius. Labels are 500, `mute` until chosen.
- **`⋯`** has `Hour height` (Comfortable, Compact), `Show weekends`, `Show declined events`, `Go to date…`, `Check for changes`, `Print…`.
- **Below 1000 px** the segments become one outline button, `Week ⌄`, the week number goes, and the title drops the year when it is this year.

Titles: "18 – 24 January 2027", "28 December – 3 January 2027", "Thursday 21 January 2027", "January 2027", "From today". Dates, first weekday and 12 or 24 hours follow the system.

## Week

*Pictures: [week](calendar/week.webp), [week-dark](calendar/week-dark.webp), [week-dusk](calendar/week-dusk.webp).*

- **Gutter** 56 px, 52 below 1000 px. It widens to fit the translated "all day" plus 16 px, so German has 72.
- **Day heads** 36 px, left-aligned 8 px in: weekday at 14 `mute`, date at 16/600 `ink`. Past days have a 400 `mute` date. Today has its weekday at 600 `ink` and its date in a 26 px `cta` disc. A click opens that day.
- **All-day row.** Bars are 22 px at a 24 px pitch, in a row of at least 32 px, with a 1 px `line` under it. A bar spans its days in one piece. Its ends are square where it goes on past the week. Three rows at most, then "2 more", which opens the row in place.
- **Hours** are 48 px, 40 in Compact. Lines are 1 px `line`, on the hour only. Labels are 12 px tabular `mute`, right-aligned 8 px from the grid. Weekend columns are 55% `frame` over `sheet`.
- **Where it opens.** One hour before now, or at 07:30 if that is earlier. Going to another week keeps the scroll.
- **Now.** The time stands in the gutter at 12/600 `cta` and replaces an hour label less than 20 minutes away. Today's column has an 8 px dot on its left edge and a 2 px `cta` line. The line runs behind events. The part of a running event that has passed takes `event-over-n`. Never `error`.

### An event on the grid

- 6 px radius, a new step between chips (4) and controls (8). 2 px from the column's left, 10 px free at its right for clicks on the grid, 2 px between events that follow each other.
- Padding 3 top, 6 right, 20 left. The mark is 7 px in and 8 px down.
- Title 13/18, 500. Below it the time and place at 12/16, tabular, one line: "14:00, Side entrance". The place shows only where the event is wider than 130 px.
- **By height:** 20 px is the least, with 12 px text. Under 40 px, the title on one line. From 40 px, title and time. From 60 px, the title wraps over the lines that fit and ends in an ellipsis. Words are never broken.
- A title stays in view while the event's start is scrolled off.
- **Over midnight.** The event is drawn in both days, square where it is cut. The second part reads "until 08:55".
- **Overlaps.** A later event starts 24 px further in and lies over the earlier one with a 2 px `sheet` ring, so the earlier title stays readable. Events that start less than 30 minutes apart share the width equally instead, with 12 px text and 17 px left padding under 84 px. Past four at once, the last lane reads "3 more" and opens a list.

## Day

*Pictures: [day](calendar/day.webp), [day-dark](calendar/day-dark.webp).* One column of the week's grid, without day heads, and a 432 px pane behind a 1 px `line`. The pane shows the open event; on arrival that is the running or next one. With nothing that day it reads "Nothing on this day." and `New event`. Events show start, end and place: "19:30 – 21:30, Rehearsal room, rue Myrha". Below 1000 px the pane goes and an event opens as in Week.

## Month

*Pictures: [month](calendar/month.webp), [month-dark](calendar/month-dark.webp).*

- Weekday heads 28 px, 12/500 `mute`. As many rows as the month needs (4 to 6) share the height.
- The date is 14 px, 9 px in. Today is a 24 px `cta` disc. The first cell and each 1st name the month ("28 Dec", "1 Jan"). Other months' dates are `mute`.
- Lines are 20 px at a 23 px pitch, 12 px text, 4 px radius. All-day events are filled bars and span days. Timed ones have no fill: mark, time in `mute`, title in `ink`; past ones are all `mute`. Unanswered and maybe keep their edge.
- As many lines as fit; when there are more, the last reads "3 more" (500 `mute`) and opens a popover with the whole day.
- A click on a date opens that day. A click in an empty part starts an all-day event. Dragging an event to another day keeps its time.

## Agenda

*Picture: [agenda](calendar/agenda.webp).*

- Days with events only, from today, each under a 1 px `line`. Scrolling up shows the past.
- On the left 112 px: the date at 22/600 (`cta` for today), beside it "Today", "Tomorrow" or the weekday over the month, 12 px.
- Rows are at least 44 px, 12 px radius: mark, a 104 px lane for the time in `mute`, title at 500, place in `mute`, and at the end the chip "Not answered" or "Maybe". Events over several days read "day 2 of 3". The open row is `selected`.
- The now rule stands before the first event that isn't over: "11:20" at 12/600 `cta` and a 1 px `cta` line.
- The same 432 px pane as Day. Below 1000 px, an event slides in over the list with a `‹ Agenda` button, as the reader does in the mail (*not drawn*).

## An event, opened

*Pictures: [event](calendar/event.webp), [event-invited](calendar/event-invited.webp), [event-invited-dark](calendar/event-invited-dark.webp), [event-900](calendar/event-900.webp), [read-only](calendar/read-only.webp).*

In Week and Month it is a popover: 392 px wide (372 below 1000 px), `sheet`, 1 px `line`, 16 px radius, the floating shadow. It stands 8 px beside the event, right first, then left, and stays 16 px inside the window. One is open at a time. A taller one scrolls between its head and its answers.

From the top, 20 px in (28 in the pane):

1. **Head,** 48 px: mark, calendar's name at 13 `mute`, then `Edit`, `Delete`, `⋯` and `Close` as icon buttons. `⋯` has `Duplicate`, `Copy to…`, `Write to the guests`, `Save as a file…`.
2. **Title** 22/28, 600.
3. **Facts,** each with a 16 px `mute` icon: when, and under it how it repeats; place; reminder. A web address in the place is a link. Nothing is fetched from it.
4. **Notes,** 14/21.
5. **Guests** over a rule: "6 people: 3 coming, 1 maybe, 1 can’t, 1 not answered". Rows are 32 px: 24 px avatar, name, "organiser" in `mute`, and at the end a glyph with words: `circle-check` "Coming" in `ink`, `circle-question-mark` "Maybe", `circle-x` "Can’t come", `circle-dashed` "No answer yet" in `mute`. Past eight, "Show all 24".
6. **Your answer,** when someone else organises: "Your answer goes to marek@example.org", then `Accept` `Maybe` `Decline`, exactly as on the mail's card.
7. **The message it came from,** a row over a rule: 32 px avatar, subject, "Message from Marek Dvořák, today, 10:52", chevron. It opens the message in the mail; the switch brings the calendar back with the event still open.

**Read-only.** No `Edit` or `Delete`. A fact with `pencil-off` reads "You can look at this calendar, not change it.", under it who shares it. The one button is `Copy to Personal`. It can't be dragged.

## Making an event

*Pictures: [create-quick](calendar/create-quick.webp), [create-900-de](calendar/create-900-de.webp).*

- **On the grid:** a click makes one hour, snapped to the half hour. A drag sets start and end in steps of 15 minutes. A click or drag in the all-day row makes an all-day event. `New event` and `c` take the next free full hour of the shown day.
- The event stands on the grid at once, drawn as open, and follows what is typed. Without a title it reads "New event".
- **The popover,** 392 px: "New event" and `Close`; the title in a 40 px field that has the focus; the date and two times; the calendar; `Save` (`cta`) and `More…`. Return saves. `More…` carries everything into the editor.
- Dates, times and choices are 32 px `field` buttons, 8 px radius. A time can be typed as "930", "9.30" or "9:30"; anything else puts the old time back.
- Esc or a click outside puts away an event without a title. With a title it is kept, with the toast "Event made · Undo".

## Editor

*Pictures: [editor](calendar/editor.webp), [editor-repeat](calendar/editor-repeat.webp), [editor-900-de](calendar/editor-900-de.webp).*

A page on the sheet, not a dialog, since the day beside it is half of the answer.

- **Head** 64 px: `‹ Week`, naming the view it goes back to.
- **Column** at most 640 px, 56 px in. The title is 22/28, 600, without a field, in a 44 px row. Rows below are at least 52 px, over 1 px rules, with a 104 px label lane in `mute`. The lane widens to its longest translated label.

| Row | Holds |
|---|---|
| When | date, start, "–", end, the `All day` switch. Another day's end adds a second date |
| | `Time zone: Paris`, quiet. Once another is chosen: `Lisbon ⌄` and "19:30 – 21:30 there is 20:30 – 22:30 for you." |
| Repeat | `Doesn’t repeat ⌄`, or `Every week on Thursday ⌄` and `until 24 June 2027 ⌄` |
| | `Custom…` opens in place: `Every 2 ⌄` `weeks ⌄` on M T W T F S S, `until ⌄` `24 June 2027`, then "23 times, the next on Tuesday 2 February." |
| Place | a line of text |
| Guests | pills as in Compose, and "Merle sends them the change from bea@example.org." |
| Calendar | mark, name, `⌄`. Only calendars that can be changed |
| Reminder | `30 minutes before ⌄` and `+` for another |
| Notes | text, grows with what is written |

- Weekday buttons are 32 px discs in `field`; chosen, `selected` with a 1.5 px `cta` ring and 600. Each has its full weekday as its accessible name.
- **Foot** 64 px over a rule: `Save and send` when guests get mail, otherwise `Save`; then `Discard`. Discarding a change asks nothing and has an Undo toast.
- **The day beside it,** 368 px, 54 px an hour, with the event as it will be, drawn as open. It can be dragged there. Hidden below 1000 px.
- End before start: the end moves along and keeps the length. No error is shown.

## Moving and changing the length

*Pictures: [move](calendar/move.webp), [resize](calendar/resize.webp), [repeat-scope](calendar/repeat-scope.webp).*

- A drag starts after 4 px. The event lifts and follows in steps of 15 minutes and whole days, with its new time in it: "11:15 – 12:15". The original stays at 45% until the drop.
- Grips are 16 × 3 px, 2 px from the top and bottom edge, on hover, with 8 px to catch them. Near the grid's edge it scrolls.
- The toast is "Moved to Friday, 11:15 · Undo", or "Now until 17:30 · Undo". With guests, a dialog comes first: "Move “The lease”?", "3 guests get the change.", `Cancel`, `Move and send`.
- **Repeating events** ask in a 440 px dialog: "Move “Choir rehearsal”?", "From Thursday 19:30 to Wednesday 19:30. 5 guests get the change.", then

| Choice | Line under it |
|---|---|
| `Only this one` (chosen first) | Thursday 21 January |
| `This and the ones after it` | 23 rehearsals, until 24 June |
| `All of them` | Past ones too |

  The count uses "events" ("23 events, until 24 June"); the picture's "rehearsals" is only for show. The buttons name the act: `Move`, `Save` or `Delete`, with "and send" when guests get mail. Only `Delete` uses the destructive button. `Cancel` puts everything back.

## In the mail

*Pictures: [mail-invitation](calendar/mail-invitation.webp), [mail-invitation-free](calendar/mail-invitation-free.webp), [mail-invitation-dark](calendar/mail-invitation-dark.webp), [mail-invitation-1280](calendar/mail-invitation-1280.webp), [mail-add](calendar/mail-add.webp).*

The invitation card stays as in DESIGN.md and gains two things. It is still at most 640 px, 12 px radius, 1 px `line`.

- **A line in words** between the facts and the answers, with a 16 px glyph:

| | Glyph | Line | Under it, 13 `mute` |
|---|---|---|---|
| Free | `circle-check` in `ok` | You’re free then. | Proof call with Nora ends at 11:00, Accounts for December starts at 14:00. |
| Busy | `clock-alert` in `mute` | You have **Invoices** then, from 15:30 to 16:30. | Before it, Lunch with Hugo until 14:00. |
| Busy twice | `clock-alert` in `mute` | You have **Invoices** and 1 more then. | |
| Nothing near | `circle-check` in `ok` | You’re free then. | Nothing else that evening. |

  "Near" is three hours either way. Events marked as free, declined or hidden calendars don't count. Unanswered ones do.
- **The day around it,** a 200 px strip on the right behind a 1 px `line`: 48 px gutter, 40 px an hour, from about two and a half hours before. The meeting is drawn as not answered, or in its colour once accepted. The strip can't be edited. At its foot, over a rule, `Open in calendar`, which moves here from under the answers.
- Where the reader is narrower than 520 px the strip goes and `Open in calendar` returns under the answers.
- **A calendar file without an invitation** (tickets, bookings) has the same card. In place of the answers: `Add to calendar` (outline) and the calendar, `Personal ⌄`. Afterwards one ticked `active` button, "In Personal"; a click takes it out again, with Undo.
- **Without a calendar** the card is as it is today, with no line and no strip.
- `Add to calendar…` is also in a message's `⋯` menu. It opens the editor with the subject as title and the message linked. Merle doesn't guess dates from the text.

## Reminders

*Picture: [reminder](calendar/reminder.webp).* System notifications, in the system's own look; the picture shows the texts and buttons.

- "Choir rehearsal at 19:30" / "In 30 minutes. Rehearsal room, rue Myrha". Buttons `Remind me at 19:25` (five minutes before; left out when that has passed) and `Open`.
- A change by the organiser: "Marek Dvořák moved “The lease”" / "Now Friday 22 January, 15:00. You’re free then."
- With Settings › Notifications › What it shows on `Only that mail came`: "An event at 19:30", without title or place.
- Do not disturb and quiet hours hold reminders back as they do mail. Settings › Notifications gets one switch, `Reminders during quiet hours`, off by default.
- Missed while the computer slept: one notification for all, "2 events started while you were away".

## Empty, offline, not set up

- **No calendar yet** (*`no-calendar`*): "No calendar here yet.", "Merle asked the servers of your accounts whether they keep one." One 72 px row for each account: "Has 2 calendars, at dav.example.org" with `Add them` (`cta`), or "No calendar found at example.net" with `Enter a server…`. Then "On this computer", "Encrypted like your mail, and nowhere else", `Start one`. Below them `Subscribe to a link…` and `Open a calendar file…`. The clock etching, 560 px tall, stands on the right, only while the sheet is wider than 1000 px. The servers are asked only when this page is first opened.
- **Nothing ahead** (*`empty`*), Agenda only: "Nothing ahead.", "Make an event, or accept an invitation in your mail, and it stands here.", and the etching. An empty week, day or month keeps its grid and says nothing.
- **Offline** (*`offline`*): a 36 px strip under the head, `field`, 10 px radius, `wifi-off`: "Offline. Your changes are kept." and `Retry`. Everything still works. A changed event has the upload glyph, and its details say "Changed here, not on the server yet", "It goes there once you’re online."
- **Changed in both places** (*not drawn*): the server's version stays. The details say "Changed on the server too." with `See yours`, which shows both times and `Use mine`.
- **The server refused it** (*not drawn*): the event goes back, with one toast: "dav.example.org didn’t take the change to “Dentist”. It is back at 14:00." and `Try again`.

## 900 px and German

*Pictures: [week-900](calendar/week-900.webp), [week-900-dark](calendar/week-900-dark.webp), [event-900](calendar/event-900.webp), [week-de](calendar/week-de.webp), [week-900-de](calendar/week-900-de.webp), [create-900-de](calendar/create-900-de.webp), [editor-900-de](calendar/editor-900-de.webp).*

- Seven days stay down to 900 px. A column is then about 109 px, and events show title and time without the place. Below 760 px, three days are shown.
- Nothing has a fixed width that holds a translated word. The gutter, the editor's label lane and all buttons take their width from the text.
- German texts: Neuer Termin, Termine suchen, Heute, Tag, Woche, Monat, Agenda, ganztägig, KW 3, bis 08:55, Speichern, Mehr Angaben…, Speichern und senden, Verwerfen, Wann, Wiederholung, Ort, Gäste, Kalender, Erinnerung, Notizen, Zeitzone: Paris. The head reads "18.–24. Januar 2027".

## Keys

Shown only in the palette, in menus and on the `?` sheet, which has its own Calendar part.

| Key | Does |
|---|---|
| Ctrl/Cmd-1, Ctrl/Cmd-2 | mail, calendar |
| `d` `w` `m` `a` | day, week, month, agenda |
| `t` | today |
| `j` `k` | next, previous period |
| `g` | go to a date |
| `c` | new event |
| arrows | next event: up and down in the day, left and right to the nearest in the next day |
| Return | open; Return again saves a new one |
| `e`, `#` or Delete | edit, delete |
| Alt-arrows | move by 15 minutes, or by a day; Return puts it down |
| Alt-Shift-up, Alt-Shift-down | end earlier, later |
| `/` | search events |
| Esc | closes what is open, or puts back what is lifted. It never leaves the calendar |

- `a` and `e` mean something else in the mail, so the keys belong to the shown place. Answers have no single key; they are in the palette.
- Focus goes from the head to the all-day row to the grid. Closing an event puts the focus back on it.
- **Read aloud:** "Choir rehearsal, Thursday 21 January, 19:30 to 21:30, Rehearsal room, calendar Choir, coming". While moving, each step says the new time.

## Motion

Follows DESIGN.md's Motion. Reduced motion turns all of it off.

- Mail and calendar, views, weeks, hiding a calendar: at once.
- Popovers and dialogs: 100 ms fade and scale from 98%, growing from the event's side. They close at once.
- A dragged event follows the pointer with no delay and drops at once. Esc takes it back in 120 ms, ease-out.
- "2 more" opens the all-day row in 140 ms, ease-out.
- The now line steps once a minute, without a transition.
- Nothing slides sideways between weeks: that is the motion seen most often, and it would only delay reading.

## Memory

- Keep the shown period and one on either side. Drop the rest.
- Work out repeating events only for that range, never for the whole series.
- The Agenda is a virtual list. The mail card's strip reads one day.
- The two etchings load when their page shows and go with it.

## Building it

- **GPUI Kit:** Button, Input, Popover, Dialog, Menu, Switch, Radio, Tooltip and Notification as they are. New are the hour grid, the event block, the all-day row, the month rows and the small month if Kit's calendar can't show the week's band. The six marks are small SVGs.
- **Icons** are Lucide from the app's icon set, except the marks. Nothing uses blur, gradients or a web view.
- **Order:** colours and marks; week with read-only events; sidebar and switch; details; making and editing; moving; month, day and agenda; the mail card; reminders.
- **Tests worth having:** the overlap layout, all-day rows, events over midnight, days with 23 and 25 hours, a series across a clock change, contrast of the colours, and the three scopes of a repeating change.

