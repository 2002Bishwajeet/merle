#!/usr/bin/env bash
# Acceptance contract for #272: installers for Linux, macOS and Windows with cargo-packager.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
version=$(cargo metadata --format-version 1 --no-deps --locked | jq -r '.packages[] | select(.name == "app") | .version')

# "scripts/release/package.sh builds the release app and packages it for the host OS: AppImage and .deb on
# Linux, .app and .dmg on macOS, an NSIS .exe on Windows. It runs on Linux in the PR (the AppImage and .deb
# are produced and listed in the PR)."
scripts/release/package.sh "$tmp/dist"
ls -l "$tmp/dist"
deb=$tmp/dist/merle_${version}_amd64.deb
appimage=$tmp/dist/merle_${version}_x86_64.AppImage
test -s "$deb" && test -x "$appimage"
mkdir "$tmp/deb" && (cd "$tmp/deb" && ar x "$deb" && tar xzf data.tar.gz && tar xzf control.tar.gz)
test -x "$tmp/deb/usr/bin/merle" && test -x "$tmp/deb/usr/bin/merle-mcp"
grep -qx 'Name=Merle' "$tmp/deb/usr/share/applications/merle.desktop"
grep -qx 'Exec=merle %u' "$tmp/deb/usr/share/applications/merle.desktop"
test -s "$tmp/deb/usr/share/icons/hicolor/512x512/apps/merle.png"
grep -qx 'Package: merle' "$tmp/deb/control"
grep -qx "Version: $version" "$tmp/deb/control"
grep -q '^Depends: .*libxkbcommon' "$tmp/deb/control"
(cd "$tmp" && "$appimage" --appimage-extract >/dev/null)
test -x "$tmp/squashfs-root/usr/bin/merle" && test -x "$tmp/squashfs-root/usr/bin/merle-mcp"
grep -qx 'Name=Merle' "$tmp/squashfs-root/merle.desktop"
test -s "$tmp/squashfs-root/.DirIcon"
# The signing identity reaches cargo-packager only when APPLE_SIGNING_IDENTITY is set (PRs and local runs build
# unsigned), and no APPLE_* value is printed: a stand-in cargo-packager records the config it is given.
mkdir "$tmp/bin"
printf '#!/usr/bin/env bash\nwhile [ $# -gt 0 ]; do [ "$1" = --config ] && printf %%s "$2" > "$CONFIG_OUT"; shift; done\n' > "$tmp/bin/cargo-packager"
chmod +x "$tmp/bin/cargo-packager"
env -u APPLE_SIGNING_IDENTITY PATH="$tmp/bin:$PATH" CONFIG_OUT="$tmp/unsigned.json" scripts/release/package.sh "$tmp/stub" > "$tmp/unsigned.log" 2>&1
jq -e '.macos.signingIdentity == null' "$tmp/unsigned.json"
PATH=$tmp/bin:$PATH CONFIG_OUT=$tmp/signed.json APPLE_SIGNING_IDENTITY='Developer ID Application: Test (TEAMID1234)' \
  APPLE_CERTIFICATE=c2VjcmV0LWNlcnQ= APPLE_CERTIFICATE_PASSWORD=secret-password APPLE_API_KEY=KEYID12345 \
  APPLE_API_ISSUER=issuer-0000 APPLE_API_KEY_PATH=/nonexistent/AuthKey_KEYID12345.p8 \
  scripts/release/package.sh "$tmp/stub" > "$tmp/signed.log" 2>&1
jq -e '.macos.signingIdentity == "Developer ID Application: Test (TEAMID1234)"' "$tmp/signed.json"
if grep -E 'c2VjcmV0LWNlcnQ=|secret-password|KEYID12345|issuer-0000' "$tmp/signed.log"; then echo 'package.sh printed a secret' >&2; exit 1; fi

# "Icons for every platform (png sizes, .icns, .ico) are generated from docs/brand/merle-mark.svg by a script
# that is committed, not by hand."
git ls-files --error-unmatch scripts/release/icons.sh
scripts/release/icons.sh "$tmp/icons"
for f in packaging/icons/*; do cmp "$f" "$tmp/icons/$(basename "$f")"; done
test "$(ls packaging/icons | wc -l)" = "$(ls "$tmp/icons" | wc -l)"
for size in 16 32 48 64 128 256 512; do
  file "packaging/icons/merle-$size.png" | grep -q "PNG image data, $size x $size"
done
file packaging/icons/merle.icns | grep -qi 'Mac OS X icon'
file packaging/icons/merle.ico | grep -q 'MS Windows icon resource'
grep -q 'docs/brand/merle-mark.svg' scripts/release/icons.sh

# "The product name is Merle, the binary is merle (after #267), the bundle id is a reverse-DNS id the PR
# states, and the version comes from the workspace version."
packager=$(cargo metadata --format-version 1 --no-deps --locked | jq -c '.packages[] | select(.name == "app") | .metadata.packager')
jq -e '.["product-name"] == "Merle"' <<<"$packager"
jq -e '.identifier == "io.github.2002bishwajeet.merle"' <<<"$packager"
jq -e '[.binaries[] | select(.main)] == [{"path": "merle", "main": true}]' <<<"$packager"
grep -qx 'version.workspace = true' crates/app/Cargo.toml
grep -A4 '^\[workspace.package\]' Cargo.toml | grep -qx "version = \"$version\""

# "docs/RELEASING.md says how to cut a release by tag and what a GitHub release workflow must run on each OS
# (the owner adds the workflow file, a protected path)."
grep -q 'git tag -a v' docs/RELEASING.md
grep -q 'git push origin v' docs/RELEASING.md
for os in '### Linux' '### macOS' '### Windows'; do grep -qx "$os" docs/RELEASING.md; done
grep -q 'cargo install cargo-packager --locked --version 0.11.8' docs/RELEASING.md
grep -q 'scripts/release/package.sh' docs/RELEASING.md
# The owner's comment: the six signing variables are documented.
for v in APPLE_CERTIFICATE APPLE_CERTIFICATE_PASSWORD APPLE_SIGNING_IDENTITY APPLE_API_KEY APPLE_API_ISSUER APPLE_API_KEY_PATH; do
  grep -q "\`$v\`" docs/RELEASING.md
done

# "Unsigned builds are documented: how to open them on macOS (right-click → Open) and past SmartScreen on Windows."
grep -qi 'right-click' docs/RELEASING.md
grep -q 'SmartScreen' docs/RELEASING.md
grep -q 'Run anyway' docs/RELEASING.md
