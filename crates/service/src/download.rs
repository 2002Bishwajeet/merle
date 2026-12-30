//! Attachments and inline images streamed from the server, and the copies the store keeps.

use std::io::{Seek as _, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use engine::{AccountId, Error, ImapSession, MessageId};
use mail_mime::Attachment;
use mail_store::{Key, Store};
use tempfile::NamedTempFile;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use tokio::sync::{Notify, oneshot};

use crate::fetch::{answer_while_answering, stream_part};
use crate::worker::{IDLE_STORE, Login, next_or_let_go, opened};

/// Long enough for a 1 MiB chunk of an attachment at 150 kbit/s.
const CHUNK_TIMEOUT: Duration = Duration::from_secs(60);

/// An attachment to write to a file.
#[derive(Debug, Clone)]
pub struct Download {
    pub account: AccountId,
    pub message: MessageId,
    pub attachment: Attachment,
    pub to: PathBuf,
    /// Shared with whoever asked, to follow and stop it.
    pub transfer: Arc<Transfer>,
}

/// How far a [`Download`] got, and whether it was asked to stop.
#[derive(Debug, Default)]
pub struct Transfer {
    written: AtomicU64,
    cancelled: AtomicBool,
}

impl Transfer {
    /// Bytes written to the file so far.
    pub fn written(&self) -> u64 {
        self.written.load(Ordering::Relaxed)
    }

    /// Stops the download after the chunk on its way; the chosen file is left as it was.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    pub fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    /// Counts `bytes` more as written.
    pub fn wrote(&self, bytes: usize) {
        self.written.fetch_add(bytes as u64, Ordering::Relaxed);
    }
}

/// An attachment to write to a file, answered once it is written or failed.
pub(crate) type FileWanted = (Download, oneshot::Sender<engine::Result<()>>);

/// Inline images of a message's body, by index, answered with those that downloaded.
pub(crate) type InlineWanted = (
    MessageId,
    Vec<(usize, Attachment)>,
    oneshot::Sender<Vec<(usize, Vec<u8>)>>,
);

/// Asks a [`Worker`](crate::Worker) for files, from any thread.
#[derive(Clone)]
pub struct Downloads {
    pub(crate) files: UnboundedSender<FileWanted>,
    pub(crate) inline: UnboundedSender<InlineWanted>,
}

impl Downloads {
    /// Streams `download`'s attachment from the server to its file. `None` when the worker is gone.
    pub async fn file(&self, download: Download) -> Option<engine::Result<()>> {
        let (done, answer) = oneshot::channel();
        self.files.send((download, done)).ok()?;
        answer.await.ok()
    }

    /// The inline `images` of `message`, by index, that download.
    pub async fn inline(
        &self,
        message: MessageId,
        images: Vec<(usize, Attachment)>,
    ) -> Vec<(usize, Vec<u8>)> {
        let (done, answer) = oneshot::channel();
        match self.inline.send((message, images, done)) {
            Ok(()) => answer.await.unwrap_or_default(),
            Err(_) => Vec::new(),
        }
    }
}

pub(crate) async fn download_files(
    login: &Login,
    (database, key): (&Path, &Key),
    mut files: UnboundedReceiver<FileWanted>,
) {
    let mut store = None;
    while let Some((download, done)) = next_or_let_go(&mut store, IDLE_STORE, files.recv()).await {
        let result = if download.transfer.cancelled() {
            Err(cancelled())
        } else {
            match opened(&mut store, database, key) {
                Ok(store) => match login.connect().await {
                    Ok(mut imap) => stream_to_file(&mut imap, store, (database, key), &download).await,
                    Err(error) => Err(error),
                },
                Err(error) => Err(error.into()),
            }
        };
        drop(done.send(result));
    }
}

/// Inline images on a queue of their own, so they don't wait for a large file to download.
pub(crate) async fn download_inline_images(
    login: &Login,
    (database, key): (&Path, &Key),
    mut wanted: UnboundedReceiver<InlineWanted>,
) {
    let mut store = None;
    while let Some((message, images, done)) = next_or_let_go(&mut store, IDLE_STORE, wanted.recv()).await {
        if done.is_closed() {
            continue;
        }
        let fetched = match (opened(&mut store, database, key), login.connect().await) {
            (Ok(store), Ok(mut imap)) => download_inline(&mut imap, store, message, images, &done).await,
            _ => Vec::new(),
        };
        drop(done.send(fetched));
    }
}

pub(crate) fn cancelled() -> Error {
    Error::Network("stopped".into())
}

#[allow(clippy::needless_pass_by_value)] // guard: used as a `map_err` callback, which hands the error over
pub(crate) fn unwritten(error: std::io::Error) -> Error {
    Error::Store(error.to_string())
}

/// A file beside `to` to write a download to, removed when dropped: a download that fails or is
/// stopped leaves whatever `to` held before.
pub fn staged(to: &Path) -> engine::Result<NamedTempFile> {
    NamedTempFile::new_in(folder_of(to)).map_err(unwritten)
}

fn folder_of(to: &Path) -> &Path {
    to.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

/// Replaces `to` with the [`staged`] `file` written for it.
pub fn put_in_place(file: NamedTempFile, to: &Path) -> engine::Result<()> {
    file.persist(to).map(drop).map_err(|error| unwritten(error.error))
}

/// Writes the copy of `download`'s attachment kept when it last downloaded to its file; false,
/// with the file untouched, when none is kept.
pub fn write_kept(store: &mut Store, download: &Download) -> engine::Result<bool> {
    let mut file = staged(&download.to)?;
    let found = store.cached_part(download.message, &download.attachment.part, |chunk| {
        if download.transfer.cancelled() {
            return Err(cancelled());
        }
        file.write_all(chunk).map_err(unwritten)?;
        download.transfer.wrote(chunk.len());
        Ok(())
    })?;
    if found {
        put_in_place(file, &download.to)?;
    }
    Ok(found)
}

/// The kept `part` of `message`, if any.
pub fn kept(store: &mut Store, message: MessageId, part: &[u32]) -> Option<Vec<u8>> {
    let mut content = Vec::new();
    let found = store.cached_part(message, part, |chunk| {
        content.extend_from_slice(chunk);
        Ok::<_, Error>(())
    });
    found.unwrap_or(false).then_some(content)
}

/// Streams `download`'s attachment from the server to its file, untouched if that fails, and
/// then keeps a copy of what it streamed.
pub(crate) async fn stream_to_file(
    imap: &mut impl ImapSession,
    store: &mut Store,
    (database, key): (&Path, &Key),
    download: &Download,
) -> engine::Result<()> {
    stream_then_keep(imap, store, download, |copy| {
        drop(keep(database, key, download, copy));
    })
    .await
}

/// Writes `bytes` to `file`. When that fails, as on a full disk, drops the `spare` copy, whose
/// space that frees, and carries on from where it stopped.
pub(crate) fn write_over_spare<T>(
    file: &mut impl Write,
    mut bytes: &[u8],
    spare: &mut Option<T>,
) -> std::io::Result<()> {
    while !bytes.is_empty() {
        match file.write(bytes) {
            Ok(0) => return Err(std::io::ErrorKind::WriteZero.into()),
            Ok(written) => bytes = &bytes[written..],
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) => {
                spare.take().ok_or(error)?;
            }
        }
    }
    Ok(())
}

/// [`stream_to_file`] with the way to keep the copy given: once the file is in place it gets
/// the bytes streamed, from an unnamed file of their own beside it, unless they are more than
/// the store keeps. The saved file is never read back: the user may change it at once.
pub(crate) async fn stream_then_keep(
    imap: &mut impl ImapSession,
    store: &mut Store,
    download: &Download,
    keep: impl FnOnce(std::fs::File),
) -> engine::Result<()> {
    let mut file = staged(&download.to)?;
    let mut copy = tempfile::tempfile_in(folder_of(&download.to)).ok();
    let transfer = &download.transfer;
    let write = |decoded: &[u8]| {
        write_over_spare(&mut file, decoded, &mut copy).map_err(unwritten)?;
        transfer.wrote(decoded.len());
        if transfer.written() > mail_store::KEPT_PARTS_LIMIT
            || copy.as_mut().is_some_and(|copy| copy.write_all(decoded).is_err())
        {
            copy = None;
        }
        Ok(())
    };
    let streamed = stream_attachment(
        imap,
        store,
        download.message,
        &download.attachment,
        transfer,
        write,
    )
    .await;
    streamed?;
    put_in_place(file, &download.to)?;
    if let Some(mut copy) = copy
        && copy.rewind().is_ok()
    {
        keep(copy);
    }
    Ok(())
}

/// Starts keeping `copy`, the attachment `download` wrote, on a thread of its own: copying
/// hundreds of MiB into the database would hold up sync and sending.
pub(crate) fn keep(
    database: &Path,
    key: &Key,
    download: &Download,
    copy: impl std::io::Read + Send + 'static,
) -> tokio::task::JoinHandle<Result<(), String>> {
    let (database, key) = (database.to_owned(), key.clone());
    let (message, part) = (download.message, download.attachment.part.clone());
    tokio::task::spawn_blocking(move || {
        Store::open(&database, &key)
            .and_then(|mut store| store.cache_part(message, &part, std::io::BufReader::new(copy)))
            .map_err(|error| error.to_string())
            .inspect_err(|error| log::warn!("a downloaded attachment wasn't kept: {error}"))
    })
}

/// The inline `images` of `message`, by index, that download: until one fails or nobody waits
/// for them any more.
pub(crate) async fn download_inline(
    imap: &mut impl ImapSession,
    store: &mut Store,
    message: MessageId,
    images: Vec<(usize, Attachment)>,
    done: &oneshot::Sender<Vec<(usize, Vec<u8>)>>,
) -> Vec<(usize, Vec<u8>)> {
    let mut fetched = Vec::new();
    for (index, attachment) in images {
        if done.is_closed() {
            break;
        }
        let mut image = Vec::new();
        let keep = |decoded: &[u8]| {
            image.extend_from_slice(decoded);
            Ok(())
        };
        let streamed = stream_attachment(imap, store, message, &attachment, &Transfer::default(), keep).await;
        if streamed.is_err() {
            break;
        }
        if let Err(error) = store.cache_part(message, &attachment.part, image.as_slice()) {
            log::warn!("an inline image wasn't kept: {error}");
        }
        fetched.push((index, image));
    }
    fetched
}

/// Streams `attachment` of `message` to `write` a chunk at a time, decoded, until it is done or
/// `transfer` is cancelled.
async fn stream_attachment(
    imap: &mut impl ImapSession,
    store: &mut Store,
    message: MessageId,
    attachment: &Attachment,
    transfer: &Transfer,
    mut write: impl FnMut(&[u8]) -> engine::Result<()>,
) -> engine::Result<()> {
    let answered = Notify::new();
    let part = (attachment.part.as_slice(), attachment.encoding);
    let streaming = stream_part(imap, store, message, part, |decoded| {
        answered.notify_one();
        if transfer.cancelled() {
            return Err(cancelled());
        }
        write(decoded)
    });
    answer_while_answering(CHUNK_TIMEOUT, &answered, streaming).await
}
