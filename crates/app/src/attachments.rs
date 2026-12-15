//! A message's attachments as the reader lists them, the images its HTML shows, and the files
//! they are saved or opened from. Nothing is downloaded until asked: a part the engine left on the
//! server is listed by name and size only.

use std::io::{BufRead, Cursor, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::RenderImage;
use gpui_kit::assets::IconName;
use image::{Frame, RgbaImage};
use mail_mime::{Attachment, ParsedMessage, SanitizedHtml, TransferDecoder, TransferEncoding};
use mail_render::Bytes;

use crate::compose::format_size;
use crate::thumbnail::thumbnail;

/// The side, in physical pixels, a preview is decoded to fit: a reader tile at scale 2.
pub const THUMBNAIL: u32 = 208;
/// The most previews decoded for one message; the rest are listed with an icon.
const THUMBNAILS: usize = 16;
/// The most bytes of inline images left on the server fetched to show a message's body.
const INLINE_ON_DEMAND: usize = 16 << 20;
/// The most encoded bytes of stored inline images held decoded for a message's body, in all; the
/// ones past it are listed and previewed from their stored content instead.
const INLINE_HELD: usize = 16 << 20;

/// What the reader shows of a message's attachments.
#[derive(Debug, Clone, Default)]
pub struct Attachments {
    /// Listed under the header, the images the HTML body shows last.
    pub files: Vec<File>,
    /// What each `attachment:N` URL of the body loads: an inline image's bytes, once here.
    pub images: Arc<[Option<Bytes>]>,
}

#[derive(Debug, Clone)]
pub struct File {
    pub attachment: Attachment,
    /// What `attachment:N` URLs of the HTML body load it as, by N, when the body shows it: it is
    /// then listed only while the body isn't laid out as sent.
    pub inline: Option<usize>,
    pub preview: Option<Arc<RenderImage>>,
}

impl File {
    pub fn is_image(&self) -> bool {
        self.attachment.content_type.starts_with("image/")
    }

    pub fn name(&self) -> String {
        sanitize_filename(self.attachment.name.as_deref().unwrap_or_default())
    }

    /// Its type and size, e.g. "PNG · 2 KB".
    pub fn description(&self) -> String {
        let kind = self
            .attachment
            .name
            .as_deref()
            .and_then(|name| Path::new(name).extension()?.to_str())
            .map(str::to_ascii_uppercase)
            .unwrap_or_else(|| self.attachment.content_type.clone());
        format!("{kind} · {}", format_size(self.attachment.size as u64))
    }

    pub fn icon(&self) -> IconName {
        let content_type = self.attachment.content_type.as_str();
        if self.is_image() {
            IconName::FileImage
        } else if content_type.contains("zip") || content_type.contains("compressed") {
            IconName::FileArchive
        } else if content_type.starts_with("text/") || content_type == "application/pdf" {
            IconName::FileText
        } else {
            IconName::File
        }
    }

    /// Whether the system's default app may be handed it: opening a program or script would run
    /// it rather than show it.
    pub fn opens(&self) -> bool {
        !is_executable(
            self.attachment.name.as_deref().unwrap_or_default(),
            &self.attachment.content_type,
        )
    }
}

impl Attachments {
    /// The attachments of `message`, parsed from `raw`, without previews, and the bytes of the
    /// inline images it holds.
    pub fn read(raw: &[u8], message: &ParsedMessage, html: Option<&SanitizedHtml>) -> Attachments {
        let inline = html.map(|html| html.inline.as_slice()).unwrap_or_default();
        let mut images = vec![None; message.attachments.len()];
        let mut held = 0;
        for &index in inline {
            let Some(attachment) = message.attachments.get(index).filter(|a| a.stored) else {
                continue;
            };
            let Some(encoded) = raw
                .get(attachment.body.clone())
                .filter(|encoded| held + encoded.len() <= INLINE_HELD)
            else {
                continue;
            };
            held += encoded.len();
            let mut decoded = Vec::with_capacity(match attachment.encoding {
                TransferEncoding::Base64 => encoded.len() / 4 * 3 + 3,
                _ => encoded.len(),
            });
            TransferDecoder::new(attachment.encoding).decode(encoded, &mut decoded);
            decoded.shrink_to_fit();
            images[index] = Some(Bytes::from(decoded));
        }
        let (mut files, inline): (Vec<File>, Vec<File>) = message
            .attachments
            .iter()
            .enumerate()
            .map(|(index, attachment)| File {
                attachment: attachment.clone(),
                inline: inline.contains(&index).then_some(index),
                preview: None,
            })
            .partition(|file| file.inline.is_none());
        files.extend(inline);
        Attachments {
            files,
            images: images.into(),
        }
    }

    /// The inline images left on the server, up to [`INLINE_ON_DEMAND`] bytes in all, to fetch for
    /// the body: by index in `files`.
    pub fn to_fetch(&self) -> Vec<(usize, Attachment)> {
        let mut bytes = 0;
        self.files
            .iter()
            .enumerate()
            .filter(|(_, file)| file.inline.is_some() && !file.attachment.stored)
            .take_while(|(_, file)| {
                bytes += file.attachment.size;
                bytes <= INLINE_ON_DEMAND
            })
            .map(|(index, file)| (index, file.attachment.clone()))
            .collect()
    }

    /// Takes in the inline images [`to_fetch`](Self::to_fetch) asked for, by index in `files`,
    /// for the body to show.
    pub fn fetched(&mut self, images: Vec<(usize, Bytes)>) {
        let mut all = self.images.to_vec();
        for (index, bytes) in images {
            if let Some(n) = self.files.get(index).and_then(|file| file.inline) {
                all[n] = Some(bytes);
            }
        }
        self.images = all.into();
    }

    /// The parts of up to [`THUMBNAILS`] stored image attachments to preview, by index in
    /// `files`: inline ones too, for when the body isn't laid out and they are listed instead.
    pub fn to_preview(&self) -> Vec<(usize, Attachment)> {
        self.files
            .iter()
            .enumerate()
            .filter(|(_, file)| file.is_image() && file.attachment.stored)
            .take(THUMBNAILS)
            .map(|(index, file)| (index, file.attachment.clone()))
            .collect()
    }
}

/// Previews of the parts of `raw` [`Attachments::to_preview`] picked, by the same index. Decodes
/// images: call it off the UI thread.
pub fn previews(raw: &[u8], wanted: &[(usize, Attachment)]) -> Vec<(usize, Arc<RenderImage>)> {
    wanted
        .iter()
        .filter_map(|(index, attachment)| {
            let encoded = raw.get(attachment.body.clone())?;
            Some((*index, preview(Decoded::new(attachment.encoding, encoded))?))
        })
        .collect()
}

/// How much of a part's transfer encoding [`Decoded`] decodes at a time.
const ENCODED_CHUNK: usize = 64 << 10;

/// A part's content decoded as it is read, a chunk at a time, so a 20 MB photo is never held
/// whole beside the message it came from. Seeking back decodes from the start again.
struct Decoded<'a> {
    encoding: TransferEncoding,
    encoded: &'a [u8],
    next: usize,
    decoder: TransferDecoder,
    chunk: Vec<u8>,
    at: usize,
    chunk_start: u64,
}

