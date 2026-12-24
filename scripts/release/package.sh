#!/usr/bin/env bash
# Builds Merle in release and packages it for the host OS with cargo-packager: an AppImage and a .deb on Linux,
# a .app and a .dmg on macOS, an NSIS installer on Windows. The config is [package.metadata.packager] in
# crates/app/Cargo.toml, with the workspace version. On macOS it signs with APPLE_SIGNING_IDENTITY and notarises
# when the APPLE_* variables in docs/RELEASING.md are set, and builds unsigned when they are not.
#   scripts/release/package.sh [out-dir]    default dist/
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
out=${1:-dist}
os=$(uname -s)
case $os in
  Linux) formats=deb,appimage ;;
  Darwin) formats=app,dmg ;;
  MINGW* | MSYS* | CYGWIN*)
    formats=nsis
    # openssl-src configures with Git Bash's own perl otherwise, which lacks modules it needs (#271).
    export OPENSSL_SRC_PERL=${OPENSSL_SRC_PERL:-C:/Strawberry/perl/bin/perl.exe}
    ;;
  *) echo "package.sh: no installer formats for $os" >&2; exit 2 ;;
esac
for tool in cargo-packager jq; do
  command -v "$tool" >/dev/null || { echo "package.sh: $tool is missing (docs/RELEASING.md lists the tools)" >&2; exit 2; }
done

# PRs can't read the update-signing secrets, so they arrive empty, and cargo-packager signs whenever the key is set.
[ -n "${CARGO_PACKAGER_SIGN_PRIVATE_KEY:-}" ] || unset CARGO_PACKAGER_SIGN_PRIVATE_KEY CARGO_PACKAGER_SIGN_PRIVATE_KEY_PASSWORD

cargo build --release --locked -p app -p mail-mcp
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
fi

mkdir -p "$out"
out=$(cd "$out" && pwd)
cd crates/app
# hdiutil sometimes fails with "Resource busy" on CI's Macs, which left v0.2.0-alpha.2 without a .dmg.
tries=1
[ "$os" = Darwin ] && tries=3
until cargo packager --config "$config" --formats "$formats" --out-dir "$out"; do
  tries=$((tries - 1))
  [ "$tries" -gt 0 ] || exit 1
  echo "package.sh: packaging failed, trying again" >&2
  sleep 10
done
