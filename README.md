<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/brand/banner-dark.png">
    <img alt="merle. Open code. Sealed letters. Agents by invitation. Over an etching of the Seine at the Pont-au-Change, Paris" src="docs/brand/banner-light.png" width="880">
  </picture>
</p>

# Merle

*Open code. Sealed letters. Agents by invitation.*

Merle is the product and the repository; the crates keep the `rust-mail` workspace name for now.

A desktop email client written entirely in Rust: GPUI for the UI, IMAP/SMTP, OpenPGP, an encrypted local store with instant search, and a built-in MCP server so agents can use your mail with your permission. Goal: the lowest memory footprint of any desktop mail client, and a better experience than Thunderbird.

Licence: AGPL-3.0-or-later (commercial licences available from the author). Contributions require signing the CLA in `CLA.md` (see `CONTRIBUTING.md`).

Status: pre-alpha. See `docs/SPEC.md` and `docs/adr/`.

Run it as `merle`. Give an agent your mail with `claude mcp add merle -- merle-mcp` (see `docs/MCP.md`).

```sh
scripts/gate.sh        # fmt, clippy, tests, licences, diff guard
```

Banner: Charles Meryon, *Le Pont-au-Change, Paris*, 1854 (The Metropolitan Museum of Art, CC0).
