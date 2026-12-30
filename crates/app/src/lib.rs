//! The Merle desktop app, built on GPUI Kit (ADR-0001).

#[macro_use]
mod texts;

pub mod account_menu;
pub mod account_page;
pub mod account_trouble;
mod address_book;
pub mod agents;
mod assets;
mod attachments;
mod autoconfig;
mod bulk;
mod commands;
pub mod components;
mod compose;
mod compose_panel;
mod correspondents;
pub mod demo;
pub mod desktop;
pub mod diagnostics;
#[cfg(any(test, feature = "driver"))]
pub mod driver;
#[cfg(any(test, feature = "driver"))]
mod fake_homebase;
#[cfg(test)]
mod fake_smtp;
mod format;
#[cfg(any(debug_assertions, test, feature = "driver"))]
pub mod gallery;
mod google;
mod gravatar;
mod import_dialog;
mod inbox;
mod inbox_tabs;
mod keyboard_sheet;
mod keys;
mod later;
pub mod mail;
mod markup;
mod meeting;
pub mod memory;
mod menu;
pub mod onboarding;
pub mod openpgp;
mod palette;
mod photo;
mod photo_dialog;
mod photo_question;
mod print;
pub mod profile;
mod quiet;
mod reader;
mod reasons;
mod recipients;
#[cfg(any(test, feature = "driver"))]
pub mod reopen;
mod sender_card;
mod sender_photos;
pub mod settings;
pub mod setup;
pub mod smime;
mod spelling;
mod tab_editor;
pub mod theme;
mod thread_list;
mod thumbnail;
mod unsubscribe;
pub mod update;

// Its path is empty: `texts::InUse` has the texts.
rust_i18n::i18n!("locales/none", fallback = "en", backend = texts::InUse);

pub use format::follow_system_clock;

use engine::MailKey;
use gpui_kit::component::WindowExt as _;
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Bounds, Entity, Global, SharedString, TaskExt as _,
    TitlebarOptions, WeakEntity, WindowBounds, WindowOptions,
};

pub use assets::AppAssets;
pub use inbox::{
    AddAccount, ApproveAgentSend, Archive, Delete, DeleteFolder, FocusSearch, Inbox, NewMessage, OpenPalette,
    OpenSettings, ToggleFlag, ToggleRead,
};
pub use mail::{Mail, MailEvent};
pub use mail_render::Remote;
pub use profile::Profile;
pub use reader::{
    Body, BodyView, NextInThread, OpenMessage, Placeholder, PreviousInThread, Reader, ReaderEvent,
    RetryRemoteContent, ThreadEntry, ToggleRemoteContent, ToggleSimplified, no_selection,
};
#[cfg(debug_assertions)]
pub use spelling::check_system_spelling;

/// Whether this is the macOS app, whose keys and window differ from the others'.
pub(crate) const MACOS: bool = cfg!(target_os = "macos");

/// Loads the bundled fonts, installs the product theme, binds the app's keys and sets the menu
/// bar. Call once after `gpui_kit::init`.
pub fn init(cx: &mut App) {
    if let Err(error) = assets::load_fonts(cx) {
        log::error!("the bundled fonts didn't load, so text uses the system's faces: {error:#}");
    }
    theme::init(cx);
    commands::init(cx);
    inbox::init(cx);
    inbox_tabs::init(cx);
    recipients::init(cx);
    tab_editor::init(cx);
    settings::init(cx);
    account_page::init(cx);
    photo_dialog::init(cx);
    import_dialog::init(cx);
    menu::init(cx);
    #[cfg(any(debug_assertions, feature = "driver"))]
    gallery::init(cx);
}

/// What the window says when the mail can't be opened.
pub fn cant_open(error: &str) -> SharedString {
    text!("app.cant_open", error = error)
}

/// The main window's size, centred, and title. On macOS the title bar is transparent, the
/// traffic lights sit in the top bar, and the top bar moves the window.
pub fn window_options(cx: &App) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            theme::window_size(),
            cx,
        ))),
        titlebar: Some(TitlebarOptions {
            title: Some("Merle".into()),
            appears_transparent: MACOS,
            traffic_light_position: MACOS.then(theme::traffic_lights),
        }),
        app_owns_titlebar_drag: MACOS,
        ..Default::default()
    }
}

