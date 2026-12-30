//! Toasts over WinRT, the notification-area icon with tray-icon, the pipe a second launch opens to
//! bring up this instance's window, and the print dialog, whose printer gets the pages the system's
//! PDF renderer draws.

use std::ops::Range;
use std::os::windows::fs::OpenOptionsExt as _;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Once};

use ::windows::Data::Pdf::{PdfDocument, PdfPage, PdfPageRenderOptions};
use ::windows::Data::Xml::Dom::XmlDocument;
use ::windows::Foundation::TypedEventHandler;
use ::windows::Storage::Streams::{DataReader, DataWriter, InMemoryRandomAccessStream};
use ::windows::UI::Notifications::{
    ToastDismissalReason, ToastDismissedEventArgs, ToastNotification, ToastNotificationManager,
};
use ::windows::Win32::Foundation::{E_FAIL, ERROR_CANCELLED, HWND};
use ::windows::Win32::Globalization::{GetLocaleInfoEx, LOCALE_IPAPERSIZE};
use ::windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteDC, GET_DEVICE_CAPS_INDEX, GetDeviceCaps,
    HALFTONE, HDC, LOGPIXELSX, LOGPIXELSY, PHYSICALHEIGHT, PHYSICALOFFSETX, PHYSICALOFFSETY, PHYSICALWIDTH,
    SRCCOPY, SetStretchBltMode, StretchDIBits,
};
use ::windows::Win32::Storage::Xps::{AbortDoc, DOCINFOW, EndDoc, EndPage, StartDocW, StartPage};
use ::windows::Win32::UI::Controls::Dialogs::{
    COMMON_DLG_ERRORS, CommDlgExtendedError, PD_HIDEPRINTTOFILE, PD_NOSELECTION, PD_PAGENUMS, PD_RETURNDC,
    PD_USEDEVMODECOPIESANDCOLLATE, PRINTDLGW, PrintDlgW,
};
use ::windows::core::{Error, HSTRING, IInspectable, Owned, PCWSTR};
use async_channel::Sender;
use gpui_kit::{App, Task, Window};
use image::{ImageFormat, RgbaImage};
use mail_render::{Bytes, Sheet};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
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

/// The most dots per inch a page is drawn with: about 35 MB for one of A4.
const MOST_DPI: i32 = 300;

static NEXT_TAG: AtomicU32 = AtomicU32::new(1);
static REGISTERED: Once = Once::new();

/// The paper of the user's region.
#[allow(unsafe_code)]
pub(super) fn paper() -> Sheet {
    let mut size = [0; 4];
    // SAFETY: a null name is the user's locale; the answer fits, or the call fails and leaves it be.
    unsafe { GetLocaleInfoEx(PCWSTR::null(), LOCALE_IPAPERSIZE, Some(&mut size)) };
    // `DMPAPER_LETTER`, as text.
    match size[..2] == [u16::from(b'1'), 0] {
        true => Sheet::LETTER,
        false => Sheet::A4,
    }
}

/// Shows the print dialog over `window` and prints `pdf`, both on a thread of their own.
pub(super) fn print(title: String, pdf: Bytes, window: &Window, cx: &mut App) -> Task<Result<(), String>> {
    let owner = match HasWindowHandle::window_handle(window).map(|handle| handle.as_raw()) {
        Ok(RawWindowHandle::Win32(handle)) => handle.hwnd.get(),
        _ => 0,
    };
    let (sender, answer) = async_channel::bounded(1);
    let spawned = std::thread::Builder::new().name("print".into()).spawn(move || {
        let printed = ask_and_print(&title, &pdf, owner);
        let _ = sender.send_blocking(printed);
    });
    cx.spawn(async move |_| {
        spawned.map_err(|error| error.to_string())?;
        answer
            .recv()
            .await
            .unwrap_or_else(|_| Err(text!("print.dialog_stopped").into()))
    })
}

