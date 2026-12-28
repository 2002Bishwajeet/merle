#!/usr/bin/env bash
# rerun-test.sh <test> [--dry-run]: runs one nextest test, by its full name, and builds only the test programs that can
# hold it. `--workspace` links every one of them, at about 1 GB of memory each.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
name=$1 fn=${1##*::}
crates=() targets=()
while IFS= read -r file; do
  crate=${file#crates/} crate=${crate%%/*}
  [ -f "crates/$crate/Cargo.toml" ] || continue
  crates+=(-p "$(sed -n 's/^name *= *"\(.*\)"/\1/p' "crates/$crate/Cargo.toml" | head -1)")
  case ${file#"crates/$crate/"} in
    src/*)
      targets+=(--bins)
      [ ! -f "crates/$crate/src/lib.rs" ] || targets+=(--lib) ;;
    tests/*/*) targets+=(--tests) ;;
    tests/*)
      stem=${file##*/} stem=${stem%.rs}
      targets+=(--test "$stem")
      # Another test program can hold the same file as a module.
      while IFS= read -r other; do other=${other##*/}; targets+=(--test "${other%.rs}"); done \
        < <(grep -lE "^(pub )?mod $stem;" "crates/$crate"/tests/*.rs || true) ;;
    *) targets+=(--tests) ;;
  esac
done < <(git grep -lwE "fn $fn" -- 'crates/*.rs')
[ ${#crates[@]} -gt 0 ] || crates=(--workspace)
command=(cargo nextest run --no-fail-fast "${crates[@]}" "${targets[@]}" -E "test(=$name)")
[ "${2:-}" != --dry-run ] || { printf '%s\n' "${command[*]}"; exit 0; }
exec "${command[@]}"