impl<'a> Decoded<'a> {
    fn new(encoding: TransferEncoding, encoded: &'a [u8]) -> Self {
        Self {
            encoding,
            encoded,
            next: 0,
            decoder: TransferDecoder::new(encoding),
            chunk: Vec::new(),
            at: 0,
            chunk_start: 0,
        }
    }

    fn position(&self) -> u64 {
        self.chunk_start + self.at as u64
    }
}

impl Read for Decoded<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let available = self.fill_buf()?;
        let n = available.len().min(buf.len());
        buf[..n].copy_from_slice(&available[..n]);
        self.consume(n);
        Ok(n)
    }
}

impl BufRead for Decoded<'_> {
    fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
        while self.at >= self.chunk.len() && self.next < self.encoded.len() {
            self.chunk_start += self.chunk.len() as u64;
            self.chunk.clear();
            self.at = 0;
            let end = (self.next + ENCODED_CHUNK).min(self.encoded.len());
            self.decoder
                .decode(&self.encoded[self.next..end], &mut self.chunk);
            self.next = end;
        }
        Ok(&self.chunk[self.at..])
    }

    fn consume(&mut self, amount: usize) {
        self.at = (self.at + amount).min(self.chunk.len());
    }
}

impl Seek for Decoded<'_> {
    fn seek(&mut self, from: SeekFrom) -> std::io::Result<u64> {
        let target = match from {
            SeekFrom::Start(at) => Some(at),
            SeekFrom::Current(by) => self.position().checked_add_signed(by),
            SeekFrom::End(_) => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::Unsupported,
                    "the decoded length isn't known before reading it",
                ));
            }
        }
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "seek before the start"))?;
        if target < self.chunk_start {
            *self = Self::new(self.encoding, self.encoded);
        }
        if let Ok(within) = usize::try_from(target - self.chunk_start) {
            self.at = within.min(self.chunk.len());
        }
        while self.position() < target {
            let skip = self.fill_buf()?.len();
            if skip == 0 {
                break;
            }
            let wanted = usize::try_from(target - self.position()).unwrap_or(usize::MAX);
            self.consume(skip.min(wanted));
        }
        Ok(self.position())
    }
}