/// Shows the print dialog over the window `owner`, 0 for none, then prints the pages asked for.
#[allow(unsafe_code)]
fn ask_and_print(title: &str, pdf: &[u8], owner: isize) -> Result<(), String> {
    let document = open_pdf(pdf).map_err(|error| error.message())?;
    let pages = document.PageCount().map_err(|error| error.message())?;
    let last = u16::try_from(pages).unwrap_or(u16::MAX);
    let mut dialog = PRINTDLGW {
        lStructSize: size_of::<PRINTDLGW>()
            .try_into()
            .map_err(|_| text!("print.dialog_closed"))?,
        hwndOwner: HWND(owner as _),
        Flags: PD_RETURNDC | PD_USEDEVMODECOPIESANDCOLLATE | PD_NOSELECTION | PD_HIDEPRINTTOFILE,
        nFromPage: 1,
        nToPage: last,
        nMinPage: 1,
        nMaxPage: last,
        nCopies: 1,
        ..PRINTDLGW::default()
    };
    // SAFETY: a filled in structure that outlives the call.
    let agreed = unsafe { PrintDlgW(&raw mut dialog) }.as_bool();
    // SAFETY: the dialog leaves both to its caller, or null, which freeing leaves alone.
    let _settings = unsafe { (Owned::new(dialog.hDevMode), Owned::new(dialog.hDevNames)) };
    if !agreed {
        // SAFETY: asks about the call just made on this thread.
        return match unsafe { CommDlgExtendedError() } {
            COMMON_DLG_ERRORS(0) => Ok(()),
            COMMON_DLG_ERRORS(code) => Err(text!("print.dialog_failed", code = format!("{code:#x}")).into()),
        };
    }
    let chosen = match dialog.Flags.contains(PD_PAGENUMS) {
        true => u32::from(dialog.nFromPage.max(1)) - 1..u32::from(dialog.nToPage).min(pages),
        false => 0..pages,
    };
    let printed = print_pages(title, &document, chosen, dialog.hDC);
    // SAFETY: the dialog made it for its caller, and nothing uses it after this.
    let _ = unsafe { DeleteDC(dialog.hDC) };
    match printed {
        // A printer that asks for more, as Microsoft Print to PDF does for a file name, was called off.
        Err(error) if error.code() == ERROR_CANCELLED.to_hresult() => Ok(()),
        printed => printed.map_err(|error| error.message()),
    }
}

fn open_pdf(pdf: &[u8]) -> ::windows::core::Result<PdfDocument> {
    let stream = InMemoryRandomAccessStream::new()?;
    let writer = DataWriter::CreateDataWriter(&stream)?;
    writer.WriteBytes(pdf)?;
    writer.StoreAsync()?.join()?;
    writer.DetachStream()?;
    stream.Seek(0)?;
    PdfDocument::LoadFromStreamAsync(&stream)?.join()
}

/// Prints `pages` of `document`, counted from 0, one at a time on `printer`.
#[allow(unsafe_code)]
fn print_pages(
    title: &str,
    document: &PdfDocument,
    pages: Range<u32>,
    printer: HDC,
) -> ::windows::core::Result<()> {
    let title = HSTRING::from(title);
    let job = DOCINFOW {
        cbSize: size_of::<DOCINFOW>().try_into().unwrap_or_default(),
        lpszDocName: PCWSTR(title.as_ptr()),
        ..DOCINFOW::default()
    };
    // SAFETY: `printer` is open and `title` outlives the call, as in all the calls below.
    started(unsafe { StartDocW(printer, &raw const job) })?;
    for index in pages {
        let printed = print_page(document, index, printer);
        if printed.is_err() {
            // SAFETY: ends the job started above.
            unsafe { AbortDoc(printer) };
            return printed;
        }
    }
    // SAFETY: ends the job started above.
    started(unsafe { EndDoc(printer) })
}

/// The last error of this thread unless a printing call returned more than 0.
fn started(answer: i32) -> ::windows::core::Result<()> {
    match answer > 0 {
        true => Ok(()),
        false => Err(Error::from_thread()),
    }
}

