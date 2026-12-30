#!/usr/bin/env python3
"""A mail server for the iPhone app's UI tests, which scripts/mobile-ios.sh starts: the simulator shares the Mac's
network. IMAP on port 31994 and SMTP on 31466 of 127.0.0.1, with a certificate made here, which only debug builds take
and only from this computer. Any account signs in with the password "right-password" and has one email in its inbox.
Searching for a word finds 39 more that a sync doesn't get; for an account whose name starts with "later", the first of
them is in the inbox from then on. An answer to a search for "slowly" takes three seconds. It takes any message to
send, but none to refused@example.org. It prints what it hears, and refuses a command it doesn't know. How sync copes
with a real server is tested in crates/mobile-core/tests/fixture_sync.rs.
"""

from __future__ import annotations

import re
import socketserver
import ssl
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

PASSWORD = "right-password"
TLS = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
CAPABILITIES = "CAPABILITY IMAP4rev1 IDLE UIDPLUS MOVE"
TEXT = "Come and see it turn on Thursday.\r\n"
ADA = '(("Ada Lovelace" NIL "ada" "example.org"))'
LAST = 40
# The accounts whose inbox has a second email.
later: set[str] = set()


def subject(uid: int) -> str:
    return "The engine is ready" if uid == 1 else f"The engine, letter {uid}"


def date(uid: int) -> str:
    return f"Tue, 29 Dec 2026 09:{uid - 1:02}:00 +0000"


def head(uid: int) -> str:
    return (
        f"From: Ada Lovelace <ada@example.org>\r\nTo: bea@merle.invalid\r\nSubject: {subject(uid)}\r\n"
        f"Date: {date(uid)}\r\nMessage-ID: <ready{uid}@example.org>\r\n"
        "MIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n"
    )


def items(uid: int) -> dict[str, str]:
    return {
        "FLAGS": "()",
        "INTERNALDATE": f'"29-Dec-2026 09:{uid - 1:02}:00 +0000"',
        "RFC822.SIZE": str(len(head(uid) + TEXT)),
        "ENVELOPE": f'("{date(uid)}" "{subject(uid)}" {ADA} {ADA} {ADA} '
        f'((NIL NIL "bea" "merle.invalid")) NIL NIL NIL "<ready{uid}@example.org>")',
        "BODYSTRUCTURE": f'("TEXT" "PLAIN" ("CHARSET" "utf-8") NIL NIL "7BIT" {len(TEXT)} 1 NIL NIL NIL NIL)',
    }


def selected(count: int) -> str:
    return (
        f"* {count} EXISTS\r\n* 0 RECENT\r\n* FLAGS (\\Seen \\Flagged \\Deleted \\Answered \\Draft)\r\n"
        "* OK [PERMANENTFLAGS (\\Seen \\Flagged \\Deleted \\Answered \\Draft \\*)] kept\r\n"
        f"* OK [UIDVALIDITY 1] valid\r\n* OK [UIDNEXT {count + 1}] next\r\n"
    )


def searched(key: str, count: int) -> list[int]:
    """The emails with every word of `key`, or those in the inbox when it has none."""
    words = [word.lower() for word in re.findall(r'TEXT "?([^" )]+)', key)]
    if "slowly" in words:
        time.sleep(3)
    if not words:
        return list(range(1, count + 1))
    return [uid for uid in range(1, LAST + 1) if all(word in (head(uid) + TEXT).lower() for word in words)]


def named(uids: str, count: int) -> list[int]:
    """The emails of a set like 2,5:9 or 1:*, where * is the last in the inbox."""
    found: set[int] = set()
    for part in uids.replace("*", str(count)).split(","):
        ends = [int(end) for end in part.split(":")]
        found.update(range(min(ends), max(ends) + 1))
    return sorted(found & set(range(1, LAST + 1)))


def section(uid: int, name: str, start: int | None, length: int | None) -> str:
    """The part of the email that BODY[name]<start.length> asks for."""
    text = head(uid) + TEXT if name == "" else head(uid) if name.startswith("HEADER") else TEXT
    label = f"BODY[{name}]"
    if start is not None:
        text, label = text[start : start + (length or 0)], f"{label}<{start}>"
    return f"{label} {{{len(text)}}}\r\n{text}"


