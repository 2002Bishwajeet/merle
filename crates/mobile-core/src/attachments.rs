//! The files an email carries, and saving one where the system can open it.

use std::io::Write as _;
use std::path::Path;
use std::sync::Arc;

use engine::MessageId;
use mail_mime::{Attachment, ParsedMessage, TransferDecoder};
use mail_service::{Download, Transfer, put_in_place, runtime, staged, stream_to_file, write_kept};
use mail_store::Store;

use crate::compose::readable;
use crate::sync::not_fetched;
use crate::{MailError, MailStore, count};

/// The longest name a file is offered under, in bytes: file systems take 255.
const NAME_MAX: usize = 200;
/// How much of a file is decoded at a time.
const CHUNK: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AttachedFile {
    /// Names it to [`MailStore::save_attachment`], within its email.
    pub id: u64,
    /// Safe as a file's name in a folder of its own: never empty or hidden, with no part of a path.
    pub name: String,
    pub size: u64,
    pub kind: FileKind,
    /// The MIME type to hand it to the system as.
    pub content_type: String,
    /// It is on this phone, so saving it needs no network.
    pub here: bool,
    /// It may be handed to an app to open: not a program, which would run.
    pub opens: bool,
}

/// What a file is, for the icon beside its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FileKind {
    Image,
    Archive,
    Document,
    Other,
}

/// How far saving a file got, and the way to stop it from another thread.
#[derive(Default, uniffi::Object)]
pub struct FileDownload(Arc<Transfer>);

#[uniffi::export]
impl FileDownload {
    #[uniffi::constructor]
    pub fn new() -> Self {
        Self::default()
    }

    /// Bytes written so far.
    pub fn written(&self) -> u64 {
        self.0.written()
    }

    pub fn stop(&self) {
        self.0.cancel();
    }
}

#[uniffi::export]
impl MailStore {
    /// Writes attachment `file` of `message` to `path`, a chunk at a time: from this phone when it is here,
    /// and else from the server with the `password` the app has kept, if it still does. `path` is untouched
    /// until the file is whole; it is the app's to delete. False when `progress` was stopped.
    pub fn save_attachment(
        &self,
        message: u64,
        file: u64,
        path: &str,
        password: Option<String>,
        progress: &FileDownload,
    ) -> Result<bool, MailError> {
        let message = MessageId(message);
        // A connection of its own, so the list can go on reading.
        let mut store = Store::open(&self.place.0, &self.place.1)?;
        let read = readable(&mut store, message)?;
        let index = usize::try_from(file).map_err(|_| MailError::Gone)?;
        let attachment = read.message.attachments.get(index).ok_or(MailError::Gone)?;
        let mailbox = store.message(message)?.ok_or(MailError::Gone)?.mailbox;
        let (account, _) = crate::place_of(&store, mailbox)?.ok_or(MailError::Gone)?;
        let download = Download {
            account,
            message,
            attachment: attachment.clone(),
            to: path.into(),
            transfer: progress.0.clone(),
        };
        let stopped = || progress.0.cancelled();
        if attachment.stored {
            let encoded = read.raw.get(attachment.body.clone()).ok_or(MailError::Gone)?;
            return write_decoded(encoded, &download);
        }
        // Several megabytes, which the download has no use for.
        drop(read);
        match write_kept(&mut store, &download) {
            Ok(false) => {}
            Err(_) if stopped() => return Ok(false),
            done => return done.map_err(unsaved),
        }
        let (account, login) = self.login(account, password)?;
        let runtime = runtime();
        let streaming = async {
            let mut imap = login.connect().await?;
            stream_to_file(&mut imap, &mut store, (&self.place.0, &self.place.1), &download).await
        };
        match runtime.block_on(streaming) {
            Ok(()) => Ok(true),
            Err(_) if stopped() => Ok(false),
            Err(error @ engine::Error::Store(_)) => Err(unsaved(error)),
            Err(error) => Err(not_fetched(&error, &account)),
        }
    }
}

fn unsaved(error: engine::Error) -> MailError {
    let why = match error {
        engine::Error::Store(why) => why,
        error => error.to_string(),
    };
    MailError::FileNotSaved { why }
}

/// Writes `encoded`, the content of `download`'s attachment as the email holds it, to its file.
fn write_decoded(encoded: &[u8], download: &Download) -> Result<bool, MailError> {
    let mut file = staged(&download.to).map_err(unsaved)?;
    let mut decoder = TransferDecoder::new(download.attachment.encoding);
    let mut decoded = Vec::new();
    let mut chunks = encoded.chunks(CHUNK).peekable();
    while let Some(chunk) = chunks.next() {
        if download.transfer.cancelled() {
            return Ok(false);
        }
        decoded.clear();
        decoder.decode(chunk, &mut decoded);
        if chunks.peek().is_none() {
            decoder.finish(&mut decoded);
        }
        file.write_all(&decoded)
            .map_err(|error| MailError::FileNotSaved {
                why: error.to_string(),
            })?;
        download.transfer.wrote(decoded.len());
    }
    put_in_place(file, &download.to).map_err(unsaved)?;
    Ok(true)
}

