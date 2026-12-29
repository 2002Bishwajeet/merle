# ADR-0005: Engine API kept UniFFI-ready; mobile later

Status: accepted (2026-12-10)

Mobile is wanted later; how is undecided. GPUI mobile (`gpui-mobile`, used by GPUI Kit) is experimental, and GPUI Kit says mobile won't be a primary target. The alternative is native SwiftUI/Compose shells over the Rust engine via UniFFI (the Matrix rust-sdk / Element X model).

## Decision
Desktop only for now. The engine crates never depend on GPUI and expose a plain API (owned types, async functions, no lifetimes or generics across the public boundary, errors as enums) so UniFFI bindings can be added without reshaping it.

## Update, 24 December 2026
The owner chose Flutter for the phone app (#393). It calls the engine through `flutter_rust_bridge`, not UniFFI. The rule above stays as it is: a plain API of owned types suits both.

## Update, 29 December 2026
The owner chose native apps instead of Flutter: SwiftUI on iPhone and Jetpack Compose on Android, over the engine through UniFFI, the alternative this ADR started from. The two share Rust and no screens. `crates/mobile-core` is the boundary: plain records and one object, whose calls block and are made off the main thread. It depends on the engine, the store and the account service, never on the desktop app. The engine runs on the phone, so an account needs no Merle server (#393).

Why:
- What the two apps would share in Kotlin or Dart, Merle already has in Rust: sync, the store, OpenPGP and MIME. Another shared runtime would add size and memory and hold little.
- A client that only talks to a server would leave out everyone without one.
- Proton Mail's apps are built this way, with native screens over a Rust core ([Proton](https://proton.me/blog/next-generation-proton-mail-mobile-apps)).

The price: each screen is built twice, and the iPhone app is built and tested only on a Mac.
