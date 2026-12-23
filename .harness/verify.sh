#!/usr/bin/env bash
set -euo pipefail
# The release workflow's publish job runs manifest.sh and attaches latest.json and latest.json.sig, and RELEASING.md describes what the workflow does
grep -q 'scripts/release/manifest.sh dist' .github/workflows/release.yml
grep -q 'latest.json latest.json.sig' .github/workflows/release.yml
grep -q 'Merle.app.tar.gz' .github/workflows/release.yml
grep -q 'release` environment, which holds the secrets' docs/RELEASING.md
# is_signed rejects an update whose package is signed in the manifest for a different platform or format (test)
scripts/harness/serial.sh cargo nextest run -p app -E 'test(an_update_signed_for_another_platform_or_format_is_refused)'
# Packages left in the updates directory by an earlier run are removed at the next start, while a package waiting for this run's restart is kept (test)
scripts/harness/serial.sh cargo nextest run -p app -E 'test(packages_from_an_earlier_run_are_removed_and_the_waiting_one_is_kept)'
