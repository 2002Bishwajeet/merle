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

/// Whether the `format` a system writes times in counts 12 hours: one for strftime by `%r`, `%I` or `%l`, any
/// other by an `h` or `K` that isn't text in quotes, as the one in "HH 'h' mm" is.
#[cfg(any(
    test,
    all(target_os = "linux", target_env = "gnu"),
    target_os = "macos",
    windows
))]
fn counts_twelve(format: &str) -> bool {
    match format.contains('%') {
        true => ["%r", "%I", "%l"].iter().any(|hours| format.contains(hours)),
        false => format
            .split('\'')
            .step_by(2)
            .any(|shown| shown.contains(['h', 'K'])),
    }
}

/// What the locale of `LC_TIME` writes a time with.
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
        let twelve = counts_twelve(&std::ffi::CStr::from_ptr(format).to_string_lossy());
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

/// The template `j` stands for the hours the user sees.
#[cfg(target_os = "macos")]
fn twelve_hours() -> bool {
    use objc2_foundation::{NSDateFormatter, NSLocale, NSString};

    let hours = NSString::from_str("j");
    let locale = NSLocale::currentLocale();
    NSDateFormatter::dateFormatFromTemplate_options_locale(&hours, 0, Some(&locale))
        .is_some_and(|format| counts_twelve(&format.to_string()))
}

/// The short time of Settings › Region, as in "h:mm tt".
#[cfg(windows)]
fn twelve_hours() -> bool {
    windows_registry::CURRENT_USER
        .open(r"Control Panel\International")
        .and_then(|region| region.get_string("sShortTime"))
        .is_ok_and(|format| counts_twelve(&format))
}

#[cfg(not(any(all(target_os = "linux", target_env = "gnu"), target_os = "macos", windows)))]
fn twelve_hours() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_systems_format_says_whether_it_counts_twelve_hours() {
        let twelve = ["%r", "%I:%M:%S %p", "%l:%M %P", "h:mm tt", "h a", "aK時"];
        let more = ["%T", "%H:%M:%S", "HH:mm", "HH 'h' mm", "HH 'h'", "H 'Uhr'", ""];
        assert_eq!(twelve.map(counts_twelve), [true; 6]);
        assert_eq!(more.map(counts_twelve), [false; 7]);
    }
}
