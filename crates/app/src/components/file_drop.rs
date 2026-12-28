//! Files dragged in from another app and dropped on an element.

use std::path::PathBuf;

use gpui_kit::{
    Bounds, Context, DragMoveEvent, ExternalPaths, InteractiveElement, MouseButton, MouseUpEvent, Pixels,
    Window,
};

/// The element's bounds and the files being dragged over it.
pub(crate) type DraggedIn = Option<(Bounds<Pixels>, Vec<PathBuf>)>;

/// A view that takes dropped files.
pub(crate) trait TakesFiles: Sized + 'static {
    fn dragged_in(&mut self) -> &mut DraggedIn;
    fn dropped(&mut self, paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>);
}

/// Gives `view` the files dropped on `element`.
pub(crate) fn on_files<E: InteractiveElement, V: TakesFiles>(element: E, cx: &Context<V>) -> E {
    element
        .on_drop(cx.listener(|view, paths: &ExternalPaths, window, cx| {
            *view.dragged_in() = None;
            view.dropped(paths.paths().to_vec(), window, cx);
        }))
        .on_drag_move(cx.listener(|view, event: &DragMoveEvent<ExternalPaths>, _, cx| {
            *view.dragged_in() = event
                .bounds
                .contains(&event.event.position)
                .then(|| (event.bounds, event.drag(cx).paths().to_vec()));
            cx.notify();
        }))
        // GPUI drops only on a hovered element, and nothing is hovered while the last input was
        // a key. Files dragged in from another app move no pointer here, so after typing their
        // drop arrives as a mouse up outside.
        .on_mouse_up_out(
            MouseButton::Left,
            cx.listener(|view, event: &MouseUpEvent, window, cx| {
                if let Some((bounds, paths)) = view.dragged_in().take()
                    && bounds.contains(&event.position)
                {
                    cx.stop_active_drag(window);
                    view.dropped(paths, window, cx);
                }
            }),
        )
}
