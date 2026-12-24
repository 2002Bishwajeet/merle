//! Background body downloads planned from the MIME structure, and bodies fetched on open, from
//! the engine's fake server into a real store.

mod common;

use std::future::poll_fn;
use std::pin::pin;
use std::task::{Context, Poll, Waker};
use std::time::{Duration, SystemTime};

use common::{Fixture, key, open, search};
use engine::testing::{FakeServer, FakeSession};
use engine::{
    AccountId, ByteBudget, Error, ImapSession, MailboxId, MessageId, PartBytes, SyncEvent, Uid, fetch_bodies,
    fetch_body, fetch_part, fetch_source, sync_account,
};
use mail_mime::{TransferDecoder, TransferEncoding};
use mail_store::Store;
use tempfile::TempDir;

const ACCOUNT: AccountId = AccountId(1);
const BUDGET: u64 = 16 * 1024 * 1024;
const MINUTE: Duration = Duration::from_secs(60);

fn uid(n: u32) -> Uid {
    Uid::new(n).unwrap()
}

fn small(n: u32) -> Vec<u8> {
    format!(
        "From: Bob <bob@example.org>\r\nTo: ada@example.org\r\nSubject: Message {n}\r\n\
         Message-ID: <{n}@example.org>\r\n\r\nBody of message {n}.\r\n"
    )
    .into_bytes()
}

/// A line of base64 that occurs only in the attachments.
const ATTACHED: &str = "QVRUQUNIRURBVFRBQ0hFREFUVEFDSEVEQVRUQUNIRURBVFRBQ0hFREFUVEFDSEVEQVRUQUNIRUQK";

fn base64_of(mib: usize) -> String {
    format!("{ATTACHED}\r\n").repeat(mib * 1024 * 1024 / (ATTACHED.len() + 2))
}

fn three_mib_of_base64() -> String {
    base64_of(3)
}

/// Over 2 MiB: a short text and a 3 MiB PDF.
fn report(n: u32) -> Vec<u8> {
    format!(
        "From: Bob <bob@example.org>\r\nTo: ada@example.org\r\nSubject: Report {n}\r\n\
         Message-ID: <report-{n}@example.org>\r\nMIME-Version: 1.0\r\n\
         Content-Type: multipart/mixed; boundary=\"b\"\r\n\r\n\
         --b\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nThe quarterly pelican report.\r\n\
         --b\r\nContent-Type: application/pdf; name=\"report.pdf\"\r\n\
         Content-Disposition: attachment; filename=\"report.pdf\"\r\n\
         Content-Transfer-Encoding: base64\r\n\r\n{}\r\n--b--\r\n",
        three_mib_of_base64()
    )
    .into_bytes()
}

/// Over 2 MiB, PGP/MIME encrypted (RFC 3156 §4).
fn encrypted(n: u32) -> Vec<u8> {
    encrypted_of(n, 3)
}

/// About `mib` MiB, PGP/MIME encrypted (RFC 3156 §4).
fn encrypted_of(n: u32, mib: usize) -> Vec<u8> {
    format!(
        "From: Bob <bob@example.org>\r\nTo: ada@example.org\r\nSubject: Secret {n}\r\n\
         Message-ID: <secret-{n}@example.org>\r\nMIME-Version: 1.0\r\n\
         Content-Type: multipart/encrypted; protocol=\"application/pgp-encrypted\"; boundary=\"p\"\r\n\r\n\
         --p\r\nContent-Type: application/pgp-encrypted\r\n\r\nVersion: 1\r\n\
         --p\r\nContent-Type: application/octet-stream\r\n\r\n\
         -----BEGIN PGP MESSAGE-----\r\n{}-----END PGP MESSAGE-----\r\n--p--\r\n",
        base64_of(mib)
    )
    .into_bytes()
}

async fn session(server: &FakeServer) -> FakeSession {
    let mut session = server.session();
    session.login("ada", "secret").await.unwrap();
    session
}