/// The inline images fetched for [`Attachments::to_fetch`], for [`Attachments::fetched`], and
/// the previews of as many as [`THUMBNAILS`] leaves after the `previewed` that
/// [`Attachments::to_preview`] picked, by the same index. Decodes images: call it off the UI
/// thread.
pub fn fetched_images(fetched: Vec<(usize, Vec<u8>)>, previewed: usize) -> FetchedImages {
    let previews = fetched
        .iter()
        .take(THUMBNAILS.saturating_sub(previewed))
        .filter_map(|(index, image)| Some((*index, preview(Cursor::new(image))?)))
        .collect();
    let images = fetched
        .into_iter()
        .map(|(index, image)| (index, Bytes::from(image)))
        .collect();
    (images, previews)
}

pub type FetchedImages = (Vec<(usize, Bytes)>, Vec<(usize, Arc<RenderImage>)>);

/// An image decoded to fit a reader tile, as GPUI draws it.
pub fn preview(source: impl std::io::BufRead + std::io::Seek) -> Option<Arc<RenderImage>> {
    thumbnail(source, THUMBNAIL).map(render_image)
}

/// `image` as GPUI draws it: GPUI's images are BGRA.
pub fn render_image(mut image: RgbaImage) -> Arc<RenderImage> {
    for pixel in image.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Arc::new(RenderImage::new([Frame::new(image)]))
}

/// Where the save dialog starts.
pub fn download_dir() -> PathBuf {
    dirs::download_dir().or_else(dirs::home_dir).unwrap_or_default()
}

/// A directory only this user can read, removed with everything staged in it when dropped.
pub fn staging() -> std::io::Result<tempfile::TempDir> {
    private_dir().prefix("rust-mail-").tempdir()
}

/// A path for `name` in a new directory under `staging`, for the system's default app to open: a
/// shared, guessable path would let another local user read it or swap it.
pub fn staged(staging: &Path, name: &str) -> std::io::Result<PathBuf> {
    let directory = private_dir().tempdir_in(staging)?.keep();
    Ok(directory.join(sanitize_filename(name)))
}

/// tempfile creates directories with the umask's permissions, often readable by everyone.
fn private_dir() -> tempfile::Builder<'static, 'static> {
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    builder
}

// Adapted from Aviary's `src/ui/attachments.rs` (`sanitize_filename_for`,
// `is_executable_attachment`, Apache-2.0), see THIRD_PARTY_NOTICES.md.

/// `name` made safe to save under: no path separators, control or bidirectional formatting
/// characters (U+202E shows `invoice\u{202E}fdp.exe` as "invoiceexe.pdf"), and on Windows none
/// of its forbidden characters, device names or trailing dots and spaces.
pub fn sanitize_filename(name: &str) -> String {
    sanitize_filename_for(name, cfg!(windows))
}

