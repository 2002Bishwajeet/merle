#!/usr/bin/env bash
# Acceptance contract for #27: MCP send with in-app approval, and the agent activity view.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
mcp() { cargo nextest run -p mail-mcp --locked "$@"; }
store() { cargo nextest run -p mail-store --locked "$@"; }
app() { scripts/harness/serial.sh cargo nextest run -p app --locked "$@"; }

# "`send_email` tool exists only when enabled in Settings; a call creates a pending send shown in
# the app as an approval card (full message visible); Approve sends through the normal outbox
# (with undo), Reject tells the agent."
mcp -E 'test(send_email_is_offered_only_when_the_user_lets_agents_ask) | test(send_email_waits_for_approval_and_says_it_was_approved) | test(a_rejected_send_tells_the_agent) | test(a_pending_send_holds_the_whole_message)'
store -E 'test(an_agent_send_waits_until_the_user_decides)'
app -E 'test(the_approval_card_shows_the_whole_message) | test(approving_an_agent_send_sends_it_with_undo) | test(rejecting_an_agent_send_tells_the_agent)'

# "Port the send safeguards from the owner's `2002Bishwajeet/mcp-gateway` `servers/mail`
# (`docs/MAIL.md` -> Security): From locked to the identity, plain recipient addresses only, at
# most 20 recipients, rate limits (10/hour, 50/day), no from/reply-to arguments."
mcp -E 'test(send_email_comes_from_the_accounts_identity) | test(send_email_takes_plain_addresses_only) | test(send_email_takes_at_most_twenty_recipients) | test(send_email_has_no_from_or_reply_to_argument)'
store -E 'test(agent_sends_are_limited_to_ten_an_hour_and_fifty_a_day) | test(a_rejected_send_is_given_back)'

# "Agent activity view lists every MCP call (time, tool, summary) from the store's log, with
# drafts/sends linked."
store -E 'test(the_agent_log_links_drafts_and_sends)'
app -E 'test(the_activity_view_lists_every_call_with_its_draft_or_send)'

# "E2e: MCP client requests a send -> approval appears -> approve via the app's action API in the
# test -> fixture receives it."
app -E 'test(fixture_an_agent_send_approved_in_the_app_reaches_the_fixture)'

# "Driver flow(s) in `scripts/ui/` cover the feature; screenshots in light and dark at 1280x800
# under `evidence/`": CI's ui job plays the flow; here it exists and shoots both themes.
test -f scripts/ui/agents.txt
grep -q 'screenshot .*-light.png' scripts/ui/agents.txt
grep -q 'screenshot .*-dark.png' scripts/ui/agents.txt
app -E 'test(the_driver_can_ask_for_an_agent_send)'

# "A message is visible to agents only if every folder it is in is allowed; Spam and Trash off by
# default; encrypted mail withheld."
mcp -E 'test(a_message_also_in_a_hidden_folder_is_hidden) | test(junk_and_trash_stay_hidden_until_the_user_shows_them) | test(encrypted_message_is_a_placeholder_without_permission)'

# "Per-minute caps on calls and on changed messages; agents edit only drafts they created; one
# approval window at a time."
mcp -E 'test(calls_over_the_per_minute_cap_are_refused) | test(changes_over_the_per_minute_cap_are_refused) | test(agents_revise_only_their_own_drafts) | test(a_draft_the_user_edited_is_no_longer_the_agents)'
store -E 'test(only_one_agent_send_waits_at_a_time)'

# "Text hidden by the sender's styles is stripped; one-line fields are sanitised so they can't
# imitate app output."
mcp -E 'test(agent_text_comes_from_the_visible_html_everywhere) | test(one_line_fields_are_sanitised)'

# "Tools to revise and discard a draft the agent created (by the returned uid/Message-ID). Today
# 'make it shorter' leaves a second copy in Drafts."
mcp -E 'test(revise_draft_replaces_the_agents_draft) | test(discard_draft_removes_the_agents_draft)'

# "`create_draft` goes through the store and outbox, so it works offline and shows in the app
# immediately. Today it APPENDs directly over IMAP."
mcp -E 'test(create_draft_works_offline_through_the_outbox) | test(draft_lands_in_drafts_unsent)'

# "Bcc, forward, and replies that add 'Re:' and quote automatically."
mcp -E 'test(a_draft_can_have_bcc) | test(a_reply_adds_re_and_quotes_its_parent) | test(a_forward_adds_fwd_and_quotes_the_message)'

# "The activity log records the account, uid and Message-ID of each draft, plus the client name
# from `initialize`, so the activity view can link drafts and sends to log entries."
mcp -E 'test(the_log_records_the_client_account_draft_and_message_id)'
store -E 'test(the_agent_log_links_drafts_and_sends)'

echo "verify: #27 acceptance contract passed"
