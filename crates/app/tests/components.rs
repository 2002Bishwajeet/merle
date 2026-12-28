use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use app::components::{
    EmptyState, ReaderHeader, ToolbarButton, Trust, dismiss_undo_toast, status_toast, undo_toast,
};
use app::gallery::Gallery;
use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, WindowExt as _, v_flex};
use gpui_kit::test::{ElementSnapshot, TestWindowExt as _};
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Background, Bounds, Context, FocusHandle, InteractiveElement as _,
    IntoElement, KeyBinding, ParentElement as _, Pixels, Render, ScaledPixels, Styled as _, TestAppContext,
    Window, WindowBounds, WindowOptions, actions, px,
};

actions!(bench, [Archive, Delete]);

const KEY_CONTEXT: &str = "Bench";

#[derive(Default, Clone)]
struct Counts {
    archived: Rc<Cell<usize>>,
    deleted: Rc<Cell<usize>>,
    checked: Rc<Cell<usize>>,
    unsubscribed: Rc<Cell<usize>>,
    retried: Rc<Cell<usize>>,
}

struct Bench {
    counts: Counts,
    focus_handle: FocusHandle,
}

impl Render for Bench {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let (archived, deleted) = (self.counts.archived.clone(), self.counts.deleted.clone());
        let (checked, unsubscribed) = (self.counts.checked.clone(), self.counts.unsubscribed.clone());
        let retried = self.counts.retried.clone();
        v_flex()
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(move |_: &Archive, _, _| archived.set(archived.get() + 1))
            .on_action(move |_: &Delete, _, _| deleted.set(deleted.get() + 1))
            .child(ToolbarButton::new(
                "archive",
                IconName::Archive,
                "Archive",
                &Archive,
                KEY_CONTEXT,
            ))
            .child(
                ToolbarButton::new("delete", IconName::Trash, "Delete", &Delete, KEY_CONTEXT)
                    .disabled_because(Some("Select a message first")),
            )
            .child(
                ReaderHeader::new("Report", "Alice", "18:00")
                    .address("alice@example.org")
                    .trust(Trust::default())
                    .on_unsubscribe(move |_, _, _| unsubscribed.set(unsubscribed.get() + 1)),
            )
            .child(EmptyState::empty("No messages in Inbox.").action(
                "check-mail",
                "Check for mail",
                move |_, _, _| checked.set(checked.get() + 1),
            ))
            .child(v_flex().id("failed").child(EmptyState::error(
                "Inbox didn't sync.",
                "retry",
                move |_, _, _| retried.set(retried.get() + 1),
            )))
            .into_any_element()
    }
}

fn options() -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            Default::default(),
            app::theme::window_size(),
        ))),
        ..Default::default()
    }
}

fn init(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        app::init(cx);
    });
}

async fn open_bench(cx: &mut TestAppContext) -> (AnyWindowHandle, Counts) {
    init(cx);
    cx.update(|cx| cx.bind_keys([KeyBinding::new("e", Archive, Some(KEY_CONTEXT))]));
    let counts = Counts::default();
    let bench_counts = counts.clone();
    let opening = cx.update(|cx| {
        gpui_kit::open_window(options(), cx, move |window, cx| {
            cx.new(|cx| {
                let focus_handle = cx.focus_handle();
                focus_handle.focus(window, cx);
                Bench {
                    counts: bench_counts,
                    focus_handle,
                }
            })
        })
    });
    let (window, _) = opening.await.expect("open the bench window");
    render(cx, window);
    (window, counts)
}

fn render(cx: &mut TestAppContext, window: AnyWindowHandle) {
    cx.update_window(window, |_, window, cx| window.render_frame(cx))
        .unwrap();
}

fn click(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) {
    cx.update_window(window, |_, window, cx| window.click(id, cx))
        .unwrap();
    cx.run_until_parked();
}

fn notification_count(cx: &mut TestAppContext, window: AnyWindowHandle) -> usize {
    cx.update_window(window, |_, window, cx| window.notifications(cx).len())
        .unwrap()
}

#[gpui_kit::test]
async fn each_button_runs_its_action_unless_disabled(cx: &mut TestAppContext) {
    let (window, counts) = open_bench(cx).await;
    for (id, count, runs) in [
        ("archive", &counts.archived, 1),
        ("delete", &counts.deleted, 0),
        ("check-mail", &counts.checked, 1),
        ("retry", &counts.retried, 1),
        ("unsubscribe", &counts.unsubscribed, 1),
    ] {
        click(cx, window, id);
        assert_eq!(count.get(), runs, "{id}");
    }
}

#[gpui_kit::test]
async fn a_disabled_toolbar_button_says_why_in_its_tooltip(cx: &mut TestAppContext) {
    let (window, _) = open_bench(cx).await;
    let (enabled, disabled) = cx
        .update_window(window, |_, window, _| {
            let description = |id| window.find(id).description().map(str::to_owned);
            (description("archive"), description("delete"))
        })
        .unwrap();
    assert_eq!(
        (enabled.as_deref(), disabled.as_deref()),
        (None, Some("Delete · Select a message first"))
    );
    assert!(shows_tooltip(cx, window, "delete"));
}

