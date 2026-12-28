#!/usr/bin/env bash
# Fails when Cargo doesn't use one of our patched copies (`[patch.crates-io]`, third_party/README.md): after an upgrade
# the build takes the published crate instead, without our fix, and Cargo only warns. It records such a patch in
# Cargo.lock, and the gate's builds are --locked, so the lockfile is up to date. When something
# else, like a dev-dependency, keeps our old copy in use, the published crate sits next to it in Cargo.lock: the entry with
# a `source`.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
unused=$(sed -n '/^\[\[patch\.unused\]\]$/,/^$/s/^name = "\(.*\)"$/\1/p' Cargo.lock)
for d in third_party/*/; do
  name=$(basename "$d")
  published=$(sed -n "/^name = \"$name\"\$/,/^\$/s/^source = .*/$name/p" Cargo.lock)
  [ -z "$published" ] || unused+=${unused:+$'\n'}$name
done
if [ -n "$unused" ]; then
  echo "patches: Cargo doesn't use our patched copy, or not everywhere, of:"
  sort -u <<<"$unused" | sed 's/^/  /'
  echo "  Move the patch to the version Cargo.lock has, as third_party/README.md says, or drop it if it's no longer needed."
  exit 1
fi
echo "patches: every patched copy is used"
