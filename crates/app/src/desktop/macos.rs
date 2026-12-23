//! Notifications through the macOS notification centre with notify-rust.

use std::sync::Once;

use async_channel::Sender;
use engine::Alert;
use notify_rust::Notification;

use super::{Request, target, text};

/// The bundle the installer makes (`package.metadata.packager` in crates/app/Cargo.toml): the
/// notification centre shows its name and icon. A build run outside it shows no notifications.
const BUNDLE: &str = "io.github.2002bishwajeet.merle";
/// What notify-rust reports for a click on the notification itself.
const DEFAULT_ACTION: &str = "default";
const DEFAULT_SOUND: &str = "NSUserNotificationDefaultSoundName";
/// The notification centre keeps its own list and offers no way to close one by id, so every
/// notification is shown under this one.
const NO_ID: u32 = 0;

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
