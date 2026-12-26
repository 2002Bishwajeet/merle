#!/usr/bin/env bash
# Appends generated messages to bob's Inbox: fill.sh <count>. They are unread, in threads of four, with the recipient
# lists of group mail and a vocabulary as wide as real mail's, since the store indexes both; a first sync doesn't read
# bodies, so those are one line. seed.sh removes them again. They go 250 to a MULTIAPPEND (RFC 3502) with LITERAL+
# (RFC 7888) literals, since the server refuses thousands of APPENDs a minute, and one of over 50 MB.
source "$(dirname "$0")/lib.sh"

# messages <first> <last> <count>: the command that appends those of the <count> messages.
messages() {
  awk -v first="$1" -v last="$2" -v count="$3" -v now="$(date +%s)" -v domain="$DOMAIN" '
    function word(n) { n = n * 7919 % 32749; return part[n % 32 + 1] part[int(n / 32) % 32 + 1] part[int(n / 1024) + 1] }
    function person(n) { n = n * 31 % 4999; return word(n) " " word(n + 5000) " <" word(n) "." n "@" word(n % 500) ".example.org>" }
    function id(n) { return "<" n * 7919 "." n "." n * 104729 ".fill@outbound.mail.example.org>" }
    BEGIN {
      split("ba ce di fo gu ha je ki lo mu na pe qui ro su ta ve wi xo yu za bre cli dra fle gro pla ske sto tru vle zwi", part, " ")
      printf "b APPEND INBOX"
      for (n = first; n <= last; n++) {
        start = n - n % 4
        subject = ""
        for (w = 0; w < 5 + start / 4 % 9; w++) subject = subject word(start * 13 + w) " "
        cc = person(n + 1)
        for (c = 1; c < n % 15; c++) cc = cc ",\r\n " person(n + c * 37)
        message = "From: " person(start + n % 3) "\r\nTo: Bob <bob@" domain ">\r\nCc: " cc "\r\n" \
          "Subject: " (n > start ? "Re: " : "") subject start "\r\nMessage-ID: " id(n) "\r\n" \
          "Date: " strftime("%a, %d %b %Y %H:%M:%S +0000", now - (count - n) * 1800, 1) "\r\n"
        if (n > start) {
          message = message "In-Reply-To: " id(n - 1) "\r\nReferences:"
          for (r = start; r < n; r++) message = message " " id(r) "\r\n"
        }
        message = message "MIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n" subject "\r\n"
        printf " {%d+}\r\n%s", length(message), message
      }
      printf "\r\n"
    }'
}
# The server takes only small literals before it has answered the login.
coproc server { exec openssl s_client -quiet -connect "127.0.0.1:$IMAPS_PORT" 2>/dev/null; }
exec {from}<&"${server[0]}" {to}>&"${server[1]}"
# Waits for the answer to the command tagged $1, and fails unless it is OK.
answered() {
  local line
  while IFS= read -r line <&"$from"; do
    [[ $line = "$1 "* ]] || continue
    [[ $line = "$1 OK"* ]] && return
    break
  done
  echo "fixture: bob's Inbox took none of the messages: ${line:-the server hung up}" >&2
  return 1
}
printf 'a LOGIN bob@%s bob-fixture-pw\r\n' "$DOMAIN" >&"$to"
answered a
for ((at = 1; at <= $1; at += 250)); do
  LC_ALL=C messages "$at" $((at + 249 < $1 ? at + 249 : $1)) "$1" >&"$to"
  answered b
done
kill "$server_PID"
echo "fixture: appended $1 messages to bob@$DOMAIN"
