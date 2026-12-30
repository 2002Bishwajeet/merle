#!/usr/bin/env python3
"""A mail server for the iPhone app's UI tests, which scripts/mobile-ios.sh starts: the simulator shares the Mac's
network. IMAP on port 31994 and SMTP on 31466 of 127.0.0.1, with a certificate made here, which only debug builds take
and only from this computer. It has one account, whose password is "right-password", with one email in its inbox. It
takes any message to send, but none to refused@example.org. It prints what it hears, and refuses a command it doesn't
know. How sync copes with a real server is tested in
crates/mobile-core/tests/fixture_sync.rs.
"""

from __future__ import annotations

import re
import socketserver
import ssl
import subprocess
import sys
import tempfile
import threading
from pathlib import Path

PASSWORD = "right-password"
TLS = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
CAPABILITIES = "CAPABILITY IMAP4rev1 IDLE UIDPLUS MOVE"
HEAD = (
    "From: Ada Lovelace <ada@example.org>\r\nTo: bea@merle.invalid\r\nSubject: The engine is ready\r\n"
    "Date: Tue, 29 Dec 2026 09:00:00 +0000\r\nMessage-ID: <ready@example.org>\r\n"
    "MIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n"
)
TEXT = "Come and see it turn on Thursday.\r\n"
SELECTED = (
    "* 1 EXISTS\r\n* 0 RECENT\r\n* FLAGS (\\Seen \\Flagged \\Deleted \\Answered \\Draft)\r\n"
    "* OK [PERMANENTFLAGS (\\Seen \\Flagged \\Deleted \\Answered \\Draft \\*)] kept\r\n"
    "* OK [UIDVALIDITY 1] valid\r\n* OK [UIDNEXT 2] next\r\n"
)
ADA = '(("Ada Lovelace" NIL "ada" "example.org"))'
ITEMS = {
    "FLAGS": "()",
    "INTERNALDATE": '"29-Dec-2026 09:00:00 +0000"',
    "RFC822.SIZE": str(len(HEAD + TEXT)),
    "ENVELOPE": f'("Tue, 29 Dec 2026 09:00:00 +0000" "The engine is ready" {ADA} {ADA} {ADA} '
    '((NIL NIL "bea" "merle.invalid")) NIL NIL NIL "<ready@example.org>")',
    "BODYSTRUCTURE": f'("TEXT" "PLAIN" ("CHARSET" "utf-8") NIL NIL "7BIT" {len(TEXT)} 1 NIL NIL NIL NIL)',
}


def section(name: str, start: int | None, length: int | None) -> str:
    """The part of the email that BODY[name]<start.length> asks for."""
    text = HEAD + TEXT if name == "" else HEAD if name.startswith("HEADER") else TEXT
    label = f"BODY[{name}]"
    if start is not None:
        text, label = text[start : start + (length or 0)], f"{label}<{start}>"
    return f"{label} {{{len(text)}}}\r\n{text}"


def fetched(wanted: str) -> str:
    answers = ["UID 1"]
    for name, start, length, item in re.findall(r"BODY(?:\.PEEK)?\[([^\]]*)\](?:<(\d+)\.(\d+)>)?|([A-Z0-9.]+)", wanted):
        if item in ITEMS:
            answers.append(f"{item} {ITEMS[item]}")
        elif not item:
            answers.append(section(name, int(start) if start else None, int(length) if length else None))
    return f"* 1 FETCH ({' '.join(answers)})\r\n"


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
        while line := self.rfile.readline().decode().rstrip("\r\n"):
            print("IMAP", line, flush=True)
            tag, _, command = line.partition(" ")
            name = command.upper()
            data = ""
            if name.startswith("LOGIN"):
                if PASSWORD not in command:
                    self.say(f"{tag} NO [AUTHENTICATIONFAILED] wrong password\r\n")
                    continue
            elif name.startswith("CAPABILITY"):
                data = f"* {CAPABILITIES}\r\n"
            elif name.startswith("LIST"):
                data = '* LIST (\\HasNoChildren) "/" INBOX\r\n'
            elif name.startswith(("SELECT", "EXAMINE")):
                data = SELECTED
            elif name.startswith("STATUS"):
                data = "* STATUS INBOX (MESSAGES 1 UIDNEXT 2 UIDVALIDITY 1 UNSEEN 1)\r\n"
            elif name.startswith("UID SEARCH"):
                data = "* SEARCH 1\r\n"
            elif fetch := re.match(r"UID FETCH (\S+) (.*)", name):
                # Only the first UID exists, and `*` is the last one there is.
                data = fetched(fetch[2]) if fetch[1].startswith("1") or "*" in fetch[1] else ""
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
