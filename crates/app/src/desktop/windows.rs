//! Toasts over WinRT, the notification-area icon with tray-icon, and the pipe a second launch
//! opens to bring up this instance's window.

use std::os::windows::fs::OpenOptionsExt as _;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Once};

use ::windows::Data::Xml::Dom::XmlDocument;
use ::windows::Foundation::TypedEventHandler;
use ::windows::UI::Notifications::{
    ToastDismissalReason, ToastDismissedEventArgs, ToastNotification, ToastNotificationManager,
};
use ::windows::core::{HSTRING, IInspectable};
use async_channel::Sender;
use gpui_kit::App;
use tokio::net::windows::named_pipe::ServerOptions;
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use super::{Desktop, Notice, Request, TrayState, pause_label, pause_request, unread_label, update_tray};

const APP_NAME: &str = "Merle";
/// The AppUserModelID toasts show under. An unpackaged app has none until it registers one, and
/// Windows drops toasts from an unregistered id.
const APP_ID: &str = "Merle.Mail";
/// Every toast's group, so one can be withdrawn by its tag.
const GROUP: &str = "mail";
/// A toast's layout. The sender and subject go into its two lines as text nodes, never as markup.
const TOAST: &str = r#"<toast><visual><binding template="ToastGeneric"><text/><text/></binding></visual><audio src="ms-winsoundevent:Notification.Mail"/></toast>"#;
const SILENT_TOAST: &str = r#"<toast><visual><binding template="ToastGeneric"><text/><text/></binding></visual><audio silent="true"/></toast>"#;
const TRAY_ICON: &[u8] = include_bytes!("../../../../docs/brand/icons/merle-32.png");

const OPEN: &str = "open";
const QUIET: &str = "quiet";
const PAUSE: &str = "pause";
const KEEP_RUNNING: &str = "keep-running";
const QUIT: &str = "quit";

/// `SECURITY_IDENTIFICATION` of `CreateFileW`.
const SECURITY_IDENTIFICATION: u32 = 0x0001_0000;

static NEXT_TAG: AtomicU32 = AtomicU32::new(1);
static REGISTERED: Once = Once::new();

/// Serves the pipe a second launch opens, and adds the tray icon.
pub(super) fn start(requests: Sender<Request>, cx: &mut App) {
    listen(requests.clone());
    spawn_tray(requests, cx);
}

/// `HKCU\Software\Classes\AppUserModelId\<id>`: the name toasts from [`APP_ID`] carry.
fn register_app_id() -> windows_registry::Result<()> {
    windows_registry::CURRENT_USER
        .create(format!(r"Software\Classes\AppUserModelId\{APP_ID}"))?
        .set_string("DisplayName", APP_NAME)
}

/// Shows `notice` as a toast; a click on it asks for its mail. The first one registers
/// [`APP_ID`].
pub(super) fn show(notice: Notice, requests: &Sender<Request>) {
    REGISTERED.call_once(|| {
        if let Err(error) = register_app_id() {
            log::warn!("can't register Merle for notifications: {error}");
        }
    });
    if let Err(error) = toast(notice, requests) {
        log::warn!("can't show a notification: {error}");
    }
}

fn toast(notice: Notice, requests: &Sender<Request>) -> ::windows::core::Result<()> {
    let Notice {
        id,
        title,
        body,
        sound,
        opens,
    } = notice;
    let xml = XmlDocument::new()?;
    xml.LoadXml(&HSTRING::from(if sound { TOAST } else { SILENT_TOAST }))?;
    let lines = xml.GetElementsByTagName(&HSTRING::from("text"))?;
    for (index, line) in (0..).zip([title, body]) {
        lines
            .Item(index)?
            .AppendChild(&xml.CreateTextNode(&HSTRING::from(line))?)?;
    }
    let toast = ToastNotification::CreateToastNotification(&xml)?;
    let tag = NEXT_TAG.fetch_add(1, Ordering::Relaxed);
    toast.SetTag(&HSTRING::from(tag.to_string()))?;
    toast.SetGroup(&HSTRING::from(GROUP))?;
    let clicks = requests.clone();
    let clicked: TypedEventHandler<ToastNotification, IInspectable> = TypedEventHandler::new(move |_, _| {
        let _ = clicks.try_send(opens.clone());
        Ok(())
    });
    toast.Activated(&clicked)?;
    let dismissals = requests.clone();
    let dismissed: TypedEventHandler<ToastNotification, ToastDismissedEventArgs> =
        TypedEventHandler::new(move |_, args| {
            if !timed_out(&args) {
                let _ = dismissals.try_send(Request::Closed(id));
            }
            Ok(())
        });
    toast.Dismissed(&dismissed)?;
    ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(APP_ID))?.Show(&toast)?;
    let _ = requests.try_send(Request::Shown(id, tag));
    Ok(())
}

