#!/usr/bin/env bash
# Fails for a merle-server that must not ship: one built with the `testing` feature, which obeys the MERLE_TEST_
# variables, or one that links more than the C library and the compiler's own.
#   scripts/release/check-server.sh <binary>
set -euo pipefail
linked=$(ldd "$1" | awk '{ sub(".*/", "", $1); print $1 }')
if more=$(grep -vxE 'linux-vdso\.so\.1|ld-linux-x86-64\.so\.2|lib(c|m|gcc_s)\.so\.[0-9]+' <<<"$linked"); then
  echo "check-server.sh: $1 links what a server may not have:" $more >&2
  exit 1
fi
if names=$(grep -aoE 'MERLE_TEST_[A-Z_]*' "$1" | sort -u); then
  echo "check-server.sh: $1 was built with the testing feature:" $names >&2
  exit 1
fi
