//! Notifications over the XDG notification service with notify-rust, the tray icon over
//! StatusNotifierItem with ksni, and the print dialog of the desktop portal with ashpd.

use std::fs::{File, Permissions};
use std::io::{Seek as _, Write as _};
use std::os::unix::fs::PermissionsExt as _;

use ashpd::WindowIdentifier;
use ashpd::desktop::ResponseError;
use ashpd::desktop::print::{PrintOptions, PrintProxy};
use async_channel::Sender;
use gpui_kit::{App, AppContext as _, Task, Window};
use ksni::menu::{CheckmarkItem, MenuItem, StandardItem};
use ksni::{Category, ToolTip, TrayMethods as _};
use mail_render::{Bytes, Sheet};
use notify_rust::{Hint, Notification};
use raw_window_handle::{HasDisplayHandle as _, HasWindowHandle};

use super::{Desktop, Notice, Request, TrayState, pause_label, pause_request, unread_label, update_tray};

const APP_NAME: &str = "Merle";
const NOTIFICATIONS: &str = "org.freedesktop.Notifications";
const NOTIFICATIONS_PATH: &str = "/org/freedesktop/Notifications";
/// The click on a notification's body; a server reports it only when it was declared as an
/// action (Desktop Notifications Specification 1.2, "Actions").
const DEFAULT_ACTION: &str = "default";
const PORTAL: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const MEMORY_MONITOR: &str = "org.freedesktop.portal.MemoryMonitor";

/// Shows `notice` from a thread of its own, which waits for a click until the notification closes.
pub(super) fn show(notice: Notice, requests: Sender<Request>) {
    let Notice { id, opens, .. } = notice;
    let mut notification = Notification::new();
    notification
        .appname(APP_NAME)
        .summary(&notice.title)
        .body(&notice.body)
        .icon("mail-unread")
        .action(DEFAULT_ACTION, "Open")
        .hint(Hint::Category("email.arrived".into()))
        .hint(if notice.sound {
            Hint::SoundName("message-new-email".into())
        } else {
            Hint::SuppressSound(true)
        });
    let spawned = std::thread::Builder::new()
        .name("notification".into())
        .spawn(move || match notification.show() {
            Ok(shown) => {
                let _ = requests.send_blocking(Request::Shown(id, shown.id()));
                shown.wait_for_action(|action| {
                    if action == DEFAULT_ACTION {
                        let _ = requests.send_blocking(opens);
                    }
                });
                let _ = requests.send_blocking(Request::Closed(id));
            }
            Err(error) => log::warn!("can't show a notification: {error}"),
        });
    if let Err(error) = spawned {
        log::warn!("can't start a notification thread: {error}");
    }
}

/// Closes the notifications the server shows under `ids`.
pub(super) async fn close(ids: Vec<u32>) {
    let connection = match zbus::Connection::session().await {
        Ok(connection) => connection,
        Err(error) => return log::warn!("can't reach the session bus: {error}"),
    };
    for id in ids {
        let closed = connection
            .call_method(
                Some(NOTIFICATIONS),
                NOTIFICATIONS_PATH,
                Some(NOTIFICATIONS),
                "CloseNotification",
                &(id,),
            )
            .await;
        if let Err(error) = closed {
            log::warn!("can't close notification {id}: {error}");
        }
    }
}

/// Gives memory back when the desktop portal says that the system runs short of it, however short.
pub(super) fn heed_memory_warnings(cx: &mut App) {
    cx.spawn(async move |cx| {
        let warnings = async { memory_warnings(&zbus::Connection::session().await?).await };
        match warnings.await {
            Ok(warnings) => crate::memory::heed(warnings, cx).await,
            Err(error) => log::warn!("can't hear when memory runs low: {error}"),
        }
    })
    .detach();
}

/// The portal's `LowMemoryWarning` signals on `connection`, one message each.
async fn memory_warnings(connection: &zbus::Connection) -> zbus::Result<zbus::MessageStream> {
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender(PORTAL)
        .path(PORTAL_PATH)
        .interface(MEMORY_MONITOR)
        .member("LowMemoryWarning")
        .build()?;
    zbus::MessageStream::for_match_rule(rule, connection, None).await
}

