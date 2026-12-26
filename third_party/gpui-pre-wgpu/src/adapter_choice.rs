//! Which adapters to test for a window, and in which order.
//!
//! Merle's addition to gpui-pre-wgpu (see `third_party/README.md`). Starting OpenGL loads a second
//! graphics driver that stays in memory, so Vulkan is tried alone first. Cargo also builds this file
//! on its own as a test target: the published crate's unit tests need fonts it doesn't ship.

#[cfg(not(target_family = "wasm"))]
use wgpu::{AdapterInfo, Backends, DeviceType};

#[derive(Clone, Copy)]
pub struct CompositorGpuHint {
    pub vendor_id: u32,
    pub device_id: u32,
}

/// The backends to start, and what to do with the software adapters they have.
#[cfg(not(target_family = "wasm"))]
#[derive(Clone, Copy)]
pub(crate) struct Attempt {
    pub(crate) backends: Backends,
    pub(crate) software: SoftwareAdapters,
}

#[cfg(not(target_family = "wasm"))]
#[derive(Clone, Copy)]
pub(crate) enum SoftwareAdapters {
    Test,
    Skip,
    /// Tests only the adapters that sort before the first software one.
    StopAt,
}

/// The attempts for one window. The second is for when the first has no adapter that can draw to it.
#[cfg(not(target_family = "wasm"))]
pub(crate) fn attempts(reject_software: bool) -> [Attempt; 2] {
    [
        Attempt {
            backends: Backends::VULKAN,
            software: SoftwareAdapters::StopAt,
        },
        Attempt {
            backends: Backends::VULKAN | Backends::GL,
            software: if reject_software {
                SoftwareAdapters::Skip
            } else {
                SoftwareAdapters::Test
            },
        },
    ]
}

#[cfg(not(target_family = "wasm"))]
impl SoftwareAdapters {
    pub(crate) fn adapters_to_test<A>(
        self,
        mut sorted: Vec<A>,
        info: impl Fn(&A) -> AdapterInfo,
    ) -> Vec<A> {
        let is_software = |adapter: &A| info(adapter).device_type == DeviceType::Cpu;
        match self {
            Self::Test => {}
            Self::Skip => sorted.retain(|adapter| !is_software(adapter)),
            Self::StopAt => {
                let gpus = sorted.iter().position(is_software);
                sorted.truncate(gpus.unwrap_or(sorted.len()));
            }
        }
        sorted
    }
}