/// A store synced with the Inbox of a server holding `messages`, UIDs from 1.
async fn synced(messages: &[Vec<u8>]) -> (FakeServer, Store) {
    let server = FakeServer::new("ada", "secret");
    for raw in messages {
        server.deliver("INBOX", raw).unwrap();
    }
    let mut store = open().store;
    sync_account(&mut session(&server).await, &mut store, ACCOUNT, |_| {})
        .await
        .unwrap();
    (server, store)
}

async fn fetch_all(server: &FakeServer, store: &mut Store, now: SystemTime) -> Vec<SyncEvent> {
    let mut events = Vec::new();
    let budget = ByteBudget::new(BUDGET);
    fetch_bodies(&mut session(server).await, store, &budget, ACCOUNT, now, |e| {
        events.push(e);
    })
    .await
    .unwrap();
    events
}

fn inbox(store: &Store) -> MailboxId {
    let mailboxes = store.mailboxes(ACCOUNT).unwrap();
    mailboxes.into_iter().find(|(_, m)| m.name == "INBOX").unwrap().0
}

fn id(store: &Store, n: u32) -> MessageId {
    store.message_at(inbox(store), uid(n)).unwrap().unwrap().id
}

fn body_of(store: &Store, n: u32) -> Option<String> {
    let body = store.body(id(store, n)).unwrap()?;
    Some(String::from_utf8(body).unwrap())
}

fn failures(store: &Store, n: u32) -> Option<u32> {
    let later = SystemTime::now() + 365 * 24 * 60 * MINUTE;
    let wanted = store.bodies_wanted(inbox(store), later, 100).unwrap();
    wanted.iter().find(|w| w.uid == uid(n)).map(|w| w.failures)
}

#[tokio::test]
async fn small_messages_are_stored_whole() {
    let messages = [small(1), small(2)];
    let (server, mut store) = synced(&messages).await;
    fetch_all(&server, &mut store, SystemTime::now()).await;
    let sources = [1, 2].map(|n| store.source(id(&store, n)).unwrap());
    assert_eq!(sources, messages.map(Some));
}

#[tokio::test]
async fn small_messages_share_one_fetch_newest_first() {
    let (server, mut store) = synced(&[small(1), small(2), small(3)]).await;
    fetch_all(&server, &mut store, SystemTime::now()).await;
    assert_eq!(server.take_section_fetches(), [[uid(3), uid(2), uid(1)]]);
}

#[tokio::test]
async fn large_message_is_stored_without_its_attachment() {
    let (server, mut store) = synced(&[report(1)]).await;
    fetch_all(&server, &mut store, SystemTime::now()).await;
    let body = body_of(&store, 1).unwrap();
    let kept = (
        body.contains("quarterly pelican report"),
        body.contains(ATTACHED),
        body.len() < 4096,
    );
    assert_eq!(kept, (true, false, true), "{body}");
}

/// The name, type and size of each attachment `raw` lists.
fn attachments(raw: &[u8]) -> Vec<(Option<String>, String, usize)> {
    mail_mime::parse(raw)
        .attachments
        .into_iter()
        .map(|a| (a.name, a.content_type, a.size))
        .collect()
}

/// `stored` lists the attachments of `raw` by name and type, with sizes within 5%.
fn lists_attachments_of(stored: &[u8], raw: &[u8]) -> bool {
    let (stored, raw) = (attachments(stored), attachments(raw));
    stored.len() == raw.len()
        && stored
            .iter()
            .zip(&raw)
            .all(|(s, r)| (&s.0, &s.1) == (&r.0, &r.1) && s.2.abs_diff(r.2) <= r.2 / 20)
}

#[tokio::test]
async fn large_message_still_lists_its_attachment() {
    let (server, mut store) = synced(&[report(1)]).await;
    fetch_all(&server, &mut store, SystemTime::now()).await;
    let body = store.body(id(&store, 1)).unwrap().unwrap();
    assert!(
        lists_attachments_of(&body, &report(1)),
        "{:?}",
        attachments(&body)
    );
}

