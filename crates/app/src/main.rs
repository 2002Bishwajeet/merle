// A release build on Windows opens no console window beside the app's own.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use app::Mail;
use app::components::EmptyState;
use gpui_kit::component::Theme;
use gpui_kit::{AppContext as _, Context, IntoElement, QuitMode, Render, SharedString, TaskExt as _, Window};

struct StartupError(SharedString);

impl Render for StartupError {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        EmptyState::empty(self.0.clone())
    }
}

fn main() {
    #[allow(unsafe_code)]
    // SAFETY: the first thing `main` does, before anything starts a thread.
    unsafe {
        app::update::set_certificate_paths();
    }
    app::memory::limit_kept_memory();
    let huge_pages = app::memory::turn_off_huge_pages();
    #[allow(clippy::print_stdout)] // guard: `--version` answers on stdout
    if std::env::args_os().skip(1).eq(["--version"]) {
        println!("merle {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    #[cfg(debug_assertions)]
    if std::env::args_os().skip(1).eq(["--check-spelling"]) {
        app::check_system_spelling();
        return;
    }
    app::diagnostics::start();
    if let Err(error) = huge_pages {
        log::debug!("transparent huge pages stay as the system has them: {error}");
    }
    #[cfg(feature = "driver")]
    if app::driver::is_headless() {
        std::process::exit(app::driver::run());
    }
    #[cfg(any(debug_assertions, feature = "driver"))]
    let gallery = std::env::args().any(|argument| argument == "--gallery");
    #[cfg(feature = "driver")]
    let (profile, _scratch) = match app::driver::profile() {
        Ok((profile, scratch)) => (Ok(profile), scratch),
        Err(error) => (Err(error), None),
    };
    #[cfg(not(feature = "driver"))]
    let profile = app::Profile::user();

    #[cfg(not(feature = "driver"))]
    #[allow(clippy::print_stderr)] // guard: a second launch tells its terminal why it exits
    let _instance = match app::desktop::claim_instance() {
        Ok(instance) => instance,
        Err(app::desktop::AlreadyRunning) => {
            if !app::desktop::wake_running() {
                eprintln!("Merle is already running");
            }
            return;
        }
    };

    // `on_window_closed` below decides whether closing the window quits; GPUI's default quits outside
    // macOS even with the tray icon up.
    let application = gpui_kit::application()
        .with_assets(app::AppAssets)
        .with_quit_mode(QuitMode::Explicit);
    // macOS reopens the running app, not a second one, when it is launched again.
    application.on_reopen(|cx| app::open_inbox(None, cx));
    application.run(move |cx| {
        gpui_kit::init(cx);
        app::init(cx);
        #[cfg(not(feature = "driver"))]
        app::follow_system_clock(cx);
        cx.on_window_closed(|cx, _| {
            if app::desktop::keeps_running(cx) {
                app::memory::give_back_soon(cx);
            } else {
                cx.quit();
            }
        })
        .detach();
        #[cfg(any(debug_assertions, feature = "driver"))]
        if gallery {
            gpui_kit::open_window(app::window_options(cx), cx, |window, cx| {
                Theme::sync_system_appearance(Some(window), cx);
                cx.new(|cx| app::gallery::Gallery::new(window, cx))
            })
            .detach_and_log_err(cx);
            return;
        }
        #[cfg(feature = "driver")]
        app::driver::listen(cx);
        match profile.and_then(|profile| Mail::open(profile, cx)) {
            Ok(mail) => {
                app::desktop::start(cx);
                app::update::start(&mail, cx);
                app::keep_mail(mail, cx);
                app::open_inbox(None, cx);
                #[cfg(feature = "driver")]
                if let Some(times) = app::reopen::times() {
                    app::reopen::start(times, cx);
                }
            }
            Err(error) => {
                gpui_kit::open_window(app::window_options(cx), cx, move |window, cx| {
                    Theme::sync_system_appearance(Some(window), cx);
                    cx.new(|_| StartupError(format!("Merle can't open its mail: {error}").into()))
                })
                .detach_and_log_err(cx);
            }
        }
    });
}
