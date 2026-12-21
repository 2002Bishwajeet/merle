#!/usr/bin/env bash
# Acceptance contract for #246: Reader: HTML mail renders white in dark mode.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
render() { scripts/harness/serial.sh cargo nextest run -p mail-render --locked "$@"; }
app() { scripts/harness/serial.sh cargo nextest run -p app --locked "$@"; }

# "In dark appearance, an HTML message with no colours of its own renders with the theme's
# background and text colour. Render test comparing the page background pixel to the theme token."
render -E 'test(dark_paper_paints_the_theme_background_and_text)'
app -E 'test(the_dark_paper_is_the_theme_background_and_text)'

# "An HTML message that sets light backgrounds or dark text on its own (a typical newsletter)
# stays readable in dark mode: either the content is shown on a light card inside the dark
# reader, or its colours are adapted so text contrast is at least 4.5:1. The PR states which
# and why. Render test on a fixture newsletter."
render -E 'test(a_newsletter_with_its_own_colours_is_kept_on_a_light_card_in_dark) | test(newsletter_text_on_the_light_card_reaches_4_5_to_1)'

# "Switching appearance while a message is open re-renders it in the new appearance without
# reopening. UI test."
app -E 'test(switching_appearance_renders_the_open_message_again)'

# "Light appearance renders exactly as before. Existing render tests pass unchanged."
render
git diff --quiet origin/main -- ':(glob)crates/render/src/lib.rs' || {
  # The existing tests' assertions stay as they were: none of their lines are removed.
  removed=$(git diff origin/main -- crates/render/src/lib.rs | grep -E '^-[^-]' | grep -cE 'assert' || true)
  [ "$removed" -eq 0 ]
}

echo "verify: #246 acceptance contract passed"
