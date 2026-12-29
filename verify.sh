#!/usr/bin/env bash
# Acceptance contract of #827. The PR gives the memory with compose closed; CI's ui job draws the screenshots.
set -euo pipefail
[ ! -f "$(dirname "$0")/lane" ] || [ -n "${ERGANE_THROTTLED:-}" ] || { echo "verify.sh runs only through the throttle here: <ergane>/bin/throttle.sh bash .harness/verify.sh" >&2; exit 2; }
cd "$(git rev-parse --show-toplevel)"

# "Misspelt words in the body and the subject get an underline that differs from a link's and is visible in light and dark."
cargo nextest run -p app --lib --locked --no-tests=fail -E 'test(=compose::spelling::tests::misspelt_words_in_the_body_and_the_subject_are_underlined) + test(=theme::tests::a_misspelt_words_underline_stands_out_in_every_theme)'

# "Right-click, and the keyboard's menu key, on such a word offers up to five suggestions, "Add to dictionary" and "Ignore". A suggestion replaces the word and can be undone."
cargo nextest run -p app --lib --locked --no-tests=fail -E 'test(=compose::spelling::tests::the_menu_key_offers_corrections_and_one_picked_can_be_undone) + test(=compose::spelling::tests::a_right_click_offers_corrections_for_the_word_under_it) + test(=compose::spelling::tests::an_added_word_is_right_in_the_next_message_and_an_ignored_one_is_not)'

# "macOS uses NSSpellChecker and Windows ISpellChecker, with the user's own words kept by the system. Linux reads the system's installed Hunspell dictionaries (...); the user's own words are kept in the encrypted store."
grep -q 'NSSpellChecker' crates/app/src/spelling/macos.rs
grep -q 'ISpellChecker' crates/app/src/spelling/windows.rs
# Both are asked for real in CI's platforms jobs: ranges, suggestions, and a word added and taken back.
grep -q 'run: cargo run -p app --locked -- --check-spelling' .github/workflows/ci.yml
cargo nextest run -p app --lib --locked --no-tests=fail -E 'test(=spelling::linux::tests::a_dictionary_is_read_in_its_own_encoding) + test(=spelling::linux::tests::each_dictionary_is_listed_once)'
cargo nextest run -p mail-store --locked --no-tests=fail -E 'test(the_users_own_words_are_kept_once_each)'

# "Merle ships no dictionaries (many are GPL). Without one, compose says once in Settings which package is missing, and never shows every word as wrong."
if git ls-files | grep -E '\.(dic|aff)$' | grep -v '^scripts/ui/spelling/'; then exit 1; fi
cargo nextest run -p app --lib --locked --no-tests=fail -E 'test(=compose::spelling::tests::without_a_dictionary_no_word_is_marked) + test(=spelling::linux::tests::the_missing_package_has_the_name_the_system_gives_it) + test(=settings::tests::compose_names_the_dictionary_that_is_missing)'

# "The language follows the system, and can be changed or turned off in Settings and per message."
cargo nextest run -p app --lib --locked --no-tests=fail -E 'test(=spelling::tests::the_dictionary_nearest_the_systems_language_is_taken) + test(=spelling::tests::a_message_is_offered_only_the_dictionaries_that_are_installed) + test(=spelling::tests::a_word_is_judged_in_each_line_where_the_system_chooses_the_language) + test(=compose::spelling::tests::spelling_is_changed_in_settings_and_for_one_message)'
cargo nextest run -p mail-store --locked --no-tests=fail -E 'test(the_spelling_language_is_kept)'

# "Addresses, links, quoted text and the signature aren't checked. The word being typed isn't marked until it is finished."
cargo nextest run -p app --lib --locked --no-tests=fail -E 'test(=spelling::words::tests::addresses_links_quoted_text_and_the_signature_are_left_out) + test(=compose::spelling::tests::a_word_is_marked_once_it_is_finished)'

# "Checking runs off the UI thread and only for what changed. Text never leaves the computer."
cargo nextest run -p app --lib --locked --no-tests=fail -E 'test(=spelling::tests::only_lines_with_a_new_word_are_checked) + test(=spelling::tests::a_word_keeps_its_mark_while_the_line_around_it_is_not_checked_again)'

# "The dictionary is loaded when compose opens and freed after it closes: the PR gives the memory with compose closed, before and after."
cargo nextest run -p app --lib --locked --no-tests=fail -E 'test(=compose::spelling::tests::the_dictionary_goes_with_the_message)'

# "Tests for the word ranges (apostrophes, accents, non-Latin text) and the actions; a driver flow with screenshots, light and dark."
cargo nextest run -p app --lib --locked --no-tests=fail -E 'test(=spelling::words::tests::a_word_keeps_its_apostrophe_and_its_accents) + test(=spelling::words::tests::words_in_other_scripts_are_found_whole)'
grep -q 'light.png' scripts/ui/spelling/spelling.txt && grep -q 'dark.png' scripts/ui/spelling/spelling.txt
grep -q 'spelling/spelling.txt' scripts/ui-check.sh
