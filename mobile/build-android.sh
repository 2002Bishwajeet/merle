#!/usr/bin/env bash
# Builds the Rust side of the Android app and its Kotlin bindings. Gradle runs it before every build:
#   mobile/build-android.sh <debug|release> <directory for the library> <directory for the bindings> <arm64-v8a|x86_64>
# The debug build has sample mail, the release build doesn't.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
profile=$1 libraries=$2 bindings=$3 abi=$4
# Android Studio starts Gradle without the shell's PATH.
export PATH="$HOME/.cargo/bin:$PATH"
case $profile in
  debug) flags=(--features sample) ;;
  release) flags=(--release) ;;
  *) echo "debug or release, not $profile" >&2; exit 2 ;;
esac
sdk=${ANDROID_HOME:-$HOME/Library/Android/sdk}
export ANDROID_NDK_HOME=${ANDROID_NDK_HOME:-$sdk/ndk/27.1.12297006}
case $abi in x86_64) target=x86_64-linux-android ;; *) target=aarch64-linux-android ;; esac
rustup --quiet target add "$target"
rm -rf "$libraries" "$bindings"
mkdir -p "$libraries" "$bindings"
# Phones with 16 KB memory pages load only libraries aligned to them.
# Built for size, as the download may be 12 MB: decrypting takes 8.0 ms instead of 7.4 on a Redmi Note 5 Pro.
# The bindings are read from the library's symbols, which Gradle strips from the app.
CARGO_PROFILE_RELEASE_OPT_LEVEL=s CARGO_PROFILE_RELEASE_STRIP=debuginfo \
CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS="-C link-arg=-Wl,-z,max-page-size=16384 -C link-arg=-Wl,--icf=safe -C link-arg=-Wl,--pack-dyn-relocs=android+relr" \
  cargo ndk -t "$abi" --platform 28 -o "$libraries" build --locked -p mobile-core --lib "${flags[@]}"
library=$libraries/$abi/libmobile_core.so
if [ "$profile" = release ] && grep -q add_sample_mail "$library"; then
  echo "$library has the sample mail, which a release must not have" >&2; exit 1
fi
cargo run --locked -q -p mobile-core --features bindgen --bin uniffi-bindgen -- \
  generate --language kotlin --no-format --out-dir "$bindings" "$library"
