use std::io::Write;
use std::sync::mpsc;

use engine::Error;
use tokio::sync::mpsc::unbounded_channel;
use tokio::sync::oneshot;

use super::*;
use crate::Download;
use crate::download::{
    cancelled, download_files, download_inline, keep, kept, stream_then_keep, stream_to_file, write_kept,
    write_over_spare,
};

/// A file on a disk with room for `room` bytes, and for as many again once `spare` is dropped.
struct FullDisk {
    written: Vec<u8>,
    room: usize,
    spare: std::rc::Weak<()>,
}

impl Write for FullDisk {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let room = if self.spare.strong_count() == 0 {
            2 * self.room
        } else {
            self.room
        };
        let fits = bytes.len().min(room - self.written.len());
        if fits == 0 {
            return Err(std::io::ErrorKind::StorageFull.into());
        }
        self.written.extend_from_slice(&bytes[..fits]);
        Ok(fits)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// `inner`, read only once `open` lets it or 30 s have gone by: it holds up what keeps it.
struct Gated<R> {
    open: Option<mpsc::Receiver<()>>,
    inner: R,
}

impl<R: std::io::Read> std::io::Read for Gated<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if let Some(open) = self.open.take() {
            let _ = open.recv_timeout(Duration::from_secs(30));
        }
        self.inner.read(buf)
    }
}

/// About 1.1 MiB of PDF in base64: two chunks to stream.
fn with_large_attachment() -> Vec<u8> {
    let line = "QVRUQUNIRURBVFRBQ0hFREFUVEFDSEVEQVRUQUNIRURBVFRBQ0hFREFUVEFDSEVEQVRUQUNIRUQK\r\n";
    format!(
        "Subject: Report\r\nMIME-Version: 1.0\r\n\
         Content-Type: multipart/mixed; boundary=\"m\"\r\n\r\n\
         --m\r\nContent-Type: text/plain\r\n\r\nSee attached.\r\n\
         --m\r\nContent-Type: application/pdf; name=\"report.pdf\"\r\n\
         Content-Transfer-Encoding: base64\r\n\r\n{}--m--\r\n",
        line.repeat(20_000)
    )
    .into_bytes()
}

const TWO_IMAGES: &[u8] = b"Subject: Logos\r\nMIME-Version: 1.0\r\n\
    Content-Type: multipart/mixed; boundary=\"m\"\r\n\r\n\
    --m\r\nContent-Type: text/plain\r\n\r\nHi.\r\n\
    --m\r\nContent-Type: image/png; name=\"1.png\"\r\nContent-Transfer-Encoding: base64\r\n\r\n\
    bG9nbzE=\r\n\
    --m\r\nContent-Type: image/png; name=\"2.png\"\r\nContent-Transfer-Encoding: base64\r\n\r\n\
    bG9nbzI=\r\n--m--\r\n";

fn report_download(directory: &TempDir, account: AccountId, message: MessageId, raw: &[u8]) -> Download {
    let mut attachment = mail_mime::parse(raw).attachments.remove(0);
    attachment.stored = false;
    Download {
        account,
        message,
        attachment,
        to: directory.path().join("report.pdf"),
        transfer: Arc::default(),
    }
}

#[test]
fn an_attachment_streams_decoded_to_its_file_and_is_kept_for_the_next_time() {
    let raw = with_large_attachment();
    let (directory, profile, mut store, server, message) = synced_with(&raw);
    let download = report_download(&directory, AccountId(1), message, &raw);
    let keys = (profile.database.as_path(), &profile.key);
    on_server(&server, async |imap| {
        stream_to_file(imap, &mut store, keys, &download).await
    })
    .unwrap();
    let again = Download {
        to: directory.path().join("again.pdf"),
        transfer: Arc::default(),
        ..download.clone()
    };
    let expected = mail_mime::part_content(&raw, &download.attachment.part).unwrap();
    assert!(expected.len() > 1 << 20);
    assert!(std::fs::read(&download.to).unwrap() == expected);
    assert_eq!(download.transfer.written(), expected.len() as u64);
    assert!(write_kept(&mut store, &again).unwrap());
    assert!(std::fs::read(&again.to).unwrap() == expected);
}

