#!/usr/bin/env bash
# Archives the iPhone app for the App Store, and with `upload` sends it to App Store Connect, whose TestFlight has it
# some minutes later. The build number is the number of commits, so a later commit is a later build.
#   mobile/release-ios.sh check     an unsigned archive, to see that it builds and how large it is
#   mobile/release-ios.sh upload    needs APP_STORE_CONNECT_API_KEY_ID and APP_STORE_CONNECT_ISSUER_ID, and that key's
#                                   file in ~/.appstoreconnect/private_keys; here, the team's Apple Distribution
#                                   certificate and the profile "Merle App Store", as an App Manager's key can't use the
#                                   certificates Apple keeps
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
what=${1:?check or upload}
if [ "$what" = upload ]; then
  [ -z "$(git status --porcelain)" ] || { echo "Commit first: a build is named after its commit." >&2; exit 1; }
  key=${APP_STORE_CONNECT_API_KEY_ID:?} issuer=${APP_STORE_CONNECT_ISSUER_ID:?}
  account=(-allowProvisioningUpdates -authenticationKeyID "$key" -authenticationKeyIssuerID "$issuer"
    -authenticationKeyPath "$HOME/.appstoreconnect/private_keys/AuthKey_$key.p8")
else
  account=(CODE_SIGNING_ALLOWED=NO)
fi
mobile/build-ios.sh release
archive=mobile/ios/build/Merle.xcarchive
rm -rf "$archive"
xcodebuild archive -quiet -project mobile/ios/Merle.xcodeproj -scheme Merle -destination generic/platform=iOS \
  -archivePath "$archive" CURRENT_PROJECT_VERSION="$(git rev-list --count HEAD)" "${account[@]}"
du -sh "$archive/Products/Applications/Merle.app"
[ "$what" = upload ] || exit 0
xcodebuild -exportArchive -archivePath "$archive" -exportOptionsPlist mobile/ios/ExportOptions.plist "${account[@]}"
