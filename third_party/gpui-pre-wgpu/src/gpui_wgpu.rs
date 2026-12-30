// Modified by Merle (see third_party/README.md): the adapter_choice, card_driver and
// shared_context modules.
mod adapter_choice;
#[cfg(not(target_family = "wasm"))]
mod card_driver;
mod cosmic_text_system;
mod shared_context;
mod wgpu_atlas;
mod wgpu_context;
mod wgpu_renderer;

pub use adapter_choice::CompositorGpuHint;
pub use cosmic_text_system::*;
pub use shared_context::release_unused_context;
pub use wgpu;
pub use wgpu_atlas::*;
pub use wgpu_context::*;
#[cfg(all(
    not(target_family = "wasm"),
    any(test, feature = "bench-support", feature = "test-support")
))]
pub use wgpu_renderer::WgpuHeadlessRenderer;
pub use wgpu_renderer::{GpuContext, WgpuRenderer, WgpuSurfaceConfig};
