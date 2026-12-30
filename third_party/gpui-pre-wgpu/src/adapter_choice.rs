//! Which drivers to start for a window, which adapters to test, and in which order.
//!
//! Merle's addition to gpui-pre-wgpu (see `third_party/README.md`). Every driver that starts stays in
//! memory, so the one of the card the display server draws on is tried alone first, then all Vulkan
//! ones, and OpenGL last. Cargo also builds this file on its own as a test target: the published
//! crate's unit tests need fonts it doesn't ship.

#[cfg(not(target_family = "wasm"))]
use std::path::{Path, PathBuf};
#[cfg(not(target_family = "wasm"))]
use wgpu::{AdapterInfo, Backends, DeviceType};

#[derive(Clone, Copy)]
pub struct CompositorGpuHint {
    pub vendor_id: u32,
    pub device_id: u32,
}

/// With one of these set, the user chose the driver or the card, and Merle leaves that to them.
#[cfg(not(target_family = "wasm"))]
const USER_CHOICES: [&str; 9] = [
    "VK_DRIVER_FILES",
    "VK_ICD_FILENAMES",
    "VK_ADD_DRIVER_FILES",
    "VK_LOADER_DRIVERS_SELECT",
    "VK_LOADER_DRIVERS_DISABLE",
    "ZED_DEVICE_ID",
    "MESA_VK_DEVICE_SELECT",
    "DRI_PRIME",
    "__VK_LAYER_NV_optimus",
];

/// The installed drivers for the card the display server draws on, the usual one first. None when
/// that card isn't known or the user chose for themselves.
#[cfg(not(target_family = "wasm"))]
pub(crate) fn card_drivers(
    compositor_gpu: Option<CompositorGpuHint>,
    is_set: impl Fn(&str) -> bool,
    installed: impl FnOnce() -> Vec<PathBuf>,
) -> Vec<PathBuf> {
    let names: &[&str] = match compositor_gpu.map(|gpu| gpu.vendor_id) {
        Some(0x1002) => &["libvulkan_radeon.", "amdvlk"],
        Some(0x8086) => &["libvulkan_intel.", "libvulkan_intel_hasvk."],
        Some(0x10de) => &["libGLX_nvidia.", "libEGL_nvidia.", "libvulkan_nouveau."],
        _ => return Vec::new(),
    };
    if USER_CHOICES.into_iter().any(is_set) {
        return Vec::new();
    }
    let rank = |driver: &Path| {
        let file = driver.file_name()?.to_str()?;
        names.iter().position(|name| file.starts_with(name))
    };
    let mut drivers = installed();
    drivers.retain(|driver| rank(driver).is_some());
    drivers.sort_by_key(|driver| rank(driver));
    drivers
}

/// The backends to start with which Vulkan drivers, and what to do with the software adapters they have.
#[cfg(not(target_family = "wasm"))]
#[derive(Debug, PartialEq)]
pub(crate) struct Attempt {
    /// The only Vulkan driver to start, or every installed one.
    pub(crate) only_driver: Option<PathBuf>,
    pub(crate) backends: Backends,
    pub(crate) software: SoftwareAdapters,
}

#[cfg(not(target_family = "wasm"))]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum SoftwareAdapters {
    Test,
    Skip,
    /// Tests only the adapters that sort before the first software one.
    StopAt,
}