#[test]
fn a_download_is_finished_without_waiting_for_the_kept_copy_of_what_it_streamed() {
    let raw = with_large_attachment();
    let (directory, profile, mut store, server, message) = synced_with(&raw);
    let download = report_download(&directory, AccountId(1), message, &raw);
    let (release, gate) = mpsc::channel::<()>();
    let runtime = runtime();
    let mut keeping = None;
    let result = runtime.block_on(async {
        let mut imap = server.session();
        imap.login("demo1@example.org", "secret").await.unwrap();
        stream_then_keep(&mut imap, &mut store, &download, |copy| {
            let gated = Gated {
                open: Some(gate),
                inner: copy,
            };
            keeping = Some(keep(&profile.database, &profile.key, &download, gated));
        })
        .await
    });
    let keeping = keeping.expect("the download hands its copy over to keep");
    let held_up = !keeping.is_finished();
    let written = std::fs::read(&download.to).unwrap();
    std::fs::write(&download.to, b"changed once saved").unwrap();
    release.send(()).unwrap();
    let kept_it = runtime.block_on(keeping).unwrap();
    let expected = mail_mime::part_content(&raw, &download.attachment.part).unwrap();
    assert_eq!(
        (result, written == expected, held_up, kept_it),
        (Ok(()), true, true, Ok(()))
    );
    assert!(kept(&mut store, message, &download.attachment.part) == Some(expected));
}

#[test]
fn a_full_disk_gives_up_the_kept_copy_before_the_download() {
    let written_with_room_for = |room| {
        let mut spare = Some(std::rc::Rc::new(()));
        let mut disk = FullDisk {
            written: Vec::new(),
            room,
            spare: spare.as_ref().map(std::rc::Rc::downgrade).unwrap(),
        };
        let result = write_over_spare(&mut disk, b"report", &mut spare);
        (
            result.map_err(|error| error.kind()),
            disk.written,
            spare.is_some(),
        )
    };
    assert_eq!(
        [6, 4, 2].map(written_with_room_for),
        [
            (Ok(()), b"report".to_vec(), true),
            (Ok(()), b"report".to_vec(), false),
            (Err(std::io::ErrorKind::StorageFull), b"repo".to_vec(), false),
        ]
    );
}

#[test]
fn a_download_stopped_mid_stream_leaves_the_chosen_file_as_it_was_and_nothing_kept() {
    let raw = with_large_attachment();
    let (directory, profile, mut store, server, message) = synced_with(&raw);
    let download = report_download(&directory, AccountId(1), message, &raw);
    std::fs::write(&download.to, b"mine").unwrap();
    let (transfer, then) = (download.transfer.clone(), server.clone());
    server.after_next("fetch_part_chunk", move || {
        then.after_next("fetch_part_chunk", move || transfer.cancel());
    });
    let keys = (profile.database.as_path(), &profile.key);
    let result = on_server(&server, async |imap| {
        stream_to_file(imap, &mut store, keys, &download).await
    });
    assert_eq!(
        (
            result,
            download.transfer.written() > 0,
            std::fs::read(&download.to).unwrap()
        ),
        (Err(cancelled()), true, b"mine".to_vec())
    );
    assert_eq!(kept(&mut store, message, &download.attachment.part), None);
    assert_eq!(staged_entries(&directory), 0);
}

fn staged_entries(directory: &TempDir) -> usize {
    std::fs::read_dir(directory.path())
        .unwrap()
        .filter(|entry| {
            entry
                .as_ref()
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".tmp")
        })
        .count()
}

