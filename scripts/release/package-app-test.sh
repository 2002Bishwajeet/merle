#!/usr/bin/env bash
# Starts the app from what package.sh wrote into a directory, on a clean Ubuntu 24.04: the .deb is installed and both of
# its programs run, then the AppImage. A binary the system's loader refuses fails here, before a release publishes it.
#   scripts/release/package-app-test.sh <dir>
set -euo pipefail
dist=$(cd "$1" && pwd)

inside=$(cat <<'INSIDE'
set -euo pipefail
fail() { echo "FAIL $*" >&2; exit 1; }
apt() { DEBIAN_FRONTEND=noninteractive apt-get -qq -o Acquire::Retries=3 "$@" >/tmp/apt.log 2>&1 || { cat /tmp/apt.log >&2; fail "apt-get $*"; }; }

apt update
apt install -y /dist/merle_*_amd64.deb
# A display and a software Vulkan driver, which a desktop has and this image doesn't.
apt install -y --no-install-recommends xvfb x11-utils dbus procps mesa-vulkan-drivers
export XDG_RUNTIME_DIR=/tmp/run
mkdir -m 700 "$XDG_RUNTIME_DIR"
Xvfb :99 -screen 0 1280x800x24 >/tmp/xvfb.log 2>&1 &
export DISPLAY=:99
for _ in $(seq 50); do xwininfo -root >/dev/null 2>&1 && break; sleep 0.2; done

# Each start gets its own empty profile. With no keyring the app shows an error window, which still is a start.
starts() {
  local name=$1 pid
  shift
  HOME=$(mktemp -d) dbus-run-session -- "$@" >"/tmp/$name.log" 2>&1 &
  pid=$!
  for _ in $(seq 60); do
    kill -0 "$pid" 2>/dev/null || break
    xwininfo -root -tree | grep -i '"merle' >/dev/null && break
    sleep 1
  done
  sleep 5
  kill -0 "$pid" 2>/dev/null && xwininfo -root -tree | grep -i '"merle' >/dev/null ||
    { cat "/tmp/$name.log" >&2; fail "$name didn't start"; }
  pkill -x merle || true
  wait "$pid" || true
  for _ in $(seq 50); do xwininfo -root -tree | grep -i '"merle' >/dev/null || break; sleep 0.2; done
  echo "ok $name starts"
}

version=$(merle-mcp --version) || fail "merle-mcp didn't start"
echo "ok $version starts"
starts deb merle
starts appimage /dist/merle_*.AppImage --appimage-extract-and-run
INSIDE
)
# The oldest system the .deb is for, and the one releases are built on.
podman run --rm -v "$dist":/dist:ro docker.io/library/ubuntu:24.04 bash -c "$inside"
