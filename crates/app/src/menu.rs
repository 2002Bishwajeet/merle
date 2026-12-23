//! The menu bar, which GPUI shows on macOS only: the app menu with About, Settings, Hide and Quit.

use gpui_kit::{App, KeyBinding, Menu, MenuItem, PromptLevel, actions};

use crate::inbox::OpenSettings;
use crate::keys;

actions!(
    merle,
    [
        /// Shows Merle's version and licence.
        About,
        Hide,
        Quit
    ]
);

/// Handles the app menu's actions and sets the menu bar; binds Cmd-H and Cmd-Q on macOS.
pub(crate) fn init(cx: &mut App) {
    cx.on_action(|_: &About, cx| about(cx));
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

/// Asks over the Inbox window, opening it first when no window is up.
fn about(cx: &mut App) {
    let Some(window) = cx.active_window() else {
        return crate::open_inbox(None, cx);
    };
    let detail = format!("Version {}\nAGPL-3.0-or-later", env!("CARGO_PKG_VERSION"));
    let _ = window.update(cx, |_, window, cx| {
        drop(window.prompt(PromptLevel::Info, "Merle", Some(&detail), &["OK"], cx));
    });
}

#[cfg(test)]
mod tests {
    use gpui_kit::{Keystroke, TestAppContext};

    use super::*;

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
