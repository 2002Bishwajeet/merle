#!/usr/bin/env bash
# Installs Ubuntu packages on a CI runner with short timeouts and retries, so one slow mirror
# can't hold a job for 25 minutes (seen on main, 15 Dec 2026).
set -uo pipefail
opts=(-o Acquire::Retries=3 -o Acquire::http::Timeout=20 -o Acquire::https::Timeout=20 -q)
for try in 1 2 3; do
  timeout 240 sudo apt-get "${opts[@]}" update && timeout 300 sudo apt-get "${opts[@]}" install -y --no-install-recommends "$@" && exit 0
  echo "apt attempt $try failed; retrying" >&2; sleep 10
done
exit 1
