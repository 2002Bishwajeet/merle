#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
# The window title, Linux app name, notification titles, error messages and About line say Merle.
grep -q 'title: Some("Merle".into())' crates/app/src/lib.rs
grep -q 'APP_NAME: &str = "Merle"' crates/app/src/desktop/linux.rs
grep -q '"Merle is already running"' crates/app/src/main.rs
grep -q 'Merle is free software' crates/app/src/settings.rs
scripts/harness/serial.sh cargo nextest run -p app --lib -E 'test(window_title_is_merle)'
# The app binary is merle and the MCP binary is merle-mcp; docs give 'claude mcp add merle -- merle-mcp'.
grep -q 'name = "merle"' crates/app/Cargo.toml
grep -q 'name = "merle-mcp"' crates/mcp/Cargo.toml
grep -q 'claude mcp add merle -- merle-mcp' README.md docs/MCP.md
scripts/harness/serial.sh cargo nextest run -p mail-mcp -E 'test(server_name_is_merle)'
# Data dir, keyring service, notifications state file and theme names keep rust-mail values.
grep -q 'STATE_FILE: &str = "rust-mail/notifications"' crates/app/src/desktop.rs
grep -q '"rust-mail Light"' crates/app/src/theme/mod.rs
scripts/harness/serial.sh cargo nextest run -p mail-store -E 'test(stored_names_are_unchanged)'
# Crate names, workspace layout and repo name unchanged.
grep -q '^name = "app"' crates/app/Cargo.toml
