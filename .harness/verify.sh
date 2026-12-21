#!/usr/bin/env bash
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
# The duplicate check is best-effort: on any error other than Network/Auth it returns Ok(None) and the append goes ahead. Engine test with a malformed draft in Drafts.
scripts/harness/serial.sh cargo nextest run -p mail-store --test sync -E 'test(duplicate_check)'
# replay_into keeps Error::Deferred actions queued (retried later) and does not dequeue them as refused. Engine test.
scripts/harness/serial.sh cargo nextest run -p mail-store --test sync -E 'test(deferred_action_stays_queued)'
