//! The menu bar, which GPUI shows on macOS only: the app menu with About, Check for
//! Updates, Settings, Hide and Quit.

use gpui_kit::{App, KeyBinding, Menu, MenuItem, actions};

use crate::inbox::OpenSettings;
use crate::keys;

actions!(
    merle,
    [
        /// Shows the system's About panel over whatever is open.
        About,
        /// Checks for updates and says what it found, also before an account is added.
        CheckForUpdates,
        Hide,
        Quit
    ]
);

/// Handles the app menu's actions and sets the menu bar; binds Cmd-H and Cmd-Q on macOS.
pub(crate) fn init(cx: &mut App) {
    // From a task of its own: AppKit tells GPUI's window at once that it is no longer the key window.
    #[cfg(target_os = "macos")]
    cx.on_action(|_: &About, cx| {
        cx.spawn(async |_| crate::desktop::show_about_panel()).detach();
    });
    // Deferred: GPUI runs this inside an update of the active window, which can't be updated again
    // until that ends.
    cx.on_action(|_: &CheckForUpdates, cx| cx.defer(crate::check_for_updates));
    cx.on_action(|_: &Hide, cx| cx.hide());
    cx.on_action(|_: &Quit, cx| cx.quit());
    if cfg!(target_os = "macos") {
        cx.bind_keys([
            KeyBinding::new(keys::HIDE, Hide, None),
            KeyBinding::new(keys::QUIT, Quit, None),
        ]);
    }
    cx.set_menus([app_menu()]);
}

/// macOS names the first menu after the app, whatever its name here.
fn app_menu() -> Menu {
    Menu::new("Merle").items([
        MenuItem::action("About Merle", About),
        MenuItem::action("Check for Updates…", CheckForUpdates),
        MenuItem::separator(),
        MenuItem::action("Settings…", OpenSettings),
        MenuItem::separator(),
        MenuItem::action("Hide Merle", Hide),
        MenuItem::action("Quit Merle", Quit),
    ])
}

#[cfg(test)]
mod tests {
    use gpui_kit::{Keystroke, TestAppContext};

    use super::*;
    use crate::settings::Area;
    use crate::{Mail, MainWindow, Profile};

    /// Starts the app on a new profile, with the Inbox window open when `open` says so.
    fn start(cx: &mut TestAppContext, open: bool) -> tempfile::TempDir {
        let directory = tempfile::tempdir().unwrap();
        let profile = Profile::scratch(directory.path());
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::init(cx);
            crate::keep_mail(Mail::open(profile, cx).unwrap(), cx);
            if open {
                crate::open_inbox(None, cx);
            }
        });
        cx.run_until_parked();
        directory
    }

    /// The windows, and the area Settings shows in the Inbox window, if they are open.
    fn shown(cx: &mut TestAppContext) -> (usize, Option<Area>) {
        let area = cx.update(|cx| match cx.try_global::<MainWindow>() {
            Some(MainWindow::Open { inbox, .. }) => inbox
                .upgrade()
                .and_then(|inbox| inbox.read(cx).settings().map(|settings| settings.read(cx).area())),
            _ => None,
        });
        (cx.windows().len(), area)
    }

    #[gpui_kit::test]
    fn about_leaves_the_first_launch_on_screen(cx: &mut TestAppContext) {
        let _directory = start(cx, true);
        cx.update(|cx| cx.dispatch_action(&About));
        cx.run_until_parked();
        assert_eq!((shown(cx), first_launch(cx)), ((1, None), true));
    }

    #[gpui_kit::test]
    fn check_for_updates_answers_over_the_first_launch(cx: &mut TestAppContext) {
        let _directory = start(cx, true);
        cx.update(|cx| crate::open_inbox(None, cx));
        cx.run_until_parked();
        assert!(cx.update(|cx| cx.active_window()).is_some());
        cx.update(|cx| cx.dispatch_action(&CheckForUpdates));
        cx.run_until_parked();
        assert_eq!((shown(cx), first_launch(cx)), ((1, None), true));
        assert_eq!(
            cx.pending_prompt().map(|(message, _)| message).as_deref(),
            Some("This build doesn't update itself")
        );
    }

    #[gpui_kit::test]
    fn check_for_updates_opens_a_closed_window_to_answer(cx: &mut TestAppContext) {
        let _directory = start(cx, false);
        cx.update(|cx| cx.dispatch_action(&CheckForUpdates));
        cx.run_until_parked();
        assert_eq!((shown(cx), cx.has_pending_prompt()), ((1, None), true));
    }

    /// Whether the Inbox window shows the first launch.
    fn first_launch(cx: &mut TestAppContext) -> bool {
        cx.update(|cx| match cx.try_global::<MainWindow>() {
            Some(MainWindow::Open { inbox, .. }) => inbox
                .upgrade()
                .is_some_and(|inbox| inbox.read(cx).onboarding().is_some()),
            _ => false,
        })
    }

    fn names(menu: &Menu) -> Vec<String> {
        menu.items
            .iter()
            .filter_map(|item| match item {
                MenuItem::Action { name, .. } => Some(name.to_string()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_app_menu_has_about_updates_settings_hide_and_quit() {
        assert_eq!(
            names(&app_menu()),
            [
                "About Merle",
                "Check for Updates…",
                "Settings…",
                "Hide Merle",
                "Quit Merle"
            ]
        );
    }

    #[gpui_kit::test]
    fn the_app_menu_shows_keys_for_settings_hide_and_quit_only(cx: &mut TestAppContext) {
        let shown = cx.update(|cx| {
            gpui_kit::init(cx);
            crate::init(cx);
            let keymap = cx.key_bindings();
            let keymap = keymap.borrow();
            app_menu()
                .items
                .iter()
                .filter_map(|item| match item {
                    MenuItem::Action { action, .. } => Some(
                        keymap
                            .bindings_for_action(action.as_ref())
                            .next()
                            .map(|binding| binding.keystrokes()[0].inner().clone()),
                    ),
                    _ => None,
                })
                .collect::<Vec<_>>()
        });
        let key = |chord| Some(Keystroke::parse(chord).unwrap());
        let macos = |chord| {
            if cfg!(target_os = "macos") {
                key(chord)
            } else {
                None
            }
        };
        assert_eq!(
            shown,
            [
                None,
                None,
                key(keys::SETTINGS),
                macos(keys::HIDE),
                macos(keys::QUIT)
            ]
        );
    }
}
