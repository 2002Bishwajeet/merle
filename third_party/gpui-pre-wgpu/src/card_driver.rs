//! Starts one of the installed Vulkan drivers and none of the others.
//!
//! Merle's addition to gpui-pre-wgpu (see `third_party/README.md`). The Vulkan loader loads every
//! installed driver, already when it is asked for its extensions, and an instance keeps them all. It
//! leaves them alone when it is handed a driver with `VK_LUNARG_direct_driver_loading`, so nothing is
//! asked of it before that, and no environment variable is needed, which other programs would inherit.
//! Cargo also builds this file on its own as a test target, as it does `adapter_choice.rs`.

use anyhow::Context as _;
use ash::vk;
use std::{
    env,
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
};

/// The libraries of the installed Vulkan drivers.
pub(crate) fn installed() -> Vec<PathBuf> {
    libraries(&manifest_directories(|name| env::var_os(name)))
}

/// Where the Vulkan loader looks for the files that name the drivers.
fn manifest_directories(variable: impl Fn(&str) -> Option<OsString>) -> Vec<PathBuf> {
    let variable = |name| variable(name).filter(|value| !value.is_empty());
    let in_home = |name, default| {
        variable(name)
            .map(PathBuf::from)
            .or_else(|| Some(PathBuf::from(variable("HOME")?).join(default)))
    };
    let on_system = |name, default: &str| {
        let directories = variable(name).unwrap_or_else(|| default.into());
        env::split_paths(&directories).collect::<Vec<_>>()
    };
    in_home("XDG_CONFIG_HOME", ".config")
        .into_iter()
        .chain(on_system("XDG_CONFIG_DIRS", "/etc/xdg"))
        .chain([PathBuf::from("/etc")])
        .chain(in_home("XDG_DATA_HOME", ".local/share"))
        .chain(on_system("XDG_DATA_DIRS", "/usr/local/share:/usr/share"))
        .map(|directory| directory.join("vulkan/icd.d"))
        .collect()
}

fn libraries(directories: &[PathBuf]) -> Vec<PathBuf> {
    let mut libraries: Vec<_> = directories
        .iter()
        .filter_map(|directory| fs::read_dir(directory).ok())
        .flatten()
        .filter_map(|manifest| Some(manifest.ok()?.path()))
        .filter(|manifest| manifest.extension().is_some_and(|extension| extension == "json"))
        .filter_map(|manifest| library(&manifest))
        .collect();
    libraries.sort();
    libraries.dedup();
    libraries
}

/// The library a manifest names. A path is relative to the manifest, and a bare name is left for the
/// system to find.
fn library(manifest: &Path) -> Option<PathBuf> {
    let content: serde_json::Value = serde_json::from_slice(&fs::read(manifest).ok()?).ok()?;
    let library = Path::new(content["ICD"]["library_path"].as_str()?);
    Some(if library.components().count() > 1 {
        manifest.parent()?.join(library)
    } else {
        library.to_owned()
    })
}

/// Makes an instance that has only the driver in `library`.
pub(crate) fn start(library: &Path) -> anyhow::Result<wgpu::Instance> {
    // SAFETY: the library is an installed Vulkan driver, which the Vulkan loader would load too. The
    // symbol has this type in every driver, and `start_driver` keeps the library for as long as it is used.
    let (driver, library) = unsafe {
        let library = libloading::Library::new(library)?;
        let driver =
            *library.get::<vk::PFN_vkGetInstanceProcAddr>(b"vk_icdGetInstanceProcAddr\0")?;
        (driver, library)
    };
    // SAFETY: as above.
    unsafe { start_driver(driver, library) }
}

