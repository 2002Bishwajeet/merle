#!/usr/bin/env bash
# Adds an account beside alice and bob: account.sh <name> <password>. seed.sh removes it again.
source "$(dirname "$0")/lib.sh"

domain=$(domain_id)
jmap '[["x:Account/set",{"create":{'"$(user "$1" "$2")"'}},"c"]]' >/dev/null
