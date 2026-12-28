#!/usr/bin/env bash
# Tests what package-server.sh wrote into a directory: check-server.sh refuses a server that must not ship, and the .deb
# is installed in a clean container, run and removed again, then installed beside the app's when that is there too.
#   scripts/release/package-server-test.sh <dir>
set -euo pipefail
check=$(cd "$(dirname "$0")" && pwd)/check-server.sh
dist=$(cd "$1" && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
fail() { echo "FAIL $*" >&2; exit 1; }

tar -C "$tmp" -xzf "$dist"/merle-server_*_x86_64.tar.gz
server=$tmp/usr/bin/merle-server
"$check" "$server" || fail "the server that ships"
{ cat "$server"; echo MERLE_TEST_ANY_CERTIFICATE; } >"$tmp/testing"
chmod +x "$tmp/testing"
! "$check" "$tmp/testing" 2>"$tmp/why" || fail "a server with the testing feature passed"
grep -q MERLE_TEST_ANY_CERTIFICATE "$tmp/why" || fail "refused for another reason: $(cat "$tmp/why")"
mkdir "$tmp/bin"
printf '#!/bin/sh\nprintf "\\tlibc.so.6 => /lib/libc.so.6 (0x1)\\n\\tlibwayland-client.so.0 => not found\\n"\n' >"$tmp/bin/ldd"
chmod +x "$tmp/bin/ldd"
! PATH=$tmp/bin:$PATH "$check" "$server" 2>"$tmp/why" || fail "a server that links a display library passed"
grep -q libwayland-client.so.0 "$tmp/why" || fail "refused for another reason: $(cat "$tmp/why")"
echo "ok a server that must not ship is refused"

inside=$(cat <<'INSIDE'
set -euo pipefail
fail() { echo "FAIL $*" >&2; exit 1; }
apt() { DEBIAN_FRONTEND=noninteractive apt-get -qq -o Acquire::Retries=3 "$@" >/tmp/apt.log 2>&1 || { cat /tmp/apt.log >&2; fail "apt-get $*"; }; }
unit=merle-server.service

apt update
apt install -y /dist/merle-server_*_amd64.deb
# This image leaves out what packages have in /usr/share/doc.
diff <(dpkg -L merle-server | grep -v ^/usr/share/doc | while read -r path; do [ -d "$path" ] || echo "$path"; done | sort) \
  <(tar -tzf /dist/merle-server_*_x86_64.tar.gz | grep -v '/$' | sed 's|^|/|' | grep -v ^/usr/share/doc | sort) ||
  fail "the package and the archive differ"
help=$(merle-server --help)
[[ $help == "Usage: merle-server "* ]] || fail "merle-server --help printed: $help"
[ -x "$(sed -n 's/^ExecStart=\([^ ]*\) .*/\1/p' "/usr/lib/systemd/system/$unit")" ] || fail "the unit starts what isn't there"
[ -x /usr/bin/merle-ctl ] || fail "no merle-ctl"
[ -f /usr/share/merle-server/$unit.d/device-unlock.conf ] || fail "no drop-in"
[ ! -e /usr/lib/systemd/system/$unit.d ] || fail "the drop-in is in force"
! dpkg-query -Wf '${Package}\n' | grep -E '^lib(fontconfig|freetype|vulkan|wayland|x11|xcb|xkbcommon|gl1|glx|egl|gtk)' ||
  fail "a server needs no graphics, font or display library"
echo "ok it installs and runs"

[ "$(id -u merle)" -lt 1000 ] || fail "merle is not a system user"
state=$(systemctl is-enabled $unit || true)
[ "$state" = disabled ] || fail "the unit is $state"
! grep ' 0A ' /proc/net/tcp /proc/net/tcp6 || fail "a port is open"
echo "ok it makes the user and starts nothing"

install -d -o merle -g merle -m 700 /var/lib/merle
echo mail >/var/lib/merle/mail.db
systemctl --quiet enable $unit
apt purge -y merle-server
[ ! -e /usr/bin/merle-server ] || fail "the server is still there"
[ ! -L /etc/systemd/system/multi-user.target.wants/$unit ] || fail "the unit is still enabled"
[ "$(cat /var/lib/merle/mail.db)" = mail ] && [ "$(stat -c %U /var/lib/merle)" = merle ] || fail "the profile changed"
echo "ok removing it keeps the profile"

if ls /dist/merle_*_amd64.deb >/dev/null 2>&1; then
  apt install -y /dist/merle_*_amd64.deb
  apt install -y /dist/merle-server_*_amd64.deb
  [ -x /usr/bin/merle ] && [ -x /usr/bin/merle-mcp ] && merle-server --help >/dev/null || fail "the app and the server don't fit"
  echo "ok it installs beside the app"
else
  echo "SKIP beside the app: its .deb isn't there"
fi
INSIDE
)
# The oldest system the .deb is for, and the one releases are built on.
podman run --rm -v "$dist":/dist:ro docker.io/library/ubuntu:24.04 bash -c "$inside"