#[tokio::test]
async fn opened_large_message_still_lists_its_attachment() {
    let (server, mut store) = synced(&[report(1)]).await;
    let message = id(&store, 1);
    let body = fetch_body(&mut session(&server).await, &mut store, message)
        .await
        .unwrap();
    assert!(
        lists_attachments_of(&body, &report(1)),
        "{:?}",
        attachments(&body)
    );
}

/// The decoded content of the attachment at `part`, streamed from the server.
async fn streamed(server: &FakeServer, store: &mut Store, message: MessageId, part: &[u32]) -> Vec<u8> {
    let stored = store.body(message).unwrap().unwrap();
    let listed = mail_mime::parse(&stored).attachments;
    let attachment = listed.iter().find(|a| a.part == part).unwrap();
    let mut decoder = None;
    let mut out = Vec::new();
    fetch_part(
        &mut session(server).await,
        store,
        message,
        part,
        |chunk, bytes| {
            let encoding = match bytes {
                PartBytes::Encoded => attachment.encoding,
                PartBytes::Decoded => TransferEncoding::Plain,
            };
            decoder
                .get_or_insert_with(|| TransferDecoder::new(encoding))
                .decode(chunk, &mut out);
            Ok(())
        },
    )
    .await
    .unwrap();
    out
}

#[tokio::test]
async fn attachment_left_on_the_server_streams_whole() {
    let (server, mut store) = synced(&[report(1)]).await;
    fetch_all(&server, &mut store, SystemTime::now()).await;
    let message = id(&store, 1);
    let streamed = streamed(&server, &mut store, message, &[2]).await;
    let expected = mail_mime::part_content(&report(1), &[2]).unwrap();
    assert!(
        streamed.len() > 2 * 1024 * 1024 && streamed == expected,
        "{}",
        streamed.len()
    );
}

#[tokio::test]
async fn attachment_streams_decoded_from_a_server_offering_binary() {
    let (server, mut store) = synced(&[report(1)]).await;
    server.with_binary();
    fetch_all(&server, &mut store, SystemTime::now()).await;
    let message = id(&store, 1);
    let streamed = streamed(&server, &mut store, message, &[2]).await;
    assert!(streamed == mail_mime::part_content(&report(1), &[2]).unwrap());
}

#[tokio::test]
async fn attachment_the_server_will_not_decode_streams_encoded() {
    let (server, mut store) = synced(&[report(1)]).await;
    server.with_binary();
    fetch_all(&server, &mut store, SystemTime::now()).await;
    let message = id(&store, 1);
    server.fail_next(
        "fetch_part_chunk",
        Error::Deferred("[UNKNOWN-CTE] can't decode it".into()),
    );
    let streamed = streamed(&server, &mut store, message, &[2]).await;
    assert!(streamed == mail_mime::part_content(&report(1), &[2]).unwrap());
}

#[tokio::test]
async fn streaming_an_attachment_stores_nothing() {
    let (server, mut store) = synced(&[report(1)]).await;
    fetch_all(&server, &mut store, SystemTime::now()).await;
    let message = id(&store, 1);
    let before = store.body(message).unwrap();
    streamed(&server, &mut store, message, &[2]).await;
    assert_eq!(store.body(message).unwrap(), before);
}

#[tokio::test]
async fn part_of_a_message_the_server_lost_is_gone() {
    let (server, mut store) = synced(&[report(1)]).await;
    let message = id(&store, 1);
    server.fail_next("fetch_part_chunk", Error::NotFound("UID 1".into()));
    let result = fetch_part(&mut session(&server).await, &mut store, message, &[2], |_, _| {
        Ok(())
    })
    .await;
    assert_eq!(result, Err(Error::Gone));
}

/// A short text and an attachment of `len` bytes.
fn attached_of(len: usize) -> Vec<u8> {
    format!(
        "From: Bob <bob@example.org>\r\nTo: ada@example.org\r\nSubject: Data\r\n\
         Message-ID: <data@example.org>\r\nMIME-Version: 1.0\r\n\
         Content-Type: multipart/mixed; boundary=\"b\"\r\n\r\n\
         --b\r\nContent-Type: text/plain\r\n\r\nThe data.\r\n\
         --b\r\nContent-Type: application/octet-stream; name=\"data.bin\"\r\n\
         Content-Disposition: attachment; filename=\"data.bin\"\r\n\r\n{}\r\n--b--\r\n",
        "a".repeat(len)
    )
    .into_bytes()
}

