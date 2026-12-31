#!/usr/bin/env bash
# Builds the Rust side of the iPhone app and its Swift bindings into mobile/ios/Generated, then the Xcode project.
#   mobile/build-ios.sh            debug, for the simulator, with sample mail
#   mobile/build-ios.sh release    release, for the simulator and iPhones, without it
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
export IPHONEOS_DEPLOYMENT_TARGET=26.0
out=mobile/ios/Generated
profile=${1:-debug}
case $profile in
  debug) targets=(aarch64-apple-ios-sim) flags=(--features sample) ;;
  release) targets=(aarch64-apple-ios-sim aarch64-apple-ios) flags=(--release) ;;
  *) echo "debug or release, not $profile" >&2; exit 2 ;;
esac
rustup target add "${targets[@]}" >/dev/null 2>&1
# Built for size, as Android's is: the download may be 12 MB, and this takes 2.3 MB off it.
export CARGO_PROFILE_RELEASE_OPT_LEVEL=s
target_dir=$(cargo metadata --format-version 1 --no-deps | python3 -c 'import json, sys; print(json.load(sys.stdin)["target_directory"])')
libraries=()
for target in "${targets[@]}"; do
  cargo rustc --locked -p mobile-core --lib --crate-type staticlib --target "$target" "${flags[@]}"
  library=$target_dir/$target/$profile/libmobile_core.a
  if [ "$profile" = release ] && grep -q add_sample_mail "$library"; then
    echo "$library has the sample mail, which a release must not have" >&2; exit 1
  fi
  libraries+=("$library")
done
rm -rf "$out"
mkdir -p "$out/headers"
cargo run --locked -q -p mobile-core --features bindgen --bin uniffi-bindgen -- \
  generate --language swift --out-dir "$out" "${libraries[0]}"
mv "$out"/*.h "$out/headers/"
mv "$out"/*.modulemap "$out/headers/module.modulemap"
arguments=()
for library in "${libraries[@]}"; do arguments+=(-library "$library" -headers "$out/headers"); done
xcodebuild -create-xcframework "${arguments[@]}" -output "$out/MerleCore.xcframework" >/dev/null
rm -r "$out/headers"
(cd mobile/ios && xcodegen generate --quiet)
echo "Ready: open mobile/ios/Merle.xcodeproj"
