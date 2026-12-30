#!/usr/bin/env bash
# Runs affected.sh in a throwaway workspace: `direct` tests against `fixture`, `indirect` depends on `direct`, and
# `apart` on neither.
set -uo pipefail
script=$(cd "$(dirname "$0")" && pwd)/affected.sh
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
fail=0
cd "$tmp" || exit 1
g() { git -c user.name=t -c user.email=t@t -c commit.gpgsign=false "$@" >/dev/null; }
# crate <name> [<extra manifest lines>]
crate() {
  mkdir -p "crates/$1/src"; touch "crates/$1/src/lib.rs"
  printf '[package]\nname = "%s"\nversion = "0.0.0"\n%s\n' "$1" "${2:-}" > "crates/$1/Cargo.toml"
}
# expect <what affected.sh prints> <changed file>
expect() {
  mkdir -p "$(dirname "$2")"; echo changed >> "$2"
  local out; out=$("$script" 2>&1)
  if [ "$out" = "$1" ]; then echo "ok $2"; else echo "FAIL $2: printed '$out', want '$1'"; fail=1; fi
  g reset -q --hard; g clean -fdq
}

printf '[workspace]\nmembers = ["crates/*"]\nresolver = "3"\n' > Cargo.toml
crate fixture
crate direct $'[dev-dependencies]\nfixture = { path = "../fixture" }'
crate indirect $'[dependencies]\ndirect = { path = "../direct" }'
crate apart
g init -q -b main
g add -A
g commit -qm base
g update-ref refs/remotes/origin/main main

expect "direct fixture indirect" scripts/fixture/seed.sh
expect "direct fixture indirect" scripts/fixture/corpus/INBOX/01.eml
expect "direct indirect" crates/direct/src/lib.rs
expect "" scripts/rss.sh
expect ALL .config/nextest.toml
exit $fail