/// The bytes `fetch_part` writes of `part` of `message`, and what it returns.
async fn written(
    server: &FakeServer,
    store: &mut Store,
    message: MessageId,
    part: &[u32],
) -> (Vec<u8>, engine::Result<()>) {
    let mut out = Vec::new();
    let result = fetch_part(&mut session(server).await, store, message, part, |chunk, _| {
        out.extend_from_slice(chunk);
        Ok(())
    })
    .await;
    (out, result)
}

#[tokio::test]
async fn part_fetch_of_a_whole_chunk_ends_with_it() {
    let chunk = 1024 * 1024;
    let (server, mut store) = synced(&[attached_of(chunk)]).await;
    let message = id(&store, 1);
    let (out, result) = written(&server, &mut store, message, &[2]).await;
    assert_eq!((out, result), ("a".repeat(chunk).into_bytes(), Ok(())));
}

#[tokio::test]
async fn part_fetch_from_a_server_that_keeps_sending_is_a_protocol_error() {
    let (server, mut store) = synced(&[attached_of(100)]).await;
    server.keep_sending_parts();
    let message = id(&store, 1);
    let (out, result) = written(&server, &mut store, message, &[2]).await;
    assert!(matches!(result, Err(Error::Protocol(_))), "{result:?}");
    assert!(out.len() <= 100, "{}", out.len());
}

/// A message whose part 2 is the text file `lines`.
fn notes_of(lines: &str) -> Vec<u8> {
    format!(
        "From: Bob <bob@example.org>\r\nTo: ada@example.org\r\nSubject: Notes\r\n\
         Message-ID: <notes@example.org>\r\nMIME-Version: 1.0\r\n\
         Content-Type: multipart/mixed; boundary=\"b\"\r\n\r\n\
         --b\r\nContent-Type: text/plain\r\n\r\nThe notes.\r\n\
         --b\r\nContent-Type: text/plain; name=\"notes.txt\"\r\n\
         Content-Disposition: attachment; filename=\"notes.txt\"\r\n\r\n{lines}\r\n--b--\r\n"
    )
    .into_bytes()
}

#[tokio::test]
async fn part_fetch_reads_on_when_a_size_in_bare_line_ends_is_a_whole_chunk() {
    let lines = "sixteen letters\r\n".repeat(1024 * 1024 / 16);
    let (server, mut store) = synced(&[notes_of(&lines)]).await;
    server.count_bare_line_ends();
    let mut probe = session(&server).await;
    probe.select("INBOX").await.unwrap();
    let structure = probe.fetch_structures(&[uid(1)]).await.unwrap().pop().unwrap();
    assert_eq!(structure.body.parts[1].size, 1024 * 1024);
    let message = id(&store, 1);
    let (out, result) = written(&server, &mut store, message, &[2]).await;
    assert_eq!((out.len(), result), (lines.len(), Ok(())));
}

#[tokio::test]
async fn part_fetch_accepts_a_part_longer_than_its_size_by_its_line_ends() {
    let lines = "A line of the notes.\r\n".repeat(100);
    let (server, mut store) = synced(&[notes_of(&lines)]).await;
    server.count_bare_line_ends();
    let message = id(&store, 1);
    let (out, result) = written(&server, &mut store, message, &[2]).await;
    assert_eq!(result, Ok(()));
    assert_eq!(String::from_utf8(out).unwrap(), lines);
}

#[tokio::test]
async fn part_fetch_from_a_server_that_sends_more_than_asked_is_a_protocol_error() {
    let (server, mut store) = synced(&[attached_of(2 * 1024 * 1024)]).await;
    server.ignore_ranges();
    let message = id(&store, 1);
    let (out, result) = written(&server, &mut store, message, &[2]).await;
    assert!(matches!(result, Err(Error::Protocol(_))), "{result:?}");
    assert_eq!(out.len(), 0);
}

