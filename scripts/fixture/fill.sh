#!/usr/bin/env bash
# Appends generated messages to bob's Inbox: fill.sh <count>. They are unread, in threads of twenty, with the long
# header lines and recipient lists of a busy mailing list; a first sync doesn't read their bodies, so those are short.
# seed.sh removes them again. They go 250 to a MULTIAPPEND (RFC 3502) with LITERAL+ (RFC 7888) literals, since the server
# refuses thousands of APPENDs a minute, and one of over 50 MB.
source "$(dirname "$0")/lib.sh"

# messages <first> <last> <count>: the command that appends those of the <count> messages.
messages() {
  awk -v first="$1" -v last="$2" -v count="$3" -v now="$(date +%s)" -v domain="$DOMAIN" '
    function person(n) {
      return given[n % givens + 1] " " family[n % families + 1] " <" tolower(given[n % givens + 1]) "." n % 400 "@mail.example.org>"
    }
    function id(n) { return "<" n * 7919 "." n "." n * 104729 ".fill@outbound.mail.example.org>" }
    BEGIN {
      givens = split("Ada Grace Alan Katherine Margaret Dennis Barbara Ken Frances Donald Radia Edsger", given, " ")
      families = split("Lovelace Hopper Turing Johnson Hamilton Ritchie Liskov Thompson Allen Knuth Perlman", family, " ")
      words = split("the plan for a train to Bergen on Tuesday was moved because our slides need one more review " \
        "before the invoice goes out and nobody has booked rooms or answered the question about lunch yet", word, " ")
      printf "b APPEND INBOX"
      for (n = first; n <= last; n++) {
        start = n - n % 20
        subject = start
        for (w = 0; w < 8 + start / 20 % 12; w++) subject = subject " " word[(start + w * 11) % words + 1]
        cc = person(n + 3)
        for (c = 1; c < n % 15; c++) cc = cc ",\r\n " person(n + c * 37)
        message = "From: " person(n) "\r\nTo: Bob <bob@" domain ">\r\nCc: " cc "\r\n" \
          "Subject: " (n > start ? "Re: " : "") subject "\r\nMessage-ID: " id(n) "\r\n" \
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
