// Modified by Merle: `release_hidden_graphics` (#843) and `before_launch` (#848), third_party/README.md.
#![cfg(any(target_os = "linux", target_os = "freebsd"))]
mod linux;

#[cfg(any(feature = "wayland", feature = "x11"))]
pub use linux::release_hidden_graphics;
pub use linux::before_launch;
pub use linux::{current_platform, linux_platform};