/// Over 2 MiB: HTML showing a logo it carries, and a 3 MiB PDF.
fn newsletter(n: u32) -> Vec<u8> {
    format!(
        "From: Bob <bob@example.org>\r\nTo: ada@example.org\r\nSubject: Newsletter {n}\r\n\
         Message-ID: <newsletter-{n}@example.org>\r\nMIME-Version: 1.0\r\n\
         Content-Type: multipart/mixed; boundary=\"m\"\r\n\r\n\
         --m\r\nContent-Type: multipart/related; boundary=\"r\"\r\n\r\n\
         --r\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<img src=\"cid:logo@example.org\">\r\n\
         --r\r\nContent-Type: image/png\r\nContent-ID: <logo@example.org>\r\n\
         Content-Transfer-Encoding: base64\r\n\r\niVBORw0KGgo=\r\n--r--\r\n\
         --m\r\nContent-Type: application/pdf; name=\"report.pdf\"\r\n\
         Content-Disposition: attachment; filename=\"report.pdf\"\r\n\
         Content-Transfer-Encoding: base64\r\n\r\n{}\r\n--m--\r\n",
        three_mib_of_base64()
    )
    .into_bytes()
}

#[tokio::test]
async fn large_message_keeps_the_images_its_html_shows() {
    let (server, mut store) = synced(&[newsletter(1)]).await;
    fetch_all(&server, &mut store, SystemTime::now()).await;
    let body = store.body(id(&store, 1)).unwrap().unwrap();
    let kept: Vec<_> = mail_mime::parse(&body)
        .attachments
        .iter()
        .map(|a| (a.part.clone(), a.stored))
        .collect();
    assert_eq!(
        (kept, mail_mime::part_content(&body, &[1, 2])),
        (
            vec![(vec![1, 2], true), (vec![2], false)],
            Some(b"\x89PNG\r\n\x1a\n".to_vec())
        )
    );
}

#[tokio::test]
async fn text_of_a_large_message_is_searchable() {
    let (server, mut store) = synced(&[report(1)]).await;
    fetch_all(&server, &mut store, SystemTime::now()).await;
    let found: Vec<MessageId> = search(&store, "has:attachment pelican", 10)
        .iter()
        .map(|m| m.id)
        .collect();
    assert_eq!(found, [id(&store, 1)]);
}

#[tokio::test]
async fn large_message_has_no_source_until_asked() {
    let (server, mut store) = synced(&[report(1)]).await;
    fetch_all(&server, &mut store, SystemTime::now()).await;
    assert_eq!(store.source(id(&store, 1)).unwrap(), None);
}

#[tokio::test]
async fn source_of_a_large_message_is_fetched_whole_and_kept() {
    let (server, mut store) = synced(&[report(1)]).await;
    fetch_all(&server, &mut store, SystemTime::now()).await;
    let message = id(&store, 1);
    let source = fetch_source(&mut session(&server).await, &mut store, message)
        .await
        .unwrap();
    assert_eq!(
        (
            source == report(1),
            store.source(message).unwrap() == Some(report(1))
        ),
        (true, true)
    );
}

#[tokio::test]
async fn text_parts_never_replace_the_whole_message() {
    let (server, mut store) = synced(&[report(1)]).await;
    let message = id(&store, 1);
    fetch_source(&mut session(&server).await, &mut store, message)
        .await
        .unwrap();
    store
        .save_text_parts(message, b"Subject: partial\r\n\r\n")
        .unwrap();
    assert_eq!(store.body(message).unwrap(), Some(report(1)));
}

#[tokio::test]
async fn large_pgp_message_is_stored_whole() {
    let (server, mut store) = synced(&[encrypted(1)]).await;
    fetch_all(&server, &mut store, SystemTime::now()).await;
    assert_eq!(store.source(id(&store, 1)).unwrap(), Some(encrypted(1)));
}

