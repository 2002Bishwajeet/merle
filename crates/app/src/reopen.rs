//! `--reopen <times>` closes the app's real window and opens it again that often, then quits (#737).
//! It prints how long each opening took until its first frame was handed to the display, and the
//! memory held with the window closed, the first time and the last. `scripts/ui-check.sh` checks both.
#![allow(clippy::print_stdout)] // guard: the numbers are the answer, on stdout

use std::time::{Duration, Instant};

use gpui_kit::{App, AsyncApp};

use crate::memory;

const ARGUMENT: &str = "--reopen";
/// How long each window stays open, so that it holds what one in use does.
const IN_USE: Duration = Duration::from_secs(1);
const POLL: Duration = Duration::from_millis(1);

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
        if opening > 0 {
            let ms = started.elapsed().as_millis();
            println!("{{\"reopened\":{opening},\"ms\":{ms}}}");
        }
        cx.background_executor().timer(IN_USE).await;
        cx.update(|cx| {
            cx.windows()
                .into_iter()
                .try_for_each(|window| window.update(cx, |_, window, _| window.remove_window()))
        })
        .map_err(|error| error.to_string())?;
        if opening == 0 || opening == times {
            cx.background_executor()
                .timer(memory::QUIET + Duration::from_secs(1))
                .await;
            println!("{{\"closed\":{opening},{}}}", held()?);
        }
    }
    Ok(())
}

/// Waits until the window's first frame was handed to the display.
async fn first_frame(cx: &mut AsyncApp) -> Result<(), String> {
    let window = loop {
        match cx.update(|cx| cx.windows().first().copied()) {
            Some(window) => break window,
            None => cx.background_executor().timer(POLL).await,
        }
    };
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
    on_screen.recv().await.map_err(|error| error.to_string())
}

/// This process's memory as JSON fields, in kB, and whether a Vulkan driver is loaded.
fn held() -> Result<String, String> {
    let read = |file: &str| std::fs::read_to_string(file).map_err(|error| error.to_string());
    let rollup = read("/proc/self/smaps_rollup")?;
    let kb = |name: &str| -> u64 {
        let fields = rollup.lines().filter_map(|line| line.strip_prefix(name));
        fields
            .filter_map(|value| value.trim().strip_suffix(" kB")?.parse::<u64>().ok())
            .sum()
    };
    let driver = read("/proc/self/maps")?.contains("/libvulkan_");
    Ok(format!(
        "\"pss_kb\":{},\"private_kb\":{},\"private_dirty_kb\":{},\"swap_kb\":{},\"driver\":{driver}",
        kb("Pss:"),
        kb("Private_Clean:") + kb("Private_Dirty:"),
        kb("Private_Dirty:"),
        kb("SwapPss:"),
    ))
}
