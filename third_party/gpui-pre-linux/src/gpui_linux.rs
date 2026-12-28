// Modified by Merle: `release_hidden_graphics` (third_party/README.md, #843).
#![cfg(any(target_os = "linux", target_os = "freebsd"))]
mod linux;

#[cfg(any(feature = "wayland", feature = "x11"))]
pub use linux::release_hidden_graphics;
pub use linux::{current_platform, linux_platform};