#[tokio::test]
async fn pgp_message_over_a_batch_is_left_for_opening() {
    let (server, mut store) = synced(&[encrypted_of(1, 9)]).await;
    let events = fetch_all(&server, &mut store, SystemTime::now()).await;
    assert_eq!(
        (
            events,
            server.take_section_fetches(),
            failures(&store, 1),
            body_of(&store, 1)
        ),
        (Vec::new(), Vec::<Vec<Uid>>::new(), Some(0), None)
    );
}

#[tokio::test]
async fn pgp_message_left_for_opening_is_not_looked_at_again_for_a_day() {
    let (server, mut store) = synced(&[encrypted_of(1, 9)]).await;
    let start = SystemTime::now();
    fetch_all(&server, &mut store, start).await;
    let wanted = |now| store.bodies_wanted(inbox(&store), now, 10).unwrap().len();
    let later = Duration::from_secs(24 * 60 * 60) + MINUTE;
    assert_eq!((wanted(start + 23 * 60 * MINUTE), wanted(start + later)), (0, 1));
}

#[tokio::test]
async fn opening_a_pgp_message_left_by_the_background_fetches_it_whole() {
    let (server, mut store) = synced(&[encrypted_of(1, 9)]).await;
    fetch_all(&server, &mut store, SystemTime::now()).await;
    let message = id(&store, 1);
    let body = fetch_body(&mut session(&server).await, &mut store, message)
        .await
        .unwrap();
    assert!(body == encrypted_of(1, 9));
}

#[tokio::test]
async fn opening_a_large_message_leaves_its_attachment_on_the_server() {
    let (server, mut store) = synced(&[report(1)]).await;
    let message = id(&store, 1);
    let body = fetch_body(&mut session(&server).await, &mut store, message)
        .await
        .unwrap();
    let body = String::from_utf8(body).unwrap();
    assert_eq!(
        (body.contains("pelican"), body.contains(ATTACHED)),
        (true, false),
        "{body}"
    );
}

#[tokio::test]
async fn unreadable_message_does_not_stop_the_others() {
    let (server, mut store) = synced(&[small(1), small(2), small(3)]).await;
    server.break_message("INBOX", uid(2));
    fetch_all(&server, &mut store, SystemTime::now()).await;
    let stored = [1, 2, 3].map(|n| body_of(&store, n).is_some());
    assert_eq!(stored, [true, false, true]);
}

#[tokio::test]
async fn unreadable_message_keeps_its_headers() {
    let (server, mut store) = synced(&[small(1), small(2)]).await;
    server.break_message("INBOX", uid(2));
    fetch_all(&server, &mut store, SystemTime::now()).await;
    let subject = store.message(id(&store, 2)).unwrap().unwrap().envelope.subject;
    assert_eq!(subject.as_deref(), Some("Message 2"));
}

#[tokio::test]
async fn unreadable_message_is_retried_only_after_a_minute() {
    let (server, mut store) = synced(&[small(1), small(2)]).await;
    server.break_message("INBOX", uid(2));
    let start = SystemTime::now();
    fetch_all(&server, &mut store, start).await;
    fetch_all(&server, &mut store, start + MINUTE / 2).await;
    let after_half_a_minute = failures(&store, 2);
    fetch_all(&server, &mut store, start + MINUTE + Duration::from_secs(1)).await;
    assert_eq!((after_half_a_minute, failures(&store, 2)), (Some(1), Some(2)));
}

#[tokio::test]
async fn empty_body_is_recorded_as_failed() {
    let (server, mut store) = synced(&[small(1)]).await;
    server.cut_body("INBOX", uid(1), 0);
    fetch_all(&server, &mut store, SystemTime::now()).await;
    assert_eq!((body_of(&store, 1), failures(&store, 1)), (None, Some(1)));
}

#[tokio::test]
async fn body_far_shorter_than_its_size_is_recorded_as_failed() {
    let (server, mut store) = synced(&[small(1)]).await;
    server.cut_body("INBOX", uid(1), small(1).len() / 3);
    fetch_all(&server, &mut store, SystemTime::now()).await;
    assert_eq!((body_of(&store, 1), failures(&store, 1)), (None, Some(1)));
}

