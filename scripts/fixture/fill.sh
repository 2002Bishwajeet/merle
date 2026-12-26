#!/usr/bin/env bash
# Appends generated messages to bob's Inbox: fill.sh <count>. Every third is HTML and all are unread. seed.sh removes
# them again. They go 250 to a MULTIAPPEND (RFC 3502) with LITERAL+ (RFC 7888) literals, since the server refuses
# thousands of APPENDs a minute, and one of over 50 MB.
source "$(dirname "$0")/lib.sh"

# messages <first> <last> <count>: the command that appends those of the <count> messages.
messages() {
  awk -v first_message="$1" -v last_message="$2" -v count="$3" -v now="$(date +%s)" -v domain="$DOMAIN" -v stories="${FILL_STORIES:-40}" '
    BEGIN {
      split("Ada Grace Alan Katherine Margaret Dennis Barbara Ken Frances Donald Radia Edsger", first, " ")
      people = split("Lovelace Hopper Turing Johnson Hamilton Ritchie Liskov Thompson Allen Knuth Perlman", last, " ")
      words = split("the plan for a train to Bergen on Tuesday was moved because our slides need one more review " \
        "before the invoice goes out and nobody has booked rooms or answered the question about lunch yet", word, " ")
      printf "b APPEND INBOX"
      for (n = first_message; n <= last_message; n++) {
        name = first[n % 12 + 1] " " last[n % people + 1]
        body = ""
        parts = n % 3 ? 2 + n % 4 : 1 + n * 13 % stories
        for (part = 0; part < parts; part++) {
          text = ""
          for (w = 0; w < 80; w++) text = text word[(n * (part + 3) + w * 11) % words + 1] (w % 12 == 11 ? "\r\n" : " ")
          body = body (n % 3 ? text "\r\n\r\n" : \
            "<table width=\"600\" style=\"background:#fafafa\"><tr><td style=\"padding:12px;font-family:Arial\">\r\n" \
            "<a href=\"https://example.org/story/" n "-" part "\" style=\"color:#1a5fb4\">Story " part "</a>\r\n<p>" \
            text "</p></td></tr></table>\r\n")
        }
        message = "From: " name " <" tolower(first[n % 12 + 1]) n % 200 "@example.org>\r\n" \
          "To: Bob <bob@" domain ">\r\nSubject: " word[n % words + 1] " " word[n * 5 % words + 1] " " n "\r\n" \
          "Date: " strftime("%a, %d %b %Y %H:%M:%S +0000", now - (count - n) * 1800, 1) "\r\n" \
          "Message-ID: <fill-" n "@example.org>\r\nMIME-Version: 1.0\r\n" \
          "Content-Type: text/" (n % 3 ? "plain" : "html") "; charset=utf-8\r\n\r\n" body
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
