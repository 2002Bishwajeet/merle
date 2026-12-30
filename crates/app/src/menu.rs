//! The menu bar, which GPUI shows on macOS only: the app menu with About, Check for
//! Updates, Settings, Hide and Quit, then File, Window and Help.

use gpui_kit::{App, KeyBinding, Menu, MenuItem, actions};

use crate::inbox::{CheckForMail, NewMessage, OpenSettings, PrintMessage, SavePdf};
use crate::keys;

actions!(
    merle,
    [
        /// Shows the system's About panel over whatever is open.
        About,
        /// Checks for updates and says what it found, also before an account is added.
        CheckForUpdates,
        Hide,
        /// Help > Keyboard. Not `ShowKeyboard`: AppKit would give the item its `?`, and with no
        /// modifier the menu takes it from a text field.
        KeyboardHelp,
        Quit,
        CloseWindow,
        Minimize,
        Zoom
    ]
);

/// Handles the menu bar's actions and sets it; binds its keys on macOS.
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
    // The Inbox window takes this first, unless it is closed or shows Settings or a dialog.
    cx.on_action(|_: &NewMessage, cx| cx.defer(crate::compose_message));
    // As above, but for a closed window: sync goes on without one.
    cx.on_action(|_: &CheckForMail, cx| crate::check_for_mail(cx));
    cx.on_action(|_: &KeyboardHelp, cx| cx.defer(crate::show_keyboard));
    cx.on_action(|_: &CloseWindow, cx| on_key_window(WindowCommand::Close, cx));
    cx.on_action(|_: &Minimize, cx| on_key_window(WindowCommand::Minimize, cx));
    cx.on_action(|_: &Zoom, cx| on_key_window(WindowCommand::Zoom, cx));
    if crate::MACOS {
        cx.bind_keys(bindings());
    }
    show(cx);
}

/// Sets the menu bar, in the language in use.
pub(crate) fn show(cx: &App) {
    cx.set_menus(menus());
}

#[derive(Clone, Copy)]
pub(crate) enum WindowCommand {
    Close,
    Minimize,
    Zoom,
}

/// Runs `command` on the window with the keys. That can be a panel of AppKit's own, such as About,
/// while GPUI's active window is still the one behind it. From a task of its own, as [`About`] is.
fn on_key_window(command: WindowCommand, cx: &mut App) {
    cx.spawn(async move |cx| {
        #[cfg(target_os = "macos")]
        if crate::desktop::panel_takes(command) {
            return;
        }
        cx.update(|cx| {
            if let Some(window) = cx.active_window()
                && let Err(error) = window.update(cx, |_, window, _| match command {
                    WindowCommand::Close => window.remove_window(),
                    WindowCommand::Minimize => window.minimize_window(),
                    WindowCommand::Zoom => window.zoom_window(),
                })
            {
                log::warn!("the window closed before its menu command ran: {error:#}");
            }
        });
    })
    .detach();
}

/// In no key context, so they also work while typing.
fn bindings() -> [KeyBinding; 5] {
    [
        KeyBinding::new(keys::NEW_MESSAGE, NewMessage, None),
        KeyBinding::new(keys::CLOSE_WINDOW, CloseWindow, None),
        KeyBinding::new(keys::MINIMIZE, Minimize, None),
        KeyBinding::new(keys::HIDE, Hide, None),
        KeyBinding::new(keys::QUIT, Quit, None),
    ]
}

fn menus() -> [Menu; 4] {
    [app_menu(), file_menu(), window_menu(), help_menu()]
}

/// macOS names the first menu after the app, whatever its name here.
fn app_menu() -> Menu {
    Menu::new("Merle").items([
        MenuItem::action(text!("menu.about"), About),
        MenuItem::action(text!("menu.updates"), CheckForUpdates),
        MenuItem::separator(),
        MenuItem::action(text!("menu.settings"), OpenSettings),
        MenuItem::separator(),
        MenuItem::action(text!("menu.hide"), Hide),
        MenuItem::action(text!("menu.quit"), Quit),
    ])
}

fn file_menu() -> Menu {
    Menu::new(text!("menu.file")).items([
        MenuItem::action(text!("menu.new_message"), NewMessage),
        MenuItem::action(text!("menu.check_mail"), CheckForMail),
        MenuItem::action(text!("menu.save_pdf"), SavePdf),
        MenuItem::action(text!("menu.print"), PrintMessage),
        MenuItem::action(text!("menu.close"), CloseWindow),
    ])
}

