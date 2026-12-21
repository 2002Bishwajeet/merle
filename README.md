<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/brand/banner-dark.png">
    <img alt="merle: fast, private mail for every account you have" src="docs/brand/banner-light.png" width="880">
  </picture>
</p>

# Merle

Merle is the product; `rust-mail` is the repository and crate workspace.

A desktop email client written entirely in Rust: GPUI for the UI, IMAP/SMTP, OpenPGP, an encrypted local store with instant search, and a built-in MCP server so agents can use your mail with your permission. Goal: the lowest memory footprint of any desktop mail client, and a better experience than Thunderbird.

Licence: AGPL-3.0-or-later (commercial licences available from the author). Contributions require signing the CLA in `CLA.md` (see `CONTRIBUTING.md`).

Status: pre-alpha. See `docs/SPEC.md` and `docs/adr/`.

```sh
scripts/gate.sh        # fmt, clippy, tests, licences, diff guard
```
