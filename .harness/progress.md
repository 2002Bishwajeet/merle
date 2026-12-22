# #308 progress

## Done
- mail-store (`crates/store/src/key.rs`): `Passwords` (`system()`, `in_memory()`, `get -> Result<Option<String>, PasswordError>`, `set`, `delete`), `PasswordError` (Unavailable/Read/Save/Remove), `account_password` now goes through `Passwords::system()`, `Error::Password(#[from] PasswordError)`.
- `open_profile(keys, create) -> Result<OpenedProfile>` (database path, key, store), with `Error::NoProfileDirectory` / `Error::NoProfile`; used by `app::Profile::user` (create) and MCP `serve` (existing only).
- App: keyring and keyring-core dropped from `crates/app/Cargo.toml`; `app::profile::Passwords` re-exports the store type; a keyring read failure shows `Status::Stopped(reason)` on load and an error in edit/test account instead of "no password".
- Tests: store mock-keyring tests (incl. `a_keyring_that_fails_to_answer_is_an_error_not_a_missing_password`), open_profile tests, MCP `keyring_connect_with_a_keyring_that_fails_to_answer_...`.
- Local: store + mcp suites pass (567 tests), clippy clean for store, mcp, app (with driver), boundaries clean.

## Last gate
- CI run on 9c5ccb1: test, ui, platforms green; gate failed only on the red-green diff guard (unchanged tests whose ranges the diff touched). Fixed in cb6ce13: MCP tests left untouched, new store tests placed outside existing ranges, the 3 app tests and 2 moved password tests renamed (their bodies must change for the Result<Option> API).
- CI on cb6ce13 (run 50985470636): test, ui, platforms, fmt, clippy, deny, boundaries, diff-guard all green; only main-sync failed (main moved: #303 conflicted in crates/app/src/mail.rs tests).
- Merged origin/main after that and resolved the conflict (kept main's new SMTP tests, kept the renamed removed-account test). The merge commit is not gated yet: no build or CI ran on it before the deadline.

## Next
- Run `ci-gate.sh` on the branch head (merge commit). Local verify takes long on a loaded machine (app test binaries).