/// The paper of the first of these that is set, as the C library reads them.
pub(super) fn paper() -> Sheet {
    let locale = ["LC_ALL", "LC_PAPER", "LANG"]
        .into_iter()
        .filter_map(|name| std::env::var(name).ok())
        .find(|locale| !locale.is_empty());
    crate::print::paper_of(&locale.unwrap_or_default())
}

/// Has the desktop portal ask how to print `pdf`, over `window`, and print it.
pub(super) fn print(title: String, pdf: Bytes, window: &Window, cx: &mut App) -> Task<Result<(), String>> {
    let writing = cx.background_spawn(async move { unnamed_file(&pdf) });
    window.spawn(cx, async move |cx| {
        let file = writing.await.map_err(|error| error.to_string())?;
        // Read right before they are used, as they are gone with the window.
        let handles = cx.update(|window, _| {
            let shown = HasWindowHandle::window_handle(window).ok()?.as_raw();
            Some((shown, window.display_handle().ok()?.as_raw()))
        });
        let parent = match handles.ok().flatten() {
            Some((window, display)) => WindowIdentifier::from_raw_handle(&window, Some(&display)).await,
            None => None,
        };
        let answer = async {
            let portal = PrintProxy::new().await?;
            let options = PrintOptions::default().set_modal(true);
            portal
                .print(parent.as_ref(), &title, &file, options)
                .await?
                .response()
        };
        match answer.await {
            Ok(()) | Err(ashpd::Error::Response(ResponseError::Cancelled)) => Ok(()),
            Err(ashpd::Error::PortalNotFound(_)) => {
                Err("this desktop has no print dialog. Save it as a PDF and print that".to_owned())
            }
            Err(error) => Err(error.to_string()),
        }
    })
}

/// A file with `content` that only this user can read and that has no name, so it is gone once the
/// last program that reads it closes it.
fn unnamed_file(content: &[u8]) -> std::io::Result<File> {
    let mut file = tempfile::tempfile()?;
    file.set_permissions(Permissions::from_mode(0o600))?;
    file.write_all(content)?;
    file.rewind()?;
    Ok(file)
}

/// The tray icon: the unread count, and a menu to open the app, mute it, or quit.
pub(super) struct Tray {
    requests: Sender<Request>,
    pub(super) state: TrayState,
}

/// Registers the tray icon. Without a StatusNotifierItem host (GNOME without the AppIndicator
/// extension, for one) there is no tray, and closing the window quits.
pub(super) fn spawn_tray(requests: Sender<Request>, cx: &mut App) {
    let tray = Tray {
        requests,
        state: TrayState::default(),
    };
    cx.spawn(async move |cx| match tray.spawn().await {
        Ok(handle) => cx.update(|cx| {
            cx.global_mut::<Desktop>().tray = Some(handle);
            update_tray(cx);
        }),
        Err(error) => log::warn!("no tray icon: {error}"),
    })
    .detach();
}

impl Tray {
    fn request(&self, request: Request) {
        let _ = self.requests.send_blocking(request);
    }
}

// Adapted from Aviary's `src/tray.rs` (Apache-2.0), see THIRD_PARTY_NOTICES.md.
impl ksni::Tray for Tray {
    fn id(&self) -> String {
        APP_NAME.into()
    }

    fn title(&self) -> String {
        match self.state.unread {
            None | Some(0) => APP_NAME.into(),
            Some(unread) => format!("{APP_NAME} ({unread} unread)"),
        }
    }

    fn category(&self) -> Category {
        Category::Communications
    }

    fn icon_name(&self) -> String {
        if self.state.unread.is_some_and(|unread| unread > 0) {
            "mail-unread"
        } else {
            "mail-read"
        }
        .into()
    }