#[test]
fn a_download_that_fails_on_the_server_midway_leaves_the_chosen_file_as_it_was() {
    let raw = with_large_attachment();
    let (directory, profile, mut store, server, message) = synced_with(&raw);
    let download = report_download(&directory, AccountId(1), message, &raw);
    std::fs::write(&download.to, b"mine").unwrap();
    let then = server.clone();
    server.after_next("fetch_part_chunk", move || {
        then.fail_next("fetch_part_chunk", Error::Network("reset".into()));
    });
    let keys = (profile.database.as_path(), &profile.key);
    let result = on_server(&server, async |imap| {
        stream_to_file(imap, &mut store, keys, &download).await
    });
    assert_eq!(
        (
            result,
            download.transfer.written() > 0,
            std::fs::read(&download.to).unwrap(),
            staged_entries(&directory),
            kept(&mut store, message, &download.attachment.part),
        ),
        (
            Err(Error::Network("reset".into())),
            true,
            b"mine".to_vec(),
            0,
            None
        )
    );
}

#[test]
fn a_download_from_a_renumbered_mailbox_leaves_the_chosen_file_as_it_was() {
    let raw = with_large_attachment();
    let (directory, profile, mut store, server, message) = synced_with(&raw);
    let download = report_download(&directory, AccountId(1), message, &raw);
    std::fs::write(&download.to, b"mine").unwrap();
    server.change_uid_validity("INBOX").unwrap();
    let keys = (profile.database.as_path(), &profile.key);
    let result = on_server(&server, async |imap| {
        stream_to_file(imap, &mut store, keys, &download).await
    });
    assert_eq!(
        (
            result,
            download.transfer.written(),
            std::fs::read(&download.to).unwrap(),
            staged_entries(&directory),
        ),
        (
            Err(Error::UidValidityChanged {
                mailbox: "INBOX".into()
            }),
            0,
            b"mine".to_vec(),
            0
        )
    );
}

#[test]
fn a_download_of_a_message_gone_from_the_server_leaves_the_chosen_file_as_it_was() {
    let raw = with_large_attachment();
    let (directory, profile, mut store, server, message) = synced_with(&raw);
    let download = report_download(&directory, AccountId(1), message, &raw);
    std::fs::write(&download.to, b"mine").unwrap();
    server.expunge("INBOX", engine::Uid::new(1).unwrap()).unwrap();
    let keys = (profile.database.as_path(), &profile.key);
    let result = on_server(&server, async |imap| {
        stream_to_file(imap, &mut store, keys, &download).await
    });
    assert_eq!(
        (
            result,
            std::fs::read(&download.to).unwrap(),
            staged_entries(&directory),
            kept(&mut store, message, &download.attachment.part),
        ),
        (Err(Error::Gone), b"mine".to_vec(), 0, None)
    );
}

#[test]
fn a_download_that_cannot_open_the_store_leaves_the_chosen_file_as_it_was() {
    let (directory, profile, _store, submission) = handed_over();
    let to = directory.path().join("agenda.csv");
    std::fs::write(&to, b"mine").unwrap();
    let download = Download {
        account: submission.account.id,
        message: MessageId(1),
        attachment: agenda(),
        to: to.clone(),
        transfer: Arc::default(),
    };
    let (files, queued) = unbounded_channel();
    let (done, answer) = oneshot::channel();
    files.send((download, done)).unwrap();
    drop(files);
    let login = login(&submission.account, &profile);
    let unopenable = directory.path().join("no-such-directory").join("mail.db");
    let keys = (unopenable.as_path(), &profile.key);
    let answer = runtime().block_on(async {
        download_files(&login, keys, queued).await;
        answer.await.unwrap()
    });
    assert_eq!(
        (
            matches!(answer, Err(Error::Store(_))),
            std::fs::read(&to).unwrap(),
            staged_entries(&directory)
        ),
        (true, b"mine".to_vec(), 0)
    );
}

#[test]
fn a_download_that_cannot_reach_the_server_leaves_the_chosen_file_as_it_was() {
    let (directory, profile, _store, submission) = handed_over();
    let account = out_of_reach(submission.account);
    let to = directory.path().join("agenda.csv");
    std::fs::write(&to, b"mine").unwrap();
    let download = Download {
        account: account.id,
        message: MessageId(1),
        attachment: agenda(),
        to: to.clone(),
        transfer: Arc::default(),
    };
    let (files, queued) = unbounded_channel();
    let (done, answer) = oneshot::channel();
    files.send((download, done)).unwrap();
    drop(files);
    let login = login(&account, &profile);
    let keys = (profile.database.as_path(), &profile.key);
    let answer = runtime().block_on(async {
        download_files(&login, keys, queued).await;
        answer.await.unwrap()
    });
    assert_eq!(
        (
            matches!(answer, Err(Error::Network(_))),
            std::fs::read(&to).unwrap(),
            staged_entries(&directory)
        ),
        (true, b"mine".to_vec(), 0)
    );
}

