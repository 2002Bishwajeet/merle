#!/usr/bin/env python3
"""Checks the texts of the app (#831): each comes from crates/app/locales/en.json, by a key.

Fails when a source writes English of its own, when the code asks for a key the catalogue lacks or for other
placeholders than its text has, when the catalogue holds a text nothing asks for, and when a text a translator
could take two ways has no note in notes.json. A note stands for all keys under its own ("date.month" for
"date.month.3"), and a placeholder's for its name.

Every other catalogue of locales/ is a language: it needs all the English texts and no others, each with the
placeholders of the English one, and a count in every form the language has for it (#832).

  scripts/harness/texts.py [<crate directory>]
"""

import json
import re
import sys
from pathlib import Path

# They show only made-up mail, or run without a screen.
WITHOUT_TEXTS = {
    "demo.rs", "driver.rs", "fake_homebase.rs", "fake_smtp.rs", "gallery.rs", "diagnostics.rs", "memory.rs", "reopen.rs", "tests.rs",
    "spelling/check.rs", "theme/literals.rs",
}
# Names, and what is typed or read by a program: the same in every language.
IN_EVERY_LANGUAGE = {
    "Merle", "Merle ", "merle", "Homebase", "Inter", "Autocrypt", "HTML", "TLS", "STARTTLS", "name@example.org", "example.org",
    "mx.example.org", "List-Id", "{} MB", "{} KB", "Ctrl Z", "© 2026 Merle contributors · AGPL-3.0-or-later",
}
# Literals by file that no screen shows: ids, key contexts, protocols, the log.
NOT_SHOWN = {
    "attachments.rs": {"the decoded length isn't known before reading it", "seek before the start"},
    "commands.rs": {"Inbox && !Input && !Compose && !Settings && !AccountPage && !TabEditor"},
    "desktop.rs": {
        "keep-running 0",
        "macOS doesn't let Merle show a number on its icon",
        "macOS doesn't let Merle show notifications",
        "macOS doesn't let Merle show notifications or a number on its icon",
    },
    "desktop/linux.rs": {"CloseNotification", "LowMemoryWarning"},
    "desktop/macos.rs": {"Copyright"},
    "desktop/windows.rs": {"DisplayName", "Merle.Mail", "Software\\Classes\\AppUserModelId\\{APP_ID}"},
    "editor.rs": {"Input"},
    "editor/copied_html.rs": {"HTML Format", "StartFragment", "EndFragment"},
    "format/clock.rs": {"Control Panel\\International", "ReadOne"},
    "google.rs": {"Bearer {}"},
    "mail.rs": {"one of its files can't be read ({})"},
    # A detail of an error, as the ones servers give.
    "mail/homebase.rs": {"the work on it stopped"},
    "mail/on_gravatar.rs": {"the account was removed"},
    "openpgp.rs": {"the key is gone", "PRIVATE KEY BLOCK"},
    # The details to copy into a bug report, which we read.
    "settings/about.rs": {
        ", software", "Merle {}\nSystem: {OS} {ARCH}\nChannel: {}\nRenderer: {renderer}",
    },
    "recipients.rs": {"RecipientInput > Input"},
    # Who the picture of a notification is from.
    "settings/notifications.rs": {"Marek Dvořák"},
    "settings/own_keys.rs": {"-----BEGIN PGP PRIVATE KEY BLOCK-----"},
    "spelling/linux.rs": {"SET "},
    "tab_editor.rs": {"TabRow && !Input"},
    "theme/mod.rs": {"rust-mail Light", "rust-mail Dark", "rust-mail Dusk"},
    "update.rs": {
        "{manifest} offers {}, which isn't for the {} channel",
        "the manifest changed after its signature was checked",
    },
}
# The screen puts what these texts hold a place for in itself: a link, or a path that wraps.
FILLED_BY_THE_SCREEN = {"about.crashes_in", "about.licence", "about.log_in", "about.mail_in"}
# What takes a literal that nobody reads on a screen.
QUIET_CALL = re.compile(
    r"(?:\blog::\w+!|\b(?:debug_)?assert\w*!|\bpanic!|\bunreachable!|\be?print(?:ln)?!|\bns_string!|\.expect|#!?)\s*[(\[]$"
    # What the ids of a view name something by.
    r"|\bfn (?:\w+_)?key\([^)]*\) -> &'static str \{$"
)
# What a language calls itself, which every language shows as it is.
LANGUAGE_NAME = re.compile(r"\bLanguage \{\s*tag: \"[\w-]+\",\s*name:\s*$")
KEY_CONTEXT = re.compile(r"\bconst \w*CONTEXT\w*: &str\s*=\s*$")
MARKUP = re.compile(r"<\w+>")
# The calls that put on the screen what they are given, and those that do after the id they take first.
SHOWN_BY = re.compile(
    r"(?:\.(?:label|child|children|(?:set_)?placeholder|set_text|aria_label|accessibility_label|tooltip|description|title"
    r"|note|detail|spoken|ok_text|cancel_text|push_notification)"
    r"|\b(?:Hint|Group|Row|Menu|PopupMenuItem|SidebarGroup|MailboxRow|Problem)::new|\bMenuItem::action"
    r"|\bEmptyState::(?:quiet|empty)|\bSyncStrip::\w+|\bPromptButton::\w+|\bBody::text|\bPlaceholder::Notice"
    r"|\b(?:muted|error)_line|\b(?:page|step)_heading|\bstatus_toast)\s*\($"
)
SHOWN_AFTER_ID = re.compile(r"(?:\.named|\b(?:(?:ToolbarButton|BodyNotice)::new|(?:step|page|small|first)_button|segment))\($")
# What hands on what it holds: a block, a list, a format, a condition.
HANDS_ON = re.compile(r"(?:\{|\[|\bformat!\(|\bSome\(|\.then\(|\.then_some\(|[^\w!>]\()$")
ASKED = re.compile(r"\b(text|plural)!\s*\($")
NUMBERED = re.compile(r"\b(?:numbered|weekday)\($")
KNOWN = re.compile(r"\bknown\(\s*&format!\($")
FORMS = ("zero", "one", "two", "few", "many", "other")
# The forms a count takes in each language, by https://cldr.unicode.org/index/cldr-spec/plural-rules. A test of
# crates/app/src/texts.rs holds them against the library Merle counts with.
COUNTS = {
    "da": {"one", "other"},
    "de": {"one", "other"},
    "es": {"one", "many", "other"},
    "fr": {"one", "many", "other"},
    "hi": {"one", "other"},
    "pt-BR": {"one", "many", "other"},
}
# What GPUI Kit's controls ask for by themselves.
LIBRARY = "component."
TOKEN = re.compile(
    r"""(?P<skip>//[^\n]*|/\*.*?\*/|'(?:\\[^']+|[^\\'])')
    |(?P<raw>\b[bc]?r(?P<hashes>\#*)"(?P<inner>.*?)"(?P=hashes))
    |"(?P<text>(?:\\.|[^"\\])*)"
    |(?P<test>\#\[cfg\((?:test|any\(test,\ feature\ =\ "driver"\)|all\(test,[^()]*\))\)\])
    |(?P<open>[(\[{])|(?P<close>[)\]}])""",
    re.S | re.X,
)