    fn tool_tip(&self) -> ToolTip {
        ToolTip {
            title: APP_NAME.into(),
            description: unread_label(self.state.unread),
            ..ToolTip::default()
        }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        self.request(Request::Open(None));
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        vec![
            StandardItem {
                label: "Open Merle".into(),
                activate: Box::new(|tray: &mut Self| tray.request(Request::Open(None))),
                ..StandardItem::default()
            }
            .into(),
            MenuItem::Separator,
            CheckmarkItem {
                label: "Do not disturb".into(),
                checked: self.state.quiet,
                activate: Box::new(|tray: &mut Self| tray.request(Request::SetQuiet(!tray.state.quiet))),
                ..CheckmarkItem::default()
            }
            .into(),
            StandardItem {
                label: pause_label(self.state.paused).into(),
                activate: Box::new(|tray: &mut Self| tray.request(pause_request(!tray.state.paused))),
                ..StandardItem::default()
            }
            .into(),
            CheckmarkItem {
                label: "Keep running when closed".into(),
                checked: self.state.keep_running,
                activate: Box::new(|tray: &mut Self| {
                    tray.request(Request::SetKeepRunning(!tray.state.keep_running));
                }),
                ..CheckmarkItem::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: "Quit".into(),
                activate: Box::new(|tray: &mut Self| tray.request(Request::Quit)),
                ..StandardItem::default()
            }
            .into(),
        ]
    }
}

#[cfg(test)]
mod tests {
    use std::io::Read as _;
    use std::os::unix::fs::MetadataExt as _;
    use std::os::unix::net::UnixStream;

    use futures_util::StreamExt as _;
    use ksni::Tray as _;

    use super::*;

    #[test]
    fn the_portals_low_memory_warning_is_heard() {
        zbus::block_on(async {
            let (ours, portals) = UnixStream::pair()?;
            let portal = zbus::connection::Builder::unix_stream(portals)
                .server(zbus::Guid::generate())
                .p2p();
            let app = zbus::connection::Builder::unix_stream(ours).p2p();
            let (portal, app) = futures_util::try_join!(portal.build(), app.build())?;
            let mut warnings = memory_warnings(&app).await?;
            for (interface, signal, level) in [
                ("org.freedesktop.portal.Settings", "SettingChanged", 0_u8),
                (MEMORY_MONITOR, "LowMemoryWarning", 50),
                (MEMORY_MONITOR, "LowMemoryWarning", 255),
            ] {
                portal
                    .emit_signal(None::<&str>, PORTAL_PATH, interface, signal, &level)
                    .await?;
            }
            for level in [50, 255] {
                let warning = warnings.next().await.expect("the portal is connected")?;
                assert_eq!(warning.body().deserialize::<u8>()?, level);
            }
            zbus::Result::Ok(())
        })
        .unwrap();
    }

    #[test]
    fn the_tray_pauses_until_tomorrow_and_resumes() {
        let (requests, asked) = async_channel::unbounded();
        let mut tray = Tray {
            requests,
            state: TrayState::default(),
        };
        for (paused, label, request) in [
            (false, "Pause until tomorrow", Request::PauseUntilTomorrow),
            (true, "Resume", Request::Resume),
        ] {
            tray.state.paused = paused;
            let items = tray.menu().into_iter().filter_map(|item| match item {
                MenuItem::Standard(item) if item.label == label => Some(item),
                _ => None,
            });
            let [item] = &items.collect::<Vec<_>>()[..] else {
                panic!("one item is {label}");
            };
            (item.activate)(&mut tray);
            assert_eq!(asked.try_recv(), Ok(request));
        }
    }

    #[test]
    fn the_file_the_print_dialog_gets_is_private_and_has_no_name() {
        let mut file = unnamed_file(b"%PDF").unwrap();
        let about = file.metadata().unwrap();
        let mut content = Vec::new();
        file.read_to_end(&mut content).unwrap();
        assert_eq!(
            (about.mode() & 0o077, about.nlink(), content),
            (0, 0, b"%PDF".to_vec())
        );
    }

    #[test]
    fn the_tooltip_counts_unread_mail() {
        let labels: Vec<String> = [None, Some(0), Some(1), Some(42)]
            .into_iter()
            .map(unread_label)
            .collect();
        assert_eq!(
            labels,
            ["", "No unread mail", "1 unread message", "42 unread messages"]
        );
    }
}
