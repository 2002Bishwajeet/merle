#!/usr/bin/env bash
# Runs patches.sh against made-up lockfiles: our copy alone, a patch Cargo records as unused, and our copy next to a
# published version of the same crate.
set -uo pipefail
script=$(cd "$(dirname "$0")" && pwd)/patches.sh
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
fail=0
git init -q "$tmp"
mkdir -p "$tmp/third_party/engine"
ours=$'[[package]]\nname = "engine"\nversion = "0.3.16"\ndependencies = [\n "other",\n]\n'
other=$'[[package]]\nname = "other"\nversion = "1.0.0"\nsource = "registry+x"\n'
# expect <name> <exit> <words the output must contain> <lockfile entries...>
expect() {
  local name=$1 want=$2 words=$3 out code; shift 3
  printf '%s\n' "$@" > "$tmp/Cargo.lock"
  out=$(cd "$tmp" && "$script" 2>&1); code=$?
  if [ "$code" = "$want" ] && grep -qF -- "$words" <<<"$out"; then echo "ok $name"
  else echo "FAIL $name: exit $code, want $want and '$words':"; sed 's/^/    /' <<<"$out"; fail=1; fi
}
expect "our copy alone" 0 "every patched copy is used" "$ours" "$other"
expect "unused patch" 1 "  engine" "$other" $'[[patch.unused]]\nname = "engine"\nversion = "0.3.16"'
expect "published version next to our copy" 1 "  engine" "$ours" \
  $'[[package]]\nname = "engine"\nversion = "0.4.0"\nsource = "registry+x"\n' "$other"
exit $fail
