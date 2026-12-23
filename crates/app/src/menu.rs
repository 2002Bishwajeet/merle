//! The menu bar, which GPUI shows on macOS only: the app menu with About, Settings, Hide and Quit.

use gpui_kit::{App, KeyBinding, Menu, MenuItem, actions};

use crate::inbox::OpenSettings;
use crate::keys;
use crate::settings::Area;

actions!(
    merle,
    [
        /// Opens Settings at About: Merle's version, licence and updates.
        About,
        Hide,
        Quit
    ]
);

/// Handles the app menu's actions and sets the menu bar; binds Cmd-H and Cmd-Q on macOS.
pub(crate) fn init(cx: &mut App) {
    cx.on_action(|_: &About, cx| crate::open_settings(Area::About, cx));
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
    fn about_opens_the_inbox_window_at_settings_about(cx: &mut TestAppContext) {
        let _directory = start(cx, false);
        cx.update(|cx| cx.dispatch_action(&About));
        cx.run_until_parked();
        assert_eq!(shown(cx), (1, Some(Area::About)));
    }

    #[gpui_kit::test]
    fn about_shows_settings_about_in_the_open_inbox_window(cx: &mut TestAppContext) {
        let _directory = start(cx, true);
        let before = shown(cx);
        cx.update(|cx| cx.dispatch_action(&About));
        cx.run_until_parked();
        assert_eq!((before, shown(cx)), ((1, None), (1, Some(Area::About))));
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
    fn the_app_menu_has_about_settings_hide_and_quit() {
        assert_eq!(
            names(&app_menu()),
            ["About Merle", "Settings…", "Hide Merle", "Quit Merle"]
        );
    }

    #[gpui_kit::test]
    fn the_app_menu_shows_the_settings_quit_and_hide_keys(cx: &mut TestAppContext) {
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
            [None, key(keys::SETTINGS), macos(keys::HIDE), macos(keys::QUIT)]
        );
    }
}
