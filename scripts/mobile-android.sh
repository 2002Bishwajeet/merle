#!/usr/bin/env bash
# Builds the Android app with its sample mail and runs its tests on a connected phone or emulator. On a computer with
# an Intel or AMD processor, as CI's `android` job has, it starts an emulator of its own when nothing is connected.
# The report, with what each failure said, is left in mobile/android/app/build/reports/androidTests.
#   scripts/mobile-android.sh [-Pandroid.testInstrumentationRunnerArguments.class=email.merle.android.SignInTest]
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
export ANDROID_HOME=${ANDROID_HOME:-$HOME/Library/Android/sdk}
export PATH="$ANDROID_HOME/platform-tools:$ANDROID_HOME/emulator:$ANDROID_HOME/cmdline-tools/latest/bin:$PATH"
# GitHub's runners start with an older Java than the Android tools want.
export JAVA_HOME=${JAVA_HOME_21_X64:-${JAVA_HOME:-}}
command -v cargo-ndk >/dev/null || cargo install --quiet --locked cargo-ndk@4.1.2
# Android 11, which the owner's phone has.
image="system-images;android-30;google_apis;x86_64"
connected() { adb devices | grep -qE '[[:space:]]device$'; }
if ! connected; then
  sdkmanager --install "ndk;27.1.12297006" emulator platform-tools "$image" >/dev/null < <(yes 2>/dev/null)
  # Without it, avdmanager on GitHub's runners writes to a folder the emulator doesn't read.
  export ANDROID_AVD_HOME="$HOME/.android/avd"
  mkdir -p "$ANDROID_AVD_HOME"
  echo no | avdmanager --silent create avd --force --name merle-tests --package "$image" --device pixel_5
  emulator -avd merle-tests -no-window -no-audio -no-boot-anim -no-snapshot -gpu swiftshader_indirect -memory 3072 \
    >/tmp/merle-emulator.log 2>&1 &
  emulator=$!
  trap 'adb emu kill >/dev/null 2>&1 || true' EXIT
fi
# Built while the emulator starts.
abi=$(uname -m | sed 's/^aarch64$/arm64-v8a/; s/^arm64$/arm64-v8a/')
cd mobile/android
./gradlew --quiet "-Pabi=$abi" assembleDebug assembleDebugAndroidTest
timeout=300
until [ "$(adb shell getprop sys.boot_completed 2>/dev/null | tr -d '\r')" = 1 ]; do
  if [ $((timeout -= 2)) -le 0 ] || { [ -n "${emulator:-}" ] && ! kill -0 "$emulator" 2>/dev/null; }; then
    echo "the emulator didn't start:"; tail -20 /tmp/merle-emulator.log; exit 1
  fi
  sleep 2
done
status=0
./gradlew --quiet "-Pabi=$abi" connectedDebugAndroidTest "$@" || status=$?
python3 - <<'P'
import glob, xml.etree.ElementTree as xml
counts = dict.fromkeys(("tests", "failures", "errors", "skipped"), 0)
for file in glob.glob("app/build/outputs/androidTest-results/connected/**/TEST-*.xml", recursive=True):
    suite = xml.parse(file).getroot()
    for count in counts:
        counts[count] += int(suite.get(count) or 0)
    for case in suite.iter("testcase"):
        for failure in case.findall("failure") + case.findall("error"):
            print("FAILED", case.get("classname"), case.get("name"), (failure.text or "")[:1500], sep="\n  ")
print(counts["tests"], "run,", counts["skipped"], "skipped,", counts["failures"] + counts["errors"], "failed")
P
exit "$status"
