//! Opens links and files in the desktop's programs. On Linux Merle starts `xdg-open` itself, not
//! through GPUI, so that the program it starts gets huge pages back ([`crate::memory`]).

use std::path::Path;

use gpui_kit::App;

/// Opens `url` in the browser or the mail composer.
pub(crate) fn url(url: &str, cx: &App) {
    // No graphical session means no display to hand over, as in tests. Anything but a web or mail
    // address goes to GPUI, which refuses what isn't a URL; `xdg-open` would open it as a file.
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    if mail_render::opens_externally(url)
        && let Some(environment) = cx.graphical_environment()
    {
        let opened = xdg_open(url.as_ref(), &environment);
        let url = url.to_owned();
        cx.spawn(async move |cx| {
            // GPUI knows other launchers and the desktop portal.
            if !matches!(opened.recv().await, Ok(true)) {
                cx.update(|cx| cx.open_url(&url));
            }
        })
        .detach();
        return;
    }
    cx.open_url(url);
}

/// Opens the file at `path` in the program the system has for it.
pub(crate) fn file(path: &Path, cx: &App) {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    if let Some(environment) = cx.graphical_environment() {
        xdg_open(path.as_os_str(), &environment);
        return;
    }
    cx.open_with_system(path);
}

/// Starts `xdg-open` on `target`. The receiver gets whether it succeeded once it ends, which can be
/// as late as the program it started: a thread of its own waits.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn xdg_open(
    target: &std::ffi::OsStr,
    environment: &gpui_kit::GraphicalEnvironment,
) -> async_channel::Receiver<bool> {
    let mut command = std::process::Command::new("xdg-open");
    command.arg(target);
    environment.apply_to(&mut command);
    crate::memory::give_huge_pages_back(&mut command);
    let (done, opened) = async_channel::bounded(1);
    std::thread::spawn(move || {
        let succeeded = match command.status() {
            Ok(status) => status.success(),
            Err(error) => {
                log::error!("xdg-open didn't start: {error}");
                false
            }
        };
        // Nobody listens for how a file's program ended.
        let _ = done.send_blocking(succeeded);
    });
    opened
}

/// A link clicked in the simplified text, opened on the clicks GPUI Kit opens one on by itself.
pub(crate) fn link(url: &str, event: &gpui_kit::ClickEvent, cx: &App) {
    let opens = match event {
        gpui_kit::ClickEvent::Mouse(click) => matches!(
            click.up.button,
            gpui_kit::MouseButton::Left | gpui_kit::MouseButton::Middle
        ),
        gpui_kit::ClickEvent::Keyboard(_) => true,
        gpui_kit::ClickEvent::Touch(click) => !click.long_press,
    };
    if opens {
        self::url(url, cx);
    }
}