#[gpui_kit::test]
async fn undo_runs_the_handler_which_may_close_the_toast_itself(cx: &mut TestAppContext) {
    let (window, _) = open_bench(cx).await;
    let undone = Rc::new(Cell::new(0));
    let on_undo = undone.clone();
    cx.update_window(window, |_, window, cx| {
        let on_undo = move |window: &mut Window, cx: &mut App| {
            on_undo.set(on_undo.get() + 1);
            dismiss_undo_toast(window, cx);
        };
        let toast = undo_toast(window, "Message archived.", on_undo, cx);
        window.push_notification(toast, cx);
    })
    .unwrap();
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    render(cx, window);
    click(cx, window, "undo");
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    assert_eq!((undone.get(), notification_count(cx, window)), (1, 0));
}

#[gpui_kit::test]
async fn the_undo_toast_leaves_after_five_seconds(cx: &mut TestAppContext) {
    let (window, _) = open_bench(cx).await;
    cx.update_window(window, |_, window, cx| {
        let toast = undo_toast(window, "Message archived.", |_, _| {}, cx);
        window.push_notification(toast, cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_millis(4500));
    cx.run_until_parked();
    assert_eq!(notification_count(cx, window), 1);
    cx.executor().advance_clock(Duration::from_millis(1500));
    cx.run_until_parked();
    assert_eq!(notification_count(cx, window), 0);
}

#[gpui_kit::test]
async fn a_new_toast_replaces_the_undo_toast(cx: &mut TestAppContext) {
    let (window, _) = open_bench(cx).await;
    let push = |cx: &mut TestAppContext, undo: bool| {
        cx.update_window(window, |_, window, cx| {
            let toast = match undo {
                true => undo_toast(window, "Sending in 1 s", |_, _| {}, cx),
                false => status_toast(window, "Sent", cx),
            };
            window.push_notification(toast, cx);
        })
        .unwrap();
    };
    for (undo, offered) in [(true, true), (false, false)] {
        push(cx, true);
        push(cx, undo);
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        render(cx, window);
        let shown = cx
            .update_window(window, |_, window, _| window.try_find("undo").is_some())
            .unwrap();
        assert_eq!((notification_count(cx, window), shown), (1, offered));
    }
}

struct ErrorPane(Pixels, &'static str);

impl Render for ErrorPane {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .w(self.0)
            .h_full()
            .child(EmptyState::error(self.1, "retry", |_, _, _| {}))
    }
}

#[gpui_kit::test]
async fn a_long_sentence_wraps_inside_a_narrow_pane(cx: &mut TestAppContext) {
    init(cx);
    let width = px(400.);
    let opening = cx.update(|cx| {
        gpui_kit::open_window(options(), cx, move |_, cx| {
            cx.new(|_| ErrorPane(width, "Not here."))
        })
    });
    let (window, pane) = opening.await.expect("open the pane");
    let block = |cx: &mut TestAppContext| {
        render(cx, window);
        part(cx, window, "empty-state").bounds()
    };
    let short = block(cx);
    pane.update(cx, |pane, cx| {
        pane.1 =
            "The message didn't download: network error: connection reset (mail last synced Today, 14:02)";
        cx.notify();
    });
    let long = block(cx);
    assert!(long.left() >= px(0.) && long.right() <= width, "{long:?}");
    assert!(long.size.height > short.size.height, "{long:?} over {short:?}");
}

async fn open_gallery(cx: &mut TestAppContext) -> AnyWindowHandle {
    init(cx);
    let opening = cx.update(|cx| {
        gpui_kit::open_window(options(), cx, |window, cx| cx.new(|cx| Gallery::new(window, cx)))
    });
    let (window, _) = opening.await.expect("open the gallery window");
    render(cx, window);
    window
}

fn popover_quads(cx: &mut TestAppContext, window: AnyWindowHandle) -> Vec<Bounds<ScaledPixels>> {
    cx.update_window(window, |_, window, cx| {
        let popover = Background::from(cx.theme().popover);
        window
            .painted_quads()
            .into_iter()
            .filter(|quad| quad.background == popover)
            .map(|quad| quad.bounds)
            .collect()
    })
    .unwrap()
}

/// Whether resting the pointer on the element `id` paints a tooltip, a popover-coloured box.
fn shows_tooltip(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) -> bool {
    render(cx, window);
    let before = popover_quads(cx, window);
    cx.update_window(window, |_, window, cx| window.hover(id, cx))
        .unwrap();
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    render(cx, window);
    popover_quads(cx, window)
        .iter()
        .any(|bounds| !before.contains(bounds))
}

/// The gallery in a window tall enough for the settings parts at its end.
async fn open_whole_gallery(cx: &mut TestAppContext) -> AnyWindowHandle {
    let window = open_gallery(cx).await;
    let mut whole = app::theme::window_size();
    whole.height *= 4.;
    cx.simulate_window_resize(window, whole);
    render(cx, window);
    window
}

fn press(cx: &mut TestAppContext, window: AnyWindowHandle, key: &str) {
    cx.update_window(window, |_, window, cx| window.press(key, cx))
        .unwrap();
    cx.run_until_parked();
    render(cx, window);
}

fn part(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) -> ElementSnapshot {
    cx.update_window(window, |_, window, _| window.find(id)).unwrap()
}

/// Presses Tab until the settings part `id` in the gallery has the focus.
fn tab_to(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) {
    for _ in 0..80 {
        if part(cx, window, id).focused() == Some(true) {
            return;
        }
        press(cx, window, "tab");
    }
    panic!("Tab never reached {id}");
}

/// The boxes of the focus rings painted.
fn focus_rings(cx: &mut TestAppContext, window: AnyWindowHandle) -> Vec<Bounds<ScaledPixels>> {
    cx.update_window(window, |_, window, cx| {
        let ring = cx.theme().ring.alpha(0.5);
        window
            .painted_quads()
            .into_iter()
            .filter(|quad| {
                let bordered = quad.border_color == ring && quad.border_widths.left.as_f32() > 0.;
                bordered || quad.background == Background::from(ring)
            })
            .map(|quad| quad.bounds)
            .collect()
    })
    .unwrap()
}

#[gpui_kit::test]
async fn the_arrows_move_through_radios_and_tiles_and_tab_leaves_them(cx: &mut TestAppContext) {
    let window = open_whole_gallery(cx).await;
    for group in [
        ["part-radio-0", "part-radio-1", "part-radio-disabled"],
        ["part-tile-0", "part-tile-1", "part-tile-disabled"],
    ] {
        let states = |cx: &mut TestAppContext| {
            group.map(|id| {
                let part = part(cx, window, id);
                (part.checked() == Some(true), part.focused() == Some(true))
            })
        };
        let (off, on) = ((false, false), (true, true));
        tab_to(cx, window, group[0]);
        let mut seen = vec![states(cx)];
        for key in ["down", "down", "up", "up"] {
            press(cx, window, key);
            seen.push(states(cx));
        }
        let (first, second) = ([on, off, off], [off, on, off]);
        assert_eq!(seen, [first, second, first, second, first], "{group:?}");
        press(cx, window, "tab");
        assert_eq!(states(cx), [(true, false), off, off], "{group:?}");
    }
}

#[gpui_kit::test]
async fn each_settings_part_shows_a_focus_ring_to_the_keyboard(cx: &mut TestAppContext) {
    let window = open_whole_gallery(cx).await;
    assert_eq!(focus_rings(cx, window), []);
    for id in [
        "part-switch",
        "part-menu",
        "part-row-0",
        "part-radio-0",
        "part-tile-0",
    ] {
        tab_to(cx, window, id);
        let scale = cx
            .update_window(window, |_, window, _| window.scale_factor())
            .unwrap();
        let bounds = part(cx, window, id).bounds().scale(scale);
        let rings = focus_rings(cx, window);
        assert!(
            rings.iter().any(|ring| ring.intersects(&bounds)),
            "{id} at {bounds:?}: {rings:?}"
        );
    }
}

#[gpui_kit::test]
async fn the_gallery_shows_each_settings_part_in_each_state(cx: &mut TestAppContext) {
    let window = open_whole_gallery(cx).await;
    let state = |cx: &mut TestAppContext, id| {
        let part = part(cx, window, id);
        (part.checked().or(part.expanded()), part.disabled() == Some(true))
    };
    let shown = [
        "part-switch",
        "part-switch-on",
        "part-switch-disabled",
        "part-row-1",
        "part-row-0",
        "part-row-disabled",
        "part-radio-1",
        "part-radio-0",
        "part-radio-disabled",
        "part-tile-1",
        "part-tile-0",
        "part-tile-disabled",
    ]
    .map(|id| state(cx, id));
    let (default, chosen, disabled) = ((Some(false), false), (Some(true), false), (Some(false), true));
    assert_eq!(
        shown,
        [
            default, chosen, disabled, default, chosen, disabled, default, chosen, disabled, default, chosen,
            disabled
        ]
    );
    assert_eq!(
        ["part-menu", "part-menu-disabled"].map(|id| state(cx, id).1),
        [false, true]
    );
    cx.update_window(window, |_, window, cx| {
        window.hover("part-row-1", cx);
        window.render_frame(cx);
        let hovered = Background::from(cx.theme().accent);
        assert!(
            window
                .painted_quads()
                .iter()
                .any(|quad| quad.background == hovered)
        );
    })
    .unwrap();
}
