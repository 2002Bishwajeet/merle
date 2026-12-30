#!/usr/bin/env python3
"""Writes a Thunderbird profile that has the mail fixture's bob as its one account, with his password saved and the
fixture's self-signed certificate accepted, so that Thunderbird syncs without anyone typing.
    thunderbird-profile.py <empty directory>
First-run pages and questions are answered, and the start page, which is a web page, is off. Every other setting
keeps its default."""
import base64
import ctypes
import hashlib
import json
import pathlib
import ssl
import sys

HOST, IMAPS_PORT, SMTPS_PORT = "127.0.0.1", 31993, 31465
EMAIL, PASSWORD = "bob@rust-mail.test", "bob-fixture-pw"

profile = pathlib.Path(sys.argv[1])

SSL_TLS, PLAIN_PASSWORD = 3, 3
server, outgoing = "mail.server.server1.", "mail.smtpserver.smtp1."
prefs = {
    "mail.accountmanager.accounts": "account1",
    "mail.accountmanager.defaultaccount": "account1",
    "mail.account.account1.server": "server1",
    "mail.account.account1.identities": "id1",
    server + "type": "imap",
    server + "hostname": HOST,
    server + "port": IMAPS_PORT,
    server + "socketType": SSL_TLS,
    server + "authMethod": PLAIN_PASSWORD,
    server + "userName": EMAIL,
    server + "name": EMAIL,
    server + "login_at_startup": True,
    server + "check_new_mail": True,
    "mail.identity.id1.useremail": EMAIL,
    "mail.identity.id1.fullName": "Bob",
    "mail.identity.id1.valid": True,
    "mail.identity.id1.smtpServer": "smtp1",
    "mail.smtpservers": "smtp1",
    "mail.smtp.defaultserver": "smtp1",
    outgoing + "hostname": HOST,
    outgoing + "port": SMTPS_PORT,
    outgoing + "try_ssl": SSL_TLS,
    outgoing + "authMethod": PLAIN_PASSWORD,
    outgoing + "username": EMAIL,
    "mail.provider.suppress_dialog_on_startup": True,
    "mail.shell.checkDefaultClient": False,
    "mail.rights.version": 1,
    "mailnews.start_page.enabled": False,
    "mailnews.start_page_override.mstone": "ignore",
    "datareporting.policy.dataSubmissionPolicyBypassNotification": True,
}
(profile / "user.js").write_text("".join(f"user_pref({json.dumps(k)}, {json.dumps(v)});\n" for k, v in prefs.items()))

certificate = ssl.PEM_cert_to_DER_cert(ssl.get_server_certificate((HOST, IMAPS_PORT)))
digest = hashlib.sha256(certificate).hexdigest().upper()
fingerprint = ":".join(digest[at : at + 2] for at in range(0, len(digest), 2))
SHA256 = "OID.2.16.840.1.101.3.4.2.1"
(profile / "cert_override.txt").write_text(
    "".join(f"{HOST}:{port}:\t{SHA256}\t{fingerprint}\t\n" for port in (IMAPS_PORT, SMTPS_PORT))
)


class Item(ctypes.Structure):
    _fields_ = [("type", ctypes.c_uint), ("data", ctypes.c_void_p), ("len", ctypes.c_uint)]


# Thunderbird keeps passwords encrypted under a key in the profile's NSS database, here one without a master password.
nss = ctypes.CDLL("libnss3.so")
nss.PK11_GetInternalKeySlot.restype = ctypes.c_void_p


def done(status):
    if status != 0:
        sys.exit(f"NSS can't save the password: error {nss.PORT_GetError()}")


done(nss.NSS_InitReadWrite(f"sql:{profile}".encode()))
slot = ctypes.c_void_p(nss.PK11_GetInternalKeySlot())
done(nss.PK11_InitPin(slot, b"", b""))
nss.PK11_FreeSlot(slot)


def encrypted(text):
    raw = text.encode()
    buffer = ctypes.create_string_buffer(raw, len(raw))
    clear, sealed = Item(0, ctypes.addressof(buffer), len(raw)), Item()
    done(nss.PK11SDR_Encrypt(ctypes.byref(Item()), ctypes.byref(clear), ctypes.byref(sealed), None))
    return base64.b64encode(ctypes.string_at(sealed.data, sealed.len)).decode()


logins = [
    {
        "id": number,
        "hostname": origin,
        "httpRealm": origin,
        "formSubmitURL": None,
        "usernameField": "",
        "passwordField": "",
        "encryptedUsername": encrypted(EMAIL),
        "encryptedPassword": encrypted(PASSWORD),
        "guid": f"{{00000000-0000-4000-8000-00000000000{number}}}",
        "encType": 1,
        "timeCreated": 0,
        "timeLastUsed": 0,
        "timePasswordChanged": 0,
        "timesUsed": 1,
    }
    for number, origin in enumerate((f"imap://{HOST}", f"smtp://{HOST}"), 1)
]
(profile / "logins.json").write_text(json.dumps({"nextId": len(logins) + 1, "logins": logins, "version": 3}))
done(nss.NSS_Shutdown())