def item_end(source, start):
    """Where the item that begins at `start` ends: at its closing brace or its semicolon."""
    depth = 0
    for token in re.compile(TOKEN.pattern + r"|(?P<end>;)", re.S | re.X).finditer(source, start):
        if token["open"]:
            depth += 1
        elif token["close"]:
            depth -= 1
            if depth < 0 or (depth == 0 and token["close"] == "}"):
                return token.end()
        elif token["end"] and depth == 0:
            return token.end()
    return len(source)


def literals(source):
    """Each string literal outside tests, with where it starts, whether a quiet call holds it and whether a call
    puts it on the screen."""
    at, open_calls = 0, [("", 0, False)]
    while token := TOKEN.search(source, at):
        at = token.end()
        if token["test"]:
            at = item_end(source, at)
        elif token["open"]:
            call = source[max(0, at - 200) : at]
            quiet = open_calls[-1][2] or bool(QUIET_CALL.search(call.rpartition("\n")[2]))
            open_calls.append((call, at, quiet))
        elif token["close"]:
            if len(open_calls) > 1:
                open_calls.pop()
        elif not token["skip"]:
            text = token["inner"] if token["raw"] else token["text"]
            quiet = open_calls[-1][2]
            yield token.start(), text, quiet, not quiet and is_shown(source, token, open_calls)


