#!/usr/bin/env bash
set -euo pipefail
[ ! -f "$(dirname "$0")/lane" ] || [ -n "${ERGANE_THROTTLED:-}" ] || { echo "verify.sh runs only through the throttle here: <ergane>/bin/throttle.sh bash .harness/verify.sh" >&2; exit 2; }
cd "$(dirname "$0")/.."

# "`rg -c 'open_alert_dialog' crates/app/src` finds matches only in components/confirm.rs and later.rs."
found=$(rg -l 'open_alert_dialog' crates/app/src | sort | tr '\n' ' ')
[ "$found" = "crates/app/src/components/confirm.rs crates/app/src/later.rs " ]

# "has_active_dialog guards appear only inside the helper."
for file in compose.rs settings.rs unsubscribe.rs print.rs settings/agents.rs settings/rules.rs settings/identities.rs settings/encryption.rs tab_editor.rs; do
  # Test modules read has_active_dialog to assert on it.
  ! sed '/^mod tests\|^#\[cfg(test)\]/,$d' "crates/app/src/$file" | rg -q 'has_active_dialog'
done
for function in delete_for_good delete_selected_draft ask_folder_name delete_folder; do
  ! sed -n "/^    fn $function(/,/^    }/p" crates/app/src/inbox.rs | rg -q 'has_active_dialog'
done
cargo nextest run -p app -E 'test(a_second_question_waits_for_the_first)'

# "Every dialog keeps its title, button text and danger styling (tests or the settings, folders and compose UI flows)."
# The settings, folders, compose, rules, identities and agents flows run in CI's ui job.
cargo nextest run -p app -E 'test(a_refused_name_keeps_the_prompt_open) | test(printing_a_decrypted_message_asks_first)'

# "Net change removes at least 120 lines."
# The helper's own tests are not counted: they are new coverage, not the dialogs' code.
git diff --numstat origin/main...HEAD -- crates/app/src | awk '{a+=$1; d+=$2} END {print a, d}' > /tmp/ergane-merle-311-lines
read -r added removed < /tmp/ergane-merle-311-lines
tests=$(sed -n '/^#\[cfg(test)\]/,$p' crates/app/src/components/confirm.rs | wc -l)
[ $((removed - added + tests)) -ge 120 ]

# "Behaviour-preserving apart from the bug named; existing tests and scripts/ui flows still pass."
# The suite and the ui job cover this.
