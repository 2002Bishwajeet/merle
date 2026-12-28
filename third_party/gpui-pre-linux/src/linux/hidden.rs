// Modified by Merle: a new file, which lets go of what hidden windows draw with (third_party/README.md, #843).

use std::cell::RefCell;

/// Releases a window's graphics if it is hidden, and says whether the window still exists.
type Release = Box<dyn Fn() -> bool>;

thread_local! {
    static WINDOWS: RefCell<Vec<Release>> = const { RefCell::new(Vec::new()) };
}

pub(crate) fn track(release: impl Fn() -> bool + 'static) {
    WINDOWS.with_borrow_mut(|windows| windows.push(Box::new(release)));
}

/// Gives back the buffers and the atlas of every window the display server isn't showing. A window
/// makes them again for the first frame it draws once it is shown. Call it on the main thread.
pub fn release_hidden_graphics() {
    WINDOWS.with_borrow_mut(|windows| windows.retain(|release| release()));
}
