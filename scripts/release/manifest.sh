#!/usr/bin/env bash
# Writes latest.json, the manifest Merle's updater reads from the latest release (crates/app/src/update.rs), from the
# update packages in a directory: for each, its URL on the release, the minisign signature cargo-packager writes beside
# it as <package>.sig when CARGO_PACKAGER_SIGN_PRIVATE_KEY is set, and its format. It then signs latest.json with the
# same key as latest.json.sig, which the app checks before it trusts the version (docs/RELEASING.md, "Signing updates").
#   scripts/release/manifest.sh <dir> <tag>    writes <dir>/latest.json and <dir>/latest.json.sig
set -euo pipefail
[ $# -eq 2 ] || { echo "usage: scripts/release/manifest.sh <dir> <tag>" >&2; exit 2; }
dir=$1 tag=$2
base="https://github.com/${GITHUB_REPOSITORY:-2002Bishwajeet/merle}/releases/download/$tag"
platforms='{}'
# add <platform> <format> <glob>: the macOS runner is Apple silicon, so its .app is aarch64.
add() {
  local file
  for file in "$dir"/$3; do
    [ -f "$file" ] || continue
    [ -f "$file.sig" ] || { echo "manifest.sh: $file has no .sig (is CARGO_PACKAGER_SIGN_PRIVATE_KEY set?)" >&2; exit 1; }
    platforms=$(jq -c --arg platform "$1" --arg format "$2" --arg url "$base/${file##*/}" --rawfile signature "$file.sig" \
      '. + {($platform): {url: $url, signature: ($signature | rtrimstr("\n")), format: $format}}' <<<"$platforms")
  done
}
add linux-x86_64 appimage 'merle_*_x86_64.AppImage'
add macos-aarch64 app 'Merle.app.tar.gz'
add windows-x86_64 nsis 'merle_*_x64-setup.exe'
[ "$platforms" != '{}' ] || { echo "manifest.sh: no update packages in $dir" >&2; exit 1; }
jq -n --arg version "${tag#v}" --arg date "$(date -u +%Y-%m-%dT%H:%M:%SZ)" --argjson platforms "$platforms" \
  '{version: $version, pub_date: $date, platforms: $platforms}' >"$dir/latest.json"
cargo packager signer sign "$dir/latest.json"