/// Sort key that puts adapters into a single priority order. Tiers (from highest to lowest):
///
/// 1. ZED_DEVICE_ID match — explicit user override
/// 2. Compositor GPU match — the GPU the display server is rendering on
/// 3. Device type (Discrete > Integrated > Other > Virtual > Cpu).
///    "Other" ranks above "Virtual" because OpenGL seems to count as "Other".
/// 4. Backend — prefer Vulkan/Metal/Dx12 over GL/etc.
#[cfg(not(target_family = "wasm"))]
pub(crate) fn priority(
    info: &AdapterInfo,
    device_id_filter: Option<u32>,
    compositor_gpu: Option<&CompositorGpuHint>,
) -> (u8, u8, u8, u8) {
    // Backends like OpenGL report device=0 for all adapters, so
    // device-based matching is only meaningful when non-zero.
    let device_known = info.device != 0;
    let user_override: u8 = match device_id_filter {
        Some(id) if device_known && info.device == id => 0,
        _ => 1,
    };
    let compositor_match: u8 = match compositor_gpu {
        Some(hint)
            if device_known && info.vendor == hint.vendor_id && info.device == hint.device_id =>
        {
            0
        }
        _ => 1,
    };
    let type_priority: u8 = match info.device_type {
        DeviceType::DiscreteGpu => 0,
        DeviceType::IntegratedGpu => 1,
        DeviceType::Other => 2,
        DeviceType::VirtualGpu => 3,
        DeviceType::Cpu => 4,
    };
    let backend_priority: u8 = match info.backend {
        wgpu::Backend::Vulkan | wgpu::Backend::Metal | wgpu::Backend::Dx12 => 0,
        _ => 1,
    };

    (
        user_override,
        compositor_match,
        type_priority,
        backend_priority,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use wgpu::Backend;

    const AMD: u32 = 0x1002;
    const NVIDIA: u32 = 0x10de;
    const RENOIR: u32 = 0x1636;
    const GTX_1650: u32 = 0x2191;

    fn adapter(name: &str, backend: Backend, device_type: DeviceType) -> AdapterInfo {
        AdapterInfo {
            name: name.into(),
            ..AdapterInfo::new(device_type, backend)
        }
    }

    fn vulkan(name: &str, device_type: DeviceType, vendor: u32, device: u32) -> AdapterInfo {
        AdapterInfo {
            vendor,
            device,
            ..adapter(name, Backend::Vulkan, device_type)
        }
    }

    fn renoir() -> AdapterInfo {
        vulkan("renoir", DeviceType::IntegratedGpu, AMD, RENOIR)
    }

    fn gtx_1650() -> AdapterInfo {
        vulkan("gtx 1650", DeviceType::DiscreteGpu, NVIDIA, GTX_1650)
    }

    fn lavapipe() -> AdapterInfo {
        adapter("lavapipe", Backend::Vulkan, DeviceType::Cpu)
    }

    fn opengl_gpu() -> AdapterInfo {
        adapter("opengl gpu", Backend::Gl, DeviceType::Other)
    }

    fn llvmpipe() -> AdapterInfo {
        adapter("llvmpipe", Backend::Gl, DeviceType::Cpu)
    }

    #[derive(Default)]
    struct Window {
        /// Adapters that can't be configured with the window's surface.
        unusable: &'static [&'static str],
        device_id_filter: Option<u32>,
        compositor_gpu: Option<CompositorGpuHint>,
        reject_software: bool,
    }

    /// The adapter the window gets on a computer with these ones, and whether OpenGL was started.
    fn chosen(computer: &[AdapterInfo], window: &Window) -> Option<(String, bool)> {
        attempts(window.reject_software)
            .into_iter()
            .find_map(|attempt| {
                let mut adapters: Vec<_> = computer
                    .iter()
                    .filter(|info| attempt.backends.contains(info.backend.into()))
                    .cloned()
                    .collect();
                adapters.sort_by_key(|info| {
                    priority(
                        info,
                        window.device_id_filter,
                        window.compositor_gpu.as_ref(),
                    )
                });
                attempt
                    .software
                    .adapters_to_test(adapters, AdapterInfo::clone)
                    .into_iter()
                    .find(|info| !window.unusable.contains(&info.name.as_str()))
                    .map(|info| (info.name, attempt.backends.contains(Backends::GL)))
            })
    }

    fn without_opengl(name: &str) -> Option<(String, bool)> {
        Some((name.into(), false))
    }

    fn with_opengl(name: &str) -> Option<(String, bool)> {
        Some((name.into(), true))
    }

    #[test]
    fn a_vulkan_gpu_is_chosen_without_starting_opengl() {
        let computer = [opengl_gpu(), llvmpipe(), lavapipe(), renoir()];
        assert_eq!(
            chosen(&computer, &Window::default()),
            without_opengl("renoir")
        );
    }

    #[test]
    fn opengl_starts_when_no_vulkan_gpu_can_draw_to_the_window() {
        let computer = [gtx_1650(), renoir(), opengl_gpu()];
        let window = Window {
            unusable: &["gtx 1650"],
            ..Window::default()
        };
        assert_eq!(chosen(&computer, &window), without_opengl("renoir"));

        let window = Window {
            unusable: &["gtx 1650", "renoir"],
            ..Window::default()
        };
        assert_eq!(chosen(&computer, &window), with_opengl("opengl gpu"));
        assert_eq!(
            chosen(&[opengl_gpu()], &Window::default()),
            with_opengl("opengl gpu")
        );
    }

    #[test]
    fn an_opengl_gpu_is_chosen_over_software_vulkan() {
        let computer = [lavapipe(), llvmpipe(), opengl_gpu()];
        assert_eq!(
            chosen(&computer, &Window::default()),
            with_opengl("opengl gpu")
        );
    }

    #[test]
    fn software_draws_only_when_no_gpu_can() {
        let computer = [llvmpipe(), lavapipe()];
        assert_eq!(
            chosen(&computer, &Window::default()),
            with_opengl("lavapipe")
        );

        let recovering = Window {
            reject_software: true,
            ..Window::default()
        };
        assert_eq!(chosen(&computer, &recovering), None);
        assert_eq!(
            chosen(&[lavapipe(), opengl_gpu()], &recovering),
            with_opengl("opengl gpu")
        );
    }

    #[test]
    fn device_id_and_compositor_choose_the_same_vulkan_gpu_as_before() {
        let computer = [opengl_gpu(), renoir(), gtx_1650()];
        let on_renoir = Some(CompositorGpuHint {
            vendor_id: AMD,
            device_id: RENOIR,
        });
        assert_eq!(
            chosen(&computer, &Window::default()),
            without_opengl("gtx 1650")
        );

        let window = Window {
            compositor_gpu: on_renoir,
            ..Window::default()
        };
        assert_eq!(chosen(&computer, &window), without_opengl("renoir"));

        let window = Window {
            device_id_filter: Some(GTX_1650),
            compositor_gpu: on_renoir,
            ..Window::default()
        };
        assert_eq!(chosen(&computer, &window), without_opengl("gtx 1650"));

        let swiftshader = vulkan("swiftshader", DeviceType::Cpu, 0x1ae0, 0xc0de);
        let window = Window {
            device_id_filter: Some(0xc0de),
            ..Window::default()
        };
        assert_eq!(
            chosen(&[renoir(), swiftshader], &window),
            with_opengl("swiftshader")
        );
    }

    #[test]
    fn another_vulkan_gpu_is_chosen_when_the_compositors_has_only_opengl() {
        let computer = [opengl_gpu(), gtx_1650()];
        let on_the_opengl_gpu = Some(CompositorGpuHint {
            vendor_id: AMD,
            device_id: 0x6798,
        });
        let window = Window {
            compositor_gpu: on_the_opengl_gpu,
            ..Window::default()
        };
        assert_eq!(chosen(&computer, &window), without_opengl("gtx 1650"));

        let window = Window {
            unusable: &["gtx 1650"],
            compositor_gpu: on_the_opengl_gpu,
            ..Window::default()
        };
        assert_eq!(chosen(&computer, &window), with_opengl("opengl gpu"));
    }
}