/// Prints page `index` in the middle of the paper, made smaller when it doesn't fit.
#[allow(unsafe_code)]
fn print_page(document: &PdfDocument, index: u32, printer: HDC) -> ::windows::core::Result<()> {
    // SAFETY: `printer` is open.
    let about = |what: GET_DEVICE_CAPS_INDEX| unsafe { GetDeviceCaps(Some(printer), what) };
    let page = document.GetPage(index)?;
    let size = page.Size()?;
    // In dots of the printer; a page's size is in 1/96 inch.
    let full = (
        f64::from(size.Width) / 96. * f64::from(about(LOGPIXELSX)),
        f64::from(size.Height) / 96. * f64::from(about(LOGPIXELSY)),
    );
    let paper = (about(PHYSICALWIDTH), about(PHYSICALHEIGHT));
    let scale = (f64::from(paper.0) / full.0)
        .min(f64::from(paper.1) / full.1)
        .min(1.);
    let (width, height) = (dots(full.0 * scale), dots(full.1 * scale));
    let detail = (f64::from(MOST_DPI) / f64::from(about(LOGPIXELSX).max(1))).min(1.);
    let picture = draw(&page, dots(f64::from(width) * detail).unsigned_abs())?;
    page.Close()?;
    let side = |pixels: u32| i32::try_from(pixels).unwrap_or(i32::MAX);
    let (columns, rows) = (side(picture.width()), side(picture.height()));
    let format = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>().try_into().unwrap_or_default(),
            biWidth: columns,
            biHeight: rows,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..BITMAPINFOHEADER::default()
        },
        ..BITMAPINFO::default()
    };
    // SAFETY: `picture` holds `rows` rows of `columns` pixels of 4 bytes, as `format` says.
    unsafe {
        started(StartPage(printer))?;
        SetStretchBltMode(printer, HALFTONE);
        started(StretchDIBits(
            printer,
            (paper.0 - width) / 2 - about(PHYSICALOFFSETX),
            (paper.1 - height) / 2 - about(PHYSICALOFFSETY),
            width,
            height,
            0,
            0,
            columns,
            rows,
            Some(picture.as_ptr().cast()),
            &raw const format,
            DIB_RGB_COLORS,
            SRCCOPY,
        ))?;
        started(EndPage(printer))
    }
}

/// `length` in whole dots, at least one and within `i32`, where the cast can only round.
fn dots(length: f64) -> i32 {
    length.clamp(1., f64::from(i32::MAX)) as i32
}

/// `page`, `width` pixels wide, as GDI takes it: the last row first, each pixel blue, green, red.
fn draw(page: &PdfPage, width: u32) -> ::windows::core::Result<RgbaImage> {
    let options = PdfPageRenderOptions::new()?;
    options.SetDestinationWidth(width)?;
    // Else a high contrast theme prints white on black.
    options.SetIsIgnoringHighContrast(true)?;
    let stream = InMemoryRandomAccessStream::new()?;
    page.RenderWithOptionsToStreamAsync(&stream, &options)?.join()?;
    let length = u32::try_from(stream.Size()?).map_err(|_| Error::empty())?;
    let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0)?)?;
    reader.LoadAsync(length)?.join()?;
    let mut png = vec![0; usize::try_from(length).map_err(|_| Error::empty())?];
    reader.ReadBytes(&mut png)?;
    let mut picture = image::load_from_memory_with_format(&png, ImageFormat::Png)
        .map_err(|error| Error::new(E_FAIL, error.to_string()))?
        .into_rgba8();
    image::imageops::flip_vertical_in_place(&mut picture);
    for pixel in picture.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Ok(picture)
}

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
    open: MenuItem,
    quiet: CheckMenuItem,
    pause: MenuItem,
    keep_running: CheckMenuItem,
    quit: MenuItem,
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
        let open = MenuItem::with_id(OPEN, "", true, None);
        let quiet = CheckMenuItem::with_id(QUIET, "", true, false, None);
        let pause = MenuItem::with_id(PAUSE, "", true, None);
        let keep_running = CheckMenuItem::with_id(KEEP_RUNNING, "", true, true, None);
        let quit = MenuItem::with_id(QUIT, "", true, None);
        let menu = Menu::with_items(&[
            &open,
            &PredefinedMenuItem::separator(),
            &quiet,
            &pause,
            &keep_running,
            &PredefinedMenuItem::separator(),
            &quit,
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
            open,
            quiet,
            pause,
            keep_running,
            quit,
            switches,
        })
    }

    pub(super) fn show(&self, state: TrayState) {
        self.switches.quiet.store(state.quiet, Ordering::Relaxed);
        self.switches.paused.store(state.paused, Ordering::Relaxed);
        self.switches
            .keep_running
            .store(state.keep_running, Ordering::Relaxed);
        self.open.set_text(text!("tray.open"));
        self.quiet.set_text(text!("tray.do_not_disturb"));
        self.keep_running.set_text(text!("tray.keep_running"));
        self.quit.set_text(text!("tray.quit"));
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