/// macOS adds its own window commands and the open windows to this menu, which GPUI knows by its English name:
/// in another language it has only ours.
fn window_menu() -> Menu {
    Menu::new(text!("menu.window")).items([
        MenuItem::action(text!("menu.minimize"), Minimize),
        MenuItem::action(text!("menu.zoom"), Zoom),
    ])
}

fn help_menu() -> Menu {
    Menu::new(text!("menu.help")).items([MenuItem::action(text!("keyboard.title"), KeyboardHelp)])
}

#[cfg(test)]
mod tests {
    use gpui_kit::component::WindowExt as _;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AppContext as _, Entity, Keystroke, TestAppContext};

    use super::*;
    use crate::settings::Area;
    use crate::{Inbox, Mail, MainWindow, Profile};

    /// Starts the app on a new profile, with the Inbox window open when `open` says so.
    fn start(cx: &mut TestAppContext, open: bool) -> tempfile::TempDir {
        let directory = tempfile::tempdir().unwrap();
        start_in(&directory, cx, open);
        directory
    }

    /// Starts the app as [`start`] does, on a profile with the demo account.
    fn start_with_account(cx: &mut TestAppContext, open: bool) -> tempfile::TempDir {
        let directory = tempfile::tempdir().unwrap();
        let profile = Profile::scratch(directory.path());
        let mut store = mail_store::Store::open(&profile.database, &profile.key).unwrap();
        crate::demo::seed(&mut store, 0).unwrap();
        drop(store);
        start_in(&directory, cx, open);
        directory
    }

    fn start_in(directory: &tempfile::TempDir, cx: &mut TestAppContext, open: bool) {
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
    }

    fn inbox(cx: &App) -> Option<Entity<Inbox>> {
        match cx.try_global::<MainWindow>() {
            Some(MainWindow::Open { inbox, .. }) => inbox.upgrade(),
            _ => None,
        }
    }

    /// Picks `action` in the menu bar while the Inbox window, if open, is the active one.
    fn pick(action: &dyn gpui_kit::Action, cx: &mut TestAppContext) {
        if let Some(window) = cx.windows().first().copied() {
            cx.update_window(window, |_, window, cx| {
                window.activate_window();
                window.render_frame(cx);
            })
            .unwrap();
            cx.run_until_parked();
        }
        cx.update(|cx| cx.dispatch_action(action));
        cx.run_until_parked();
    }

    /// The windows, and whether the Inbox window shows a message to write with nothing over it.
    fn composing(cx: &mut TestAppContext) -> (usize, bool) {
        let composing = cx.update(|cx| {
            inbox(cx).is_some_and(|inbox| {
                let inbox = inbox.read(cx);
                inbox.compose().is_some() && inbox.settings().is_none() && inbox.onboarding().is_none()
            })
        });
        (cx.windows().len(), composing)
    }

    /// The windows, and the area Settings shows in the Inbox window, if they are open.
    fn shown(cx: &mut TestAppContext) -> (usize, Option<Area>) {
        let area = cx.update(|cx| {
            inbox(cx).and_then(|inbox| inbox.read(cx).settings().map(|settings| settings.read(cx).area()))
        });
        (cx.windows().len(), area)
    }

    #[gpui_kit::test]
    fn the_menu_bar_leaves_the_first_launch_on_screen(cx: &mut TestAppContext) {
        let _directory = start(cx, true);
        cx.update(|cx| cx.dispatch_action(&About));
        cx.run_until_parked();
        assert_eq!((shown(cx), first_launch(cx)), ((1, None), true), "About");
        pick(&NewMessage, cx);
        assert_eq!(
            (composing(cx), first_launch(cx)),
            ((1, false), true),
            "New Message"
        );
        assert!(cx.update(|cx| cx.active_window()).is_some());
        cx.update(|cx| cx.dispatch_action(&CheckForUpdates));
        cx.run_until_parked();
        assert_eq!(
            (shown(cx), first_launch(cx)),
            ((1, None), true),
            "Check for Updates"
        );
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
        cx.update(|cx| inbox(cx).is_some_and(|inbox| inbox.read(cx).onboarding().is_some()))
    }

    #[gpui_kit::test]
    fn new_message_opens_a_closed_window_to_compose_in(cx: &mut TestAppContext) {
        let _directory = start_with_account(cx, false);
        pick(&NewMessage, cx);
        assert_eq!(composing(cx), (1, true));
    }

    #[gpui_kit::test]
    fn check_for_new_mail_works_from_the_menu_bar_with_the_window_closed(cx: &mut TestAppContext) {
        let _directory = start_with_account(cx, false);
        cx.executor().allow_parking();
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mail = cx.update(|cx| cx.global::<crate::KeptMail>().0.clone());
        let account = mail.update(cx, |mail, _| mail.sync_with(&server));
        pick(&CheckForMail, cx);
        let asked = mail.update(cx, |mail, _| mail.asked(account));
        drop(server);
        assert_eq!((asked, cx.windows().len()), (vec![engine::Wake::Everything], 0));
    }

    #[gpui_kit::test]
    fn new_message_leaves_settings_to_compose(cx: &mut TestAppContext) {
        let _directory = start_with_account(cx, true);
        pick(&OpenSettings, cx);
        let settings = shown(cx).1.is_some();
        pick(&NewMessage, cx);
        assert_eq!((settings, composing(cx)), (true, (1, true)));
    }

    #[gpui_kit::test]
    fn new_message_leaves_the_account_page_to_compose(cx: &mut TestAppContext) {
        let _directory = start_with_account(cx, true);
        pick(&crate::AddAccount, cx);
        let page = |cx: &mut TestAppContext| {
            cx.update(|cx| inbox(cx).is_some_and(|inbox| inbox.read(cx).setup().is_some()))
        };
        let before = page(cx);
        pick(&NewMessage, cx);
        assert_eq!((before, page(cx), composing(cx)), (true, false, (1, true)));
    }

    #[gpui_kit::test]
    fn new_message_opens_nothing_behind_a_dialog(cx: &mut TestAppContext) {
        let _directory = start_with_account(cx, true);
        pick(&crate::OpenPalette, cx);
        pick(&NewMessage, cx);
        assert_eq!(composing(cx), (1, false));
    }

    #[gpui_kit::test]
    fn cmd_n_opens_compose_while_typing_in_the_search(cx: &mut TestAppContext) {
        let _directory = start_with_account(cx, true);
        cx.update(|cx| cx.bind_keys(bindings()));
        pick(&crate::FocusSearch, cx);
        let window = cx.windows()[0];
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.press(keys::NEW_MESSAGE, cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(composing(cx), (1, true));
    }

    #[gpui_kit::test]
    fn close_window_closes_it_and_leaves_the_mail_open(cx: &mut TestAppContext) {
        let _directory = start_with_account(cx, true);
        pick(&CloseWindow, cx);
        let closed = cx.windows().len();
        cx.update(|cx| crate::open_inbox(None, cx));
        cx.run_until_parked();
        assert_eq!((closed, cx.windows().len()), (0, 1));
    }

    #[gpui_kit::test]
    fn the_help_menu_has_keyboard(cx: &mut TestAppContext) {
        let _directory = start_with_account(cx, false);
        let help = menus().into_iter().last().unwrap();
        let named: Vec<_> = help
            .items
            .iter()
            .filter_map(|item| match item {
                MenuItem::Action { name, .. } => Some(name.to_string()),
                _ => None,
            })
            .collect();
        // With the window closed it opens one, with the sheet over it.
        pick(&KeyboardHelp, cx);
        let window = cx.windows()[0];
        let sheet = cx
            .update_window(window, |_, window, cx| window.has_active_dialog(cx))
            .unwrap();
        assert_eq!(
            (help.name.as_ref(), named, sheet),
            ("Help", vec!["Keyboard".to_owned()], true)
        );
    }

    #[gpui_kit::test]
    fn the_menus_show_the_usual_macos_keys(cx: &mut TestAppContext) {
        let shown = cx.update(|cx| {
            gpui_kit::init(cx);
            crate::init(cx);
            cx.bind_keys(bindings());
            let keymap = cx.key_bindings();
            let keymap = keymap.borrow();
            menus()
                .iter()
                .flat_map(|menu| &menu.items)
                .filter_map(|item| match item {
                    // As GPUI picks the key it shows: the first in no context, else the first.
                    MenuItem::Action { action, .. } => Some(
                        keymap
                            .bindings_for_action(action.as_ref())
                            .min_by_key(|binding| binding.predicate().is_some())
                            .map(|binding| binding.keystrokes()[0].inner().clone()),
                    ),
                    _ => None,
                })
                .collect::<Vec<_>>()
        });
        assert!(
            shown.iter().flatten().all(|key| key.modifiers.modified()),
            "a menu key with no modifier is taken from text fields"
        );
        let key = |chord| Some(Keystroke::parse(chord).unwrap());
        assert_eq!(
            shown,
            [
                None,
                None,
                key(keys::SETTINGS),
                key("cmd-h"),
                key("cmd-q"),
                key("cmd-n"),
                key(keys::CHECK_MAIL),
                None,
                key(keys::PRINT),
                key("cmd-w"),
                key("cmd-m"),
                None,
                None,
            ]
        );
    }
}
