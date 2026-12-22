#!/usr/bin/env bash
set -euo pipefail

# "mail-store exposes get, set and delete of an account password with typed errors, tested
# against a mock keyring store."
grep -q 'pub struct Passwords' crates/store/src/key.rs
grep -q 'pub enum PasswordError' crates/store/src/key.rs
cargo nextest run -p mail-store --lib -E 'test(a_keyring_keeps_passwords_per_login_and_has_none_for_another) | test(a_removed_password_reads_as_none_and_removing_it_again_is_fine) | test(a_keyring_that_fails_to_save_or_remove_says_so)'

# "crates/app/Cargo.toml no longer lists keyring or keyring-core."
if grep -nE '^keyring(-core)?\b' crates/app/Cargo.toml; then exit 1; fi
if rg -n 'keyring(_core)?::' crates/app/src crates/app/tests; then exit 1; fi
cargo nextest run -p app --test fixture_setup

# "One mail-store function opens the profile, used by both the app and the MCP server."
grep -q 'pub fn open_profile(' crates/store/src/key.rs
rg -q 'open_profile\(' crates/app/src/profile.rs
rg -q 'open_profile\(' crates/mcp/src/run.rs
cargo nextest run -p mail-store --lib -E 'test(opening_the_profile_creates_its_directory_and_database) | test(opening_a_profile_that_has_no_database_without_creating_it_is_refused) | test(opening_without_a_profile_directory_is_refused)'
cargo nextest run -p mail-mcp --test binary -E 'test(refuses_to_start_without_a_store) | test(answers_tools_list_and_exits_cleanly_when_stdin_closes)'

# "Test: a keyring that fails to answer is reported as an error, distinct from 'no password
# stored'."
cargo nextest run -p mail-store -p mail-mcp --lib -E 'test(a_keyring_that_fails_to_answer_is_an_error_not_a_missing_password) | test(keyring_connect_with_a_keyring_that_fails_to_answer)'

# "Behaviour-preserving apart from the bug named; existing tests and scripts/ui flows still pass."
cargo nextest run -p mail-store -p mail-mcp -E 'not test(perf_)'
cargo nextest run -p app --lib -E 'test(password) | test(keyring) | test(removed_account)'
