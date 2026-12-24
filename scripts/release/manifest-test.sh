#!/usr/bin/env bash
# Runs manifest.sh on made-up packages, with a stand-in for cargo-packager's signer that writes <file>.sig: an alpha
# tag writes only latest-alpha.json, a beta tag only latest-beta.json, a plain tag only latest.json, each signed, and
# nothing passes unsigned.
set -uo pipefail
script=$(cd "$(dirname "$0")" && pwd)/manifest.sh
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
fail=0
mkdir "$tmp/bin"
cat >"$tmp/bin/cargo" <<'EOF'
#!/usr/bin/env bash
[ "$1 $2 $3" = "packager signer sign" ] && [ -z "${NO_KEY:-}" ] && printf 'signed %s' "$(sha256sum <"$4")" >"$4.sig"
EOF
chmod +x "$tmp/bin/cargo"
export PATH="$tmp/bin:$PATH" GITHUB_REPOSITORY=someone/merle

packages() {
  rm -rf "$tmp/dist"; mkdir "$tmp/dist"
  for f in "merle_$1_x86_64.AppImage" Merle.app.tar.gz; do echo "$f" >"$tmp/dist/$f"; echo "sig of $f" >"$tmp/dist/$f.sig"; done
}
# check <name> <command...>
check() {
  local name=$1; shift
  if "$@"; then echo "ok $name"; else echo "FAIL $name"; ls "$tmp/dist" | sed 's/^/    /'; fail=1; fi
}
# published <tag> <manifest>: that manifest and no other, in the format installed versions read.
published() {
  local dir=$tmp/dist version=${1#v}
  packages "$version"
  "$script" "$dir" "$1" && [ "$(cd "$dir" && echo latest*)" = "$2 $2.sig" ] &&
    [ "$(cat "$dir/$2.sig")" = "signed $(sha256sum <"$dir/$2")" ] &&
    jq -e --arg version "$version" --arg url "https://github.com/someone/merle/releases/download/$1/merle_${version}_x86_64.AppImage" \
      '.version == $version and .platforms["linux-x86_64"] == {url: $url, signature: "sig of merle_\($version)_x86_64.AppImage", format: "appimage"}
        and (.platforms | keys) == ["linux-x86_64", "macos-aarch64"] and (.pub_date | fromdate) > 0
        and keys == ["platforms", "pub_date", "version"]' "$dir/$2" >/dev/null
}
unsigned_package() { packages 0.3.0; rm "$tmp/dist/Merle.app.tar.gz.sig"; ! "$script" "$tmp/dist" v0.3.0 2>/dev/null; }
no_key() { packages 0.3.0-alpha.2; ! NO_KEY=1 "$script" "$tmp/dist" v0.3.0-alpha.2; }

# The publish step's own list, on everything the three builds upload: GitHub refuses a second asset of the same name.
each_package_once() {
  local list
  list=$(grep -m1 -oE 'files=\(.*\)' "$(dirname "$script")/../../.github/workflows/release.yml") || return 1
  rm -rf "$tmp/dist"; mkdir "$tmp/dist"
  (
    cd "$tmp/dist" || exit 1
    touch merle_0.3.0_{x86_64.AppImage,amd64.deb,x64-setup.exe}{,.sig} Merle_0.3.0_aarch64.dmg Merle.app.tar.gz{,.sig}
    shopt -s nullglob
    eval "$list"
    [ "$(printf '%s\n' "${files[@]}" | sort)" = "$(printf '%s\n' * | sort)" ]
  )
}

check "an alpha tag writes a signed latest-alpha.json" published v0.3.0-alpha.2 latest-alpha.json
check "a beta tag writes a signed latest-beta.json" published v0.3.0-beta.2 latest-beta.json
check "a plain tag writes a signed latest.json" published v0.3.0 latest.json
check "a package without a signature fails" unsigned_package
check "a manifest that can't be signed fails" no_key
check "every package is published, each once" each_package_once
exit $fail