def is_shown(source, literal, open_calls):
    """Whether the calls around `literal` put it on the screen, and it isn't what a condition compares with."""
    before, after = source[max(0, literal.start() - 50) : literal.start()], source[literal.end() : literal.end() + 50]
    if re.search(r"[!=]=\s*$", before) or re.match(r"\s*(?:=>|\||[!=]=)", after):
        return False
    for call, start, _ in reversed(open_calls):
        if SHOWN_BY.search(call):
            return True
        if SHOWN_AFTER_ID.search(call):
            return "," in source[start : literal.start()]
        if not HANDS_ON.search(call):
            return False
    return False


def plain(literal):
    """The literal as it is read, its line breaks in the source left out."""
    literal = re.sub(r"\\\n\s*", "", literal)
    literal = re.sub(r"\\u\{([0-9a-fA-F]+)\}", lambda code: chr(int(code[1], 16)), literal)
    return literal.replace("\\n", "\n").replace('\\"', '"')


def is_words(text, shown):
    """Whether `text` reads as words: more than one, or one with a capital, or any that goes on the screen."""
    text = re.sub(r"\{[^}]*\}", "", text)
    if MARKUP.match(text) or not re.search(r"[^\W\d_]{2}", text):
        return False
    return shown or " " in text or bool(re.match(r"[A-Z][a-z]", text))


def names_after(source, at):
    """The names of the values a `text!` or `plural!` call gives after its key, from `at`."""
    depth, names = 0, set()
    name = re.compile(TOKEN.pattern + r"|,\s*(?P<name>\w+)\s*=(?!=)", re.S | re.X)
    for token in name.finditer(source, at):
        if token["open"]:
            depth += 1
        elif token["close"]:
            depth -= 1
            if depth < 0:
                break
        elif token["name"] and depth == 0:
            names.add(token["name"])
    return names


def placeholders(text):
    return set(re.findall(r"%\{(\w+)\}", text))


def stem(key):
    start, _, form = key.rpartition(".")
    return start if form in FORMS else key


def noted(key, notes):
    while key:
        if key in notes:
            return True
        key = key.rpartition(".")[0]
    return False


def needs_note(text):
    """One or two words, or a text that begins as if inside a sentence, can mean several things: "All sent"."""
    text = re.sub(r"%\{\w+\}", "", text)
    return len(re.findall(r"[^\W\d_][\w'’-]*", text)) <= 2 or text[0].islower()


def read(path, problems):
    """The texts of the catalogue at `path`, after what is wrong with how it is written."""
    raw = path.read_text()
    try:
        texts = json.loads(raw)
    except json.JSONDecodeError as error:
        problems.append(f"locales/{path.name}:{error.lineno}: this isn't JSON: {error.msg}")
        return {}
    if raw != json.dumps(dict(sorted(texts.items())), ensure_ascii=False, indent=2) + "\n":
        problems.append(f"locales/{path.name}: sort it by key, one text a line")
    if "\\" in raw:
        problems.append(f"locales/{path.name}: a text has an escape; it is read in place")
    return texts


