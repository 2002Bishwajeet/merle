<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/brand/banner-dark.png">
    <img alt="merle. Open code. Sealed letters. Agents by invitation. Over an etching of the Seine at the Pont-au-Change, Paris" src="docs/brand/banner-light.png" width="880">
  </picture>
</p>

# Merle

*Open code. Sealed letters. Agents by invitation.*

A mail client written entirely in Rust, built to keep your mail yours. It reads IMAP and POP3 accounts, sends over SMTP, encrypts and verifies with OpenPGP and S/MIME, keeps everything in an encrypted local store with instant search, and lets AI agents work with your mail only as far as you allow.

**Status: alpha.** The owner uses it daily. Expect rough edges, and keep another client around for now.

## Install

Download the latest build from [Releases](https://github.com/2002Bishwajeet/merle/releases):

- **macOS** (Apple silicon): `Merle_…_aarch64.dmg`. Open it and drag Merle to Applications. Signed with Developer ID and notarised by Apple.
- **Linux** (x86_64): `merle_…_x86_64.AppImage` (make it executable and run it) or `merle_…_amd64.deb` (`sudo apt install ./merle_…_amd64.deb`).
- **Windows**: `merle_…_x64-setup.exe`, experimental: run it to install Merle. It isn't signed with a Windows certificate, so SmartScreen warns first.

Each release lists what changed. The macOS app, the AppImage and the Windows installer check for updates once a day; you can turn that off in Settings › About.

Or build it: `cargo build --release -p app -p mail-mcp` (Rust toolchain from `rust-toolchain.toml`). Linking takes more than 6 GB of memory; on a machine short of it, set `CARGO_PROFILE_RELEASE_LTO=thin`.

## What it does

- Several accounts in one inbox; app passwords today, Gmail and Outlook sign-in next.
- Push sync, offline reading and queued actions that replay when you're back online.
- Remote images blocked by default; HTML is sanitised before it is shown.
- OpenPGP and S/MIME: decrypt, verify, sign and encrypt, with clear trust indicators.
- Passwords and keys stay in your OS keyring; the store is encrypted with SQLCipher.

## Agents

`merle-mcp` gives an agent your mail over MCP, and is off until you turn it on in Settings. You choose the accounts and folders it sees, everything it does is logged, and nothing is sent without your approval.

Any agent that can start a local MCP server can use it. Most take a configuration like this one:

```json
{
  "mcpServers": {
    "merle": { "command": "merle-mcp" }
  }
}
```

`merle-mcp` is on the path when Merle was installed from the `.deb`. On macOS the command is `/Applications/Merle.app/Contents/MacOS/merle-mcp`.

Details in [docs/MCP.md](docs/MCP.md). A headless Merle server, with web and mobile clients, is planned in [#371](https://github.com/2002Bishwajeet/merle/issues/371).

## Contributing

Read [CONTRIBUTING.md](CONTRIBUTING.md). Contributions need the CLA in [CLA.md](CLA.md). `scripts/gate.sh` runs the same checks as CI. Security issues go through [private reporting](SECURITY.md), not public issues.

Licence: AGPL-3.0-or-later; commercial licences are available from the author.

Banner: Charles Meryon, *Le Pont-au-Change, Paris*, 1854 (The Metropolitan Museum of Art, CC0).
