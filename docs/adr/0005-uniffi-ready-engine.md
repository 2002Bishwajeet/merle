# ADR-0005: Engine API kept UniFFI-ready; mobile later

Status: accepted (2026-12-10)

Mobile is wanted later; how is undecided. GPUI mobile (`gpui-mobile`, used by GPUI Kit) is experimental, and GPUI Kit says mobile won't be a primary target. The alternative is native SwiftUI/Compose shells over the Rust engine via UniFFI (the Matrix rust-sdk / Element X model).

## Decision
Desktop only for now. The engine crates never depend on GPUI and expose a plain API (owned types, async functions, no lifetimes or generics across the public boundary, errors as enums) so UniFFI bindings can be added without reshaping it.

## Update, 24 December 2026
The owner chose Flutter for the phone app (#393). It calls the engine through `flutter_rust_bridge`, not UniFFI. The rule above stays as it is: a plain API of owned types suits both.
