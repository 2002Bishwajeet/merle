#!/usr/bin/env bash
# Installs cargo tools on a Linux CI runner from their GitHub releases, each checked against a pinned SHA-256 (the
# one the release publishes), into ~/.cargo/bin. The gate job holds the Ergane deploy key, so it can't use a
# third-party installer action (#402). To bump a tool, change its URL and checksum together.
#   scripts/ci-tools.sh cargo-nextest cargo-deny
set -euo pipefail
declare -A url sha
url[cargo-nextest]=https://github.com/nextest-rs/nextest/releases/download/cargo-nextest-0.9.154/cargo-nextest-0.9.154-x86_64-unknown-linux-gnu.tar.gz
sha[cargo-nextest]=4168dffaa1d41dd9490c7027e4f59fe654d0a139cebcc96bf418d42c7c4b0e31
url[cargo-deny]=https://github.com/EmbarkStudios/cargo-deny/releases/download/0.22.3/cargo-deny-0.22.3-x86_64-unknown-linux-musl.tar.gz
sha[cargo-deny]=f035cdae94653ba549241b4ef9e442b35649e9f7f5c1ee462381571763a9ff8c
bin=${CARGO_HOME:-$HOME/.cargo}/bin
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
for tool in "$@"; do
  [ -n "${url[$tool]:-}" ] || { echo "ci-tools: no pinned release for $tool" >&2; exit 1; }
  curl -fsSL --retry 3 --connect-timeout 20 -o "$tmp/$tool.tar.gz" "${url[$tool]}"
  echo "${sha[$tool]}  $tmp/$tool.tar.gz" | sha256sum -c --quiet -
  mkdir "$tmp/$tool"
  tar -xzf "$tmp/$tool.tar.gz" -C "$tmp/$tool"
  install -m 755 "$(find "$tmp/$tool" -type f -name "$tool" | head -1)" "$bin/$tool"
  "$bin/$tool" --version
done
