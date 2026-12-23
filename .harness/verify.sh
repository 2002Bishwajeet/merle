#!/usr/bin/env bash
set -euo pipefail

# "A POP3 LOGIN-DELAY value is clamped to a sane range (e.g. 0-3600 s) before scheduling (test with
# a huge value)."
cargo nextest run -p engine --lib -E 'test(a_huge_login_delay_is_clamped_to_an_hour)'

# "Replay::undeleted is acted on: a cancelled draft is removed from the server's Drafts and its
# draft_versions row cleared (test against the fixture)."
cargo nextest run -p mail-store --test sync -E 'test(the_watcher_retries_deleting_the_cancelled_draft_replay_could_not_delete)'

# "Mark-all-read and the read toggle withdraw the matching OS notifications (unit test on the
# notification set)."
cargo nextest run -p app --lib -E 'test(mail_marked_read_here_closes_its_notifications) | test(marking_part_of_a_summary_read_keeps_it_on_screen) | test(only_marking_read_names_mail_whose_notifications_go)'