/// The attachments of `message`, but for those at the indices `aside`.
pub(crate) fn attached_files(
    store: &Store,
    id: MessageId,
    message: &ParsedMessage,
    aside: &[usize],
) -> Result<Vec<AttachedFile>, MailError> {
    let files = message.attachments.iter().enumerate();
    files
        .filter(|(index, _)| !aside.contains(index))
        .map(|(index, file)| attached(store, id, index, file))
        .collect()
}

pub(crate) fn attached(
    store: &Store,
    id: MessageId,
    index: usize,
    file: &Attachment,
) -> Result<AttachedFile, MailError> {
    let name = file_name(file.name.as_deref().unwrap_or_default());
    // What the name says is what the system goes by; senders often declare no more than "a file".
    let content_type = match mail_mime::content_type(&name) {
        "application/octet-stream" => file.content_type.clone(),
        known => known.to_owned(),
    };
    let extension = Path::new(&name).extension();
    let installs = extension.is_some_and(|extension| extension.eq_ignore_ascii_case("apk"))
        || file.content_type == "application/vnd.android.package-archive";
    Ok(AttachedFile {
        id: count(index),
        size: count(file.size),
        kind: match mail_mime::FileKind::of(&content_type) {
            mail_mime::FileKind::Image => FileKind::Image,
            mail_mime::FileKind::Archive => FileKind::Archive,
            mail_mime::FileKind::Text => FileKind::Document,
            mail_mime::FileKind::Other => FileKind::Other,
        },
        opens: !installs && !mail_mime::is_executable(&name, &file.content_type),
        content_type,
        here: file.stored || store.has_cached_part(id, &file.part)?,
        name,
    })
}

/// `name`, which the sender chose, as [`AttachedFile::name`].
fn file_name(name: &str) -> String {
    let name = match name.trim() {
        "" => String::new(),
        name => mail_mime::sanitize_filename(name, false),
    };
    let name = name.trim_start_matches(|c: char| c == '.' || c.is_whitespace());
    if name.is_empty() {
        return "Unnamed file".to_owned();
    }
    if name.len() <= NAME_MAX {
        return name.to_owned();
    }
    let extension = Path::new(name)
        .extension()
        .and_then(|extension| extension.to_str());
    let ending = extension
        .filter(|extension| extension.len() <= 16)
        .map_or_default(|extension| format!(".{extension}"));
    let start = &name[..name.floor_char_boundary(NAME_MAX - ending.len())];
    format!("{start}{ending}")
}

#[cfg(all(test, feature = "sample"))]
mod tests {
    use super::*;
    use crate::testing::{Received, received};

    /// An email with a file named `name` of `content`, base64-encoded, and one still on the server.
    fn with_files(name: &str, content: &[u8]) -> Received {
        use base64::Engine as _;
        let encoded = base64::engine::general_purpose::STANDARD.encode(content);
        received(&format!(
            "From: Ada <ada@example.org>\r\nTo: bea@example.org\r\nSubject: Files\r\nMIME-Version: 1.0\r\n\
             Content-Type: multipart/mixed; boundary=b\r\n\r\n--b\r\nContent-Type: text/plain\r\n\r\nHere.\r\n\
             --b\r\nContent-Type: application/octet-stream\r\nContent-Transfer-Encoding: base64\r\n\
             Content-Disposition: attachment; filename=\"{name}\"\r\n\r\n{encoded}\r\n\
             --b\r\nContent-Type: video/mp4\r\nContent-Transfer-Encoding: base64\r\n\
             Content-Disposition: attachment; filename=\"Lake.mp4\"; size=9\r\n\r\n\r\n--b--\r\n"
        ))
    }

    #[test]
    fn the_files_of_an_email_are_listed_with_what_they_are_and_whether_they_are_here() {
        let mail = with_files("Plan.PDF", b"%PDF-1.4\n");
        let listed = mail.opened().attachments;
        let file = |id, name: &str, kind, content_type: &str, here| AttachedFile {
            id,
            name: name.to_owned(),
            size: 9,
            kind,
            content_type: content_type.to_owned(),
            here,
            opens: true,
        };
        assert_eq!(
            listed,
            [
                file(0, "Plan.PDF", FileKind::Document, "application/pdf", true),
                file(1, "Lake.mp4", FileKind::Other, "video/mp4", false),
            ]
        );
        mail.store
            .lock()
            .cache_part(MessageId(mail.message), &[3], b"the video".as_slice())
            .unwrap();
        assert!(mail.opened().attachments[1].here);
    }

