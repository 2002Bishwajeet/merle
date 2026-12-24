//! Notifications through the macOS notification centre with notify-rust, the Dock badge, and the
//! About panel.

use std::sync::Once;

use async_channel::Sender;
use engine::Alert;
use notify_rust::Notification;
use objc2::MainThreadMarker;
use objc2::runtime::AnyObject;
use objc2_app_kit::{
    NSAboutPanelOptionApplicationName, NSAboutPanelOptionApplicationVersion, NSAboutPanelOptionVersion,
    NSApplication,
};
use objc2_foundation::{NSDictionary, NSString, ns_string};

use super::{Request, target, text};
use crate::menu::WindowCommand;

/// The bundle the installer makes (`package.metadata.packager` in crates/app/Cargo.toml): the
/// notification centre shows its name and icon. A build run outside it shows no notifications.
const BUNDLE: &str = "io.github.2002bishwajeet.merle";
/// What notify-rust reports for a click on the notification itself.
const DEFAULT_ACTION: &str = "default";
const DEFAULT_SOUND: &str = "NSUserNotificationDefaultSoundName";
/// The notification centre keeps its own list and offers no way to close one by id, so every
/// notification is shown under this one.
const NO_ID: u32 = 0;

const ABOUT: &str =
    "Open code. Sealed letters. Agents by invitation.\n© 2026 Merle contributors · AGPL-3.0-or-later";

static APPLICATION: Once = Once::new();

/// Shows `alert` from a thread of its own, which waits for a click until the notification goes.
pub(super) fn show(alert: &Alert, requests: Sender<Request>) {
    let (title, body) = text(alert);
    let opens = target(alert);
    let id = alert.id;
    let mut notification = Notification::new();
    notification.summary(&title).body(&body);
    if alert.sound {
        notification.sound_name(DEFAULT_SOUND);
    }
    let spawned = std::thread::Builder::new()
        .name("notification".into())
        .spawn(move || {
            // Before the first notification, or notify-rust looks for a bundle with AppleScript.
            APPLICATION.call_once(|| {
                if let Err(error) = notify_rust::set_application(BUNDLE) {
                    log::warn!("notifications can't go out as {BUNDLE}: {error}");
                }
            });
            match notification.show() {
                Ok(shown) => {
                    let _ = requests.send_blocking(Request::Shown(id, NO_ID));
                    shown.wait_for_action(|action| {
                        if action == DEFAULT_ACTION {
                            let _ = requests.send_blocking(Request::Open(opens));
                        }
                    });
                    let _ = requests.send_blocking(Request::Closed(id));
                }
                Err(error) => log::warn!("can't show a notification: {error}"),
            }
        });
    if let Err(error) = spawned {
        log::warn!("can't start a notification thread: {error}");
    }
}

/// Shows `badge` on the Dock icon, or no badge without one. Does nothing off the main thread.
pub(super) fn show_badge(badge: Option<&str>) {
    let Some(main_thread) = MainThreadMarker::new() else {
        return;
    };
    let badge = badge.map(NSString::from_str);
    NSApplication::sharedApplication(main_thread)
        .dockTile()
        .setBadgeLabel(badge.as_deref());
}

/// Runs `command` on the key window when that isn't the main window, which GPUI's always are: a
/// panel such as About takes the keys and leaves the window behind it main. Says whether it did.
pub(crate) fn panel_takes(command: WindowCommand) -> bool {
    let Some(main_thread) = MainThreadMarker::new() else {
        return false;
    };
    let app = NSApplication::sharedApplication(main_thread);
    let Some(panel) = app
        .keyWindow()
        .filter(|key| app.mainWindow().as_ref() != Some(key))
    else {
        return false;
    };
    match command {
        WindowCommand::Close => panel.performClose(None),
        WindowCommand::Minimize => panel.performMiniaturize(None),
        WindowCommand::Zoom => panel.performZoom(None),
    }
    true
}

/// Shows the system's About panel, or brings it to the front: the icon, name and version, and
/// [`ABOUT`]. Does nothing off the main thread.
#[allow(unsafe_code)]
pub(crate) fn show_about_panel() {
    let Some(main_thread) = MainThreadMarker::new() else {
        return;
    };
    let version = NSString::from_str(env!("CARGO_PKG_VERSION"));
    let about = NSString::from_str(ABOUT);
    // SAFETY: AppKit's own constants, set before the app runs.
    let (name_key, version_key, build_key) = unsafe {
        (
            NSAboutPanelOptionApplicationName,
            NSAboutPanelOptionApplicationVersion,
            NSAboutPanelOptionVersion,
        )
    };
    // AppKit has no constant for the copyright's key. An empty build number keeps the bundle's own out.
    let keys = [name_key, version_key, build_key, ns_string!("Copyright")];
    let values: [&AnyObject; 4] = [ns_string!("Merle"), &version, ns_string!(""), &about];
    let options = NSDictionary::from_slices(&keys, &values);
    // SAFETY: each of these options takes an `NSString`.
    unsafe {
        NSApplication::sharedApplication(main_thread).orderFrontStandardAboutPanelWithOptions(&options);
    }
}
