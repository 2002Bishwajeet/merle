#!/usr/bin/env bash
# Trims target/ before CI saves it to the cache, as Swatinem/rust-cache did: keeps the dependencies' build artifacts
# and drops the workspace crates' (rebuilt after every change anyway), incremental data and the final binaries.
# Fails when it finds nothing of the workspace to drop: then cargo's layout changed, as it did in 1.100, and the cache
# would grow to many times its size without anyone noticing.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
[ -d target ] || exit 0
mapfile -t names < <(cargo metadata --no-deps --format-version 1 | jq -r '.packages[].name' | sort -u)
dropped=0
for dir in target/*/build/; do
  [ -d "$dir" ] || continue
  profile=${dir%build/}
  rm -rf "${profile}incremental" "${profile}examples"
  find "$profile" -maxdepth 1 -type f -delete
  # Since cargo 1.100, everything a package builds is in build/<package>/.
  for n in "${names[@]}"; do
    [ -d "$dir$n" ] || continue
    rm -rf "${dir:?}$n"
    dropped=$((dropped + 1))
  done
done
du -sh target
[ "$dropped" -gt 0 ] || { echo "no workspace crate found under target/*/build/: cargo's layout changed, fix this script" >&2; exit 1; }
