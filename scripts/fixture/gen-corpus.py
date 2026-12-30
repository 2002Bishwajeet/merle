#!/usr/bin/env python3
"""Writes the seed corpus to scripts/fixture/corpus/<mailbox>/NN-<slug>.eml.

Output is deterministic (fixed dates, Message-IDs and MIME boundaries), so rerunning it only
changes files when this script changes. Run: python3 scripts/fixture/gen-corpus.py
"""

import base64
import hashlib
import shutil
import struct
import zlib
from datetime import datetime, timedelta, timezone
from email import policy
from email.message import EmailMessage
from email.utils import format_datetime
from pathlib import Path

OUT = Path(__file__).resolve().parent / "corpus"
ALICE = "Alice Example <alice@rust-mail.test>"
BOB = "Bob Example <bob@rust-mail.test>"
CAROL = "Carol Jones <carol@example.org>"
DAVE = "Dave Müller <dave@example.net>"
NEWS = "Weekly Digest <news@lists.example.com>"
START = datetime(2026, 11, 2, 9, 0, tzinfo=timezone.utc)

written = {}


def message(n, sender, to, subject, at=None, **headers):
    msg = EmailMessage(policy=policy.SMTP)
    msg["From"] = sender
    msg["To"] = to
    msg["Subject"] = subject
    msg["Date"] = format_datetime(START + timedelta(hours=7 * (n if at is None else at)))
    msg["Message-ID"] = f"<{n}@corpus.rust-mail.test>"
    for name, value in headers.items():
        msg[name.replace("_", "-")] = value
    return msg


def save(mailbox, kind, msg):
    for i, part in enumerate(msg.walk()):
        if part.is_multipart():
            part.set_boundary(f"=_rm_{sum(written.values())}_{i}")
    written[mailbox] = written.get(mailbox, 0) + 1
    path = OUT / mailbox / f"{written[mailbox]:02}-{kind}.eml"
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(msg.as_bytes())


def plain(n, mailbox, sender, to, subject, body, at=None, **headers):
    msg = message(n, sender, to, subject, at, **headers)
    msg.set_content(body)
    save(mailbox, "plain", msg)


def html(n, mailbox, sender, to, subject, body, alternative=True):
    msg = message(n, sender, to, subject)
    markup = f"<html><body><h1>{subject}</h1><p>{body}</p><p><a href=\"https://example.com/{n}\">Read more</a></p></body></html>"
    if alternative:
        msg.set_content(f"{subject}\n\n{body}\n\nRead more: https://example.com/{n}")
        msg.add_alternative(markup, subtype="html")
    else:
        msg.set_content(markup, subtype="html")
    save(mailbox, "html", msg)


def png(width, height, rgb):
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    rows = b"".join(b"\0" + bytes(rgb) * width for _ in range(height))
    header = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b"")


def pdf(text):
    stream = f"BT /F1 18 Tf 72 720 Td ({text}) Tj ET".encode()
    return b"%PDF-1.4\n" + b"\n".join([
        b"1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj",
        b"2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj",
        b"3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R "
        b"/Resources << /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >> >> endobj",
        b"4 0 obj << /Length %d >> stream\n%s\nendstream endobj" % (len(stream), stream),
        b"trailer << /Root 1 0 R >>\n%%EOF\n",
    ])


def with_attachments(n, mailbox, sender, to, subject, body, files):
    msg = message(n, sender, to, subject)
    msg.set_content(body)
    for name, maintype, subtype, data in files:
        msg.add_attachment(data, maintype=maintype, subtype=subtype, filename=name)
    save(mailbox, "attachments", msg)


def armor(data):
    crc = 0xB704CE
    for byte in data:
        crc ^= byte << 16
        for _ in range(8):
            crc = (crc << 1) ^ 0x1864CFB if crc & 0x800000 else crc << 1
    b64 = base64.b64encode(data).decode()
    lines = [b64[i:i + 64] for i in range(0, len(b64), 64)]
    checksum = base64.b64encode((crc & 0xFFFFFF).to_bytes(3, "big")).decode()
    return "\n".join(["-----BEGIN PGP MESSAGE-----", "", *lines, "=" + checksum, "-----END PGP MESSAGE-----", ""])


