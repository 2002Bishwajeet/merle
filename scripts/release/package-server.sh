#!/usr/bin/env bash
# Builds merle-server in release and packages it for Linux on x86_64, as a .deb and as an archive of the same files.
# The app and its graphics libraries are not needed, and neither are cargo-packager's tools (docs/RELEASING.md).
#   scripts/release/package-server.sh [out-dir]    default dist/
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
out=${1:-dist}
[ "$(uname -sm)" = "Linux x86_64" ] || { echo "package-server.sh: only for Linux on x86_64" >&2; exit 2; }
for tool in dpkg-deb jq; do
  command -v "$tool" >/dev/null || { echo "package-server.sh: $tool is missing (docs/RELEASING.md lists the tools)" >&2; exit 2; }
done

# On its own, so that no other crate of the workspace turns a feature of its libraries on.
cargo build --release --locked -p mail-server
{ read -r target; read -r version; } < <(cargo metadata --format-version 1 --no-deps --locked |
  jq -r '.target_directory, (.packages[] | select(.name == "mail-server").version)')
binary=$target/release/merle-server
scripts/release/check-server.sh "$binary"

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
root=$work/root
install -Dm755 -t "$root/usr/bin" "$binary" packaging/linux/merle-ctl
install -Dm644 -t "$root/usr/lib/systemd/system" packaging/linux/merle-server.service
install -Dm644 packaging/linux/merle-server.sysusers "$root/usr/lib/sysusers.d/merle-server.conf"
# Beside the unit the drop-in would be in force, and the server would do without the TPM.
install -Dm644 -t "$root/usr/share/merle-server/merle-server.service.d" packaging/linux/merle-server.service.d/*.conf
install -Dm644 LICENSE "$root/usr/share/doc/merle-server/copyright"

mkdir -p "$out"
tar -C "$root" --owner=0 --group=0 --numeric-owner -czf "$out/merle-server_${version}_x86_64.tar.gz" usr

glibc=$(readelf --version-info "$binary" | grep -oE 'GLIBC_[0-9.]+' | sort -uV | tail -n 1)
install -Dm755 -t "$root/DEBIAN" packaging/linux/deb/{postinst,prerm}
# dpkg sorts 0.3.0~alpha.1 before 0.3.0, and 0.3.0-alpha.1 after it. The TPM2 libraries are what systemd-creds seals the
# root key with; systemd only suggests them.
cat >"$root/DEBIAN/control" <<CONTROL
Package: merle-server
Version: ${version/-/\~}
Architecture: amd64
Maintainer: Merle contributors
Section: mail
Priority: optional
Homepage: https://github.com/2002Bishwajeet/merle
Installed-Size: $(du -sk "$root/usr" | cut -f1)
Depends: libc6 (>= ${glibc#GLIBC_}), libgcc-s1, systemd (>= 254)
Recommends: libtss2-esys-3.0.2-0t64, libtss2-mu-4.0.1-0t64, libtss2-rc0t64, libtss2-tcti-device0t64
Description: Merle's mail server, without a window
 Syncs your mail accounts, sends their mail and gives agents the access you allow, on a machine that is always on.
CONTROL
dpkg-deb -Zxz --root-owner-group --build "$root" "$out/merle-server_${version}_amd64.deb"
