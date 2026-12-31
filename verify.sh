#!/usr/bin/env bash
set -euo pipefail
[ ! -f "$(dirname "$0")/lane" ] || [ -n "${ERGANE_THROTTLED:-}" ] || { echo "verify.sh runs only through the throttle here: <ergane>/bin/throttle.sh bash .harness/verify.sh" >&2; exit 2; }

# "driver::tests::no_screen_shows_english_in_the_test_language passes 20 runs in a row"
# For diagnosis: many runs side by side, as under the suite's load, with the panic message left last.
export RUST_BACKTRACE=0
seq 400 | xargs -P8 -I{} cargo nextest run -p app --lib -E 'test(=driver::tests::no_screen_shows_english_in_the_test_language)'
