//! What a frame of the message list costs the UI thread while 10,000 messages scroll by. The window is
//! GPUI's test window: rows are read from the store, built, laid out and painted into a scene, but text
//! is measured with stand-in glyphs and no GPU draws.

use app::{Inbox, Mail, Profile};
use criterion::{Criterion, criterion_group, criterion_main};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AppContext as _, InputEvent as _, ScrollDelta, ScrollEvent, TestAppContext, point, px};
use mail_store::Store;

const MESSAGES: usize = 10_000;
/// A fast flick: about two rows a frame.
const STEP: f32 = 120.;
/// How many frames the list goes one way before it turns round, all within the messages.
const SWEEP: u32 = 4000;

fn scrolling(c: &mut Criterion) {
    c.benchmark_group("scroll").bench_function("10000_messages", |b| {
        let mut cx = TestAppContext::single();
        let directory = tempfile::tempdir().unwrap();
        let profile = Profile::scratch(directory.path());
        let mut store = Store::open(&profile.database, &profile.key).unwrap();
        app::demo::seed(&mut store, MESSAGES).unwrap();
        drop(store);
        let opening = cx.update(|cx| {
            gpui_kit::init(cx);
            app::init(cx);
            let mail = Mail::open(profile, cx).unwrap();
            gpui_kit::open_window(app::window_options(cx), cx, |window, cx| {
                cx.new(|cx| Inbox::new(mail, window, cx))
            })
        });
        let (window, inbox) = cx.foreground_executor().block_test(opening).unwrap();
        cx.run_until_parked();
        let position = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                window.find("list-column").bounds().center()
            })
            .unwrap();
        let mut frames = 0_u32;
        let mut frame = |cx: &mut TestAppContext| {
            let down = (frames / SWEEP).is_multiple_of(2);
            frames += 1;
            let event = ScrollEvent {
                position,
                delta: ScrollDelta::Pixels(point(px(0.), px(if down { -STEP } else { STEP }))),
                ..ScrollEvent::default()
            };
            // The window is drawn once at the end of the update, as the event left it dirty.
            cx.update_window(window, |_, window, cx| {
                window.dispatch_event(event.to_platform_input(), cx);
            })
            .unwrap();
        };
        frame(&mut cx);
        frame(&mut cx);
        let scrolled = cx.update(|cx| inbox.read(cx).list_scroll_offset(cx));
        assert_eq!(scrolled, px(-2. * STEP));
        b.iter(|| frame(&mut cx));
        cx.quit();
        drop(inbox);
    });
}

criterion_group!(benches, scrolling);
criterion_main!(benches);
