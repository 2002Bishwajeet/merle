#!/usr/bin/env bash
# Fuzzes the parsers that read what a server, a sender or a web page wrote (fuzz/), each target for a
# while. A crash fails the run and leaves its input in fuzz/artifacts/<target>/.
#   scripts/fuzz.sh [seconds] [target…]    60 seconds of every target by default
# Needs `rustup toolchain install nightly --profile minimal` and `cargo install cargo-fuzz --locked`. What a run learns
# stays in fuzz/corpus/<target>/ (ignored by git), and the next run starts from it.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
seconds=${1:-60}
targets=("${@:2}")
[ ${#targets[@]} = 0 ] && targets=(attachments authorization calendar imap mime oauth pgp sanitize)
messages=(scripts/fixture/corpus crates/mime/tests/corpus)
for target in "${targets[@]}"; do
  case $target in
    attachments) max_len=8192 seeds=(fuzz/seeds/attachments) ;;
    authorization) max_len=2048 seeds=(fuzz/seeds/authorization) ;;
    calendar) max_len=4096 seeds=(fuzz/seeds/calendar) ;;
    imap) max_len=4096 seeds=(fuzz/seeds/imap) ;;
    mime) max_len=4096 seeds=("${messages[@]}") ;;
    oauth) max_len=2048 seeds=(fuzz/seeds/oauth) ;;
    pgp) max_len=8192 seeds=(crates/pgp/tests/fixtures) ;;
    # Enough to nest past the sanitiser's limit; more only makes slow inputs.
    sanitize) max_len=2048 seeds=(fuzz/seeds/sanitize "${messages[@]}") ;;
    *) echo "fuzz: no target $target (attachments, authorization, calendar, imap, mime, oauth, pgp, sanitize)" >&2; exit 2 ;;
  esac
  mkdir -p "fuzz/corpus/$target"
  echo "== $target: ${seconds}s"
  cargo +nightly fuzz run "$target" "fuzz/corpus/$target" "${seeds[@]}" -- \
    -max_total_time="$seconds" -max_len=$max_len -timeout=10 -rss_limit_mb=1024 -print_final_stats=1
done
