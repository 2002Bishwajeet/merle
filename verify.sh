#!/usr/bin/env bash
set -euo pipefail
[ ! -f "$(dirname "$0")/lane" ] || [ -n "${ERGANE_THROTTLED:-}" ] || { echo "verify.sh runs only through the throttle here: <ergane>/bin/throttle.sh bash .harness/verify.sh" >&2; exit 2; }
cd "$(git rev-parse --show-toplevel)"

# "The shared GPU context is dropped when the last window closes, on Wayland and X11, and the next window makes a new
# one (test for the life of the context)."
cargo nextest run --locked -p gpui-pre-wgpu -E 'test(windows_share_one_context_until_the_last_closes) | test(the_next_window_makes_a_new_context)'
for client in wayland x11; do
  file=third_party/gpui-pre-linux/src/linux/$client/client.rs
  # Its drop_window releases the context.
  sed -n '/pub fn drop_window/,/^    }$/p' "$file" | grep -q 'release_unused_context(&state.gpu_context, state.windows.len())'
  # A context made again gets the compositor's GPU, as the first did.
  if grep -n 'compositor_gpu.take()' "$file"; then exit 1; fi
done

# "Opening and closing a window ten times doesn't grow memory (the PR gives the numbers)."
# "The window opens again within 0.5 s on CI, and shows the same mail and scroll position as today."
# CI's ui job opens the real window ten more times under Xvfb. It fails over either budget, and when a window shows other
# mail, another selection or another scroll position than the first. This job has no display.
grep -q -- '--reopen 10' scripts/ui-check.sh
grep -q 'reopen_budget_ms=500 growth_budget_kb=12288$' scripts/ui-check.sh
grep -q 'map({rows, first, selected, scroll}) | unique | length) == 1' scripts/ui-check.sh
grep -q 'fail=1' <(sed -n '/--reopen 10/,$p' scripts/ui-check.sh)
bash -n scripts/ui-check.sh
cargo nextest run --locked -p app -E 'test(reopening_brings_up_the_one_inbox_window) | test(a_reopened_window_lists_the_same_mail_from_the_top) | test(a_window_that_never_opens_ends_the_wait)'

# "The PR gives PSS and private memory with the window closed, before and after, measured the same way."
# The numbers are in the PR body; `merle --reopen <times>` prints both, the same way each time.
grep -q 'private_kb' crates/app/src/reopen.rs
grep -q 'pss_kb' crates/app/src/reopen.rs

# "third_party/README.md lists the change."
grep -q '^## gpui-pre-linux 0.3.16' third_party/README.md
grep -q '#737' third_party/README.md
grep -q 'third_party/gpui-pre-linux' THIRD_PARTY_NOTICES.md
test -f third_party/gpui-pre-linux/LICENSE-APACHE
scripts/harness/patches.sh