def check_language(path, english, problems):
    """Whether the language at `path` has all the `english` texts, each saying as much."""
    if path.stem not in COUNTS:
        problems.append(f"locales/{path.name}: say in COUNTS of scripts/harness/texts.py which forms its counts take")
        return
    texts = read(path, problems)
    wanted = {}
    for key, text in english.items():
        if stem(key) == key:
            wanted[key] = text
            continue
        for form in COUNTS[path.stem]:
            wanted[f"{stem(key)}.{form}"] = english.get(f"{stem(key)}.{'one' if form == 'one' else 'other'}", text)
    for key in sorted(wanted.keys() - texts.keys()):
        problems.append(f"locales/{path.name}: no text for {key} ({wanted[key]!r})")
    for key in sorted(texts.keys() - wanted.keys()):
        problems.append(f"locales/{path.name}: English has no text {key}")
    for key in sorted(texts.keys() & wanted.keys()):
        if not texts[key]:
            problems.append(f"locales/{path.name}: {key} is empty")
        elif (has := placeholders(texts[key])) != (needs := placeholders(wanted[key])):
            named = lambda names: ", ".join(f"%{{{name}}}" for name in sorted(names)) or "none"
            problems.append(f"locales/{path.name}: {key} has the placeholders {named(has)}, the English text {named(needs)}")


def check(crate):
    problems = []
    texts = read(crate / "locales/en.json", problems)
    notes = json.loads((crate / "locales/notes.json").read_text())
    for path in sorted((crate / "locales").glob("*.json")):
        if path.name not in ("en.json", "notes.json"):
            check_language(path, texts, problems)

    asked, numbered = set(), set()
    for path in sorted((crate / "src").rglob("*.rs")):
        file = path.relative_to(crate / "src").as_posix()
        if file in WITHOUT_TEXTS or path.name in WITHOUT_TEXTS:
            continue
        source = path.read_text()
        for start, literal, quiet, shown in literals(source):
            before = source[max(0, start - 200) : start].rstrip()
            where = f"src/{file}:{source.count(chr(10), 0, start) + 1}"
            if call := ASKED.search(before):
                asked.add(literal)
                keys = [literal] if call[1] == "text" else [f"{literal}.one", f"{literal}.other"]
                given = names_after(source, start + len(literal) + 2)
                for key in keys:
                    if key not in texts:
                        problems.append(f"{where}: no English text for {key}")
                    elif literal not in FILLED_BY_THE_SCREEN and placeholders(texts[key]) - {"count"} != given - {"count"}:
                        problems.append(f"{where}: {key} has {placeholders(texts[key])}, the call gives {given}")
            elif NUMBERED.search(before):
                numbered.add(literal)
            elif KNOWN.search(before):
                numbered.add(literal.rpartition(".")[0])
            elif not quiet and not KEY_CONTEXT.search(before) and not LANGUAGE_NAME.search(before):
                text = plain(literal)
                kept = text in IN_EVERY_LANGUAGE or (not shown and text in NOT_SHOWN.get(file, set()))
                if not kept and is_words(text, shown):
                    problems.append(f"{where}: {text!r} is not in the catalogue")

    names = set()
    for key, text in texts.items():
        names |= placeholders(text)
        used = stem(key) in asked or key in asked or key.rpartition(".")[0] in numbered or key.startswith(LIBRARY)
        if not used:
            problems.append(f"locales/en.json: nothing asks for {key}")
        if needs_note(text) and not noted(key, notes["texts"]):
            problems.append(f"locales/notes.json: say what {key} ({text!r}) means")
    for name in sorted(names - set(notes["placeholders"])):
        problems.append(f"locales/notes.json: say what %{{{name}}} stands for")
    for name in sorted(set(notes["placeholders"]) - names):
        problems.append(f"locales/notes.json: no text has %{{{name}}}")
    for key in notes["texts"]:
        if not any(text == key or text.startswith(f"{key}.") for text in texts):
            problems.append(f"locales/notes.json: there is no text {key}")
    return problems


if __name__ == "__main__":
    crate = Path(sys.argv[1]) if len(sys.argv) > 1 else Path(__file__).parents[2] / "crates/app"
    found = check(crate)
    print("\n".join(found) if found else "every text comes from the catalogue")
    sys.exit(bool(found))
