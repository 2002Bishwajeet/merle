#!/usr/bin/env bash
# Trims target/ before CI saves it to the cache, as Swatinem/rust-cache did: keeps the dependencies' build artifacts
# and drops the workspace crates' (rebuilt after every change anyway), incremental data and the final binaries.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
[ -d target ] || exit 0
mapfile -t names < <(cargo metadata --no-deps --format-version 1 | jq -r '.packages[] | .name, .targets[].name' | sort -u)
for dir in target/*/; do
  [ -d "${dir}deps" ] || continue
  rm -rf "${dir}incremental"
  find "$dir" -maxdepth 1 -type f -delete
  for n in "${names[@]}"; do
    u=${n//-/_}
    rm -rf "${dir}deps/$u-"* "${dir}deps/lib$u-"* "${dir}.fingerprint/$n-"* "${dir}build/$n-"*
  done
done
du -sh target