struct KeptMail(Entity<Mail>);

impl Global for KeptMail {}

/// The mail [`keep_mail`] keeps open.
pub(crate) fn kept_mail(cx: &App) -> Option<&Entity<Mail>> {
    cx.try_global::<KeptMail>().map(|kept| &kept.0)
}

/// Keeps `mail` open for the rest of the run, window or no window, so sync goes on in the tray:
/// its new Inbox mail notifies, and the tray counts its unread Inbox mail, both as the user chose.
/// [`open_inbox`] shows it.
pub fn keep_mail(mail: Entity<Mail>, cx: &mut App) {
    desktop::set_unread(mail.read(cx).icon_number(), cx);
    cx.subscribe(&mail, |mail, event: &MailEvent, cx| match event {
        MailEvent::Changed => {
            desktop::set_unread(mail.read(cx).icon_number(), cx);
            desktop::mail_filed(cx);
            desktop::ask_permission(cx);
        }
        MailEvent::Inbox(change) => desktop::mail_changed(change.clone(), cx),
        MailEvent::Body(_)
        | MailEvent::Problem(_)
        | MailEvent::RulesRan(..)
        | MailEvent::Contacts
        | MailEvent::Sent(_)
        | MailEvent::Queued(_)
        | MailEvent::NotSent(..)
        | MailEvent::KeysLookedUp
        | MailEvent::FilesWaiting(_) => {}
    })
    .detach();
    cx.set_global(KeptMail(mail));
    desktop::ask_permission(cx);
}

/// What the Inbox window shows once it is up.
#[derive(Clone, Copy)]
enum Show {
    Message(MailKey),
    /// The newest of the messages a summary counts, selected in its mailbox's list.
    NewMail(MailKey),
    /// What a check for updates finds.
    Updates,
    /// A message to write.
    Compose,
    /// The keys, in the sheet that lists them.
    Keyboard,
}

impl Show {
    fn apply(self, inbox: &Entity<Inbox>, window: &mut gpui_kit::Window, cx: &mut App) {
        match self {
            Self::Message(key) => inbox.update(cx, |inbox, cx| inbox.open_message(key, window, cx)),
            Self::NewMail(key) => inbox.update(cx, |inbox, cx| inbox.select_message(key, window, cx)),
            Self::Updates => update::check_and_tell(window, cx),
            // Compose would open behind the dialog.
            Self::Compose if window.has_active_dialog(cx) => {}
            Self::Compose => inbox.update(cx, |inbox, cx| inbox.new_message(&NewMessage, window, cx)),
            Self::Keyboard => {
                inbox.update(cx, |inbox, cx| {
                    inbox.show_keyboard(&inbox::ShowKeyboard, window, cx);
                });
            }
        }
    }
}

enum MainWindow {
    /// The window is on its way; it shows this once it is there.
    Opening(Option<Show>),
    Open {
        window: AnyWindowHandle,
        inbox: WeakEntity<Inbox>,
    },
}

impl Global for MainWindow {}

/// Brings the Inbox window to the front, opening it if it is closed, and shows `message` there.
/// Shows nothing before [`keep_mail`].
pub fn open_inbox(message: Option<MailKey>, cx: &mut App) {
    bring_up(message.map(Show::Message), cx);
}

/// Brings the Inbox window up as [`open_inbox`] does, with `message` selected in its mailbox's list.
pub(crate) fn select_in_inbox(message: Option<MailKey>, cx: &mut App) {
    bring_up(message.map(Show::NewMail), cx);
}

/// Brings the Inbox window up as [`open_inbox`] does, checks for updates and says there what it found.
pub(crate) fn check_for_updates(cx: &mut App) {
    bring_up(Some(Show::Updates), cx);
}

/// Brings the Inbox window up as [`open_inbox`] does, with a message to write.
pub(crate) fn compose_message(cx: &mut App) {
    bring_up(Some(Show::Compose), cx);
}

