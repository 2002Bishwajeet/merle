#!/usr/bin/env bash
# Runs alpha-channel.sh against a stand-in for gh that keeps each release as a directory of its assets.
set -uo pipefail
script=$(cd "$(dirname "$0")" && pwd)/alpha-channel.sh
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
fail=0
export RELEASES=$tmp/releases GITHUB_REPOSITORY=someone/merle
mkdir "$tmp/bin"
cat >"$tmp/bin/gh" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
case "$1 $2" in
  "api repos/someone/merle/releases")
    for r in "$RELEASES"/*/; do
      ls "$r" | jq -Rn --arg tag "$(basename "$r")" '{tag_name: $tag, draft: false, assets: [inputs | {name: .}]}'
    done | jq -s . | jq -r "$5" ;;
  "release view") [ -d "$RELEASES/$3" ] ;;
  "release create") mkdir "$RELEASES/$3" ;;
  "release download") cp "$RELEASES/$3/$9" "$RELEASES/$3/${11}" "$7" ;;
  "release upload")
    rm -f "$RELEASES/$3"/*
    [ -z "${BREAK_UPLOAD:-}" ] || exit 1
    cp "$4" "$5" "$RELEASES/$3" ;;
  *) echo "unexpected: gh $*" >&2; exit 1 ;;
esac
EOF
chmod +x "$tmp/bin/gh"
export PATH="$tmp/bin:$PATH"

# release <tag> <asset...>: each asset holds its tag.
release() { local tag=$1 asset; shift; mkdir -p "$RELEASES/$tag"; for asset; do echo "$tag" >"$RELEASES/$tag/$asset"; done; }
alpha() { release "$1" latest-alpha.json latest-alpha.json.sig; }
beta() { release "$1" latest-beta.json latest-beta.json.sig; }
start() { name=$1; rm -rf "$RELEASES"; mkdir "$RELEASES"; }
# expect <tag>: alpha-channel.sh passes and the alpha release has that tag's manifest and signature.
expect() {
  if "$script" >/dev/null && [ "$(cat "$RELEASES"/alpha/latest-alpha.json{,.sig})" = "$1"$'\n'"$1" ]; then echo "ok $name"
  else echo "FAIL $name, want $1, have:"; head "$RELEASES"/alpha/* 2>&1 | sed 's/^/    /'; fail=1; fi
}

start "alpha.10 is newer than alpha.9, and the missing alpha release is created"
alpha v0.3.0-alpha.10; alpha v0.3.0-alpha.9
expect v0.3.0-alpha.10

start "an older alpha published last doesn't replace a newer one"
alpha v0.3.0-alpha.4; expect v0.3.0-alpha.4
alpha v0.3.0-alpha.3; expect v0.3.0-alpha.4

start "stable releases and alphas without a signed manifest are left out"
alpha v0.3.0-alpha.1; release v0.3.0-alpha.2 latest-alpha.json; release v0.3.0-alpha.3 latest-alpha.json.sig; release v0.2.0-alpha.2 latest.json latest.json.sig; release v0.3.0 latest.json
expect v0.3.0-alpha.1

start "running again repairs an upload that broke"
alpha v0.3.0-alpha.1; expect v0.3.0-alpha.1
if BREAK_UPLOAD=1 "$script" >/dev/null 2>&1; then echo "FAIL $name: a broken upload passed"; fail=1; fi
expect v0.3.0-alpha.1

start "the newest beta goes to the beta release, and the alpha one keeps the newest alpha"
alpha v0.3.0-alpha.2; beta v0.2.0-beta.10; beta v0.2.0-beta.9; release v0.3.0-beta.1 latest-beta.json
expect v0.3.0-alpha.2
if [ "$(cat "$RELEASES"/beta/latest-beta.json{,.sig})" = v0.2.0-beta.10$'\n'v0.2.0-beta.10 ] && [ ! -e "$RELEASES/alpha/latest-beta.json" ]
then echo "ok $name"; else echo "FAIL $name"; fail=1; fi

start "no alpha yet"
release v0.3.0 latest.json
if "$script" >/dev/null && [ ! -e "$RELEASES/alpha" ]; then echo "ok $name"; else echo "FAIL $name"; fail=1; fi
exit $fail