def fetched(uid: int, wanted: str) -> str:
    answers = [f"UID {uid}"]
    known = items(uid)
    for name, start, length, item in re.findall(r"BODY(?:\.PEEK)?\[([^\]]*)\](?:<(\d+)\.(\d+)>)?|([A-Z0-9.]+)", wanted):
        if item in known:
            answers.append(f"{item} {known[item]}")
        elif not item:
            answers.append(section(uid, name, int(start) if start else None, int(length) if length else None))
    return f"* {uid} FETCH ({' '.join(answers)})\r\n"


class Mail(socketserver.StreamRequestHandler):
    def encrypt(self) -> None:
        self.request = TLS.wrap_socket(self.request, server_side=True)
        self.setup()

    def say(self, words: str) -> None:
        self.wfile.write(words.encode())


class Imap(Mail):
    def handle(self) -> None:
        self.encrypt()
        self.say(f"* OK [{CAPABILITIES}] ready\r\n")
        account = ""
        while line := self.rfile.readline().decode().rstrip("\r\n"):
            print("IMAP", line, flush=True)
            tag, _, command = line.partition(" ")
            name = command.upper()
            data = ""
            count = 2 if account in later else 1
            if name.startswith("LOGIN"):
                if PASSWORD not in command:
                    self.say(f"{tag} NO [AUTHENTICATIONFAILED] wrong password\r\n")
                    continue
                account = command.split()[1].strip('"')
            elif name.startswith("CAPABILITY"):
                data = f"* {CAPABILITIES}\r\n"
            elif name.startswith("LIST"):
                data = '* LIST (\\HasNoChildren) "/" INBOX\r\n'
            elif name.startswith(("SELECT", "EXAMINE")):
                data = selected(count)
            elif name.startswith("STATUS"):
                data = f"* STATUS INBOX (MESSAGES {count} UIDNEXT {count + 1} UIDVALIDITY 1 UNSEEN {count})\r\n"
            elif name.startswith("UID SEARCH"):
                found = searched(command, count)
                data = f"* SEARCH {' '.join(map(str, found))}\r\n"
                if found[count:] and account.startswith("later"):
                    later.add(account)
            elif fetch := re.match(r"UID FETCH (\S+) (.*)", name):
                data = "".join(fetched(uid, fetch[2]) for uid in named(fetch[1], count))
            elif name == "IDLE":
                self.say("+ waiting\r\n")
                self.rfile.readline()
            elif name == "LOGOUT":
                self.say(f"* BYE\r\n{tag} OK done\r\n")
                return
            elif not name.startswith(("NOOP", "UID STORE")):
                self.say(f"{tag} BAD not here\r\n")
                continue
            self.say(f"{data}{tag} OK done\r\n")


class Smtp(Mail):
    """Port 465 is the one that begins encrypted; on any other the app asks for it."""

    def handle(self) -> None:
        self.say("220 ready\r\n")
        while line := self.rfile.readline().decode().strip():
            print("SMTP", line, flush=True)
            name = line.split()[0].upper()
            if name == "DATA":
                self.say("354 go on\r\n")
                while (text := self.rfile.readline().decode()) not in ("", ".\r\n"):
                    print("SMTP text", text.rstrip("\r\n"), flush=True)
            if "REFUSED@EXAMPLE.ORG" in line.upper():
                self.say("550 5.1.1 nobody here has that address\r\n")
                continue
            answers = {"EHLO": "250-fake\r\n250-STARTTLS\r\n250 AUTH PLAIN LOGIN", "AUTH": "235 signed in", "STARTTLS": "220 go on", "QUIT": "221 bye"}
            self.say(f"{answers.get(name, '250 fine')}\r\n")
            if name == "STARTTLS":
                self.encrypt()


class Server(socketserver.ThreadingTCPServer):
    allow_reuse_address = True
    daemon_threads = True

    def handle_error(self, request, client_address) -> None:
        print("lost a client:", repr(sys.exc_info()[1]), flush=True)


def main() -> None:
    with tempfile.TemporaryDirectory() as directory:
        key, certificate = Path(directory, "key.pem"), Path(directory, "certificate.pem")
        subprocess.run(
            ["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2", "-subj", "/CN=127.0.0.1"]
            + ["-keyout", key, "-out", certificate],
            check=True,
            capture_output=True,
        )
        TLS.load_cert_chain(certificate, key)
    imap, smtp = Server(("127.0.0.1", 31994), Imap), Server(("127.0.0.1", 31466), Smtp)
    threading.Thread(target=smtp.serve_forever, daemon=True).start()
    imap.serve_forever()


if __name__ == "__main__":
    main()