#[tokio::test]
async fn body_a_little_shorter_than_its_size_is_saved() {
    let raw = small(1);
    let (server, mut store) = synced(std::slice::from_ref(&raw)).await;
    server.cut_body("INBOX", uid(1), raw.len() - 4);
    fetch_all(&server, &mut store, SystemTime::now()).await;
    assert_eq!(
        store.source(id(&store, 1)).unwrap(),
        Some(raw[..raw.len() - 4].to_vec())
    );
}

#[tokio::test]
async fn retries_widen_to_fifteen_minutes_after_three_failures() {
    let (server, mut store) = synced(&[small(1)]).await;
    server.break_message("INBOX", uid(1));
    let mut now = SystemTime::now();
    for _ in 0..3 {
        fetch_all(&server, &mut store, now).await;
        now += MINUTE;
    }
    fetch_all(&server, &mut store, now).await;
    let fourth = failures(&store, 1);
    fetch_all(&server, &mut store, now + 14 * MINUTE).await;
    assert_eq!((fourth, failures(&store, 1)), (Some(4), Some(4)));
}

#[tokio::test]
async fn opening_an_unreadable_message_fetches_it_at_once() {
    let (server, mut store) = synced(&[small(1)]).await;
    server.break_message("INBOX", uid(1));
    fetch_all(&server, &mut store, SystemTime::now()).await;
    let message = id(&store, 1);
    let body = fetch_body(&mut session(&server).await, &mut store, message).await;
    assert_eq!(body, Ok(small(1)));
}

#[tokio::test]
async fn opened_message_is_no_longer_wanted() {
    let (server, mut store) = synced(&[small(1)]).await;
    server.break_message("INBOX", uid(1));
    fetch_all(&server, &mut store, SystemTime::now()).await;
    let message = id(&store, 1);
    fetch_body(&mut session(&server).await, &mut store, message)
        .await
        .unwrap();
    assert_eq!(failures(&store, 1), None);
}

#[tokio::test]
async fn fetch_waits_for_its_bytes_in_the_shared_budget() {
    let (server, mut store) = synced(&[small(1)]).await;
    let budget = ByteBudget::new(BUDGET);
    let held = budget.reserve(BUDGET).await;
    let mut imap = session(&server).await;
    let mut fetch = pin!(fetch_bodies(
        &mut imap,
        &mut store,
        &budget,
        ACCOUNT,
        SystemTime::now(),
        |_| {}
    ));
    let waiting = poll_fn(|cx| Poll::Ready(fetch.as_mut().poll(cx).is_pending())).await;
    let fetched_while_held = server.take_section_fetches().len();
    drop(held);
    fetch.await.unwrap();
    assert_eq!(
        (waiting, fetched_while_held, server.take_section_fetches().len()),
        (true, 0, 1)
    );
}

fn sendable<F: Future + Send>(future: F) -> F {
    future
}

#[tokio::test]
async fn background_fetch_can_run_on_a_task_of_its_own() {
    let (server, mut store) = synced(&[small(1)]).await;
    let budget = ByteBudget::new(BUDGET);
    let mut imap = session(&server).await;
    let fetch = fetch_bodies(&mut imap, &mut store, &budget, ACCOUNT, SystemTime::now(), |_| {});
    sendable(fetch).await.unwrap();
    assert!(body_of(&store, 1).is_some());
}

#[tokio::test]
async fn renumbered_mailbox_is_left_for_the_next_sync() {
    let (server, mut store) = synced(&[small(1)]).await;
    server.change_uid_validity("INBOX").unwrap();
    fetch_all(&server, &mut store, SystemTime::now()).await;
    assert_eq!(
        (server.take_section_fetches().len(), failures(&store, 1)),
        (0, Some(0))
    );
}

fn now_or_never<T>(future: impl Future<Output = T>) -> T {
    match pin!(future).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(value) => value,
        Poll::Pending => panic!("future is pending"),
    }
}