/// A toast that timed out moves to the notification centre, where it can still be withdrawn.
fn timed_out(args: &Option<ToastDismissedEventArgs>) -> bool {
    args.as_ref().and_then(|args| args.Reason().ok()) == Some(ToastDismissalReason::TimedOut)
}

/// Withdraws the toasts tagged `tags`, on screen or in the notification centre.
pub(super) fn close(tags: &[u32]) {
    if tags.is_empty() {
        return;
    }
    let history = match ToastNotificationManager::History() {
        Ok(history) => history,
        Err(error) => return log::warn!("can't reach the notification centre: {error}"),
    };
    for tag in tags {
        let removed = history.RemoveGroupedTagWithId(
            &HSTRING::from(tag.to_string()),
            &HSTRING::from(GROUP),
            &HSTRING::from(APP_ID),
        );
        if let Err(error) = removed {
            log::warn!("can't withdraw notification {tag}: {error}");
        }
    }
}

/// One pipe per user: the instance lock is per user too.
fn pipe_name() -> String {
    let user = std::env::var("USERNAME").unwrap_or_default();
    format!(r"\\.\pipe\merle-{user}")
}

/// Brings up the running instance's window by connecting to its pipe.
pub(super) fn wake_running() -> bool {
    wake(&pipe_name())
}

/// Connects to the pipe `name`. Any account may have created it first, so its server gets to
/// identify the user but not to act as them.
fn wake(name: &str) -> bool {
    std::fs::OpenOptions::new()
        .write(true)
        .security_qos_flags(SECURITY_IDENTIFICATION)
        .open(name)
        .is_ok()
}

/// Serves the pipe from a thread of its own: each connection asks for the window.
fn listen(requests: Sender<Request>) {
    let spawned = std::thread::Builder::new()
        .name("instance".into())
        .spawn(
            move || match tokio::runtime::Builder::new_current_thread().enable_io().build() {
                Ok(runtime) => runtime.block_on(serve(&pipe_name(), &requests)),
                Err(error) => log::warn!("a second launch can't reach this one: {error}"),
            },
        );
    if let Err(error) = spawned {
        log::warn!("a second launch can't reach this one: {error}");
    }
}

async fn serve(name: &str, requests: &Sender<Request>) {
    let mut options = ServerOptions::new();
    let mut first = true;
    loop {
        let server = match options.first_pipe_instance(first).create(name) {
            Ok(server) => server,
            Err(error) => return log::warn!("a second launch can't reach this one: {error}"),
        };
        first = false;
        if let Err(error) = server.connect().await {
            return log::warn!("a second launch can't reach this one: {error}");
        }
        if requests.send(Request::Open(None)).await.is_err() {
            return;
        }
    }
}

/// The tray icon and the menu items that follow the settings.
pub(super) struct Tray {
    icon: TrayIcon,
    quiet: CheckMenuItem,
    pause: MenuItem,
    keep_running: CheckMenuItem,
    /// The settings as last shown, for the menu handler to negate: it can't reach [`Desktop`].
    switches: Arc<Switches>,
}

#[derive(Default)]
struct Switches {
    quiet: AtomicBool,
    paused: AtomicBool,
    keep_running: AtomicBool,
}

