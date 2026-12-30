# Merle for phones

Two native apps, SwiftUI for iPhone and Jetpack Compose for Android, on the engine the desktop app uses. The Rust code runs on the phone, so mail syncs, is stored and is decrypted there, without a server of ours.

The iPhone app is built on the system's bars and Liquid Glass, the Android app on Material 3 Expressive, both in the desktop's colours. Each has a folder for the list, the reader and the protection sheet, and one, `design`, for what they share.

| Path | What it is |
|---|---|
| `../crates/mobile-core` | The calls both apps make, as plain records and one object. UniFFI writes the Swift and Kotlin for it. |
| `ios/` | The iPhone app. `project.yml` describes the Xcode project. |
| `android/` | The Android app. |
| `icons.py` | Copies the desktop's icons into both apps. |
| `SCREENS.md` | Every desktop screen, and where its phone form stands. |

Today both apps look up a mail provider's servers, sign in with a password or an app password, keep the inbox in step with the server, and open, decrypt and check email, plain or HTML. The rest is in [#906](https://github.com/2002Bishwajeet/merle/issues/906).

## iPhone

For iOS 26 and later. Needs a Mac with Xcode, Rust and `brew install xcodegen`.

```sh
mobile/build-ios.sh
xcodebuild test -project mobile/ios/Merle.xcodeproj -scheme Merle -destination 'platform=iOS Simulator,name=Merle'
```

`Merle` is a simulator of its own: `xcrun simctl create Merle "iPhone 18 Pro"`.

Run `mobile/build-ios.sh` again after a change in Rust or in `project.yml`. `scripts/mobile-ios.sh` does both steps, as CI does.

The app starts at its welcome. Debug builds take two launch arguments: `-samples 10000` for that many made-up conversations, and `-store name` for a store of its own, which the UI tests use.

`mobile/release-ios.sh check` makes the archive for the App Store without signing it; `upload` sends one to TestFlight. The script says what it needs.

## Android

For Android 9 and later. Needs Rust, a JDK 21, the Android SDK with NDK 27.1.12297006, and `cargo install cargo-ndk`. Gradle builds the Rust side itself.

```sh
cd mobile/android
export ANDROID_SERIAL=<serial>   # from `adb devices`; without it Gradle installs on every connected phone
./gradlew installDebug
./gradlew connectedDebugAndroidTest
```

To see the app in light, dark or at 200% text without changing the phone's settings, start `LightActivity`, `DarkActivity` or `LargeTextActivity`, which debug builds have:

```sh
adb shell am start -n email.merle.android/.DarkActivity
```

CI runs the tests with `scripts/mobile-android.sh`, in an emulator with Android 11.

Test on a phone. The emulator `merle` is for what an older phone doesn't have, such as 16 KB memory pages: `emulator -avd merle`.

## Sync

Both apps have a test that syncs the test mail server on the computer, and skip it when that isn't running. Debug builds take its self-signed certificate, on `127.0.0.1` only.

```sh
scripts/fixture/up.sh && scripts/fixture/seed.sh
adb reverse tcp:31993 tcp:31993 && adb reverse tcp:31465 tcp:31465   # Android only
```
