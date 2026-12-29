#!/usr/bin/env bash
# Builds Merle in release and packages it for the host OS with cargo-packager: an AppImage and a .deb on Linux,
# a .app and a .dmg (by dmgbuild) on macOS, an NSIS installer on Windows. On Linux package-server.sh adds the server's
# own .deb and archive, and CI tests them. The config is [package.metadata.packager] in
# crates/app/Cargo.toml, with the workspace version. On macOS it signs with APPLE_SIGNING_IDENTITY and notarises
# when the APPLE_* variables in docs/RELEASING.md are set, and builds unsigned when they are not.
#   scripts/release/package.sh [out-dir]    default dist/
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
out=${1:-dist}
os=$(uname -s)
case $os in
  Linux) formats=deb,appimage tools='dpkg-deb readelf' ;;
  Darwin) formats=app ;;
  MINGW* | MSYS* | CYGWIN*)
    formats=nsis
    # openssl-src configures with Git Bash's own perl otherwise, which lacks modules it needs (#271).
    export OPENSSL_SRC_PERL=${OPENSSL_SRC_PERL:-C:/Strawberry/perl/bin/perl.exe}
    ;;
  *) echo "package.sh: no installer formats for $os" >&2; exit 2 ;;
esac
for tool in cargo-packager jq ${tools:-}; do
  command -v "$tool" >/dev/null || { echo "package.sh: $tool is missing (docs/RELEASING.md lists the tools)" >&2; exit 2; }
done

# PRs can't read the update-signing secrets, so they arrive empty, and cargo-packager signs whenever the key is set.
[ -n "${CARGO_PACKAGER_SIGN_PRIVATE_KEY:-}" ] || unset CARGO_PACKAGER_SIGN_PRIVATE_KEY CARGO_PACKAGER_SIGN_PRIVATE_KEY_PASSWORD

# Packed relative relocations (DT_RELR): the loader reads them in full at every start. glibc 2.36 reads them, and these
# builds need 2.39. Only the x86_64 Linux target reads this variable; merle-server is built without it (#731).
CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS='-C link-arg=-Wl,-z,pack-relative-relocs' cargo build --release --locked -p app -p mail-mcp
# cargo-packager only reads its own config with --config, so this passes it what it would take from Cargo.toml
# itself, plus the signing identity, which it reads from no environment variable.
config=$(cargo metadata --format-version 1 --no-deps --locked | jq -c '
  .target_directory as $target
  | .packages[] | select(.name == "app")
  | .metadata.packager + {version, binariesDir: "\($target)/release"}
  | if env.APPLE_SIGNING_IDENTITY // "" | length > 0 then .macos.signingIdentity = env.APPLE_SIGNING_IDENTITY else . end')

if [ "$os" = Linux ]; then
  # linuxdeploy's strip fails on newer distributions' libraries (unknown section .relr.dyn); they ship stripped.
  export NO_STRIP=1
  # cargo-packager downloads AppRun with mode 0764, and appimagetool now refuses an AppRun others can't run.
  # Fetched here first with 0755, it isn't downloaded again.
  apprun=${XDG_CACHE_HOME:-$HOME/.cache}/.cargo-packager/AppImage/AppRun-$(uname -m)
  [ -f "$apprun" ] || curl -fsSL --create-dirs -o "$apprun" \
    "https://github.com/tauri-apps/binary-releases/releases/download/apprun-old/AppRun-$(uname -m)"
  chmod 755 "$apprun"
  bins=$(jq -r .binariesDir <<<"$config")
  for bin in merle merle-mcp; do
    readelf -S "$bins/$bin" | grep -F .relr.dyn >/dev/null ||
      { echo "package.sh: $bin has no .relr.dyn, so its relocations aren't packed" >&2; exit 1; }
  done
fi

mkdir -p "$out"
out=$(cd "$out" && pwd)
(cd crates/app && cargo packager --config "$config" --formats "$formats" --out-dir "$out")
if [ "$os" = Linux ]; then
  scripts/release/package-server.sh "$out"
  [ -z "${CI:-}" ] || scripts/release/package-server-test.sh "$out"
fi
[ "$os" = Darwin ] || exit 0

# cargo-packager lays its .dmg's window out by scripting Finder, which it skips on CI, so dmgbuild makes the .dmg: it
# writes the layout itself. It needs none of the signing secrets, so it and pip run without the environment.
venv=$(mktemp -d)
trap 'rm -rf "$venv"' EXIT
clean() { env -i PATH="$PATH" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" LANG=en_US.UTF-8 "$@"; }
clean python3 -m venv "$venv"
clean "$venv/bin/pip" install -q --disable-pip-version-check --only-binary :all: --require-hashes \
  -r scripts/release/dmg-requirements.txt
arch=$(uname -m)
dmg=$out/Merle_$(jq -r .version <<<"$config")_${arch/arm64/aarch64}.dmg
# Disk images sometimes fail with "Resource busy" on CI's Macs, which left v0.2.0-alpha.2 without a .dmg.
tries=3
until rm -f "$dmg" && clean "$venv/bin/dmgbuild" -s packaging/macos/dmg.py -D app="$out/Merle.app" \
  -D background=packaging/macos/dmg-background.png -D icon=packaging/icons/merle.icns Merle "$dmg"; do
  tries=$((tries - 1))
  [ "$tries" -gt 0 ] || exit 1
  echo "package.sh: the disk image failed, trying again" >&2
  sleep 10
done
[ -z "${APPLE_SIGNING_IDENTITY:-}" ] || codesign --force --timestamp --sign "$APPLE_SIGNING_IDENTITY" "$dmg"
