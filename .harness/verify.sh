#!/usr/bin/env bash
set -euo pipefail

# "Tools `mark_read`, `mark_unread`, `flag`, `unflag`, `move` (archive means the account's Archive
# mailbox), `add_keyword` and `remove_keyword`, each taking message ids from earlier results, at
# most 50 per call."
cargo nextest run -p mail-mcp --test changes -E 'test(mark_read_and_mark_unread_reach_the_server_on_replay) | test(flag_and_unflag_reach_the_server_on_replay) | test(add_and_remove_keyword_reach_the_server_on_replay) | test(move_files_messages_in_another_mailbox_on_the_server) | test(move_to_archive_files_messages_in_the_accounts_archive_mailbox) | test(more_than_50_ids_are_refused)'

# "They go through the engine's existing action queue, as the app's actions do, so they work
# offline and reach IMAP on replay. On POP3 accounts they change only the local copy."
cargo nextest run -p mail-mcp --test changes -E 'test(changes_are_queued_and_shown_locally_while_offline) | test(changes_of_a_pop3_account_change_only_the_local_copy)'

# "Each tool is off by default and switched on per account in the desktop Settings and the server
# CLI. A disabled tool is refused with a typed reason (test)."
cargo nextest run -p engine --lib -E 'test(agent_tools_are_off_until_switched_on_per_account)'
cargo nextest run -p mail-store --test settings -E 'test(agent_tool_switches_are_kept_per_account)'
cargo nextest run -p mail-mcp --test changes -E 'test(change_tools_are_off_by_default_and_refused_with_a_typed_reason) | test(a_tool_switched_on_for_one_account_is_refused_for_another)'
cargo nextest run -p mail-mcp --test binary -E 'test(agent_tools_are_switched_per_account_from_the_command_line)'
grep -q 'allow_tool' crates/app/src/settings.rs

# "Limits per agent, per minute and per day, separate from the send limits and stated in
# docs/MCP.md. Over the limit the call is refused with when to retry (test)."
cargo nextest run -p mail-store --test agents -E 'test(agent_changes_over_the_daily_limit_are_refused_with_when_to_retry) | test(agent_change_limits_count_each_agent_apart)'
cargo nextest run -p mail-mcp --test changes -E 'test(changes_over_the_per_minute_limit_are_refused_with_when_to_retry)'
per_minute=$(sed -n 's/^pub const AGENT_CHANGES_PER_MINUTE: usize = \([0-9]*\);$/\1/p' crates/store/src/agent_changes.rs)
per_day=$(sed -n 's/^pub const AGENT_CHANGES_PER_DAY: usize = \([0-9]*\);$/\1/p' crates/store/src/agent_changes.rs)
[ -n "$per_minute" ] && [ -n "$per_day" ]
grep -q "may make $per_minute changes a minute and $per_day a day, apart from the" docs/MCP.md

# "Every change is in the action log with the state before and after. `undo_action` reverses a
# logged change where IMAP allows it (flags, keywords, moves with a known destination UID) and
# says so where it cannot. Tests for each."
cargo nextest run -p mail-mcp --test changes -E 'test(every_change_is_logged_with_its_state_before_and_after) | test(undo_action_takes_back_flags_on_the_server) | test(undo_action_takes_back_keywords) | test(undo_action_moves_messages_back_after_the_server_moved_them) | test(undo_action_says_when_a_move_cannot_be_undone) | test(undo_action_takes_back_a_change_only_once)'

# "Agents never delete permanently: no expunge and no `\Deleted`. A `trash` tool moves messages to
# the account's Trash, off by default like the others, logged and undoable with `undo_action`.
# Moves into Junk are refused. Only `\Seen`, `\Flagged` and user keywords can be set. Tests."
cargo nextest run -p mail-mcp --test changes -E 'test(trash_moves_to_trash_and_undo_action_brings_messages_back) | test(trash_never_deletes_a_message_already_in_trash) | test(moves_into_junk_are_refused) | test(system_flags_are_refused_as_keywords)'

# "Moves only between mailboxes visible to agents under Settings; a hidden target is refused
# (test)."
cargo nextest run -p mail-mcp --test changes -E 'test(a_move_to_a_hidden_mailbox_is_refused)'