def pgp_mime(n, mailbox, sender, to):
    """RFC 3156 §4 structure. The ciphertext is filler bytes in an SEIPD packet: decryptable
    GnuPG fixtures belong to the pgp crate (#10)."""
    filler = b"".join(hashlib.sha256(bytes([i])).digest() for i in range(4))
    packet = bytes([0xC0 | 18, len(filler) + 1, 1]) + filler
    msg = message(n, sender, to, "Encrypted: quarterly numbers", MIME_Version="1.0")
    msg.add_header("Content-Type", "multipart/encrypted", protocol="application/pgp-encrypted")
    control = EmailMessage(policy=policy.SMTP)
    control.set_content(b"Version: 1\n", maintype="application", subtype="pgp-encrypted", cte="7bit")
    control.add_header("Content-Description", "PGP/MIME version identification")
    payload = EmailMessage(policy=policy.SMTP)
    payload.set_content(armor(packet).encode(), maintype="application", subtype="octet-stream",
                        cte="7bit", disposition="inline", filename="encrypted.asc")
    payload.add_header("Content-Description", "OpenPGP encrypted message")
    msg.set_payload([control, payload])
    save(mailbox, "pgp", msg)


def inbox():
    senders = [BOB, CAROL, DAVE, NEWS]
    for n in range(10):
        plain(n, "INBOX", senders[n % 4], ALICE, f"Plain note {n + 1}",
              f"Hi Alice,\n\nThis is plain text message number {n + 1}.\n\nCheers\n")
    for n in range(10, 16):
        html(n, "INBOX", NEWS, ALICE, f"Digest issue {n - 9}", f"Highlights for issue {n - 9}.")
    for n in range(16, 18):
        html(n, "INBOX", CAROL, ALICE, f"HTML only {n - 15}", "This message has no text part.", alternative=False)
    with_attachments(18, "INBOX", BOB, ALICE, "Invoice attached", "The invoice is attached.\n",
                     [("invoice.pdf", "application", "pdf", pdf("Invoice 42"))])
    with_attachments(19, "INBOX", CAROL, ALICE, "Holiday photos", "Two pictures from the trip.\n",
                     [("sunset.png", "image", "png", png(4, 4, (250, 120, 40))),
                      ("sea.png", "image", "png", png(4, 4, (20, 90, 200)))])
    with_attachments(20, "INBOX", DAVE, ALICE, "Expenses spreadsheet", "Numbers for November.\n",
                     [("expenses.csv", "text", "csv", b"item,amount\ntrain,42.50\nhotel,180.00\n")])
    with_attachments(21, "INBOX", BOB, ALICE, "Meeting invite and notes", "See attached.\n",
                     [("notes.txt", "text", "plain", b"Agenda:\n1. Sync engine\n2. Store\n"),
                      ("agenda.pdf", "application", "pdf", pdf("Agenda"))])
    for n, subject in enumerate(["Grüße aus München", "日本語の件名テスト", "Привет из Москвы", "Party time 🎉"], 22):
        plain(n, "INBOX", DAVE, ALICE, subject, f"Non-ASCII subject: {subject}\n")
    pgp_mime(26, "INBOX", BOB, ALICE)


def thread():
    """Five messages, alternating INBOX and Sent, linked by In-Reply-To and References."""
    ids = []
    for i in range(5):
        n = 30 + i
        mine = i % 2 == 1
        headers = {}
        if ids:
            headers = {"In_Reply_To": ids[-1], "References": " ".join(ids)}
        subject = "Plans for the release" if i == 0 else "Re: Plans for the release"
        sender, to = (ALICE, BOB) if mine else (BOB, ALICE)
        plain(n, "Sent" if mine else "INBOX", sender, to, subject, f"Thread message {i + 1} of 5.\n", **headers)
        ids.append(f"<{n}@corpus.rust-mail.test>")


def archive():
    for n in range(40, 52):
        if n % 3 == 0:
            html(n, "Archive", NEWS, ALICE, f"Old digest {n}", "Archived newsletter.")
        else:
            plain(n, "Archive", CAROL, ALICE, f"Archived note {n}", f"Old message {n}.\n")


def sent():
    for n in range(60, 66):
        plain(n, "Sent", ALICE, [BOB, CAROL][n % 2], f"Sent note {n}", f"Alice wrote message {n}.\n")


def scripts():
    """Right-to-left and complex scripts, for glyph coverage in the list and reader (#138).
    Dated before the rest of the Inbox, so they sit at the bottom, clear of the rows the UI flows act on."""
    for n, subject, body in [
        (70, "مرحبا بالعالم", "مرحبا يا أليس، هذه رسالة تجريبية باللغة العربية.\n"),
        (71, "שלום עולם", "שלום אליס, זו הודעת בדיקה בעברית.\n"),
        (72, "नमस्ते दुनिया", "नमस्ते ऐलिस, यह हिन्दी में एक परीक्षण संदेश है।\n"),
    ]:
        plain(n, "INBOX", DAVE, ALICE, subject, body, at=n - 73)


