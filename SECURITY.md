# Security policy

Merle handles mail from strangers, encryption keys and account passwords, so security reports are welcome and taken seriously.

## Reporting a vulnerability

Report privately through GitHub: **Security → Report a vulnerability** on this repository (https://github.com/2002Bishwajeet/rust-mail/security/advisories/new). Please don't open a public issue.

Include what you found, how to reproduce it, and what an attacker gains. You'll get an answer within 7 days. Fixes are released before details are published, and reporters are credited unless they prefer not to be.

## Supported versions

Merle has no stable release yet. Only the latest commit on `main` is supported.

## Scope

In scope:

- parsing and rendering of mail (MIME, HTML sanitising, remote-content blocking, attachments);
- OpenPGP and S/MIME (signature checks, decryption, key and certificate handling);
- the local store and keyring (anything that leaks mail or passwords to disk or to other users);
- the MCP server (anything that lets an agent read hidden accounts, send without approval, or escape the untrusted-content fence);
- IMAP and SMTP connections (TLS validation, credential handling).

Out of scope: weaknesses in a mail server you connect to, and attacks that need an already compromised user account on the machine.
