//! Notifications through the macOS notification centre with notify-rust, the user's permission for
//! them, the Dock badge, the About panel, and the print panel with PDFKit.

use std::ptr::NonNull;
use std::sync::Once;

use async_channel::Sender;
use block2::RcBlock;
use gpui_kit::{App, Task, Window};
use mail_render::{Bytes, Sheet};
use notify_rust::Notification;
use objc2::runtime::{AnyObject, Bool};
use objc2::{AnyThread as _, MainThreadMarker};
use objc2_app_kit::{
    NSAboutPanelOptionApplicationName, NSAboutPanelOptionApplicationVersion, NSAboutPanelOptionVersion,
    NSApplication, NSPrintInfo,
};
use objc2_foundation::{NSCopying as _, NSData, NSDictionary, NSError, NSString, ns_string};
use objc2_pdf_kit::{PDFDocument, PDFPrintScalingMode};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNAuthorizationStatus, UNNotificationSetting, UNNotificationSettings,
    UNUserNotificationCenter,
};

use super::{BUNDLE, Notice, Request, denied};
use crate::menu::WindowCommand;

/// What notify-rust reports for a click on the notification itself.
const DEFAULT_ACTION: &str = "default";
const DEFAULT_SOUND: &str = "NSUserNotificationDefaultSoundName";
/// The notification centre keeps its own list and offers no way to close one by id, so every
/// notification is shown under this one.
const NO_ID: u32 = 0;

const COPYRIGHT: &str = "© 2026 Merle contributors · AGPL-3.0-or-later";

static APPLICATION: Once = Once::new();

/// Shows `notice` from a thread of its own, which waits for a click until the notification goes.
pub(super) fn show(notice: Notice, requests: Sender<Request>) {
    let Notice { id, opens, .. } = notice;
    let mut notification = Notification::new();
    notification.summary(&notice.title).body(&notice.body);
    if notice.sound {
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
                            let _ = requests.send_blocking(opens);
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

/// Asks for alerts, sounds and badges together, logs what is refused, and sends
/// [`Request::Answered`] once there is an answer. macOS puts the question to the user the first time
/// only. It may wait on the system's service, so not for the UI thread, and it aborts outside an
/// app bundle.
#[allow(unsafe_code)]
pub(super) fn ask_permission(requests: Sender<Request>) {
    let answered = RcBlock::new(move |granted: Bool, error: *mut NSError| {
        // SAFETY: null, or an error that lives as long as this call.
        if let Some(error) = unsafe { error.as_ref() } {
            log::warn!(
                "macOS doesn't let Merle show notifications or a number on its icon: {}",
                error.localizedDescription()
            );
            let _ = requests.try_send(Request::Answered);
            return;
        }
        let requests = requests.clone();
        let settings = RcBlock::new(move |settings: NonNull<UNNotificationSettings>| {
            // SAFETY: the settings live as long as this call.
            let badge = unsafe { settings.as_ref() }.badgeSetting();
            if let Some(line) = denied(granted.as_bool(), badge == UNNotificationSetting::Enabled) {
                log::warn!("{line}");
            }
            let _ = requests.try_send(Request::Answered);
        });
        UNUserNotificationCenter::currentNotificationCenter()
            .getNotificationSettingsWithCompletionHandler(&settings);
    });
    UNUserNotificationCenter::currentNotificationCenter().requestAuthorizationWithOptions_completionHandler(
        UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound | UNAuthorizationOptions::Badge,
        &answered,
    );
}

/// Answers whether the user lets Merle show notifications, or `None` before they were asked. As with
/// [`ask_permission`], not for the UI thread nor outside an app bundle.
#[allow(unsafe_code)]
pub(super) fn allowed(answer: Sender<Option<bool>>) {
    let settings = RcBlock::new(move |settings: NonNull<UNNotificationSettings>| {
        // SAFETY: the settings live as long as this call.
        let status = unsafe { settings.as_ref() }.authorizationStatus();
        let asked = status != UNAuthorizationStatus::NotDetermined;
        let _ = answer.try_send(asked.then_some(status != UNAuthorizationStatus::Denied));
    });
    UNUserNotificationCenter::currentNotificationCenter()
        .getNotificationSettingsWithCompletionHandler(&settings);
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

/// Whether a window is in the Dock.
pub(crate) fn any_window_miniaturized() -> bool {
    MainThreadMarker::new().is_some_and(|main_thread| {
        let windows = NSApplication::sharedApplication(main_thread).windows();
        windows.to_vec().iter().any(|window| window.isMiniaturized())
    })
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

/// The paper of the user's default printer.
pub(super) fn paper() -> Sheet {
    let paper = NSPrintInfo::sharedPrintInfo().paperSize();
    // The nearest of the two, as printers say a point more or less.
    match (paper.height - 792.).abs() < (paper.height - 842.).abs() {
        true => Sheet::LETTER,
        false => Sheet::A4,
    }
}

/// Shows the system's print panel for `pdf` over the main window. The pages reach the printer from
/// memory.
pub(super) fn print(title: String, pdf: Bytes, _: &Window, cx: &mut App) -> Task<Result<(), String>> {
    // From a task, as the panel draws the window again, which GPUI can't while it runs this.
    cx.spawn(async move |_| show_print_panel(&title, &pdf))
}

#[allow(unsafe_code)]
fn show_print_panel(title: &str, pdf: &[u8]) -> Result<(), String> {
    let not_ready = || String::from(text!("print.macos_cant"));
    let main_thread = MainThreadMarker::new().ok_or_else(not_ready)?;
    let info = NSPrintInfo::sharedPrintInfo().copy();
    info.setTopMargin(0.);
    info.setBottomMargin(0.);
    info.setLeftMargin(0.);
    info.setRightMargin(0.);
    // SAFETY: the data is a whole PDF that PDFKit copies.
    let document = unsafe { PDFDocument::initWithData(PDFDocument::alloc(), &NSData::with_bytes(pdf)) }
        .ok_or_else(not_ready)?;
    // SAFETY: on the main thread, with a print info of its own.
    let operation = unsafe {
        document.printOperationForPrintInfo_scalingMode_autoRotate(
            Some(&info),
            PDFPrintScalingMode::PageScaleDownToFit,
            true,
            main_thread,
        )
    }
    .ok_or_else(not_ready)?;
    operation.setJobTitle(Some(&NSString::from_str(title)));
    match NSApplication::sharedApplication(main_thread).mainWindow() {
        // SAFETY: without a delegate there is no selector to call and no context to keep alive.
        Some(window) => unsafe {
            operation.runOperationModalForWindow_delegate_didRunSelector_contextInfo(
                &window,
                None,
                None,
                std::ptr::null_mut(),
            );
        },
        None => {
            operation.runOperation();
        }
    }
    Ok(())
}

/// Shows the system's About panel, or brings it to the front: the icon, name and version, and
/// [`COPYRIGHT`] under the tagline. Does nothing off the main thread.
#[allow(unsafe_code)]
pub(crate) fn show_about_panel() {
    let Some(main_thread) = MainThreadMarker::new() else {
        return;
    };
    let version = NSString::from_str(env!("CARGO_PKG_VERSION"));
    let about = NSString::from_str(&format!("{}\n{COPYRIGHT}", text!("about.tagline")));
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
