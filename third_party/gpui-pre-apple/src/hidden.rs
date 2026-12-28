// Modified by Merle: a new file, which lets go of what minimised windows draw with (third_party/README.md, #843).

use std::cell::RefCell;

use objc2::{msg_send, rc::Retained, runtime::NSObject};
use objc2_quartz_core::CAMetalLayer;

/// Releases a window's graphics if it is minimised, and says whether the window still exists.
type Release = Box<dyn Fn() -> bool>;

thread_local! {
    static WINDOWS: RefCell<Vec<Release>> = const { RefCell::new(Vec::new()) };
}

pub(crate) fn track(release: impl Fn() -> bool + 'static) {
    WINDOWS.with_borrow_mut(|windows| windows.push(Box::new(release)));
}

/// Gives back the buffers and the atlas of every minimised window. A window makes them again for the
/// first frame it draws once it is back; until then the layer shows its last one. Call it on the main
/// thread.
pub fn release_hidden_graphics() {
    WINDOWS.with_borrow_mut(|windows| windows.retain(|release| release()));
}

/// Whether the window that `layer` draws is in the Dock. One that is only covered, or on another
/// Space, can still show, as in Mission Control.
pub(crate) fn is_miniaturized(layer: &CAMetalLayer) -> bool {
    // SAFETY: The delegate of a view's backing layer is the view, whose window is an NSWindow or nil.
    unsafe {
        let view: Option<Retained<NSObject>> = msg_send![layer, delegate];
        let window: Option<Retained<NSObject>> = view.and_then(|view| msg_send![&*view, window]);
        window.is_some_and(|window| msg_send![&*window, isMiniaturized])
    }
}
