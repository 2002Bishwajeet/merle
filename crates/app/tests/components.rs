use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use app::components::{
    Density, EmptyState, MessageRow, ReaderHeader, ToolbarButton, Trust, dismiss_undo_toast, status_toast,
    undo_toast,
};
use app::gallery::Gallery;
use app::theme::TextRole;
use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Theme, ThemeMode, WindowExt as _, h_flex, v_flex};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AnyWindowHandle, AppContext as _, Background, Bounds, Context, FocusHandle, FontWeight,
    InteractiveElement as _, IntoElement, KeyBinding, ParentElement as _, Pixels, Render, ScaledPixels,
    SharedString, Styled as _, TestAppContext, TestSupportExt as _, Window, WindowBounds, WindowOptions,
    actions,
};

actions!(bench, [Archive, Delete, Unbound]);

const KEY_CONTEXT: &str = "Bench";

#[derive(Default, Clone)]
struct Counts {
    archived: Rc<Cell<usize>>,
    deleted: Rc<Cell<usize>>,
    checked: Rc<Cell<usize>>,
    unsubscribed: Rc<Cell<usize>>,
}

struct Bench {
    counts: Counts,
    focus_handle: FocusHandle,
}

impl Render for Bench {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let (archived, deleted) = (self.counts.archived.clone(), self.counts.deleted.clone());
        let (checked, unsubscribed) = (self.counts.checked.clone(), self.counts.unsubscribed.clone());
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
            .child(ToolbarButton::new(
                "archive-unbound",
                IconName::Archive,
                "Archive",
                &Unbound,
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
fn the_product_theme_replaces_the_kit_default(cx: &mut TestAppContext) {
    init(cx);
    assert_eq!(cx.update(|cx| cx.theme().theme_name().clone()), "rust-mail Light");
}

#[gpui_kit::test]
fn dark_mode_uses_the_product_dark_theme(cx: &mut TestAppContext) {
    init(cx);
    cx.update(|cx| Theme::change(ThemeMode::Dark, None, cx));
    assert_eq!(cx.update(|cx| cx.theme().theme_name().clone()), "rust-mail Dark");
}

#[gpui_kit::test]
fn read_rows_are_mute_at_400_and_unread_rows_ink_at_600(cx: &mut TestAppContext) {
    init(cx);
    for mode in [ThemeMode::Light, ThemeMode::Dark] {
        cx.update(|cx| {
            Theme::change(mode, None, cx);
            let theme = cx.theme();
            let row = |unread| MessageRow::new("Ada Lovelace", "Invoice 7", "18:00").unread(unread);
            assert_eq!(
                row(false).emphasis(theme),
                (theme.muted_foreground, FontWeight::NORMAL)
            );
            assert_eq!(
                row(true).emphasis(theme),
                (theme.foreground, FontWeight::SEMIBOLD)
            );
            assert_ne!(theme.foreground, theme.muted_foreground, "{mode:?}");
        });
    }
}

#[gpui_kit::test]
async fn a_toolbar_button_dispatches_its_action(cx: &mut TestAppContext) {
    let (window, counts) = open_bench(cx).await;
    click(cx, window, "archive");
    assert_eq!(counts.archived.get(), 1);
}

#[gpui_kit::test]
async fn a_disabled_toolbar_button_does_nothing(cx: &mut TestAppContext) {
    let (window, counts) = open_bench(cx).await;
    click(cx, window, "delete");
    assert_eq!(counts.deleted.get(), 0);
}

#[gpui_kit::test]
async fn the_empty_state_runs_its_action(cx: &mut TestAppContext) {
    let (window, counts) = open_bench(cx).await;
    click(cx, window, "check-mail");
    assert_eq!(counts.checked.get(), 1);
}

const NOT_SYNCED: &str = "Inbox didn't sync. Last synced at 09:41.";

/// Each empty state variant in a quarter of the window, the element `("pane", index)`.
struct Panes {
    retried: Rc<Cell<usize>>,
}

impl Render for Panes {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let retried = self.retried.clone();
        let states = [
            EmptyState::quiet(app::KEY_HINT),
            EmptyState::empty("No drafts"),
            EmptyState::zero("Archived mail is in Archive"),
            EmptyState::error(NOT_SYNCED, "retry", move |_, _, _| retried.set(retried.get() + 1)),
        ];
        h_flex()
            .size_full()
            .children(states.into_iter().enumerate().map(|(index, state)| {
                v_flex()
                    .id(("pane", index))
                    .test_support()
                    .flex_1()
                    .h_full()
                    .child(state)
            }))
    }
}

async fn open_panes(cx: &mut TestAppContext) -> (AnyWindowHandle, Rc<Cell<usize>>) {
    init(cx);
    let retried = Rc::new(Cell::new(0));
    let shared = retried.clone();
    let opening = cx.update(|cx| {
        gpui_kit::open_window(options(), cx, move |_, cx| cx.new(|_| Panes { retried: shared }))
    });
    let (window, _) = opening.await.expect("open the panes window");
    render(cx, window);
    (window, retried)
}

#[gpui_kit::test]
async fn each_empty_state_variant_is_centred_on_its_pane(cx: &mut TestAppContext) {
    let (window, _) = open_panes(cx).await;
    let labels = [app::KEY_HINT, "No drafts", "You're all caught up", NOT_SYNCED];
    let off_centre: Vec<(f32, f32)> = cx
        .update_window(window, |_, window, _| {
            labels
                .iter()
                .enumerate()
                .map(|(index, label)| {
                    let pane = window.find(("pane", index)).bounds().center();
                    let state = window
                        .within(("pane", index))
                        .find_by_label(label)
                        .bounds()
                        .center();
                    (
                        f32::from(state.x - pane.x).abs().round(),
                        f32::from(state.y - pane.y).abs().round(),
                    )
                })
                .collect()
        })
        .unwrap();
    assert_eq!(off_centre, vec![(0., 0.); 4]);
}

#[gpui_kit::test]
async fn inbox_zero_says_you_are_all_caught_up_at_16_500_over_one_mute_line(cx: &mut TestAppContext) {
    let (window, _) = open_panes(cx).await;
    let (height, expected) = cx
        .update_window(window, |_, window, cx| {
            let block = window
                .within(("pane", 2usize))
                .find_by_label("You're all caught up");
            let rem = window.rem_size();
            let expected = TextRole::PaneTitle.line_height().to_pixels(rem)
                + cx.theme().spacing_tokens().xs
                + TextRole::Chrome.line_height().to_pixels(rem);
            (block.bounds().size.height, expected)
        })
        .unwrap();
    assert_eq!(height, expected);
}

#[gpui_kit::test]
async fn the_error_state_retries(cx: &mut TestAppContext) {
    let (window, retried) = open_panes(cx).await;
    click(cx, window, "retry");
    assert_eq!(retried.get(), 1);
}

#[gpui_kit::test]
async fn unsubscribe_is_a_text_button_beside_the_sender(cx: &mut TestAppContext) {
    let (window, counts) = open_bench(cx).await;
    let [sender, address, unsubscribe] = cx
        .update_window(window, |_, window, _| {
            ["reader-sender", "reader-address", "unsubscribe"].map(|id| window.find(id).bounds())
        })
        .unwrap();
    click(cx, window, "unsubscribe");
    assert!(
        sender.right() <= address.left()
            && address.right() <= unsubscribe.left()
            && (unsubscribe.center().y - sender.center().y).abs() < gpui_kit::px(2.),
        "sender {sender:?}, address {address:?}, unsubscribe {unsubscribe:?}"
    );
    assert_eq!(counts.unsubscribed.get(), 1);
}

#[gpui_kit::test]
async fn plain_mail_draws_no_trust_line(cx: &mut TestAppContext) {
    let (window, _) = open_bench(cx).await;
    let found = cx
        .update_window(window, |_, window, _| window.try_find("trust-line").is_some())
        .unwrap();
    assert!(!found);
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
        (Some("Archive"), Some("Delete · Select a message first"))
    );
    tooltip_width(cx, window, "delete");
}

#[gpui_kit::test]
async fn undo_runs_the_handler_which_may_close_the_toast_itself(cx: &mut TestAppContext) {
    let (window, _) = open_bench(cx).await;
    let undone = Rc::new(Cell::new(0));
    let on_undo = undone.clone();
    cx.update_window(window, |_, window, cx| {
        let toast = undo_toast(window, "Message archived.", move |window, cx| {
            on_undo.set(on_undo.get() + 1);
            dismiss_undo_toast(window, cx);
        });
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
        let toast = undo_toast(window, "Message archived.", |_, _| {});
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
async fn a_new_undo_toast_replaces_the_old_one(cx: &mut TestAppContext) {
    let (window, _) = open_bench(cx).await;
    cx.update_window(window, |_, window, cx| {
        let toast = undo_toast(window, "Archived", |_, _| {});
        window.push_notification(toast, cx);
        let toast = undo_toast(window, "Moved to Trash", |_, _| {});
        window.push_notification(toast, cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(notification_count(cx, window), 1);
}

#[gpui_kit::test]
async fn the_undo_toast_sits_at_the_bottom_of_the_content_area_not_over_the_sidebar(cx: &mut TestAppContext) {
    let (window, _) = open_bench(cx).await;
    cx.update_window(window, |_, window, cx| {
        let toast = undo_toast(window, "Archived", |_, _| {});
        window.push_notification(toast, cx);
    })
    .unwrap();
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    render(cx, window);
    let (button, viewport) = cx
        .update_window(window, |_, window, _| {
            (window.find("undo").bounds(), window.viewport_size())
        })
        .unwrap();
    assert!(
        button.origin.x >= app::theme::sidebar_width(),
        "clear of the sidebar: {button:?}"
    );
    assert!(
        button.bottom() > viewport.height * 0.75,
        "near the bottom: {button:?}"
    );
    assert!(
        button.origin.x < viewport.width * 0.75,
        "not at the right: {button:?}"
    );
}

#[gpui_kit::test]
async fn a_status_toast_replaces_the_undo_toast(cx: &mut TestAppContext) {
    let (window, _) = open_bench(cx).await;
    cx.update_window(window, |_, window, cx| {
        let toast = undo_toast(window, "Sending in 1 s", |_, _| {});
        window.push_notification(toast, cx);
        let toast = status_toast(window, "Sent");
        window.push_notification(toast, cx);
    })
    .unwrap();
    cx.run_until_parked();
    render(cx, window);
    let undo_left = cx
        .update_window(window, |_, window, _| window.try_find("undo").is_some())
        .unwrap();
    assert_eq!((notification_count(cx, window), undo_left), (1, false));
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

#[gpui_kit::test]
async fn the_gallery_shows_the_toolbar_buttons(cx: &mut TestAppContext) {
    let window = open_gallery(cx).await;
    let found = cx
        .update_window(window, |_, window, _| window.try_find("archive").is_some())
        .unwrap();
    assert!(found);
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

/// The width of the tooltip painted while the pointer rests on the element `id`: the one
/// popover-coloured box that hovering adds, which GPUI Kit paints in several layered quads.
fn tooltip_width(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) -> ScaledPixels {
    render(cx, window);
    let before = popover_quads(cx, window);
    cx.update_window(window, |_, window, cx| window.hover(id, cx))
        .unwrap();
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    render(cx, window);
    let mut added: Vec<_> = popover_quads(cx, window)
        .into_iter()
        .filter(|bounds| !before.contains(bounds))
        .collect();
    added.dedup();
    assert_eq!(added.len(), 1, "one tooltip while hovering {id}");
    added[0].size.width
}

#[gpui_kit::test]
async fn a_toolbar_tooltip_shows_the_key_bound_in_its_context(cx: &mut TestAppContext) {
    let (window, _) = open_bench(cx).await;
    let unbound = tooltip_width(cx, window, "archive-unbound");
    let bound = tooltip_width(cx, window, "archive");
    assert!(
        bound > unbound,
        "a tooltip with a key ({bound:?}) is wider than one without ({unbound:?})"
    );
}

/// Message rows listed one under another as wide as the message list, the first `row-0`.
struct Rows(Vec<MessageRow>);

impl Render for Rows {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .w(app::theme::message_list_width(engine::DEFAULT_LIST_WIDTH))
            .children(
                self.0
                    .iter()
                    .enumerate()
                    .map(|(index, row)| row.clone().list_item(SharedString::from(format!("row-{index}")))),
            )
    }
}

async fn open_rows(cx: &mut TestAppContext, rows: Vec<MessageRow>) -> AnyWindowHandle {
    init(cx);
    let opening = cx.update(|cx| gpui_kit::open_window(options(), cx, move |_, cx| cx.new(|_| Rows(rows))));
    let (window, _) = opening.await.expect("open the rows window");
    render(cx, window);
    window
}

/// Where the element `id` of the row at `index` is drawn.
fn bounds_in_row(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    index: usize,
    id: &'static str,
) -> Bounds<Pixels> {
    cx.update_window(window, |_, window, _| {
        let row = SharedString::from(format!("row-{index}"));
        window.within(row).find(id).bounds()
    })
    .unwrap()
}

fn row_bounds(cx: &mut TestAppContext, window: AnyWindowHandle, index: usize) -> Bounds<Pixels> {
    cx.update_window(window, |_, window, _| {
        window.find(SharedString::from(format!("row-{index}"))).bounds()
    })
    .unwrap()
}

fn row(density: Density) -> MessageRow {
    MessageRow::new("Ada Lovelace", "Invoice 7", "18:00")
        .address("ada@example.org")
        .snippet("Your invoice is ready")
        .density(density)
}

#[gpui_kit::test]
async fn rows_are_as_tall_as_their_density(cx: &mut TestAppContext) {
    let window = open_rows(cx, vec![row(Density::Comfortable), row(Density::Compact)]).await;
    let heights = [0, 1].map(|index| f32::from(row_bounds(cx, window, index).size.height).round());
    assert_eq!(heights, [84., 36.]);
}

#[gpui_kit::test]
async fn rows_keep_12_px_padding_inside_their_edges(cx: &mut TestAppContext) {
    let window = open_rows(cx, vec![row(Density::Comfortable), row(Density::Compact)]).await;
    for index in [0, 1] {
        let row = row_bounds(cx, window, index);
        let time = bounds_in_row(cx, window, index, "message-time");
        assert_eq!(f32::from(row.right() - time.right()).round(), 12., "row {index}");
    }
    let row = row_bounds(cx, window, 0);
    let text = bounds_in_row(cx, window, 0, "message-text");
    assert_eq!(
        f32::from(text.origin.x - row.origin.x).round(),
        12. + 32. + 12.,
        "padding, avatar and gap"
    );
}

#[gpui_kit::test]
async fn checked_rows_keep_the_text_where_it_was(cx: &mut TestAppContext) {
    let densities = [Density::Comfortable, Density::Compact];
    let rows = densities
        .into_iter()
        .flat_map(|density| {
            [
                row(density),
                row(density).checked(true),
                row(density).unread(true).checked(true),
                row(density).cursor(true).focused(true),
            ]
        })
        .collect();
    let window = open_rows(cx, rows).await;
    for (at, density) in densities.into_iter().enumerate() {
        let first = at * 4;
        let unchecked = bounds_in_row(cx, window, first, "message-text").origin.x;
        for index in first + 1..first + 4 {
            let x = bounds_in_row(cx, window, index, "message-text").origin.x;
            assert_eq!(x, unchecked, "{density:?} row {index}");
        }
    }
}

#[gpui_kit::test]
async fn the_flag_never_moves_the_time(cx: &mut TestAppContext) {
    let densities = [Density::Comfortable, Density::Compact];
    let rows = densities
        .into_iter()
        .flat_map(|density| [row(density), row(density).flagged(true), row(density).count(12)])
        .collect();
    let window = open_rows(cx, rows).await;
    let slot = |cx: &mut TestAppContext, index| {
        let time = bounds_in_row(cx, window, index, "message-time");
        (time.origin.x, time.size.width)
    };
    for (at, density) in densities.into_iter().enumerate() {
        let first = at * 3;
        let plain = slot(cx, first);
        for index in first + 1..first + 3 {
            assert_eq!(slot(cx, index), plain, "{density:?} row {index}");
        }
    }
}

#[gpui_kit::test]
async fn a_label_chip_sits_at_the_end_of_the_second_line(cx: &mut TestAppContext) {
    let window = open_rows(cx, vec![row(Density::Comfortable).label("Work")]).await;
    let chip = bounds_in_row(cx, window, 0, "label-chip");
    let time = bounds_in_row(cx, window, 0, "message-time");
    assert_eq!(f32::from(chip.size.height).round(), 20.);
    assert!(chip.top() >= time.bottom(), "{chip:?} under {time:?}");
    assert_eq!(chip.right(), time.right());
}

#[gpui_kit::test]
async fn the_gallery_shows_every_row_state(cx: &mut TestAppContext) {
    let window = open_gallery(cx).await;
    cx.update_window(window, |_, window, cx| {
        for density in ["comfortable", "compact"] {
            for index in 0..5 {
                let id = SharedString::from(format!("{density}-row-{index}"));
                assert!(window.try_find(id.clone()).is_some(), "{id}");
            }
        }
        let theme = cx.theme();
        let quads = window.painted_quads();
        let filled = |colour| {
            quads
                .iter()
                .filter(|quad| quad.background == Background::from(colour))
                .count()
        };
        assert!(
            filled(app::theme::selected_fill(theme)) >= 2,
            "the cursor in each density"
        );
        assert!(filled(theme.list_hover) >= 2, "a checked row in each density");
        assert!(
            filled(theme.chart_1) + filled(theme.chart_2) + filled(theme.chart_3) + filled(theme.chart_4)
                >= 4,
            "avatars"
        );
        // GPUI paints a plain border as its quad filled with the border colour and masked to each
        // edge in turn, so a ring shows as a bordered quad or as long thin masks in `ring`.
        let ringed = quads
            .iter()
            .filter(|quad| {
                let bordered = quad.border_color == theme.ring && quad.border_widths.left.as_f32() > 0.;
                let edge = quad.content_mask.bounds.size;
                let strip = quad.background == Background::from(theme.ring)
                    && edge.width.as_f32() > edge.height.as_f32() * 20.;
                bordered || strip
            })
            .count();
        assert!(ringed >= 2, "keyboard focus in each density");
    })
    .unwrap();
}

#[gpui_kit::test]
async fn a_long_subject_leaves_room_in_the_list(cx: &mut TestAppContext) {
    let long = |density| {
        MessageRow::new(
            "Margaret Hamilton",
            "Notes from the planning call about the next release (9998)",
            "18:00",
        )
        .address("margaret@example.org")
        .snippet("Thanks, the second option reads better to me.")
        .density(density)
    };
    let window = open_rows(cx, vec![long(Density::Comfortable), long(Density::Compact)]).await;
    let subject = bounds_in_row(cx, window, 0, "message-subject");
    let snippet = bounds_in_row(cx, window, 0, "message-snippet");
    assert!(snippet.top() < subject.bottom(), "{snippet:?} beside {subject:?}");
    assert!(f32::from(snippet.size.width) >= 56., "{snippet:?}");
    let subject = bounds_in_row(cx, window, 1, "message-subject");
    assert!(f32::from(subject.size.width) >= 56., "compact {subject:?}");
}