/// The attempts for one window. Each is for when those before it have no adapter that can draw to it.
#[cfg(not(target_family = "wasm"))]
pub(crate) fn attempts(
    card_drivers: Vec<PathBuf>,
    reject_software: bool,
) -> impl Iterator<Item = Attempt> {
    let vulkan = |only_driver| Attempt {
        only_driver,
        backends: Backends::VULKAN,
        software: SoftwareAdapters::StopAt,
    };
    let vulkan_and_opengl = Attempt {
        only_driver: None,
        backends: Backends::VULKAN | Backends::GL,
        software: if reject_software {
            SoftwareAdapters::Skip
        } else {
            SoftwareAdapters::Test
        },
    };
    card_drivers
        .into_iter()
        .map(Some)
        .chain([None])
        .map(vulkan)
        .chain([vulkan_and_opengl])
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
    const INTEL: u32 = 0x8086;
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
        /// The environment variables the user set.
        set: &'static [&'static str],
    }

    /// The library of the Vulkan driver an adapter comes from.
    fn driver(info: &AdapterInfo) -> &'static str {
        match info.vendor {
            AMD => "/usr/lib/libvulkan_radeon.so",
            INTEL => "/usr/lib/libvulkan_intel.so",
            NVIDIA => "libGLX_nvidia.so.0",
            _ => "libvulkan_lvp.so",
        }
    }

    fn drivers_for(installed: &[&str], window: &Window) -> Vec<PathBuf> {
        card_drivers(
            window.compositor_gpu,
            |name| window.set.contains(&name),
            || installed.iter().map(PathBuf::from).collect(),
        )
    }

    /// The adapter the window gets on a computer with these ones and their drivers, and what started
    /// for it.
    fn started(computer: &[AdapterInfo], window: &Window) -> Option<(String, Attempt)> {
        let installed: Vec<_> = computer
            .iter()
            .filter(|info| info.backend == Backend::Vulkan)
            .map(driver)
            .collect();
        attempts(drivers_for(&installed, window), window.reject_software).find_map(|attempt| {
            let is_started = |info: &&AdapterInfo| {
                let only = attempt.only_driver.as_deref();
                attempt.backends.contains(info.backend.into())
                    && only.is_none_or(|only| only == Path::new(driver(info)))
            };
            let mut adapters: Vec<_> = computer.iter().filter(is_started).cloned().collect();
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
                .map(|info| (info.name, attempt))
        })
    }

    /// The adapter the window gets, and whether OpenGL was started.
    fn chosen(computer: &[AdapterInfo], window: &Window) -> Option<(String, bool)> {
        started(computer, window)
            .map(|(name, attempt)| (name, attempt.backends.contains(Backends::GL)))
    }

    /// The adapter the window gets, and the driver that was started for it alone.
    fn alone(computer: &[AdapterInfo], window: &Window) -> Option<(String, Option<PathBuf>)> {
        started(computer, window).map(|(name, attempt)| (name, attempt.only_driver))
    }

    fn on(card: &AdapterInfo) -> Window {
        Window {
            compositor_gpu: Some(CompositorGpuHint {
                vendor_id: card.vendor,
                device_id: card.device,
            }),
            ..Window::default()
        }
    }

    fn without_opengl(name: &str) -> Option<(String, bool)> {
        Some((name.into(), false))
    }

    fn with_opengl(name: &str) -> Option<(String, bool)> {
        Some((name.into(), true))
    }

    #[test]
    fn the_compositors_card_starts_only_its_own_driver() {
        let intel = vulkan("tiger lake", DeviceType::IntegratedGpu, INTEL, 0x9a49);
        for card in [renoir(), intel, gtx_1650()] {
            let only_its_own = Some((card.name.clone(), Some(driver(&card).into())));
            let computer = [
                gtx_1650(),
                lavapipe(),
                opengl_gpu(),
                llvmpipe(),
                card.clone(),
            ];
            assert_eq!(alone(&computer, &on(&card)), only_its_own);
        }
    }

    #[test]
    fn the_cards_driver_then_every_driver_then_opengl() {
        let attempt = |only_driver: Option<&str>, backends, software| Attempt {
            only_driver: only_driver.map(PathBuf::from),
            backends,
            software,
        };
        let opengl_too = Backends::VULKAN | Backends::GL;
        for (reject_software, last) in [
            (false, SoftwareAdapters::Test),
            (true, SoftwareAdapters::Skip),
        ] {
            let attempts: Vec<_> = attempts(vec!["radeon".into()], reject_software).collect();
            assert_eq!(
                attempts,
                [
                    attempt(Some("radeon"), Backends::VULKAN, SoftwareAdapters::StopAt),
                    attempt(None, Backends::VULKAN, SoftwareAdapters::StopAt),
                    attempt(None, opengl_too, last),
                ]
            );
        }

        let computer = [renoir(), gtx_1650(), opengl_gpu()];
        let window = Window {
            unusable: &["renoir"],
            ..on(&renoir())
        };
        assert_eq!(alone(&computer, &window), Some(("gtx 1650".into(), None)));
        assert_eq!(chosen(&computer, &window), without_opengl("gtx 1650"));
        let window = Window {
            unusable: &["renoir", "gtx 1650"],
            ..on(&renoir())
        };
        assert_eq!(chosen(&computer, &window), with_opengl("opengl gpu"));
    }

    #[test]
    fn every_computer_gets_a_window() {
        let radeon = || Some(PathBuf::from("/usr/lib/libvulkan_radeon.so"));
        let nvidia = || Some(PathBuf::from("libGLX_nvidia.so.0"));
        let no_card = Window::default;
        let without_vulkan = AdapterInfo {
            vendor: AMD,
            device: 0x6798,
            ..opengl_gpu()
        };
        for (computer, window, gets) in [
            (vec![renoir()], on(&renoir()), ("renoir", radeon())),
            (vec![gtx_1650()], on(&gtx_1650()), ("gtx 1650", nvidia())),
            (vec![lavapipe()], no_card(), ("lavapipe", None)),
            (vec![renoir(), lavapipe()], no_card(), ("renoir", None)),
            (vec![renoir(), gtx_1650()], no_card(), ("gtx 1650", None)),
            (vec![gtx_1650()], on(&without_vulkan), ("gtx 1650", None)),
            (
                vec![without_vulkan.clone()],
                on(&without_vulkan),
                ("opengl gpu", None),
            ),
        ] {
            let (name, driver) = gets;
            assert_eq!(alone(&computer, &window), Some((name.into(), driver)));
        }
    }

    #[test]
    fn a_choice_the_user_made_stays() {
        let computer = [renoir(), gtx_1650()];
        for name in &USER_CHOICES {
            let window = Window {
                set: std::slice::from_ref(name),
                ..on(&renoir())
            };
            assert_eq!(
                alone(&computer, &window),
                Some(("renoir".into(), None)),
                "{name}"
            );
        }
    }

    #[test]
    fn a_cards_usual_driver_is_first() {
        let installed = [
            "/usr/lib/amdvlk64.so",
            "libGLX_nvidia.so.0",
            "libvulkan_gfxstream.so",
            "libvulkan_intel.so",
            "libvulkan_intel_hasvk.so",
            "libvulkan_nouveau.so",
            "libvulkan_radeon.so",
        ];
        for (vendor, drivers) in [
            (AMD, vec!["libvulkan_radeon.so", "/usr/lib/amdvlk64.so"]),
            (
                INTEL,
                vec!["libvulkan_intel.so", "libvulkan_intel_hasvk.so"],
            ),
            (NVIDIA, vec!["libGLX_nvidia.so.0", "libvulkan_nouveau.so"]),
            (0x1af4, vec![]),
        ] {
            let card = vulkan("card", DeviceType::Other, vendor, 1);
            let drivers: Vec<_> = drivers.into_iter().map(PathBuf::from).collect();
            assert_eq!(drivers_for(&installed, &on(&card)), drivers);
        }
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
            set: &["ZED_DEVICE_ID"],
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
