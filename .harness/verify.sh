#!/usr/bin/env bash
set -euo pipefail
# settings.rs Agent access page tells users to connect with merle-mcp, not rust-mail mcp
# Remaining user-visible rust-mail strings in settings.rs, mail.rs:1609 and smime.rs:88 say Merle
cargo nextest run -p app -E 'test(settings_text_names_merle_and_its_mcp_binary) | test(a_refused_login_is_explained_without_the_server_text) | test(unreadable_encryption_names_merle)'
# tools/codemods/267-rename-to-merle.py no longer edits docs/SPEC.md
! grep -q 'docs/SPEC.md' tools/codemods/267-rename-to-merle.py
python3 -c "import ast;ast.parse(open('tools/codemods/267-rename-to-merle.py').read())"