impl Tray {
    fn new(switches: Arc<Switches>) -> Result<Tray, String> {
        let quiet = CheckMenuItem::with_id(QUIET, "Do not disturb", true, false, None);
        let pause = MenuItem::with_id(PAUSE, pause_label(false), true, None);
        let keep_running = CheckMenuItem::with_id(KEEP_RUNNING, "Keep running when closed", true, true, None);
        let menu = Menu::with_items(&[
            &MenuItem::with_id(OPEN, "Open Merle", true, None),
            &PredefinedMenuItem::separator(),
            &quiet,
            &pause,
            &keep_running,
            &PredefinedMenuItem::separator(),
            &MenuItem::with_id(QUIT, "Quit", true, None),
        ])
        .map_err(|error| error.to_string())?;
        let image = image::load_from_memory_with_format(TRAY_ICON, image::ImageFormat::Png)
            .map_err(|error| error.to_string())?
            .into_rgba8();
        let (width, height) = image.dimensions();
        let picture = Icon::from_rgba(image.into_raw(), width, height).map_err(|error| error.to_string())?;
        let icon = TrayIconBuilder::new()
            .with_icon(picture)
            .with_tooltip(APP_NAME)
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()
            .map_err(|error| error.to_string())?;
        Ok(Tray {
            icon,
            quiet,
            pause,
            keep_running,
            switches,
        })
    }

    pub(super) fn show(&self, state: TrayState) {
        self.switches.quiet.store(state.quiet, Ordering::Relaxed);
        self.switches.paused.store(state.paused, Ordering::Relaxed);
        self.switches
            .keep_running
            .store(state.keep_running, Ordering::Relaxed);
        self.quiet.set_checked(state.quiet);
        self.pause.set_text(pause_label(state.paused));
        self.keep_running.set_checked(state.keep_running);
        let tooltip = format!("{APP_NAME}\n{}", unread_label(state.unread));
        if let Err(error) = self.icon.set_tooltip(Some(tooltip.trim_end())) {
            log::warn!("can't update the tray icon: {error}");
        }
    }
}

/// Adds the tray icon on the UI thread, whose message loop serves its window. A left click opens
/// the app; the menu is on a right click.
fn spawn_tray(requests: Sender<Request>, cx: &mut App) {
    let switches = Arc::new(Switches::default());
    let clicks = requests.clone();
    TrayIconEvent::set_event_handler(Some(move |event| {
        if let TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        } = event
        {
            let _ = clicks.try_send(Request::Open(None));
        }
    }));
    let flipped = switches.clone();
    MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
        let request = if event.id == OPEN {
            Request::Open(None)
        } else if event.id == QUIET {
            Request::SetQuiet(!flipped.quiet.load(Ordering::Relaxed))
        } else if event.id == PAUSE {
            pause_request(!flipped.paused.load(Ordering::Relaxed))
        } else if event.id == KEEP_RUNNING {
            Request::SetKeepRunning(!flipped.keep_running.load(Ordering::Relaxed))
        } else if event.id == QUIT {
            Request::Quit
        } else {
            return;
        };
        let _ = requests.try_send(request);
    })));
    match Tray::new(switches) {
        Ok(tray) => {
            cx.global_mut::<Desktop>().tray = Some(tray);
            update_tray(cx);
        }
        Err(error) => log::warn!("no tray icon: {error}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_second_launch_asks_the_running_one_for_its_window() {
        let name = format!(r"\\.\pipe\merle-test-{}", std::process::id());
        let (requests, received) = async_channel::unbounded();
        let served = name.clone();
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_io()
                .build()
                .unwrap();
            runtime.block_on(serve(&served, &requests));
        });
        for _ in 0..2 {
            // The pipe is missing until the server starts, and between two connections.
            let woken = (0..500).any(|_| {
                std::thread::sleep(std::time::Duration::from_millis(10));
                wake(&name)
            });
            assert!(woken);
            assert_eq!(received.recv_blocking(), Ok(Request::Open(None)));
        }
    }
}
