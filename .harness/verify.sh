#!/usr/bin/env bash
set -euo pipefail
# The app crate's GUI tests run on CI only (too heavy to build under the local cap), so these blocks check the source.
# Each negated check uses `if ...; then exit 1; fi` because `! cmd` never trips errexit.
# settings.rs Agent access page tells users to connect with merle-mcp, not rust-mail mcp
grep -q 'Agents connect with merle-mcp' crates/app/src/settings.rs
if grep -n 'rust-mail mcp' crates/app/src/settings.rs; then exit 1; fi
# Remaining user-visible rust-mail strings in settings.rs, mail.rs:1609 and smime.rs:88 say Merle
if grep -n '"[^"]*rust-mail' crates/app/src/settings.rs crates/app/src/smime.rs; then exit 1; fi
if grep -n 'rust-mail doesn' crates/app/src/mail.rs; then exit 1; fi
# tools/codemods/267-rename-to-merle.py no longer edits docs/SPEC.md
if grep -n 'docs/SPEC.md' tools/codemods/267-rename-to-merle.py; then exit 1; fi
python3 -c "import ast;ast.parse(open('tools/codemods/267-rename-to-merle.py').read())"
