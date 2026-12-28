//! Whether the system shows times with 12 or 24 hours.

use std::sync::atomic::Ordering;

use gpui_kit::App;

/// Shows times as the system does. Call once at the start: the choice is read then.
pub fn follow_system_clock(cx: &mut App) {
    super::TWELVE_HOURS.store(twelve_hours(), Ordering::Relaxed);
    #[cfg(target_os = "linux")]
    if std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|desktop| desktop.contains("GNOME")) {
        cx.spawn(async |cx| match gnome_twelve_hours().await {
            Ok(twelve) => {
                super::TWELVE_HOURS.store(twelve, Ordering::Relaxed);
                cx.update(App::refresh_windows);
            }
            Err(error) => log::debug!("GNOME doesn't say which clock it shows: {error}"),
        })
        .detach();
    }
    #[cfg(not(target_os = "linux"))]
    let _ = cx;
}

/// What the locale of `LC_TIME` writes a time with: "%r" and "%I" have 12 hours.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn twelve_hours() -> bool {
    #[allow(unsafe_code)]
    // SAFETY: the locale is made from the environment and used and freed here only, once it isn't null, and
    // the text is read before that.
    unsafe {
        let locale = libc::newlocale(libc::LC_TIME_MASK, c"".as_ptr(), std::ptr::null_mut());
        if locale.is_null() {
            return false;
        }
        let format = libc::nl_langinfo_l(libc::T_FMT, locale);
        let format = std::ffi::CStr::from_ptr(format).to_string_lossy();
        let twelve = ["%r", "%I", "%l"].iter().any(|hours| format.contains(hours));
        libc::freelocale(locale);
        twelve
    }
}

/// GNOME keeps its own choice, which `LC_TIME` doesn't say.
#[cfg(target_os = "linux")]
async fn gnome_twelve_hours() -> zbus::Result<bool> {
    const PORTAL: &str = "org.freedesktop.portal.Desktop";
    let connection = zbus::Connection::session().await?;
    let reply = connection
        .call_method(
            Some(PORTAL),
            "/org/freedesktop/portal/desktop",
            Some("org.freedesktop.portal.Settings"),
            "ReadOne",
            &("org.gnome.desktop.interface", "clock-format"),
        )
        .await?;
    let format: zbus::OwnedVariant = reply.body().deserialize()?;
    Ok(<&str>::try_from(&*format)? == "12h")
}

/// The template `j` stands for the hours the user sees; `a` in what it becomes is AM or PM.
#[cfg(target_os = "macos")]
fn twelve_hours() -> bool {
    use objc2_foundation::{NSDateFormatter, NSLocale, NSString};

    let hours = NSString::from_str("j");
    let locale = NSLocale::currentLocale();
    NSDateFormatter::dateFormatFromTemplate_options_locale(&hours, 0, Some(&locale))
        .is_some_and(|format| format.to_string().contains('a'))
}

/// The short time of Settings › Region, as in "h:mm tt".
#[cfg(windows)]
fn twelve_hours() -> bool {
    windows_registry::CURRENT_USER
        .open(r"Control Panel\International")
        .and_then(|region| region.get_string("sShortTime"))
        .is_ok_and(|format| format.contains('h'))
}

#[cfg(not(any(all(target_os = "linux", target_env = "gnu"), target_os = "macos", windows)))]
fn twelve_hours() -> bool {
    false
}