/// Brings the Inbox window up as [`open_inbox`] does, with the keyboard sheet over it.
pub(crate) fn show_keyboard(cx: &mut App) {
    bring_up(Some(Show::Keyboard), cx);
}

/// Has every account look for new mail now, window or no window.
pub(crate) fn check_for_mail(cx: &mut App) {
    if let Some(mail) = kept_mail(cx).cloned() {
        mail.update(cx, Mail::check_mail);
    }
}

fn bring_up(show: Option<Show>, cx: &mut App) {
    let open = match cx.try_global::<MainWindow>() {
        Some(MainWindow::Opening(_)) => {
            if show.is_some() {
                cx.set_global(MainWindow::Opening(show));
            }
            return;
        }
        Some(MainWindow::Open { window, inbox }) => inbox.upgrade().map(|inbox| (*window, inbox)),
        None => None,
    };
    if let Some((window, inbox)) = open {
        let shown = window.update(cx, |_, window, cx| {
            window.activate_window();
            if let Some(show) = show {
                show.apply(&inbox, window, cx);
            }
        });
        if shown.is_ok() {
            return;
        }
    }
    let Some(mail) = kept_mail(cx).cloned() else {
        return;
    };
    cx.set_global(MainWindow::Opening(show));
    let opening = gpui_kit::open_window(window_options(cx), cx, |window, cx| {
        theme::show_appearance(settings::appearance(cx), Some(window), cx);
        cx.new(|cx| Inbox::new(mail, window, cx))
    });
    cx.spawn(async move |cx| {
        let opened = opening.await;
        cx.update(|cx| {
            let show = match cx.try_global::<MainWindow>() {
                Some(MainWindow::Opening(show)) => *show,
                _ => None,
            };
            let (window, inbox) = match opened {
                Ok(opened) => opened,
                Err(error) => {
                    cx.remove_global::<MainWindow>();
                    return Err(error);
                }
            };
            cx.set_global(MainWindow::Open {
                window,
                inbox: inbox.downgrade(),
            });
            match show {
                Some(show) => window.update(cx, |_, window, cx| show.apply(&inbox, window, cx)),
                None => Ok(()),
            }
        })
    })
    .detach_and_log_err(cx);
}

#[cfg(test)]
mod tests {
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{TestAppContext, WindowVisibility};

    use super::*;

