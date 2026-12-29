# Merle for phones

Two native apps, SwiftUI for iPhone and Jetpack Compose for Android, on the engine the desktop app uses. The Rust code runs on the phone, so mail syncs, is stored and is decrypted there, without a server of ours.

| Path | What it is |
|---|---|
| `../crates/mobile-core` | The calls both apps make, as plain records and one object. UniFFI writes the Swift and Kotlin for it. |
| `ios/` | The iPhone app. `project.yml` describes the Xcode project. |
| `android/` | The Android app. |

Today both apps open an encrypted store on the phone and page through 10,000 made-up conversations. There is no account yet: see [#393](https://github.com/2002Bishwajeet/merle/issues/393).

## iPhone

Needs a Mac with Xcode, Rust and `brew install xcodegen`.

```sh
mobile/build-ios.sh
xcodebuild test -project mobile/ios/Merle.xcodeproj -scheme Merle -destination 'platform=iOS Simulator,name=Merle'
```

`Merle` is a simulator of its own: `xcrun simctl create Merle "iPhone 18 Pro"`.

Run `mobile/build-ios.sh` again after a change in Rust or in `project.yml`.

## Android

Needs Rust, a JDK 21, the Android SDK with NDK 27.1.12297006, and `cargo install cargo-ndk`. Gradle builds the Rust side itself.

```sh
cd mobile/android
export ANDROID_SERIAL=<serial>   # from `adb devices`; without it Gradle installs on every connected phone
./gradlew installDebug
./gradlew connectedDebugAndroidTest
```

Test on a phone. The emulator `merle` is for what an older phone doesn't have, such as 16 KB memory pages: `emulator -avd merle`.
