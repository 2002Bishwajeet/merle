#!/usr/bin/env bash
# Runs migrations.sh against throwaway repos: a clean branch, two files with one number in the tree, and
# a branch that adds a number origin/main meanwhile gave to another file, then renumbers it.
set -uo pipefail
script=$(cd "$(dirname "$0")" && pwd)/migrations.sh
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
fail=0
g() { git -C "$tmp/repo" -c user.name=t -c user.email=t@t -c commit.gpgsign=false "$@" >/dev/null; }
add() { touch "$tmp/repo/crates/store/migrations/$1"; g add -A; g commit -qm "$1"; }
# expect <exit> <words the output must contain...>
expect() {
  local want=$1; shift
  out=$(cd "$tmp/repo" && "$script" 2>&1); code=$?
  [ "$code" = "$want" ] || { echo "FAIL $name: exit $code, want $want:"; sed 's/^/    /' <<<"$out"; fail=1; return; }
  for w in "$@"; do
    grep -qF -- "$w" <<<"$out" || { echo "FAIL $name: output lacks '$w':"; sed 's/^/    /' <<<"$out"; fail=1; return; }
  done
  echo "ok $name"
}

mkdir -p "$tmp/repo/crates/store/migrations"
g init -q -b main
add 0017_base.sql

name="clean branch"
g checkout -q -b feature
add 0018_x.sql
g update-ref refs/remotes/origin/main main
expect 0 "migrations: clean"

name="same number twice in the tree"
add 0018_z.sql
expect 1 crates/store/migrations/0018_x.sql crates/store/migrations/0018_z.sql
g rm -q crates/store/migrations/0018_z.sql; g commit -qm "drop 0018_z"

name="branch takes a number origin/main gave to another file"
g checkout -q main
add 0018_y.sql
g update-ref refs/remotes/origin/main main
g checkout -q feature
expect 1 crates/store/migrations/0018_x.sql crates/store/migrations/0018_y.sql

name="renumbered after main's last"
g merge -q --no-edit main
g mv crates/store/migrations/0018_x.sql crates/store/migrations/0019_x.sql
g commit -qm renumber
expect 0 "migrations: clean"

exit $fail