    #[gpui_kit::test]
    async fn there_is_one_inbox_window_however_often_it_is_opened(cx: &mut TestAppContext) {
        let directory = tempfile::tempdir().unwrap();
        let profile = Profile::scratch(directory.path());
        cx.update(|cx| {
            gpui_kit::init(cx);
            init(cx);
            let mail = Mail::open(profile, cx).unwrap();
            keep_mail(mail, cx);
            open_inbox(None, cx);
            open_inbox(None, cx);
        });
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 1, "opened again before the window was up");
        cx.update(|cx| open_inbox(None, cx));
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 1, "opened again while it is up");
        let window = cx.windows()[0];
        cx.update(|cx| window.update(cx, |_, window, _| window.remove_window()))
            .unwrap();
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 0);
        cx.update(|cx| open_inbox(None, cx));
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 1, "opened again once closed");
    }

    #[gpui_kit::test]
    async fn a_reopened_window_lists_the_same_mail_from_the_top(cx: &mut TestAppContext) {
        let directory = tempfile::tempdir().unwrap();
        let profile = Profile::scratch(directory.path());
        cx.update(|cx| {
            gpui_kit::init(cx);
            init(cx);
            let mail = Mail::open(profile, cx).unwrap();
            mail.update(cx, |mail, cx| {
                demo::seed(mail.store_mut(), 200).unwrap();
                mail.reload(cx);
            });
            keep_mail(mail, cx);
            open_inbox(None, cx);
        });
        let shown = |cx: &mut TestAppContext| {
            for _ in 0..4 {
                cx.run_until_parked();
                let window = cx.windows()[0];
                cx.update_window(window, |_, window, cx| window.render_frame(cx))
                    .unwrap();
            }
            cx.update(|cx| {
                let list = reopen::shown(cx).unwrap();
                let Some(MainWindow::Open { inbox, .. }) = cx.try_global::<MainWindow>() else {
                    panic!("no Inbox window");
                };
                let inbox = inbox.upgrade().unwrap();
                let messages: Vec<_> = (0..list.rows)
                    .map(|row| inbox.update(cx, |inbox, cx| inbox.message_at_row(row, cx)))
                    .collect();
                (list, messages)
            })
        };
        let first = shown(cx);
        let window = cx.windows()[0];
        for _ in 0..30 {
            cx.update_window(window, |_, window, cx| window.press("j", cx))
                .unwrap();
            cx.run_until_parked();
        }
        let (moved, _) = shown(cx);
        cx.update_window(window, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
        assert!(cx.windows().is_empty());
        cx.update(|cx| open_inbox(None, cx));
        assert_eq!((first.0.selected, first.0.scroll), (Some(0), 0.));
        assert!(moved.selected > Some(0) && moved.scroll < 0., "{moved:?}");
        assert!(first.1.len() > 100 && first.1.iter().all(Option::is_some));
        assert_eq!(shown(cx), first);
    }

    #[gpui_kit::test]
    async fn a_restored_window_shows_what_it_showed(cx: &mut TestAppContext) {
        let directory = tempfile::tempdir().unwrap();
        let profile = Profile::scratch(directory.path());
        cx.update(|cx| {
            gpui_kit::init(cx);
            init(cx);
            let mail = Mail::open(profile, cx).unwrap();
            mail.update(cx, |mail, cx| {
                demo::seed(mail.store_mut(), 200).unwrap();
                mail.reload(cx);
            });
            keep_mail(mail, cx);
            open_inbox(None, cx);
        });
        let settle = |cx: &mut TestAppContext| {
            for _ in 0..4 {
                cx.run_until_parked();
                let window = cx.windows()[0];
                cx.update_window(window, |_, window, cx| window.render_frame(cx))
                    .unwrap();
            }
        };
        settle(cx);
        let window = cx.windows()[0];
        for _ in 0..30 {
            cx.update_window(window, |_, window, cx| window.press("j", cx))
                .unwrap();
            cx.run_until_parked();
        }
        cx.update_window(window, |_, window, cx| window.press("c", cx))
            .unwrap();
        settle(cx);
        cx.update_window(window, |_, window, cx| window.input("grace", cx))
            .unwrap();
        settle(cx);
        let shown = |cx: &mut TestAppContext| {
            cx.update(|cx| {
                let list = reopen::shown(cx).unwrap();
                let Some(MainWindow::Open { inbox, .. }) = cx.try_global::<MainWindow>() else {
                    panic!("no Inbox window");
                };
                let inbox = inbox.upgrade().unwrap();
                let row = list
                    .selected
                    .and_then(|row| inbox.update(cx, |inbox, cx| inbox.message_at_row(row, cx)));
                let inbox = inbox.read(cx);
                let reader = inbox.reader().read(cx);
                let unsent = inbox.compose().map(|compose| compose.read(cx).draft(cx));
                (list, row, inbox.current_mailbox(), reader.shown(), unsent)
            })
        };
        let before = shown(cx);
        cx.simulate_window_visibility_change(window, WindowVisibility::Hidden);
        cx.executor().advance_clock(memory::MINIMISED);
        cx.run_until_parked();
        assert_eq!(memory::graphics_given_back(), 1);
        cx.simulate_window_visibility_change(window, WindowVisibility::Visible);
        assert_eq!(shown(cx), before, "at once");
        settle(cx);
        assert_eq!(shown(cx), before, "settled");
        let (list, row, mailbox, opened, unsent) = before;
        assert!(list.selected > Some(0) && list.scroll < 0., "{list:?}");
        assert!(row.is_some() && mailbox.is_some() && opened.is_some());
        assert!(format!("{unsent:?}").contains("grace"), "{unsent:?}");
    }
}
