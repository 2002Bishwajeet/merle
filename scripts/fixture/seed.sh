#!/usr/bin/env bash
# Resets the fixture to its known state: deletes every account, recreates alice and bob
# (password <name>-fixture-pw), and appends corpus/<mailbox>/*.eml to alice's mailboxes.
# Bob starts empty. Needs up.sh first.
source "$(dirname "$0")/lib.sh"

domain=$(jmap '[["x:Domain/query",{},"q"]]' | grep -oE '"ids":\["[^"]+"' | cut -d'"' -f4)
[ -n "$domain" ] || { echo "fixture: no domain, run scripts/fixture/up.sh first" >&2; exit 1; }

user() { echo '"'"$1"'":{"@type":"User","name":"'"$1"'","domainId":"'"$domain"'","credentials":{"0":{"@type":"Password","secret":"'"$1"'-fixture-pw"}}}'; }
jmap '[
  ["x:Account/query",{},"q"],
  ["x:Account/set",{"#destroy":{"resultOf":"q","name":"x:Account/query","path":"/ids"}},"d"],
  ["x:Account/set",{"create":{'"$(user alice),$(user bob)"'}},"c"]
]' >/dev/null

imap=(curl -sSf --insecure -u "alice@$DOMAIN:alice-fixture-pw")
"${imap[@]}" "imaps://127.0.0.1:$IMAPS_PORT/" -X 'CREATE Archive (USE (\Archive))' >/dev/null
# One curl for every message: it keeps the connection, and a login per message is most of a reset.
uploads=()
for eml in "$DIR"/corpus/*/*.eml; do
  mailbox=$(basename "$(dirname "$eml")")
  # Stalwart names the \Sent mailbox "Sent Items".
  [ "$mailbox" = Sent ] && mailbox=Sent%20Items
  uploads+=(-T "$eml" "imaps://127.0.0.1:$IMAPS_PORT/$mailbox")
done
"${imap[@]}" --fail-early "${uploads[@]}"
count=$((${#uploads[@]} / 3))

# The server indexes a message after it takes it, and a search before that misses it. Every message
# in the corpus names alice.
folders=(); for mailbox in INBOX Archive Sent%20Items; do folders+=("imaps://127.0.0.1:$IMAPS_PORT/$mailbox"); done
for ((tries = 0; ; tries++)); do
  found=$("${imap[@]}" -X 'SEARCH TEXT alice' "${folders[@]}" | tr -d '\r' | grep -oE ' [0-9]+' | wc -l || true)
  [ "$found" -ge "$count" ] && break
  [ "$tries" -lt 100 ] || { echo "fixture: the server indexed $found of $count messages" >&2; exit 1; }
  sleep 0.1
done
echo "fixture: seeded alice@$DOMAIN with $count messages, bob@$DOMAIN empty"
