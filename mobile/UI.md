# Screens on the phones

How a screen is built, behaves and is checked, on both phones. What it looks like is in `docs/DESIGN.md`, which screens there are in `SCREENS.md`. Adapted from chat-kmp's guides, cut down to what fits Merle.

## Before you write

1. **Is it a rule about mail?** Then it goes in Rust, once: what can be done with an email, which emails fold, which links open. A `when` or `switch` that both apps would have is the sign.
2. **Is the part there already?** Look in `design` first (`mobile/android/.../design`, `mobile/ios/Merle/Design`), then in the other features. Use it, or give it the one parameter it lacks.
3. **Second use:** move it to `design` in the same change. Copies that are alike by chance stay apart.

## Code

| | iPhone | Android |
|---|---|---|
| State | One `@Observable` model per feature | `XViewModel` with one flat `XUiState`, changed with `update { }` |
| Screen | Small views that take only what they show | `XContent(state, onAction)`, with no view model in it |
| Collecting | Observation | `collectAsStateWithLifecycle()` |
| Once-only news | Shown from state, then cleared | The same, so it survives a rotation |
| Work | `Task`, or `.task` where leaving ends it | `viewModelScope`; for what must outlive the screen, the repository's scope |
| Colour and type | `Color` from `Design`, text styles | `MaterialTheme.colorScheme` and `typography` |
| Words | `String(localized:)` or `Text` | `strings.xml` and plurals, never a literal |

- A row takes its own data, not the whole screen's state: one notice must not redraw every row.
- Lazy rows have a stable key. Nothing reads a file, decodes a picture or parses mail while drawing.
- A choice opens where it was asked for: a menu or a popover at the button. A sheet is for what needs room, such as a date, many folders or comparing keys. The mailboxes are beside the list, a swipe away.
- `start` and `end`, never `left` and `right`. Icons that point somewhere are mirrored.
- Text someone wrote is never cut by code unit: that splits an emoji. Cut by character, or let the system shorten it.
- Whatever starts something ends it: a listener, a web view, a scope, a Rust object with a `close`. Say where.

## Behaviour

**Slow work** (the network, the disk, another app):
- The button says what is happening ("Sending…"), keeps its width, and can't start it twice, by touch, VoiceOver or TalkBack.
- That state lives in the model, and ends when the work fails too.
- The person sees how it ended: the result, the screen closing, or a notice.
- A send, a save or a move goes on when the screen closes. Work that only feeds the screen ends with it.

**Failures** say what went wrong and what to do:
- What can be known before is checked before: no password, no key, a file too large.
- "Check your connection" only when the connection failed. "Try again" only when that can help.
- A server's own reason is passed on, never swapped for "Something went wrong".
- What was typed stays.

**Only what's true:** "Sends at 9:00" needs something that does it at 9:00, also with the app closed. If it only happens while Merle is open, say that.

**Dangerous things** (deleting, removing an account or a key) say what is lost, and undo is better than a question. Closing never loses typed work without asking.

**The keyboard** never covers the field being typed in, or its button. Look on a phone or in a simulator, with text long enough to wrap. Return goes on to the next field, and in the last one does what the page is for. Digits and long texts have no return: on iPhone `fieldsInTurn()` puts the way on and Done above the keyboard, and `submits` marks the last field. Scrolling down puts the keyboard away, also where someone writes mail.

**Movement** shows where something came from or went, and stops for Reduce Motion or removed animations.

## Bugs

Find the cause before fixing: a trace, a log, a failing test. These hide one instead: a delay, a time limit around something slow, a caught error nobody sees, a snapshot of state so that "it doesn't freeze", a test run again until it passes. A bug on one phone: look whether the other one has it.

## Before the PR

- One problem per PR. A title that needs "and" is probably two.
- Simplify first, then review. After deep fixes, review again.
- Both looks, text at 200%, the smallest phone, and sideways where the screen turns.
- The empty screen, the slow one, the failed one, the longest name.
- The PR says what ran where: simulator, emulator, a real phone, or compiled only.
- No screenshots of real mail, anywhere.