def conversation():
    """A three-message thread whose replies quote what came before, the last in HTML as Gmail
    sends it, and a newsletter with a remote image and one-click List-Unsubscribe (#55). Dated
    before everything else, so they sit at the bottom of the Inbox: the reader flow reaches them
    by wrapping up from the top row."""
    first = "Shall we go to Lisbon in March? Flights are cheap in the second week.\n\nCarol\n"
    plain(80, "INBOX", CAROL, ALICE, "Lisbon in March?", first, at=-12)
    second = ("Count me in. I can book the flat near Alfama.\n\nBob\n\n"
              "On Mon, 26 Oct 2026 at 01:00, Carol Jones <carol@example.org> wrote:\n"
              + "".join(f"> {line}\n" if line else ">\n" for line in first.rstrip("\n").split("\n")))
    plain(81, "INBOX", BOB, ALICE, "Re: Lisbon in March?", second, at=-11,
          In_Reply_To="<80@corpus.rust-mail.test>", References="<80@corpus.rust-mail.test>")
    msg = message(82, CAROL, ALICE, "Re: Lisbon in March?", at=-10,
                  In_Reply_To="<81@corpus.rust-mail.test>",
                  References="<80@corpus.rust-mail.test> <81@corpus.rust-mail.test>")
    reply = "Lovely. I booked the flights for the 9th."
    msg.set_content(f"{reply}\n\nCarol\n\nOn Mon, Bob Example wrote:\n> Count me in.\n")
    msg.add_alternative(
        f"<div dir=\"ltr\"><p>{reply}</p><p>Carol</p></div><br>"
        "<div class=\"gmail_quote gmail_quote_container\"><div class=\"gmail_attr\">On Mon, Bob Example wrote:</div>"
        "<blockquote class=\"gmail_quote\"><p>Count me in. I can book the flat near Alfama.</p></blockquote></div>",
        subtype="html")
    save("INBOX", "html", msg)

    msg = message(83, NEWS, ALICE, "Spring sale: 30% off", at=-13,
                  List_Unsubscribe="<mailto:leave@lists.example.com?subject=unsubscribe>, <https://lists.example.com/u/alice>",
                  List_Unsubscribe_Post="List-Unsubscribe=One-Click")
    msg.set_content("Spring sale\n\nEverything is 30% off this week.\n")
    msg.add_alternative(
        "<html><body><h1>Spring sale</h1><img src=\"https://images.lists.example.com/spring.png\" "
        "width=\"480\" height=\"160\" alt=\"Spring flowers\"><p>Everything is 30% off this week.</p>"
        "<p><a href=\"https://lists.example.com/sale\">Shop now</a></p></body></html>",
        subtype="html")
    save("INBOX", "html", msg)


# Made once with the pgp crate from a throwaway key for carol@example.org (#52): the value of an
# Autocrypt header offering her key, and a PGP/MIME signed message (RFC 3156 §5) from its
# Content-Type on. The signature covers only the signed part, so the headers around it are free
# to change.
CAROL_AUTOCRYPT = """addr=carol@example.org; keydata=
 xjMEayDwmRYJKwYBBAHaRw8BAQdAS30serW/Yf5BXhyRzBjg5ppgUG8ogw97QfgzZvWZjOrN
 H0Nhcm9sIEpvbmVzIDxjYXJvbEBleGFtcGxlLm9yZz7ChgQTFggALgUCayDwmRYhBGaG+aFa
 wx2vrX8VZK+vkK+Zn9qbAhsDAh4BAQsBFQEWAScCGQEACgkQr6+Qr5mf2psY0AEAhr34Udx0
 SWYyd+tSzbW51+aFX5Md/9E355z991tC7HUBAKEL/bSxlVk9s0y9OJH80iG1qhoe5X8rHYIy
 3RstCLUBzjgEayDwmRIKKwYBBAGXVQEFAQEHQPKZ5HrgXOpcsmTbZNPUVMbsLS8ZSIDvtu6J
 9XaA5+djAwEIB8J4BBgWCAAgBQJrIPCZAhsMFiEEZob5oVrDHa+tfxVkr6+Qr5mf2psACgkQ
 r6+Qr5mf2pvxugD/RuzaGz+MeEATe3Nrj8QtkV6tMkT00B8WJXakz0OkHKMA/RbXBKubK9Qy
 eqQ8kRBh2ycaDhJ/UBExuFZlMXVCOU4B"""