/// A store synced with the Inbox of a server holding `count` small messages, and a hook that
/// renumbers that Inbox and syncs it on another connection. The store lives in the `TempDir`.
async fn renumbering(count: u32) -> (TempDir, FakeServer, Store, impl FnOnce() + Send + 'static) {
    let server = FakeServer::new("ada", "secret");
    for n in 1..=count {
        server.deliver("INBOX", &small(n)).unwrap();
    }
    let Fixture {
        dir, path, mut store, ..
    } = open();
    sync_account(&mut session(&server).await, &mut store, ACCOUNT, |_| {})
        .await
        .unwrap();
    let mut live_sync = Store::open(&path, &key()).unwrap();
    let live = server.clone();
    let renumber = move || {
        live.change_uid_validity("INBOX").unwrap();
        now_or_never(async {
            sync_account(&mut session(&live).await, &mut live_sync, ACCOUNT, |_| {}).await
        })
        .unwrap();
    };
    (dir, server, store, renumber)
}

#[tokio::test]
async fn message_removed_during_a_fetch_does_not_stop_the_others() {
    let server = FakeServer::new("ada", "secret");
    for n in 1..=3 {
        server.deliver("INBOX", &small(n)).unwrap();
    }
    let Fixture {
        dir: _dir,
        path,
        mut store,
        ..
    } = open();
    sync_account(&mut session(&server).await, &mut store, ACCOUNT, |_| {})
        .await
        .unwrap();
    let removed = id(&store, 2);
    let mut live_sync = Store::open(&path, &key()).unwrap();
    server.after_next("fetch_sections", move || {
        live_sync.remove_message(removed).unwrap();
    });
    let events = fetch_all(&server, &mut store, SystemTime::now()).await;
    let stored = [1, 3].map(|n| body_of(&store, n).is_some());
    assert_eq!((events, stored), (Vec::new(), [true, true]));
}

#[tokio::test]
async fn mailbox_renumbered_during_a_fetch_gets_no_bodies() {
    let (_dir, server, mut store, renumber) = renumbering(3).await;
    server.after_next("fetch_sections", renumber);
    fetch_all(&server, &mut store, SystemTime::now()).await;
    let with_body = (1..=3).filter(|&n| body_of(&store, n).is_some()).count();
    assert_eq!(with_body, 0);
}

#[tokio::test]
async fn mailbox_renumbered_between_pages_is_fetched_no_further() {
    let (_dir, server, mut store, renumber) = renumbering(201).await;
    for n in 2..=201 {
        server.break_message("INBOX", uid(n));
    }
    server.after_next("fetch_structures", renumber);
    fetch_all(&server, &mut store, SystemTime::now()).await;
    assert_eq!(
        (server.take_section_fetches(), body_of(&store, 1)),
        (Vec::<Vec<Uid>>::new(), None)
    );
}

#[tokio::test]
async fn refused_fetch_is_neither_split_nor_counted_against_its_messages() {
    let (server, mut store) = synced(&[small(1), small(2), small(3)]).await;
    let throttled = Error::Deferred("NO [THROTTLED] try later".into());
    server.fail_next("fetch_sections", throttled.clone());
    let events = fetch_all(&server, &mut store, SystemTime::now()).await;
    let failures: Vec<Option<u32>> = (1..=3).map(|n| failures(&store, n)).collect();
    assert_eq!(
        (events, server.take_section_fetches(), failures),
        (
            vec![SyncEvent::Failed {
                mailbox: "INBOX".into(),
                error: throttled
            }],
            Vec::<Vec<Uid>>::new(),
            vec![Some(0); 3]
        )
    );
}

#[tokio::test]
async fn lost_connection_stops_the_fetch() {
    let (server, mut store) = synced(&[small(1)]).await;
    server.fail_next("fetch_sections", Error::Network("reset".into()));
    let budget = ByteBudget::new(BUDGET);
    let result = fetch_bodies(
        &mut session(&server).await,
        &mut store,
        &budget,
        ACCOUNT,
        SystemTime::now(),
        |_| {},
    )
    .await;
    assert_eq!(
        (result, failures(&store, 1)),
        (Err(Error::Network("reset".into())), Some(0))
    );
}
