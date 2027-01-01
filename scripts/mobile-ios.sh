#!/usr/bin/env bash
# Builds the iPhone app with its sample mail and runs its unit and UI tests in a simulator named Merle, which it makes
# when there is none. CI's `iphone` job runs this. The result, with a screenshot of each failure, is left in
# mobile/ios/build/tests.xcresult.
#   scripts/mobile-ios.sh [-only-testing:MerleUITests/SignInUITests]
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
command -v xcodegen >/dev/null || brew install --quiet xcodegen
if ! xcrun simctl list devices available | grep -q '^ *Merle ('; then
  xcrun simctl create Merle "iPhone 18 Pro" >/dev/null
  # Its first start takes minutes, in which no app opens in time: it starts while the app is built.
  xcrun simctl boot Merle
  first_start=1
fi
mobile/build-ios.sh
result=mobile/ios/build/tests.xcresult
[ -z "${first_start:-}" ] || xcrun simctl bootstatus Merle
rm -rf "$result"
mkdir -p mobile/ios/build
mobile/fake-mail-server.py >mobile/ios/build/fake-mail-server.log &
trap 'kill %1' EXIT
run_tests() {
  xcodebuild test -quiet -project mobile/ios/Merle.xcodeproj -scheme Merle \
    -destination 'platform=iOS Simulator,name=Merle' -derivedDataPath mobile/ios/build "$@"
}
# In a new simulator the first UI test waits for all that iOS starts for it, longer than Apple's audit may take: this
# one goes ahead and doesn't count. It runs again with the others.
[ -z "${first_start:-}" ] || run_tests -only-testing:MerleUITests/AccessibilityUITests/testJunk || true
run_tests -resultBundlePath "$result" "$@"
xcrun xcresulttool get test-results summary --path "$result" --compact |
  python3 -c 'import json, sys; r = json.load(sys.stdin); print(r["passedTests"], "passed,", r["skippedTests"], "skipped,", r["failedTests"], "failed"); sys.exit(r["passedTests"] == 0)'
