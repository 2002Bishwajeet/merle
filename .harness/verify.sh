#!/usr/bin/env bash
set -euo pipefail
# The app crate's GUI tests run on CI only (too heavy to build under the local cap), so these blocks check the source.
# settings.rs Agent access page tells users to connect with merle-mcp, not rust-mail mcp
grep -q 'Agents connect with merle-mcp' crates/app/src/settings.rs
! grep -q 'rust-mail mcp' crates/app/src/settings.rs
# Remaining user-visible rust-mail strings in settings.rs, mail.rs:1609 and smime.rs:88 say Merle
! grep -n '"[^"]*rust-mail' crates/app/src/settings.rs crates/app/src/smime.rs
! grep -n 'rust-mail doesn' crates/app/src/mail.rs
# tools/codemods/267-rename-to-merle.py no longer edits docs/SPEC.md
! grep -q 'docs/SPEC.md' tools/codemods/267-rename-to-merle.py
python3 -c "import ast;ast.parse(open('tools/codemods/267-rename-to-merle.py').read())"
