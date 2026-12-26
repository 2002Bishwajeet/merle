#!/usr/bin/env bash
# Appends generated messages to bob's Inbox: fill.sh <count>. Every third is HTML and all are unread. seed.sh removes
# them again. They go in one MULTIAPPEND (RFC 3502) with LITERAL+ (RFC 7888) literals, since the server refuses
# thousands of separate APPENDs a minute.
source "$(dirname "$0")/lib.sh"

messages() {
  awk -v count="$1" -v now="$(date +%s)" -v domain="$DOMAIN" '
    BEGIN {
      split("Ada Grace Alan Katherine Margaret Dennis Barbara Ken Frances Donald Radia Edsger", first, " ")
      people = split("Lovelace Hopper Turing Johnson Hamilton Ritchie Liskov Thompson Allen Knuth Perlman", last, " ")
      words = split("the plan for a train to Bergen on Tuesday was moved because our slides need one more review " \
        "before the invoice goes out and nobody has booked rooms or answered the question about lunch yet", word, " ")
      printf "b APPEND INBOX"
      for (n = 1; n <= count; n++) {
        name = first[n % 12 + 1] " " last[n % people + 1]
        body = ""
        for (paragraph = 0; paragraph < 2 + n % 4; paragraph++) {
          text = ""
          for (w = 0; w < 80; w++) text = text word[(n * (paragraph + 3) + w * 7) % words + 1] (w % 12 == 11 ? "\r\n" : " ")
          body = body (n % 3 ? text "\r\n\r\n" : "<p>" text "</p>\r\n")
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
# openssl fails when the server hangs up after LOGOUT, so only the answer counts.
answer=$({
  printf 'a LOGIN bob@%s bob-fixture-pw\r\n' "$DOMAIN"
  LC_ALL=C messages "$1"
  printf 'c LOGOUT\r\n'
} | openssl s_client -quiet -connect "127.0.0.1:$IMAPS_PORT" 2>/dev/null) || true
grep -q '^b OK' <<<"$answer" || { echo "fixture: bob's Inbox refused the $1 messages: $answer" >&2; exit 1; }
echo "fixture: appended $1 messages to bob@$DOMAIN"
