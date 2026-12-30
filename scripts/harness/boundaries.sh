#!/usr/bin/env bash
# Fails when a crate depends on a workspace crate or UI toolkit its layer may not use (CLAUDE.md, Layout).
# Dev-dependencies and optional deps behind a test feature are free; this checks what ships.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
cargo metadata --format-version 1 --no-deps | python3 -c '
import json, sys
# Normal (shipped) workspace dependencies each crate may have. A new crate must be added here.
ALLOWED = {
    "engine": set(),
    "fixture": set(),
    "mail-mime": {"engine"},
    "homebase": {"engine"},
    "imap": {"engine"},
    "mail-pop3": {"engine"},
    "mail-smtp": {"engine", "mail-mime"},
    "mail-pgp": {"engine", "mail-mime"},
    "mail-smime": {"mail-mime"},
    "mail-store": {"engine", "mail-mime"},
    "mail-render": {"engine", "mail-mime"},
    "mail-service": {"engine", "homebase", "imap", "mail-mime", "mail-pgp", "mail-pop3", "mail-smime", "mail-smtp", "mail-store"},
    "mail-mcp": {"engine", "mail-mime", "mail-pgp", "mail-store", "imap", "mail-smtp", "mail-service"},
    "mail-server": {"engine", "imap", "mail-mcp", "mail-pgp", "mail-service", "mail-smtp", "mail-store", "fixture"},
    "mobile-core": {"engine", "imap", "mail-mime", "mail-pgp", "mail-pop3", "mail-service", "mail-smime", "mail-smtp", "mail-store", "fixture"},
    "app": {"engine", "imap", "mail-mime", "mail-pgp", "mail-render", "mail-service", "mail-smime", "mail-smtp", "mail-store", "fixture"},
}
WHY = {
    "app": "The app and the MCP server depend on the engine, never on each other (ADR-0006, #102).",
    "mail-mcp": "The app and the MCP server depend on the engine, never on each other (ADR-0006, #102).",
    "mail-server": "The server runs the account service without a window: it never depends on the app (ADR-0009, #375).",
    "mobile-core": "The phone apps run the engine and the account service without the desktop app (ADR-0005, #393).",
    "engine": "The engine depends on no other workspace crate, so UniFFI can wrap it alone (ADR-0005).",
}
LAYERS = "Layers: engine <- protocol crates (imap, pop3, mime, smtp, pgp, smime, homebase, store) <- service <- app / mcp / server / mobile-core."
UI = ("gpui", "gpui-kit", "blitz", "blitz-dom", "blitz-html", "blitz-paint")
UI_OK = {"app", "mail-render"}
bad = []
for p in json.load(sys.stdin)["packages"]:
    name = p["name"]
    if name not in ALLOWED:
        bad.append(f"{name}: new crate. Add it to ALLOWED in scripts/harness/boundaries.sh with the workspace crates it may use, and say why in the PR.")
        continue
    for d in p["dependencies"]:
        if d.get("kind") == "dev":
            continue
        dep = d["name"]
        if d.get("path"):
            if dep == "fixture" and not d.get("optional") and name != "fixture":
                bad.append(f"{name} -> fixture: the test mail server may only be a dev-dependency or an optional test feature.")
            elif dep not in ALLOWED[name]:
                bad.append(f"{name} -> {dep}: not allowed. {WHY.get(name, WHY.get(dep, LAYERS))} Move the shared code down into engine or mail-mime instead of adding this edge.")
        elif dep.startswith(UI) and name not in UI_OK:
            bad.append(f"{name} -> {dep}: only app and mail-render may use UI crates. The engine never depends on GPUI; put UI code in app.")
if bad:
    print("boundaries: crate dependency rules broken:")
    print("\n".join("  " + b for b in bad))
    sys.exit(1)
print("boundaries: clean")
'