CAROL_SIGNED = """Content-Type: multipart/signed; micalg="pgp-sha256";
 protocol="application/pgp-signature";
 boundary="18f15dcc1fb66884_bb0487572201d18c_295226eb928cdf91"

--18f15dcc1fb66884_bb0487572201d18c_295226eb928cdf91
Content-Type: text/plain; charset="utf-8"
Content-Transfer-Encoding: quoted-printable

Alice,

The 08:12 from Porto gets in at 11:05. I signed this one so you can see it'=
s from me.

Carol

--18f15dcc1fb66884_bb0487572201d18c_295226eb928cdf91
Content-Type: application/pgp-signature
Content-Disposition: attachment; filename="signature.asc"
Content-Transfer-Encoding: base64

LS0tLS1CRUdJTiBQR1AgU0lHTkFUVVJFLS0tLS0KCnduVUVBQllJQUIwV0lRUm1odm1oV3NNZHI2
MS9GV1N2cjVDdm1aL2Ftd1VDYXlEd21RQUtDUkN2cjVDdm1aL2EKbXdESUFQNHk2NEprZXg5a2Z2
MXlnS09keHlvZFhQZ2VvNVJXT1Zid1NzbVJIU05JYWdEN0JhaWlVNzM1UzM5KworZUd1NUk2SERz
aHFZZzJkSEVMQTNuQ2FQZmRZalE4PQo9dHhDSgotLS0tLUVORCBQR1AgU0lHTkFUVVJFLS0tLS0K

--18f15dcc1fb66884_bb0487572201d18c_295226eb928cdf91--
"""


def save_signed(kind, msg, signed):
    """`signed`, the last headers and the body, below the headers of `msg`, byte for byte."""
    head = msg.as_bytes().split(b"\r\n\r\n")[0]
    written["INBOX"] = written.get("INBOX", 0) + 1
    path = OUT / "INBOX" / f"{written['INBOX']:02}-{kind}.eml"
    path.write_bytes(head + b"\r\n" + signed.replace("\n", "\r\n").encode())


def autocrypt_signed():
    """Carol's signed message whose Autocrypt header offers her key, so reading it keeps the key;
    her signature checks out with that key but reads as not verified, since anyone can offer a key
    that way (#52). Dated after the conversation and before the other
    scripts, clear of the rows the UI flows act on."""
    msg = message(84, CAROL, ALICE, "Signed: train times for Lisbon", at=-6)
    save_signed("signed", msg, f"Autocrypt: {CAROL_AUTOCRYPT}\nMIME-Version: 1.0\n{CAROL_SIGNED}")


