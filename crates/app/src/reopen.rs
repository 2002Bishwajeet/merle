//! `--reopen <times>` closes the app's real window and opens it again that often, then quits (#737).
//! It prints how long each opening took until its first frame was handed to the display, what the list
//! then showed, and the memory held with the window closed: at first, halfway and at the end.
//! `scripts/ui-check.sh` checks them.
#![allow(clippy::print_stdout)] // guard: the numbers are the answer, on stdout

use std::time::{Duration, Instant};

use engine::MessageId;
use gpui_kit::{App, AsyncApp};

use crate::{MainWindow, memory};

const ARGUMENT: &str = "--reopen";
/// How long each window stays open, so that it holds what one in use does.
const IN_USE: Duration = Duration::from_secs(1);
const POLL: Duration = Duration::from_millis(1);
/// How long a window that doesn't come up is waited for.
const GIVE_UP: Duration = Duration::from_secs(10);

/// How often the command line asks for the window to be opened again.
pub fn times() -> Option<usize> {
    let mut arguments = std::env::args().skip_while(|argument| argument != ARGUMENT);
    arguments.nth(1)?.parse().ok()
}

/// Starts with the window that is opening.
pub fn start(times: usize, cx: &mut App) {
    cx.spawn(async move |cx| {
        if let Err(error) = run(times, cx).await {
            println!("{{\"error\":{error:?}}}");
        }
        cx.update(|cx| cx.quit());
    })
    .detach();
}

async fn run(times: usize, cx: &mut AsyncApp) -> Result<(), String> {
    for opening in 0..=times {
        let started = Instant::now();
        cx.update(|cx| crate::open_inbox(None, cx));
        first_frame(cx).await?;
        let ms = started.elapsed().as_millis();
        cx.background_executor().timer(IN_USE).await;
        let shown = cx.update(shown).ok_or("the window has no Inbox")?;
        println!(
            "{}",
            serde_json::json!({
                "opened": opening,
                "ms": u64::try_from(ms).unwrap_or(u64::MAX),
                "rows": shown.rows,
                "first": shown.first.map(|message| message.0),
                "selected": shown.selected,
                "scroll": shown.scroll,
            })
        );
        cx.update(|cx| {
            cx.windows()
                .into_iter()
                .try_for_each(|window| window.update(cx, |_, window, _| window.remove_window()))
        })
        .map_err(|error| error.to_string())?;
        if [0, times / 2, times].contains(&opening) {
            cx.background_executor()
                .timer(memory::QUIET + Duration::from_secs(1))
                .await;
            println!("{{\"closed\":{opening},{}}}", held()?);
        }
    }
    Ok(())
}

/// What the Inbox window's list shows.
#[derive(Debug, PartialEq)]
pub(crate) struct Shown {
    pub rows: usize,
    pub first: Option<MessageId>,
    pub selected: Option<usize>,
    pub scroll: f32,
}

pub(crate) fn shown(cx: &mut App) -> Option<Shown> {
    let Some(MainWindow::Open { inbox, .. }) = cx.try_global::<MainWindow>() else {
        return None;
    };
    inbox.upgrade()?.update(cx, |inbox, cx| {
        Some(Shown {
            rows: inbox.row_count(cx),
            first: inbox.message_at_row(0, cx),
            selected: inbox.selected_row(cx),
            scroll: f32::from(inbox.list_scroll_offset(cx)),
        })
    })
}

/// Waits until the window's first frame was handed to the display, or fails after [`GIVE_UP`].
async fn first_frame(cx: &mut AsyncApp) -> Result<(), String> {
    let give_up = cx.background_executor().now() + GIVE_UP;
    let window = until(give_up, "no window opened", cx, |cx| {
        cx.update(|cx| cx.windows().first().copied())
    })
    .await?;
    let (shown, on_screen) = async_channel::bounded(1);
    window
        .update(cx, |_, window, _| {
            // These run before the frame they are for is presented, so the second runs after the first
            // frame was.
            window.on_next_frame(move |window, _| {
                window.on_next_frame(move |_, _| {
                    let _ = shown.try_send(());
                });
            });
        })
        .map_err(|error| error.to_string())?;
    until(give_up, "the window drew nothing", cx, |_| {
        on_screen.try_recv().ok()
    })
    .await
}

/// Asks `ready` until it has an answer; fails with `failure` at `give_up`.
async fn until<T>(
    give_up: Instant,
    failure: &str,
    cx: &mut AsyncApp,
    mut ready: impl FnMut(&mut AsyncApp) -> Option<T>,
) -> Result<T, String> {
    loop {
        if let Some(answer) = ready(cx) {
            return Ok(answer);
        }
        if cx.background_executor().now() >= give_up {
            return Err(failure.into());
        }
        cx.background_executor().timer(POLL).await;
    }
}

/// This process's memory as JSON fields, in kB, and whether Vulkan is loaded. The loader goes with the
/// last instance. The driver can stay without one: glibc never unloads Ubuntu's lavapipe, because of its
/// unique symbols.
fn held() -> Result<String, String> {
    let read = |file: &str| std::fs::read_to_string(file).map_err(|error| error.to_string());
    let rollup = read("/proc/self/smaps_rollup")?;
    let kb = |name: &str| -> u64 {
        let fields = rollup.lines().filter_map(|line| line.strip_prefix(name));
        fields
            .filter_map(|value| value.trim().strip_suffix(" kB")?.parse::<u64>().ok())
            .sum()
    };
    let vulkan = read("/proc/self/maps")?.contains("/libvulkan.so");
    Ok(format!(
        "\"pss_kb\":{},\"private_kb\":{},\"private_dirty_kb\":{},\"swap_kb\":{},\"vulkan\":{vulkan}",
        kb("Pss:"),
        kb("Private_Clean:") + kb("Private_Dirty:"),
        kb("Private_Dirty:"),
        kb("SwapPss:"),
    ))
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;

    use super::*;

    #[gpui_kit::test]
    async fn a_window_that_never_opens_ends_the_wait(cx: &mut TestAppContext) {
        let wait = cx.spawn(async move |mut cx| first_frame(&mut cx).await);
        cx.executor().advance_clock(GIVE_UP / 2);
        assert!(!wait.is_ready());
        cx.executor().advance_clock(GIVE_UP);
        assert!(wait.is_ready());
        assert_eq!(wait.await, Err("no window opened".into()));
    }
}
