#!/usr/bin/env bash
# Runs texts.py against a made-up crate: one with all its texts in the catalogue, then with each mistake the check is
# for, and the same for its French.
set -uo pipefail
script=$(cd "$(dirname "$0")" && pwd)/texts.py
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
fail=0
screen='fn screen() {
    // "A comment" and an id are not shown.
    log::warn!("The log is {}", "in English");
    let title = text!("mail.sent_to", name = "ada");
    row().id("mail-row").label(title).child(plural!("mail.count", 2)).child("·").child(numbered("day", 1))
        .child(texts::known(&format!("language.{code}")))
        .child(if state == "open" { Button::new("close") } else { step_button("open", title) })
}
fn key(self) -> &'"'"'static str {
    "Archive"
}
#[cfg(test)]
mod tests {
    const SHOWN: &str = "Not a text of the app";
}
#[cfg(all(test, target_os = "linux"))]
mod linux_tests {
    const SHOWN: &str = "Not a text of the app either";
}'
texts='{
  "day.1": "Monday",
  "language.fr": "French",
  "mail.count.one": "%{count} message",
  "mail.count.other": "%{count} messages",
  "mail.sent_to": "Sent to %{name}"
}'
notes='{"placeholders": {"count": "A number.", "name": "A person."}, "texts": {"day": "A day of the week.", "language": "A language.", "mail": "About mail."}}'
# expect <name> <exit> <words the output must contain> <source> <catalogue> <notes>
expect() {
  local name=$1 want=$2 words=$3 out code
  mkdir -p "$tmp/src" "$tmp/locales"
  printf '%s\n' "$4" > "$tmp/src/screen.rs"
  printf '%s\n' "$5" > "$tmp/locales/en.json"
  printf '%s\n' "$6" > "$tmp/locales/notes.json"
  out=$("$script" "$tmp" 2>&1); code=$?
  if [ "$code" = "$want" ] && grep -qF -- "$words" <<<"$out"; then echo "ok $name"
  else echo "FAIL $name: exit $code, want $want and '$words':"; sed 's/^/    /' <<<"$out"; fail=1; fi
}
expect "all in the catalogue" 0 "every text comes from the catalogue" "$screen" "$texts" "$notes"
expect "a sentence in a screen" 1 "src/screen.rs:4: 'No mail here' is not" "${screen/text!(\"mail.sent_to\", name = \"ada\")/\"No mail here\"}" "$texts" "$notes"
expect "a small word on a label" 1 "src/screen.rs:5: 'archive' is not" "${screen/label(title)/label(\"archive\")}" "$texts" "$notes"
expect "a word that names an id on a label" 1 "src/screen.rs:5: 'Archive' is not" "${screen/label(title)/label(\"Archive\")}" "$texts" "$notes"
expect "a small word in a hint" 1 "src/screen.rs:7: 'close' is not" "${screen/Button::new(\"close\")/Hint::new(\"close\")}" "$texts" "$notes"
expect "a small word in a condition" 1 "src/screen.rs:7: 'close' is not" "${screen/Button::new(\"close\")/\"close\"}" "$texts" "$notes"
expect "a small word after an id" 1 "src/screen.rs:7: 'reopen' is not" "${screen/\"open\", title/\"open\", \"reopen\"}" "$texts" "$notes"
expect "a small word that names a command" 1 "src/screen.rs:7: 'reopen' is not" "${screen/step_button(\"open\", title)/archive.named(Mail, \"reopen\")}" "$texts" "$notes"
expect "a word in a format" 1 "src/screen.rs:5: '{} new' is not" "${screen/label(title)/label(format!(\"{\} new\", 3))}" "$texts" "$notes"
expect "a key without a text" 1 "src/screen.rs:4: no English text for mail.sent_from" "${screen/mail.sent_to/mail.sent_from}" "$texts" "$notes"
expect "a count without a form" 1 "no English text for mail.count.one" "$screen" "$(grep -v count.one <<<"$texts")" "$notes"
expect "a value without a place" 1 "mail.sent_to has {'name'}" "${screen/name = /address = }" "$texts" "$notes"
expect "a text nothing asks for" 1 "nothing asks for mail.sent_to" "${screen/text!(\"mail.sent_to\", name = \"ada\")/subject()}" "$texts" "$notes"
expect "a catalogue out of order" 1 "sort it by key" "$screen" "${texts/day.1/night.1}" "$notes"
expect "a word without a note" 1 "say what day.1 ('Monday') means" "$screen" "$texts" "${notes/\"day\": \"A day of the week.\", /}"
expect "two words without a note" 1 "say what mail.sent_to ('Sent to %{name}') means" "$screen" "$texts" "${notes/, \"mail\": \"About mail.\"/}"
expect "a placeholder without a note" 1 "say what %{name} stands for" "$screen" "$texts" "${notes/, \"name\": \"A person.\"/}"
expect "a note without a text" 1 "there is no text night" "$screen" "$texts" "${notes/\"day\": /\"night\": \"A night.\", \"day\": }"
french='{
  "day.1": "lundi",
  "language.fr": "français",
  "mail.count.many": "%{count} messages",
  "mail.count.one": "%{count} message",
  "mail.count.other": "%{count} messages",
  "mail.sent_to": "Envoyé à %{name}"
}'
# expect_french <name> <exit> <words the output must contain> <catalogue> [<tag>]
expect_french() {
  local tag=${5:-fr}
  mkdir -p "$tmp/locales"
  printf '%s\n' "$4" > "$tmp/locales/$tag.json"
  expect "$1" "$2" "$3" "$screen" "$texts" "$notes"
  rm "$tmp/locales/$tag.json"
}
expect_french "a language with every text" 0 "every text comes from the catalogue" "$french"
expect_french "a language without a text" 1 "locales/fr.json: no text for day.1 ('Monday')" "$(grep -v day.1 <<<"$french")"
expect_french "a language without a form of a count" 1 "locales/fr.json: no text for mail.count.many" "$(grep -v count.many <<<"$french")"
expect_french "a text English doesn't have" 1 "locales/fr.json: English has no text day.2" "${french/$'\n'  \"language/$'\n'  \"day.2\": \"mardi\",$'\n'  \"language}"
expect_french "an empty text" 1 "locales/fr.json: day.1 is empty" "${french/lundi/}"
expect_french "another placeholder" 1 "locales/fr.json: mail.sent_to has the placeholders %{nom}, the English text %{name}" "$(sed 's/%{name/%{nom/' <<<"$french")"
expect_french "a count without its number" 1 "locales/fr.json: mail.count.one has the placeholders none" "$(sed 's/%{count} message"/un message"/' <<<"$french")"
expect_french "an escape" 1 "locales/fr.json: a text has an escape" "${french/lundi/\\\"lundi\\\"}"
expect_french "a catalogue that isn't JSON" 1 "locales/fr.json:3: this isn't JSON" "${french/\"lundi\",/\"lundi\"}"
expect_french "a language whose counts nobody described" 1 "locales/xx.json: say in COUNTS" "$french" xx
exit $fail
