// Modified by Merle: a new file, which lets go of what minimised windows draw with (third_party/README.md, #843).

use std::{
    cell::RefCell,
    rc::{Rc, Weak},
    sync::Arc,
};

use anyhow::Result;
use gpui::{DevicePixels, GpuSpecs, PlatformAtlas, Scene, Size, WindowBackgroundAppearance};
use gpui_util::ResultExt;

use crate::{directx_devices::DirectXDevices, directx_renderer};

thread_local! {
    static WINDOWS: RefCell<Vec<Weak<RefCell<directx_renderer::D3D11Renderer>>>> =
        const { RefCell::new(Vec::new()) };
}

/// Gives back the buffers and the atlas of every minimised window. A window makes them again for the
/// first frame it draws once it is back. Call it on the thread of the windows.
pub fn release_hidden_graphics() {
    WINDOWS.with_borrow_mut(|windows| {
        windows.retain(|window| {
            let Some(renderer) = window.upgrade() else {
                return false;
            };
            renderer.borrow_mut().release_if_minimised().log_err();
            true
        });
    });
}

/// A window's renderer, which [`release_hidden_graphics`] can reach too.
pub struct D3D11Renderer(Rc<RefCell<directx_renderer::D3D11Renderer>>);

impl D3D11Renderer {
    pub(crate) fn new(renderer: directx_renderer::D3D11Renderer) -> Self {
        let renderer = Rc::new(RefCell::new(renderer));
        WINDOWS.with_borrow_mut(|windows| windows.push(Rc::downgrade(&renderer)));
        Self(renderer)
    }

    pub fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas> {
        self.0.borrow().sprite_atlas()
    }

    pub(crate) fn handle_device_lost(&mut self, directx_devices: &DirectXDevices) -> Result<()> {
        self.0.borrow_mut().handle_device_lost(directx_devices)
    }

    pub fn draw(
        &mut self,
        scene: &Scene,
        background_appearance: WindowBackgroundAppearance,
    ) -> Result<()> {
        self.0.borrow_mut().draw(scene, background_appearance)
    }

    #[cfg(feature = "test-support")]
    pub fn render_to_image(
        &mut self,
        scene: &Scene,
        background_appearance: WindowBackgroundAppearance,
    ) -> Result<image::RgbaImage> {
        self.0
            .borrow_mut()
            .render_to_image(scene, background_appearance)
    }

    pub fn resize(&mut self, new_size: Size<DevicePixels>) {
        self.0.borrow_mut().resize(new_size);
    }

    pub fn gpu_specs(&self) -> Result<GpuSpecs> {
        self.0.borrow().gpu_specs()
    }

    pub fn mark_drawable(&mut self) {
        self.0.borrow_mut().mark_drawable();
    }
}