fn sanitize_filename_for(name: &str, windows: bool) -> String {
    let mut cleaned: String = name
        .chars()
        .filter(|&character| !is_invisible_or_control(character))
        .map(|character| {
            let forbidden_on_windows = matches!(character, '<' | '>' | '"' | '|' | '?' | '*');
            if matches!(character, '/' | '\\' | ':') || (windows && forbidden_on_windows) {
                '_'
            } else {
                character
            }
        })
        .collect();
    if windows {
        let trimmed = cleaned.trim_end_matches(['.', ' ']).len();
        cleaned.truncate(trimmed);
        if is_reserved_windows_name(&cleaned) {
            cleaned.insert(0, '_');
        }
    }
    if cleaned.trim().is_empty() || cleaned == "." || cleaned == ".." {
        "attachment".to_owned()
    } else {
        cleaned
    }
}

fn is_invisible_or_control(character: char) -> bool {
    character.is_control()
        || matches!(
            character,
            '\u{200E}' | '\u{200F}' | '\u{061C}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
        )
}

/// `CON`, `NUL.txt`, `com1.tar.gz`: Windows opens a device under these names, whatever the
/// extension or case.
fn is_reserved_windows_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).trim_end_matches(' ');
    let upper = stem.to_ascii_uppercase();
    matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((upper.starts_with("COM") || upper.starts_with("LPT"))
            && upper.len() == 4
            && matches!(upper.as_bytes()[3], b'1'..=b'9'))
}

/// What a double click runs, installs, mounts or interprets rather than shows, macro documents
/// included.
const EXECUTABLE_EXTENSIONS: &[&str] = &[
    "exe",
    "com",
    "bat",
    "cmd",
    "msi",
    "msp",
    "mst",
    "scr",
    "pif",
    "cpl",
    "hta",
    "js",
    "jse",
    "vbs",
    "vbe",
    "wsf",
    "wsc",
    "wsh",
    "ps1",
    "ps1xml",
    "psc1",
    "psd1",
    "psm1",
    "msc",
    "lnk",
    "url",
    "inf",
    "reg",
    "scf",
    "chm",
    "gadget",
    "application",
    "appref-ms",
    "settingcontent-ms",
    "library-ms",
    "search-ms",
    "appx",
    "appxbundle",
    "msix",
    "msixbundle",
    "jar",
    "py",
    "pyw",
    "pl",
    "app",
    "command",
    "tool",
    "workflow",
    "sh",
    "bash",
    "csh",
    "ksh",
    "zsh",
    "run",
    "bin",
    "appimage",
    "desktop",
    "deb",
    "rpm",
    "snap",
    "flatpakref",
    "pkg",
    "mpkg",
    "dmg",
    "iso",
    "img",
    "vhd",
    "vhdx",
    "xll",
    "xla",
    "xlam",
    "docm",
    "dotm",
    "xlsm",
    "xltm",
    "xlsb",
    "pptm",
    "potm",
    "ppam",
    "ppsm",
    "sldm",
];

/// Program types, for a file whose name says nothing.
const EXECUTABLE_TYPES: &[&str] = &[
    "application/x-msdownload",
    "application/x-dosexec",
    "application/x-executable",
    "application/x-msi",
    "application/x-ms-installer",
    "application/x-sh",
    "application/x-shellscript",
    "application/x-apple-diskimage",
    "application/java-archive",
    "application/hta",
    "application/x-ms-shortcut",
    "application/vnd.microsoft.portable-executable",
];

