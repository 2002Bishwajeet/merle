//! The HTML another program copied with its text. On Linux, GPUI hands it over in the text's metadata
//! (`third_party/README.md`, #210); on macOS and Windows it gives the text alone, so this asks the system.

use gpui_kit::ClipboardItem;

/// What the HTML of copied text follows in the clipboard's metadata.
pub(super) const HTML: &str = "text/html,";

/// The HTML of the text in `item`, which the clipboard gave.
pub(super) fn copied_html(item: &ClipboardItem) -> Option<String> {
    match item.metadata() {
        Some(metadata) => metadata.strip_prefix(HTML).map(str::to_owned),
        None => item.text().and_then(|_| from_system()),
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
fn from_system() -> Option<String> {
    None
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
fn from_system() -> Option<String> {
    use objc2_app_kit::{NSPasteboard, NSPasteboardTypeHTML};

    // SAFETY: AppKit's own constant, set before the app runs.
    let html = unsafe { NSPasteboardTypeHTML };
    let copied = NSPasteboard::generalPasteboard().stringForType(html)?;
    Some(copied.to_string())
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn from_system() -> Option<String> {
    use windows::Win32::Foundation::HGLOBAL;
    use windows::Win32::System::DataExchange::{
        CloseClipboard, GetClipboardData, OpenClipboard, RegisterClipboardFormatW,
    };
    use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
    use windows::core::w;

    // SAFETY: the clipboard is closed again below, and its memory is read only while it is open and locked, within
    // its size.
    let copied = unsafe {
        OpenClipboard(None).ok()?;
        let copied = GetClipboardData(RegisterClipboardFormatW(w!("HTML Format")))
            .ok()
            .and_then(|data| {
                let memory = HGLOBAL(data.0);
                let start = GlobalLock(memory).cast::<u8>().cast_const();
                if start.is_null() {
                    return None;
                }
                let copied = std::slice::from_raw_parts(start, GlobalSize(memory)).to_vec();
                // Unlocking for the last time reports an error that isn't one.
                let _ = GlobalUnlock(memory);
                Some(copied)
            });
        let _ = CloseClipboard();
        copied?
    };
    fragment(&copied).map(str::to_owned)
}

/// What was copied, from Windows' `HTML Format`: lines that say at which bytes it starts and ends, then the page
/// around it.
#[cfg(any(windows, test))]
fn fragment(copied: &[u8]) -> Option<&str> {
    let at = |name: &str| {
        let head = copied.split(|&byte| byte == b'<').next()?;
        let lines = str::from_utf8(head).ok()?.lines();
        let mut values = lines.filter_map(|line| line.strip_prefix(name)?.strip_prefix(':'));
        values.next()?.trim().parse::<usize>().ok()
    };
    str::from_utf8(copied.get(at("StartFragment")?..at("EndFragment")?)?).ok()
}

#[cfg(test)]
mod tests {
    use super::fragment;

    #[test]
    fn windows_html_is_read_between_the_bytes_its_head_names() {
        let copied = "Version:0.9\r\nStartHTML:0000000105\r\nEndHTML:0000000183\r\nStartFragment:0000000141\r\n\
            EndFragment:0000000147\r\n<html>\r\n<body>\r\n<!--StartFragment--><b>é</b><!--EndFragment-->\r\n</body>\r\n</html>\0";
        let start = copied.find("<b>").unwrap();
        let end = copied.find("<!--EndFragment").unwrap();
        let copied = copied
            .replace("0000000141", &format!("{start:010}"))
            .replace("0000000147", &format!("{end:010}"));
        assert_eq!(fragment(copied.as_bytes()), Some("<b>é</b>"));
        assert_eq!(fragment(b"StartFragment:4\r\nEndFragment:900\r\n<b>"), None);
        assert_eq!(fragment(b"<b>StartFragment:1</b>"), None);
    }
}
