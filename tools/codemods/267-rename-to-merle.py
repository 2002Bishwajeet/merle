#!/usr/bin/env python3
"""#267: user-visible product name rust-mail -> Merle. Stored names (data dir, keyring,
notifications state file, themes, env vars) stay. Run from the repo root."""
import pathlib, sys

EDITS = {
    "crates/app/src/lib.rs": [
        ("//! The rust-mail desktop app", "//! The Merle desktop app"),
        ('title: Some("rust-mail".into())', 'title: Some("Merle".into())'),
    ],
    "crates/app/src/main.rs": [
        ('"rust-mail is already running"', '"Merle is already running"'),
        ('"rust-mail can\'t open its mail:', '"Merle can\'t open its mail:'),
    ],
    "crates/app/src/desktop.rs": [
        ("/// Another rust-mail already", "/// Another Merle already"),
        ("one rust-mail at a time", "one Merle at a time"),
        ('"rust-mail".into()),', '"Merle".into()),'),
    ],
    "crates/app/src/desktop/linux.rs": [
        ('const APP_NAME: &str = "rust-mail";', 'const APP_NAME: &str = "Merle";'),
        ('"Open rust-mail"', '"Open Merle"'),
    ],
    "crates/app/src/settings.rs": [
        ('"rust-mail is free software."', '"Merle is free software."'),
    ],
    "crates/mcp/Cargo.toml": [('name = "rust-mail-mcp"', 'name = "merle-mcp"')],
    "crates/mcp/tests/binary.rs": [
        ("`rust-mail-mcp`", "`merle-mcp`"),
        ("CARGO_BIN_EXE_rust-mail-mcp", "CARGO_BIN_EXE_merle-mcp"),
    ],
    "crates/mcp/src/server.rs": [
        ('Implementation::new("rust-mail"', 'Implementation::new("merle"'),
        ("from the rust-mail app's", "from the Merle app's"),
    ],
    "crates/mcp/src/run.rs": [
        ("/// `rust-mail-mcp`:", "/// `merle-mcp`:"),
        ('"rust-mail-mcp: {error}"', '"merle-mcp: {error}"'),
        ("Start rust-mail and", "Start Merle and"),
    ],
    "crates/mcp/src/lib.rs": [("(`rust-mail-mcp`)", "(`merle-mcp`)")],
    "README.md": [("# rust-mail (working name)", "# Merle")],
    "docs/MCP.md": [
        ("# Using rust-mail from an agent", "# Using Merle from an agent"),
        ("`rust-mail-mcp` serves", "`merle-mcp` serves"),
        ("claude mcp add rust-mail -- rust-mail-mcp", "claude mcp add merle -- merle-mcp"),
        ('"rust-mail": { "command": "rust-mail-mcp" }', '"merle": { "command": "merle-mcp" }'),
        ("when `rust-mail-mcp` is not", "when `merle-mcp` is not"),
    ],
    "docs/DESIGN.md": [("claude mcp add mail -- rust-mail-mcp", "claude mcp add merle -- merle-mcp")],
    "docs/FEATURES.md": [("- `rust-mail-mcp` binary", "- `merle-mcp` binary")],
    "docs/SPEC.md": [
        ("# rust-mail — product spec", "# Merle — product spec"),
        ("- `rust-mail-mcp` (its", "- `merle-mcp` (its"),
    ],
}
bad = 0
for path, pairs in EDITS.items():
    p = pathlib.Path(path)
    text = p.read_text()
    for old, new in pairs:
        if old not in text:
            print(f"missing in {path}: {old}", file=sys.stderr); bad += 1
        text = text.replace(old, new)
    p.write_text(text)
sys.exit(bad)