    #[test]
    fn a_file_is_written_whole_where_the_app_says() {
        let content: Vec<u8> = (0..300_000_u32).map(|n| n.to_le_bytes()[0]).collect();
        let mail = with_files("Photo.raw", &content);
        let path = mail.directory.path().join("Photo.raw");
        let progress = FileDownload::new();
        let save = |file, progress: &FileDownload| {
            mail.store
                .save_attachment(mail.message, file, &path.to_string_lossy(), None, progress)
        };
        assert!(save(0, &progress).unwrap());
        assert_eq!(std::fs::read(&path).unwrap(), content);
        assert_eq!(progress.written(), 300_000);

        // One stopped, or that can't be had, leaves the file that is there.
        let stopped = FileDownload::new();
        stopped.stop();
        assert!(!save(0, &stopped).unwrap());
        assert!(matches!(
            save(1, &FileDownload::new()),
            Err(MailError::NoPassword { .. })
        ));
        assert!(matches!(save(7, &FileDownload::new()), Err(MailError::Gone)));
        assert_eq!(std::fs::read(&path).unwrap(), content);

        mail.store
            .lock()
            .cache_part(MessageId(mail.message), &[3], b"the video".as_slice())
            .unwrap();
        assert!(!save(1, &stopped).unwrap());
        assert!(save(1, &FileDownload::new()).unwrap());
        assert_eq!(std::fs::read(&path).unwrap(), b"the video");

        let nowhere = mail.directory.path().join("gone/Photo.raw");
        let failed = mail.store.save_attachment(
            mail.message,
            0,
            &nowhere.to_string_lossy(),
            None,
            &FileDownload::new(),
        );
        let words = failed.unwrap_err().to_string();
        assert!(
            words.starts_with("The file couldn't be saved: No such file"),
            "{words}"
        );
    }

    #[test]
    fn an_image_in_the_page_is_not_listed_and_quoted_text_is_saved_to_its_last_character() {
        let part = |head: &str, content: &str| format!("--b\r\n{head}\r\n\r\n{content}\r\n");
        let mail = received(&format!(
            "From: Ada <ada@example.org>\r\nTo: bea@example.org\r\nSubject: Page\r\nMIME-Version: 1.0\r\n\
             Content-Type: multipart/related; boundary=b\r\n\r\n{}{}{}--b--\r\n",
            part("Content-Type: text/html", "<img src=\"cid:a\">"),
            part(
                "Content-Type: image/png\r\nContent-ID: <a>\r\nContent-Transfer-Encoding: base64",
                "iVBORw0KGgo="
            ),
            part(
                "Content-Type: text/plain\r\nContent-Transfer-Encoding: quoted-printable\r\n\
                 Content-Disposition: attachment; filename=sum.txt",
                "1 + 1 ="
            ),
        ));
        let listed = mail.opened().attachments;
        let names: Vec<_> = listed.iter().map(|file| &*file.name).collect();
        assert_eq!(names, ["sum.txt"]);
        let path = mail.directory.path().join("sum.txt");
        let saved = mail.store.save_attachment(
            mail.message,
            listed[0].id,
            &path.to_string_lossy(),
            None,
            &FileDownload::new(),
        );
        assert!(saved.unwrap());
        assert_eq!(std::fs::read_to_string(path).unwrap(), "1 + 1 =");
    }

    #[test]
    fn a_name_from_mail_is_only_ever_a_visible_file_in_the_folder_it_is_put_in() {
        for (name, safe) in [
            ("Invoice 218.pdf", "Invoice 218.pdf"),
            ("../../Library/mail.db", "_.._Library_mail.db"),
            ("/etc/passwd", "_etc_passwd"),
            ("C:\\Windows\\win.ini", "C__Windows_win.ini"),
            (".bashrc", "bashrc"),
            (" . .hidden.txt", "hidden.txt"),
            ("a\0b\r\n.txt", "ab.txt"),
            ("invoice\u{202e}fdp.exe", "invoicefdp.exe"),
            ("", "Unnamed file"),
            (" ", "Unnamed file"),
            ("..", "attachment"),
            ("...", "Unnamed file"),
        ] {
            assert_eq!(file_name(name), safe, "{name:?}");
        }
        let long = file_name(&format!("{}.pdf", "é".repeat(400)));
        assert!(long.len() <= NAME_MAX && long.ends_with("é.pdf"), "{long}");
        assert_eq!(file_name(&format!("a.{}", "b".repeat(400))).len(), NAME_MAX);
    }

    #[test]
    fn a_program_is_not_opened() {
        for name in ["setup.exe", "Update.APK", "run.sh"] {
            assert!(!with_files(name, b"x").opened().attachments[0].opens, "{name}");
        }
    }
}
