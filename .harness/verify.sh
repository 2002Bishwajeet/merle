#!/usr/bin/env bash
# Acceptance contract for #227: property tests (proptest) for MIME and IMAP conversions.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
# The gate runs this script under the machine-wide build lock already, so cargo runs directly.

# Runs exactly one named test of a package and fails unless it exists in `file` and passes.
prop() {
  local package=$1 file=$2 name=$3
  grep -q "fn $name" "$file" || { echo "missing $name in $file"; exit 1; }
  cargo nextest run -p "$package" --no-tests=fail -E "test(/(^|::)$name\$/)"
}

# "TransferDecoder chunk invariance: for any input bytes and any split into chunks, decoding chunk
# by chunk equals decoding in one call, for each of Plain, QuotedPrintable and Base64. Test
# prop_transfer_decoder_chunk_invariant in crates/mime/tests/prop_decode.rs."
prop mail-mime crates/mime/tests/prop_decode.rs prop_transfer_decoder_chunk_invariant
for encoding in Plain QuotedPrintable Base64; do
  grep -q "TransferEncoding::$encoding" crates/mime/tests/prop_decode.rs
done

# "Base64 and quoted-printable round trip: for any bytes, encoding them as build.rs does and
# decoding with TransferDecoder returns the same bytes. Test prop_transfer_round_trip."
prop mail-mime crates/mime/tests/prop_decode.rs prop_transfer_round_trip

# "parse never panics on arbitrary bytes (up to 64 KiB), and part_content never panics for any
# path it reports. Test prop_parse_total in crates/mime/tests/prop_parse.rs."
prop mail-mime crates/mime/tests/prop_parse.rs prop_parse_total
grep -q "part_content" crates/mime/tests/prop_parse.rs

# "build_message -> parse round trip: for generated drafts (ASCII and non-ASCII subjects, display
# names, bodies, 0-3 attachments), the parsed subject, addresses, text body and attachment names
# and bytes equal the draft's. Test prop_build_parse_round_trip."
prop mail-mime crates/mime/tests/prop_parse.rs prop_build_parse_round_trip

# "sanitize_html is idempotent, and its output never contains <script, an on*= attribute or a
# javascript: URL, for generated HTML. Test prop_sanitize_safe_and_idempotent in
# crates/mime/tests/prop_sanitize.rs."
prop mail-mime crates/mime/tests/prop_sanitize.rs prop_sanitize_safe_and_idempotent

# "IMAP conversions: uid_ranges -> uid_set covers exactly the input UIDs, and
# flags(imap_flags(f)) == f for any Flags the engine can produce. Tests prop_uid_set_exact and
# prop_flags_round_trip in crates/imap/src/convert.rs."
prop imap crates/imap/src/convert.rs prop_uid_set_exact
prop imap crates/imap/src/convert.rs prop_flags_round_trip

# "Every bug a property finds is fixed in this PR, with its shrunk case committed under
# proptest-regressions/, or ... the property is narrowed and a follow-up issue is filed."
# Regression files must be committable: none of them may be ignored by git.
if compgen -G 'crates/*/proptest-regressions' > /dev/null; then
  if git check-ignore -q crates/*/proptest-regressions/*; then echo "regressions ignored"; exit 1; fi
  [ -z "$(git ls-files --others --exclude-standard 'crates/*/proptest-regressions')" ]
fi

# "Case counts stay at proptest's default (256), so the gate's test time grows by under 30 s."
if grep -nE 'cases|PROPTEST_CASES|ProptestConfig' crates/mime/tests/prop_*.rs crates/imap/src/convert.rs; then
  echo "case count changed"; exit 1
fi

# Scope: proptest is a dev-dependency only.
grep -qE '^proptest\b' Cargo.toml
if cargo tree -e normal -p mail-mime -p imap | grep -q proptest; then
  echo "proptest is a normal dependency"; exit 1
fi

# Verification: every property of both crates passes. The IMAP properties are unit tests, named
# convert::tests::prop_*, so the issue's /^prop_/ filter would select none there.
cargo nextest run -p mail-mime --no-tests=fail -E 'test(/^prop_/)'
cargo nextest run -p imap --no-tests=fail -E 'test(/prop_/)'
