#!/usr/bin/env bash
# Lets cargo take its cached builds as they are. It rebuilds a crate when a file it was built from is newer than the
# build, and on a fresh runner every file is: the packages apt just installed (fontconfig's build script watches the
# folder of the system libraries, and GPUI is built on it) and, with --vendored, the crates in third_party/. Use
# --vendored only when the cache's key, which has their hash, matched exactly.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
sudo find "$(pkg-config --variable=libdir fontconfig)" -exec touch -h -d @0 {} +
[ "${1:-}" != --vendored ] || find third_party -type f -exec touch -d @0 {} +