# Made once with the smime crate from a throwaway certificate for dave@example.net, issued by a test
# authority nobody trusts (#313): an S/MIME signed message (RFC 8551 §3.5.3) from its Content-Type on.
DAVE_SIGNED = """Content-Type: multipart/signed; protocol="application/pkcs7-signature";
 micalg="sha-256";
 boundary="18f5ef518b3cafe8_460a8d771be0beae_378c9b33f0a92a73"

--18f5ef518b3cafe8_460a8d771be0beae_378c9b33f0a92a73
Content-Type: text/plain; charset="utf-8"
Content-Transfer-Encoding: quoted-printable

Alice,

The hotel by the river has two rooms left. I signed this one with my work c=
ertificate,
so you can see it's from me.

Dave M=C3=BCller

--18f5ef518b3cafe8_460a8d771be0beae_378c9b33f0a92a73
Content-Type: application/pkcs7-signature; name="smime.p7s"
Content-Disposition: attachment; filename="smime.p7s"
Content-Transfer-Encoding: base64

MIIFHAYJKoZIhvcNAQcCoIIFDTCCBQkCAQExDTALBglghkgBZQMEAgEwCwYJKoZIhvcNAQcBoIID
KjCCAyYwggIOoAMCAQICCBsSP1FK0dl5MA0GCSqGSIb3DQEBCwUAMBgxFjAUBgNVBAMMDU1lcmxl
IFRlc3QgQ0EwHhcNMjUxMjMwMDQ1OTE5WhcNMjcxMjMwMDQ1OTE5WjAPMQ0wCwYDVQQDDARkYXZl
MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEAs/UeZP9/sObto+dOu9vEZLolzITVpJr3
HAlCd6qKqe+ompUSmFCYPaVLL/e9OhkhInA/Q4BW88I16Qn4J5xMpigHMLCwyPtqdCIEdrsoE8Gv
fQPQpOYm9GCMJ/c/hdNOPPjSQ8ne3aW4HJhQTpjk/UvovmQ2RUIKN7TDHBv8En+0vbYQX66RTQnj
WVqkw+LoRlzhU1VOmuCyoMusuFFSaxHnbvIyRvAoMlF+X0J1Rrud/nC5Mf5B0wkJG6j/wi0km0rk
djF2HMgIy60Xsy4CFg/7pCm0VzNNo29lO2p3dOKY9l5nDubAhKZT/WCIE8ljaA4zxxTR/cb6+J0r
iKIFmwIDAQABo30wezAdBgNVHQ4EFgQUqfuSfIbMscX3fcWsYiQeOGBzrDUwHwYDVR0jBBgwFoAU
eiGBNJhajlgY3TazMTADVgedQMIwDAYDVR0TAQH/BAIwADAOBgNVHQ8BAf8EBAMCBeAwGwYDVR0R
BBQwEoEQZGF2ZUBleGFtcGxlLm5ldDANBgkqhkiG9w0BAQsFAAOCAQEAuRgXBo/BC26sH2vhHN7q
Iv3v5A2INUO9XKxYXeZhSk1U582Qxz+HAwX30NXQ6RsDfrNdaowYSYSJNARpwCzY32JkPuBLALgj
7RNa8IFsmWdxDAbsuv5+nd8cs4LqdLc4eWo2EgN1vCcqhEq0fFb6CHqSwxSo7oAc63aExji8oRVH
azCa8tWyKsa6qqoFkMA3+f/vUy/ANoZX/0DkoiO0+3/2jGTrDf+Qc8YGRu/F0v2t1fetoONSExfx
Fp1i5lvFMyE5uHaPoSKVBbC3Q9Z/rrLyJJTcT/Wwpq9ahCu3BanwloDWHKQUQEsK4dh72cQ99M3s
AMnm9h5tScfVY4jpizGCAbgwggG0AgEBMCQwGDEWMBQGA1UEAwwNTWVybGUgVGVzdCBDQQIIGxI/
UUrR2XkwCwYJYIZIAWUDBAIBoGkwGAYJKoZIhvcNAQkDMQsGCSqGSIb3DQEHATAcBgkqhkiG9w0B
CQUxDxcNMjYxMjMwMDQ1OTE5WjAvBgkqhkiG9w0BCQQxIgQgpBW0icKIwjx7vkpnZDp6o0YRa2o3
toosiW2HHdarOF4wDQYJKoZIhvcNAQELBQAEggEAaMr/LeLmapHOPkKeGnpVUjUl2zcq6S6QdCLK
tEe89AUKkTwHKLSt9Nupa1HHrA+HNazSc/SGsh7rQl44owbAG3Xg7ABXHcUR5SezLPsD9UBI1NAc
gJLAPkAryGfb9FOosA3hZE4sKgX/ugiZBnekkyZx6XbMHMPNBXid7kBz0AGp8E5qL+2F9tEtPsLl
JgqIjNGZdyKlYI/vaMPi3BtrCT5gWFlbUYw4GS7RfduDcHila62OyC7DnSrSkTwfQn4So8L1vnK+
Gwa6YXJgB428n5UV/85nBJykykq0pHDFJisWC9fafyYU7EciIaagccamSiE+IWeaEDG2p2N7T7AY
WQ==

--18f5ef518b3cafe8_460a8d771be0beae_378c9b33f0a92a73--
"""


def smime_signed():
    """Dave's signed message: the signature matches, its certificate leads to no trusted root. Dated
    between the conversation and Carol's signed message, clear of the rows the UI flows act on.
    `crates/mime/tests/corpus/37-smime-signed.eml` is a copy of it."""
    msg = message(85, DAVE, ALICE, "S/MIME: the hotel by the river", at=-7)
    save_signed("smime-signed", msg, f"MIME-Version: 1.0\n{DAVE_SIGNED}")


if __name__ == "__main__":
    shutil.rmtree(OUT, ignore_errors=True)
    inbox()
    thread()
    archive()
    sent()
    scripts()
    conversation()
    autocrypt_signed()
    smime_signed()
    print(", ".join(f"{box}: {count}" for box, count in sorted(written.items())))
