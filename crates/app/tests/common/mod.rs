use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, TestAppContext, Window};

/// Draws frames until one leaves every element as the frame before drew it.
pub fn settle(cx: &mut TestAppContext, window: AnyWindowHandle) {
    for _ in 0..4 {
        cx.run_until_parked();
        let still = cx
            .update_window(window, |_, window, cx| {
                let before = drawn(window);
                window.render_frame(cx);
                before == drawn(window)
            })
            .unwrap();
        if still {
            break;
        }
    }
}

/// Every element of the last frame, with its place and its state.
fn drawn(window: &Window) -> Vec<String> {
    let elements = gpui_kit::base::test_support::snapshots(window);
    let mut drawn: Vec<String> = elements.iter().map(|element| format!("{element:?}")).collect();
    drawn.sort_unstable();
    drawn
}
