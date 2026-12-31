# Merle for phones

Read `README.md` here for the build commands, and issue #393 for what comes next. The root `CLAUDE.md` holds too, with these differences:

- **Builds:** run cargo, Xcode and Gradle directly here. `scripts/harness/serial.sh` and Ergane are for the Linux machine that builds the desktop app.
- **Where code goes:** anything both apps need, and everything about mail, goes in Rust: `crates/mobile-core`, or the engine crate it belongs in. Swift and Kotlin hold screens and what only the platform can do (Keychain, Keystore, notifications).
- **The Rust boundary:** plain records, enums and one object. No lifetimes, generics or callbacks that block. Every call blocks, so call it off the main thread.
- **Lists:** keep ids, page the rows, let go of pages far from the screen. Memory is a feature on phones too.
- **Secrets:** the store's key lives in the iOS Keychain and under the Android Keystore, never in a plain file, a log or a backup. A key that can't be read is an error, never a reason to make a new one.
- **Test phones:** Android runs on the owner's Redmi Note 5 Pro (Android 11), the owner's choice over an emulator. Other projects' agents use it too: check what's in front first, keep it short, change no settings, and go back to their app. iPhone runs in the simulator `Merle`, never in another project's simulator; shut it down when you're done.
- **Test mail only:** sample mail or `crates/fixture`, never a real mailbox.
- **Design:** `docs/DESIGN.md` for colour, words and art; the platform's own controls, type and gestures for everything else. The owner sees mockups before a new screen is built.
- **Platform style (owner, 30 Dec 2026):** Liquid Glass on iPhone, on the system's bars and sheets and what floats, never on mail. Material 3 Expressive on Android. Both in Merle's palette, so no dynamic colour. `docs/DESIGN.md` rules both out for the desktop only.
- **Screens:** read `UI.md` before writing or changing one: shared parts, state, slow work, failures, and what to check.
- **Modules:** one folder or package per feature (`list`, `reader`, `protection`), shared parts in `design`, one type or screen part per file. Android screens follow chat-kmp: `XViewModel` holds one `XUiState`, `XContent(state, onAction)` draws it, `XAction` names what a person can do.
- **Both apps:** a feature is done when it works on both, with a test on each, VoiceOver and TalkBack read it, and text at 200% isn't cut off. Look at screenshots in light and dark.
- **Landing:** a branch and a PR against `main`, never a push to `main`. CI checks the Rust crate, sync tests included, so no Docker on the Mac for it. Run the app tests here before opening the PR and say so in it.