/// Read from the name cleaned by Windows rules on every platform: Windows runs `virus.exe.` as
/// `virus.exe`.
fn is_executable(name: &str, content_type: &str) -> bool {
    let cleaned = sanitize_filename_for(name, true);
    let extension = Path::new(&cleaned)
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase);
    extension
        .as_deref()
        .is_some_and(|extension| EXECUTABLE_EXTENSIONS.contains(&extension))
        || EXECUTABLE_TYPES
            .iter()
            .any(|candidate| candidate.eq_ignore_ascii_case(content_type))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG_1X1: &str =
        "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";

    fn newsletter() -> Vec<u8> {
        format!(
            "From: a@example.com\r\nSubject: Photos\r\nMIME-Version: 1.0\r\n\
             Content-Type: multipart/mixed; boundary=\"m\"\r\n\r\n\
             --m\r\nContent-Type: multipart/related; boundary=\"r\"\r\n\r\n\
             --r\r\nContent-Type: text/html\r\n\r\n<p>Hi</p><img src=\"cid:logo\">\r\n\
             --r\r\nContent-Type: image/png\r\nContent-ID: <logo>\r\nContent-Transfer-Encoding: base64\r\n\r\n{PNG_1X1}\r\n\
             --r--\r\n\
             --m\r\nContent-Type: image/png; name=\"photo.png\"\r\nContent-Disposition: attachment; filename=\"photo.png\"\r\n\
             Content-Transfer-Encoding: base64\r\n\r\n{PNG_1X1}\r\n\
             --m\r\nContent-Type: application/pdf; name=\"agenda.pdf\"\r\nContent-Disposition: attachment; filename=\"agenda.pdf\"\r\n\r\n%PDF-1.4\r\n\
             --m--\r\n"
        )
        .into_bytes()
    }

    fn read(raw: &[u8]) -> Attachments {
        let message = mail_mime::parse(raw);
        let html =
            mail_mime::sanitize_html(message.html.as_deref().unwrap_or_default(), &message.attachments);
        Attachments::read(raw, &message, Some(&html))
    }

    #[test]
    fn an_image_the_body_shows_is_loaded_for_it_and_listed_last_as_inline() {
        let attachments = read(&newsletter());
        let listed: Vec<_> = attachments
            .files
            .iter()
            .map(|file| (file.name(), file.inline.is_some()))
            .collect();
        let expected = [("photo.png", false), ("agenda.pdf", false), ("attachment", true)]
            .map(|(name, inline)| (name.to_owned(), inline));
        assert_eq!(listed, expected);
        assert!(
            attachments.images[0]
                .as_ref()
                .is_some_and(|png| png.starts_with(b"\x89PNG"))
        );
        assert_eq!(attachments.images[1..], [None, None]);
    }

    #[test]
    fn inline_images_left_on_the_server_are_fetched_for_the_body() {
        let raw = newsletter();
        let mut message = mail_mime::parse(&raw);
        message.attachments[0].stored = false;
        let html =
            mail_mime::sanitize_html(message.html.as_deref().unwrap_or_default(), &message.attachments);
        let mut attachments = Attachments::read(&raw, &message, Some(&html));
        let wanted: Vec<_> = attachments
            .to_fetch()
            .into_iter()
            .map(|(index, attachment)| (index, attachment.part))
            .collect();
        let before = attachments.images[0].clone();
        attachments.fetched(vec![(2, Bytes::from_static(b"png"))]);
        assert_eq!(
            (wanted, before, attachments.images[0].as_deref()),
            (vec![(2, vec![1, 2])], None, Some(&b"png"[..]))
        );
    }

    #[test]
    fn inline_images_past_the_limit_are_not_fetched() {
        let raw = newsletter();
        let mut message = mail_mime::parse(&raw);
        message.attachments[0].stored = false;
        message.attachments[0].size = INLINE_ON_DEMAND + 1;
        let html =
            mail_mime::sanitize_html(message.html.as_deref().unwrap_or_default(), &message.attachments);
        assert!(
            Attachments::read(&raw, &message, Some(&html))
                .to_fetch()
                .is_empty()
        );
    }

    #[test]
    fn stored_images_inline_ones_included_are_previewed() {
        let raw = newsletter();
        let attachments = read(&raw);
        let previews: Vec<_> = previews(&raw, &attachments.to_preview())
            .into_iter()
            .map(|(index, image)| {
                let size = image.size(0);
                (index, (size.width.0, size.height.0))
            })
            .collect();
        assert_eq!(previews, [(0, (1, 1)), (2, (1, 1))]);
    }

    #[test]
    fn fetched_inline_images_are_previewed_only_up_to_the_limit_with_those_already_previewed() {
        let png = mail_mime::part_content(&newsletter(), &[2]).unwrap();
        let fetched: Vec<_> = (0..40).map(|index| (index, png.clone())).collect();
        let previews = |previewed| fetched_images(fetched.clone(), previewed).1.len();
        assert_eq!((previews(0), previews(10), previews(20)), (16, 6, 0));
    }

    #[test]
    fn stored_inline_images_are_held_for_the_body_up_to_a_total_limit() {
        let filler = base64_of(&vec![7u8; INLINE_HELD]);
        let raw = [
            &b"Subject: Big\r\nMIME-Version: 1.0\r\nContent-Type: multipart/related; boundary=\"r\"\r\n\r\n\
            --r\r\nContent-Type: text/html\r\n\r\n<img src=\"cid:big\">\r\n\
            --r\r\nContent-Type: image/png\r\nContent-ID: <big>\r\nContent-Transfer-Encoding: base64\r\n\r\n"
                [..],
            &filler,
            b"\r\n--r--\r\n",
        ]
        .concat();
        let attachments = read(&raw);
        assert_eq!(attachments.files.len(), 1);
        assert!(attachments.files[0].inline.is_some());
        assert_eq!(attachments.images[..], [None]);

        let small = base64_of(&vec![7u8; 3 << 20]);
        let raw = [
            &b"Subject: Big\r\nMIME-Version: 1.0\r\nContent-Type: multipart/related; boundary=\"r\"\r\n\r\n\
            --r\r\nContent-Type: text/html\r\n\r\n<img src=\"cid:big\">\r\n\
            --r\r\nContent-Type: image/png\r\nContent-ID: <big>\r\nContent-Transfer-Encoding: base64\r\n\r\n"
                [..],
            &small,
            b"\r\n--r--\r\n",
        ]
        .concat();
        assert_eq!(read(&raw).images[0].as_ref().map(|image| image.len()), Some(3 << 20));
    }

    #[test]
    fn a_multi_megabyte_stored_jpeg_previews_at_thumbnail_size() {
        let mut seed = 1u32;
        let image = image::RgbImage::from_fn(1600, 1600, |_, _| {
            let mut next = || {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                u8::try_from(seed >> 24).unwrap()
            };
            image::Rgb([next(), next(), next()])
        });
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 95)
            .encode_image(&image)
            .unwrap();
        assert!(jpeg.len() > 2 << 20);
        let raw = [
            &b"Subject: Photo\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"m\"\r\n\r\n\
            --m\r\nContent-Type: text/plain\r\n\r\nHi\r\n\
            --m\r\nContent-Type: image/jpeg; name=\"p.jpg\"\r\nContent-Transfer-Encoding: base64\r\n\r\n"[..],
            &base64_of(&jpeg),
            b"\r\n--m--\r\n",
        ]
        .concat();
        let attachments = read(&raw);
        assert_eq!(attachments.images[..], [None]);
        let previews = previews(&raw, &attachments.to_preview());
        let sizes: Vec<_> = previews.iter().map(|(_, image)| image.size(0).width.0).collect();
        assert_eq!(sizes, [i32::try_from(THUMBNAIL).unwrap()]);
    }

    struct Counting;

    thread_local! {
        static LIVE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
        static PEAK: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    #[allow(unsafe_code)]
    // SAFETY: forwards every call to `System` and only counts bytes in thread-local cells.
    unsafe impl std::alloc::GlobalAlloc for Counting {
        unsafe fn alloc(&self, layout: std::alloc::Layout) -> *mut u8 {
            let live = LIVE.get() + layout.size();
            LIVE.set(live);
            PEAK.set(PEAK.get().max(live));
            unsafe { std::alloc::System.alloc(layout) }
        }

        unsafe fn dealloc(&self, ptr: *mut u8, layout: std::alloc::Layout) {
            LIVE.set(LIVE.get().saturating_sub(layout.size()));
            unsafe { std::alloc::System.dealloc(ptr, layout) }
        }
    }

    #[global_allocator]
    static ALLOCATOR: Counting = Counting;

    #[test]
    fn perf_a_20_mb_stored_jpeg_in_a_25_mb_message_previews_within_10_mb() {
        let mut seed = 1u32;
        let image = image::RgbImage::from_fn(1600, 1600, |_, _| {
            let mut next = || {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                u8::try_from(seed >> 24).unwrap()
            };
            image::Rgb([next(), next(), next()])
        });
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 95)
            .encode_image(&image)
            .unwrap();
        drop(image);
        jpeg.resize(20 << 20, 0);
        let raw = [
            &b"Subject: Photo\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"m\"\r\n\r\n\
            --m\r\nContent-Type: text/plain\r\n\r\nHi\r\n\
            --m\r\nContent-Type: image/jpeg; name=\"p.jpg\"\r\nContent-Transfer-Encoding: base64\r\n\r\n"[..],
            &base64_of(&jpeg),
            b"\r\n--m--\r\n",
        ]
        .concat();
        drop(jpeg);
        assert!(raw.len() > 25 << 20);
        let attachments = read(&raw);
        let wanted = attachments.to_preview();
        let baseline = LIVE.get();
        PEAK.set(baseline);
        let previews = previews(&raw, &wanted);
        let peak = PEAK.get() - baseline;
        assert_eq!(previews.len(), 1);
        assert!(peak < 10 << 20, "previewing allocated {peak} bytes at its peak");
    }

    fn base64_of(bytes: &[u8]) -> Vec<u8> {
        use base64::Engine;
        let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
        encoded
            .as_bytes()
            .chunks(76)
            .flat_map(|line| line.iter().copied().chain(*b"\r\n"))
            .collect()
    }

    #[test]
    fn a_large_part_is_read_through_a_buffer_far_smaller_than_itself() {
        let content: Vec<u8> = (0..6_000_000u32)
            .map(|n| u8::try_from(n % 251).unwrap())
            .collect();
        let encoded = base64_of(&content);
        let mut part = Decoded::new(TransferEncoding::Base64, &encoded);
        let copied = std::io::copy(&mut part, &mut std::io::sink()).unwrap();
        assert_eq!(copied, u64::try_from(content.len()).unwrap());
        assert!(part.chunk.capacity() < content.len() / 8);
    }

    #[test]
    fn a_part_is_decoded_a_chunk_at_a_time_and_can_be_read_again() {
        let content: Vec<u8> = (0..3 * ENCODED_CHUNK)
            .map(|n| u8::try_from(n * 7 % 251).unwrap())
            .collect();
        let encoded = base64_of(&content);
        let mut part = Decoded::new(TransferEncoding::Base64, &encoded);
        let mut read = Vec::new();
        part.read_to_end(&mut read).unwrap();
        assert!(read == content);
        assert!(part.chunk.capacity() <= ENCODED_CHUNK);
        part.seek(SeekFrom::Start(100_000)).unwrap();
        let mut again = [0; 4];
        part.read_exact(&mut again).unwrap();
        assert_eq!(again, content[100_000..100_004]);
        part.seek(SeekFrom::Start(10)).unwrap();
        part.read_exact(&mut again).unwrap();
        assert_eq!(again, content[10..14]);
        assert_eq!(part.seek(SeekFrom::Current(-4)).unwrap(), 10);
        part.read_exact(&mut again).unwrap();
        assert_eq!(again, content[10..14]);
    }

    #[test]
    fn a_stored_jpeg_is_previewed_from_its_encoded_content() {
        let image = image::RgbImage::from_fn(640, 480, |x, y| {
            image::Rgb([u8::try_from(x % 256).unwrap(), u8::try_from(y % 256).unwrap(), 7])
        });
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 90)
            .encode_image(&image)
            .unwrap();
        let raw = [
            &b"Subject: Photo\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"m\"\r\n\r\n\
            --m\r\nContent-Type: text/plain\r\n\r\nHi\r\n\
            --m\r\nContent-Type: image/jpeg; name=\"p.jpg\"\r\nContent-Transfer-Encoding: base64\r\n\r\n"[..],
            &base64_of(&jpeg),
            b"\r\n--m--\r\n",
        ]
        .concat();
        let attachments = read(&raw);
        let previews = previews(&raw, &attachments.to_preview());
        let sizes: Vec<_> = previews.iter().map(|(_, image)| image.size(0).width.0).collect();
        assert_eq!(sizes, [i32::try_from(THUMBNAIL).unwrap()]);
    }

    #[test]
    fn a_stored_jpeg_larger_than_a_chunk_previews_as_it_does_whole() {
        let mut seed = 1u32;
        let image = image::RgbImage::from_fn(900, 900, |_, _| {
            let mut next = || {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                u8::try_from(seed >> 24).unwrap()
            };
            image::Rgb([next(), next(), next()])
        });
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 95)
            .encode_image(&image)
            .unwrap();
        assert!(jpeg.len() > 4 * ENCODED_CHUNK);
        let encoded = base64_of(&jpeg);
        let streamed = preview(Decoded::new(TransferEncoding::Base64, &encoded)).unwrap();
        let whole = preview(Cursor::new(jpeg)).unwrap();
        assert!(streamed.as_bytes(0) == whole.as_bytes(0));
    }

    #[test]
    fn files_are_described_by_their_type_and_size() {
        let attachments = read(&newsletter());
        assert_eq!(attachments.files[1].description(), "PDF · 8 bytes");
        assert_eq!(attachments.files[1].icon(), IconName::FileText);
        assert_eq!(attachments.files[0].icon(), IconName::FileImage);
    }

    #[test]
    fn sanitizes_path_separators() {
        assert_eq!(
            sanitize_filename_for("../../etc/passwd", false),
            ".._.._etc_passwd"
        );
        assert_eq!(sanitize_filename_for("C:\\evil.txt", false), "C__evil.txt");
    }

    #[test]
    fn strips_control_and_bidi_formatting_characters() {
        assert_eq!(
            sanitize_filename_for("invoice\u{202E}fdp.exe", false),
            "invoicefdp.exe"
        );
        assert_eq!(sanitize_filename_for("a\u{0}b\nc", false), "abc");
    }

    #[test]
    fn applies_windows_rules_only_when_asked() {
        assert_eq!(sanitize_filename_for("what?.txt", false), "what?.txt");
        assert_eq!(sanitize_filename_for("what?.txt", true), "what_.txt");
        assert_eq!(sanitize_filename_for("virus.exe. ", true), "virus.exe");
        assert_eq!(sanitize_filename_for("con.txt", true), "_con.txt");
    }

    #[test]
    fn never_yields_a_directory_reference_or_an_empty_name() {
        for name in ["", ".", "..", "\u{202E}", " "] {
            assert_eq!(sanitize_filename_for(name, false), "attachment");
        }
    }

    #[test]
    fn flags_programs_scripts_and_macro_documents() {
        assert!(is_executable("setup.EXE", "application/octet-stream"));
        assert!(is_executable("virus.exe.", "application/octet-stream"));
        assert!(is_executable("budget.xlsm", "application/vnd.ms-excel"));
        assert!(is_executable("noname", "application/x-msdownload"));
        assert!(!is_executable("photo.jpg", "image/jpeg"));
        assert!(!is_executable("agenda.pdf", "application/pdf"));
    }

    #[test]
    fn staged_files_never_collide_and_their_directory_is_private() {
        let staging = staging().unwrap();
        let stage = || staged(staging.path(), "a.pdf").unwrap();
        let (first, second) = (stage(), stage());
        assert_ne!(first, second);
        assert_eq!(first.file_name(), second.file_name());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            for directory in [staging.path(), first.parent().unwrap()] {
                let mode = std::fs::metadata(directory).unwrap().permissions().mode();
                assert_eq!(mode & 0o077, 0);
            }
        }
    }
}