#[test]
fn a_kept_copy_stopped_while_written_leaves_the_chosen_file_as_it_was() {
    let raw = with_large_attachment();
    let (directory, profile, mut store, server, message) = synced_with(&raw);
    let download = report_download(&directory, AccountId(1), message, &raw);
    let keys = (profile.database.as_path(), &profile.key);
    on_server(&server, async |imap| {
        stream_to_file(imap, &mut store, keys, &download).await
    })
    .unwrap();
    let again = Download {
        to: directory.path().join("again.pdf"),
        transfer: Arc::default(),
        ..download
    };
    std::fs::write(&again.to, b"mine").unwrap();
    again.transfer.cancel();
    assert_eq!(write_kept(&mut store, &again), Err(cancelled()));
    assert_eq!(std::fs::read(&again.to).unwrap(), b"mine");
}

#[test]
fn a_download_stopped_while_queued_leaves_the_chosen_file_alone() {
    let (directory, profile, _store, submission) = handed_over();
    let to = directory.path().join("agenda.csv");
    std::fs::write(&to, b"mine").unwrap();
    let download = Download {
        account: submission.account.id,
        message: MessageId(1),
        attachment: agenda(),
        to: to.clone(),
        transfer: Arc::default(),
    };
    download.transfer.cancel();
    let (files, queued) = unbounded_channel();
    let (done, answer) = oneshot::channel();
    files.send((download, done)).unwrap();
    drop(files);
    let login = login(&submission.account, &profile);
    let keys = (profile.database.as_path(), &profile.key);
    let answer = runtime().block_on(async {
        download_files(&login, keys, queued).await;
        answer.await.unwrap()
    });
    assert_eq!(
        (answer, std::fs::read(&to).unwrap()),
        (Err(cancelled()), b"mine".to_vec())
    );
}

fn images(raw: &[u8]) -> Vec<(usize, Attachment)> {
    mail_mime::parse(raw)
        .attachments
        .into_iter()
        .enumerate()
        .collect()
}

#[test]
fn inline_images_download_and_are_kept() {
    let (_directory, _profile, mut store, server, message) = synced_with(TWO_IMAGES);
    let (done, _answer) = oneshot::channel();
    let fetched = on_server(&server, async |imap| {
        download_inline(imap, &mut store, message, images(TWO_IMAGES), &done).await
    });
    assert_eq!(fetched, [(0, b"logo1".to_vec()), (1, b"logo2".to_vec())]);
    assert_eq!(kept(&mut store, message, &[3]), Some(b"logo2".to_vec()));
}

#[test]
fn inline_images_nobody_waits_for_any_more_are_not_downloaded() {
    let (_directory, _profile, mut store, server, message) = synced_with(TWO_IMAGES);
    let (done, answer) = oneshot::channel();
    server.after_next("fetch_part_chunk", move || drop(answer));
    let fetched = on_server(&server, async |imap| {
        download_inline(imap, &mut store, message, images(TWO_IMAGES), &done).await
    });
    assert_eq!(fetched, [(0, b"logo1".to_vec())]);
}

#[test]
fn inline_images_stop_at_the_first_that_fails() {
    let (_directory, _profile, mut store, server, message) = synced_with(TWO_IMAGES);
    server.fail_next("fetch_part_chunk", Error::Network("reset".into()));
    let (done, _answer) = oneshot::channel();
    let fetched = on_server(&server, async |imap| {
        download_inline(imap, &mut store, message, images(TWO_IMAGES), &done).await
    });
    assert_eq!(fetched, []);
}