/// # Safety
///
/// `driver` must be the `vk_icdGetInstanceProcAddr` of a Vulkan driver, valid until `library` drops.
unsafe fn start_driver(
    driver: vk::PFN_vkGetInstanceProcAddr,
    library: impl Send + Sync + 'static,
) -> anyhow::Result<wgpu::Instance> {
    use wgpu::hal::{api, vulkan};

    let flags = wgpu::InstanceFlags::default();
    // SAFETY: `driver` answers for a Vulkan driver, and the loader is the system's.
    let (driver_alone, loader) = unsafe {
        let functions = ash::StaticFn {
            get_instance_proc_addr: driver,
        };
        (
            ash::Entry::from_static_fn(functions),
            ash::Entry::load().context("no Vulkan loader")?,
        )
    };
    // SAFETY: no more than a call into the loader, which looks at no driver for it.
    let version = unsafe { loader.try_enumerate_instance_version() }?
        .context("the Vulkan loader is too old to take a driver")?;
    let mut extensions = vulkan::Instance::desired_extensions(&driver_alone, version, flags)?;
    extensions.push(ash::lunarg::direct_driver_loading::NAME);

    let extension_names: Vec<_> = extensions.iter().map(|name| name.as_ptr()).collect();
    // The newest version wgpu-hal supports, which it asks for too.
    let application = vk::ApplicationInfo::default().api_version(vk::API_VERSION_1_3);
    let drivers =
        [vk::DirectDriverLoadingInfoLUNARG::default().pfn_get_instance_proc_addr(Some(driver))];
    let mut only_this_driver = vk::DirectDriverLoadingListLUNARG::default()
        .mode(vk::DirectDriverLoadingModeLUNARG::EXCLUSIVE)
        .drivers(&drivers);
    let info = vk::InstanceCreateInfo::default()
        .application_info(&application)
        .enabled_extension_names(&extension_names)
        .push_next(&mut only_this_driver);
    // SAFETY: everything `info` points to is alive, and its extensions are the driver's and the loader's.
    let instance = unsafe { loader.create_instance(&info, None) }?;

    let destroy = {
        let (instance, loader) = (instance.clone(), loader.clone());
        move || {
            // SAFETY: wgpu-hal calls this once, after the last use of the instance.
            unsafe { instance.destroy_instance(None) };
            drop((loader, library));
        }
    };
    // SAFETY: the instance was made from `loader` with this version and these extensions, and lives
    // until `destroy` is called.
    unsafe {
        let instance = vulkan::Instance::from_raw(
            loader,
            instance,
            version,
            0,
            None,
            extensions,
            flags,
            wgpu::MemoryBudgetThresholds::default(),
            false,
            Some(Box::new(destroy)),
        )?;
        Ok(wgpu::Instance::from_hal::<api::Vulkan>(instance))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        ffi::{CStr, c_char},
        process::Command,
        sync::Arc,
    };

    /// Answers the Vulkan loader as a driver without a GPU does.
    unsafe extern "system" fn driver(
        _: vk::Instance,
        name: *const c_char,
    ) -> vk::PFN_vkVoidFunction {
        unsafe extern "system" fn negotiate(version: *mut u32) -> vk::Result {
            // SAFETY: the loader passes a pointer to the newest version it knows.
            unsafe { *version = (*version).min(7) };
            vk::Result::SUCCESS
        }
        unsafe extern "system" fn create_instance(
            _: *const vk::InstanceCreateInfo<'_>,
            _: *const vk::AllocationCallbacks<'_>,
            instance: *mut vk::Instance,
        ) -> vk::Result {
            static HANDLE: usize = 0;
            // SAFETY: the loader passes a place for the handle. It never looks inside.
            unsafe { *instance = std::mem::transmute(&raw const HANDLE) };
            vk::Result::SUCCESS
        }
        unsafe extern "system" fn extensions(
            _: *const c_char,
            count: *mut u32,
            _: *mut vk::ExtensionProperties,
        ) -> vk::Result {
            // SAFETY: Vulkan passes a place for the count.
            unsafe { *count = 0 };
            vk::Result::SUCCESS
        }
        unsafe extern "system" fn gpus(
            _: vk::Instance,
            count: *mut u32,
            _: *mut vk::PhysicalDevice,
        ) -> vk::Result {
            // SAFETY: as above.
            unsafe { *count = 0 };
            vk::Result::SUCCESS
        }
        unsafe extern "system" fn anything_else() -> vk::Result {
            vk::Result::SUCCESS
        }

        // SAFETY: Vulkan passes a C string, and calls each function by the type its name has.
        unsafe {
            let function = match CStr::from_ptr(name).to_bytes() {
                b"vk_icdNegotiateLoaderICDInterfaceVersion" => negotiate as *const (),
                b"vkCreateInstance" => create_instance as *const (),
                b"vkEnumerateInstanceExtensionProperties" => extensions as *const (),
                b"vkEnumeratePhysicalDevices" => gpus as *const (),
                _ => anything_else as *const (),
            };
            std::mem::transmute(function)
        }
    }

    fn start_test_driver(library: impl Send + Sync + 'static) -> wgpu::Instance {
        // SAFETY: `driver` is part of this program.
        unsafe { start_driver(driver, library) }.unwrap()
    }

    fn manifest(directory: &Path, name: &str, library: &str) {
        fs::create_dir_all(directory).unwrap();
        let content = serde_json::json!({
            "file_format_version": "1.0.1",
            "ICD": { "library_path": library, "api_version": "1.4.363" },
        });
        fs::write(directory.join(name), content.to_string()).unwrap();
    }

    fn temporary(name: &str) -> PathBuf {
        env::temp_dir().join(format!("merle-{name}-{}", std::process::id()))
    }

    /// Runs itself again with a driver installed that the loader would find, and has the loader say what
    /// it does.
    #[test]
    fn no_other_installed_driver_is_loaded() {
        const AGAIN: &str = "MERLE_TEST_STARTS_DRIVERS";
        const EVERY_DRIVER: &str = "now every driver";
        if env::var_os(AGAIN).is_some() {
            drop(start_test_driver(()));
            eprintln!("{EVERY_DRIVER}");
            drop(wgpu::Instance::new(wgpu::InstanceDescriptor {
                backends: wgpu::Backends::VULKAN,
                ..wgpu::InstanceDescriptor::new_without_display_handle()
            }));
            return;
        }

        let data = temporary("other-driver");
        manifest(&data.join("vulkan/icd.d"), "other_icd.json", "libother.so");
        let output = Command::new(env::current_exe().unwrap())
            .args(["--exact", "tests::no_other_installed_driver_is_loaded"])
            .arg("--nocapture")
            .env(AGAIN, "1")
            .env("XDG_DATA_HOME", &data)
            .env("VK_LOADER_DEBUG", "all")
            .output()
            .unwrap();
        fs::remove_dir_all(&data).unwrap();

        let said = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{said}");
        let (alone, every) = said.split_once(EVERY_DRIVER).unwrap();
        assert!(!alone.contains("other_icd.json"), "{alone}");
        assert!(every.contains("other_icd.json"), "{every}");
    }

    /// The same with the drivers this computer has. CI's test job has none.
    #[test]
    fn an_installed_driver_brings_no_other() {
        let drivers = installed();
        let loaded = |driver: &Path| {
            // What a link points to has a longer version at its end, and `libvulkan_intel` is also the
            // start of `libvulkan_intel_hasvk`.
            let file = driver.file_name().unwrap().to_str().unwrap();
            let name = file.split(".so").next().unwrap();
            fs::read_to_string("/proc/self/maps")
                .unwrap()
                .contains(&format!("/{name}.so"))
        };
        for driver in &drivers {
            let before: Vec<_> = drivers.iter().map(|other| loaded(other)).collect();
            let Ok(instance) = start(driver) else {
                continue;
            };
            assert!(loaded(driver));
            for (other, was_loaded) in drivers.iter().zip(before) {
                assert!(
                    other == driver || loaded(other) == was_loaded,
                    "{driver:?} brought {other:?}"
                );
            }
            drop(instance);
        }
    }

    #[test]
    fn the_environment_stays_as_it_was() {
        let before: Vec<_> = env::vars_os().collect();
        let instance = start_test_driver(());
        assert_eq!(env::vars_os().collect::<Vec<_>>(), before);
        drop(instance);
        assert_eq!(env::vars_os().collect::<Vec<_>>(), before);
    }

    #[test]
    fn the_driver_goes_with_its_instance() {
        let library = Arc::new(());
        let instance = start_test_driver(Arc::clone(&library));
        assert_eq!(Arc::strong_count(&library), 2);
        drop(instance);
        assert_eq!(Arc::strong_count(&library), 1);
    }

    #[test]
    fn the_drivers_are_found_where_the_vulkan_loader_looks() {
        let directories = |set: &[(&str, &str)]| {
            let set: Vec<(String, OsString)> = set
                .iter()
                .map(|(name, value)| ((*name).into(), value.into()))
                .collect();
            manifest_directories(|name| Some(set.iter().find(|(set, _)| set == name)?.1.clone()))
        };
        let paths = |paths: &[&str]| paths.iter().map(PathBuf::from).collect::<Vec<_>>();
        assert_eq!(
            directories(&[("HOME", "/home/bob"), ("XDG_DATA_DIRS", "")]),
            paths(&[
                "/home/bob/.config/vulkan/icd.d",
                "/etc/xdg/vulkan/icd.d",
                "/etc/vulkan/icd.d",
                "/home/bob/.local/share/vulkan/icd.d",
                "/usr/local/share/vulkan/icd.d",
                "/usr/share/vulkan/icd.d",
            ])
        );
        assert_eq!(
            directories(&[
                ("XDG_CONFIG_HOME", "/config"),
                ("XDG_CONFIG_DIRS", "/nix/xdg"),
                ("XDG_DATA_HOME", "/data"),
                ("XDG_DATA_DIRS", "/run/opengl-driver/share:/app/share"),
            ]),
            paths(&[
                "/config/vulkan/icd.d",
                "/nix/xdg/vulkan/icd.d",
                "/etc/vulkan/icd.d",
                "/data/vulkan/icd.d",
                "/run/opengl-driver/share/vulkan/icd.d",
                "/app/share/vulkan/icd.d",
            ])
        );
    }

    #[test]
    fn a_manifest_names_its_library_as_the_loader_reads_it() {
        let directory = temporary("manifests");
        manifest(&directory, "nvidia_icd.json", "libGLX_nvidia.so.0");
        manifest(
            &directory,
            "radeon_icd.x86_64.json",
            "/usr/lib64/libvulkan_radeon.so",
        );
        manifest(
            &directory,
            "radeon_icd.i686.json",
            "/usr/lib64/libvulkan_radeon.so",
        );
        manifest(&directory, "intel_icd.json", "../lib/libvulkan_intel.so");
        manifest(&directory, "radeon_icd.json.disabled", "libdisabled.so");
        fs::write(directory.join("broken_icd.json"), "{").unwrap();

        let found = libraries(&[directory.join("missing"), directory.clone()]);
        fs::remove_dir_all(&directory).unwrap();

        let mut expected = [
            directory.join("../lib/libvulkan_intel.so"),
            "/usr/lib64/libvulkan_radeon.so".into(),
            "libGLX_nvidia.so.0".into(),
        ];
        expected.sort();
        assert_eq!(found, expected);
    }
}
