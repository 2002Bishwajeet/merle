#!/usr/bin/env bash
# Sets the workspace version in Cargo.toml and Cargo.lock. The release workflow does it in its checkout, so a tag names
# the version without a commit on main.
#   scripts/release/set-version.sh <version>
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
version=${1:-}
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+(-(alpha|beta)\.[0-9]+)?$ ]] ||
  { echo "set-version.sh: '$version' is not X.Y.Z, X.Y.Z-alpha.N or X.Y.Z-beta.N" >&2; exit 2; }
manifest=$(sed "/^\[workspace.package\]/,/^\[/s/^version = .*/version = \"$version\"/" Cargo.toml)
printf '%s\n' "$manifest" >Cargo.toml
cargo update --workspace
grep -qxF "version = \"$version\"" Cargo.lock
