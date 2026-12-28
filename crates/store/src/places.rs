//! Where each attachment sits in its stored message, and reading one out of the compressed body
//! a chunk at a time, so taking one attachment of a large message never holds the rest (#416).

use std::io::Read as _;
use std::ops::Range;

use engine::MessageId;
use mail_mime::TransferEncoding;
use miniz_oxide::inflate::stream::{InflateState, inflate};
use miniz_oxide::{DataFormat, MZError, MZFlush, MZStatus};
use rusqlite::{MAIN_DB, OptionalExtension};

use crate::messages::list_attachments;
use crate::{Error, Result, Store};

const CHUNK: usize = 64 << 10;

/// An attachment of a stored message, as its listing places it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentPlace {
    pub name: Option<String>,
    pub content_type: String,
    /// Decoded size in bytes, or the size its Content-Disposition announces when not stored.
    pub size: u64,
    /// The IMAP section path of the part.
    pub part: Vec<u32>,
    pub encoding: TransferEncoding,
    /// The `charset` parameter of its Content-Type, as given.
    pub charset: Option<String>,
    /// The message is encrypted: the part is ciphertext, not the attachment the reader sees.
    pub sealed: bool,
    /// Its still transfer-encoded content in the stored body, unless stored without it.
    pub body: Option<Range<u64>>,
}

impl Store {
    /// Attachment `index`, from 0, of message `id` as its stored body lists it; `None` when it
    /// has no such attachment. A listing made before attachments were placed is made again
    /// from the stored body, once.
    pub fn attachment_place(&mut self, id: MessageId, index: usize) -> Result<Option<AttachmentPlace>> {
        Ok(self.attachment_places(id)?.into_iter().nth(index))
    }

    /// Every attachment of message `id`, in order, as [`Store::attachment_place`] gives each.
    pub fn attachment_places(&mut self, id: MessageId) -> Result<Vec<AttachmentPlace>> {
        let mut listed = self.listed_places(id)?;
        if listed.iter().any(|(placed, _)| !placed) {
            self.list_again(id)?;
            listed = self.listed_places(id)?;
        }
        Ok(listed.into_iter().map(|(_, place)| place).collect())
    }

    /// Lists the attachments of message `id` again from its stored body.
    fn list_again(&mut self, id: MessageId) -> Result<()> {
        if let Some(raw) = self.body(id)? {
            let parsed = mail_mime::parse(&raw);
            drop(raw);
            let tx = self.write()?;
            list_attachments(&tx, id, &parsed.attachments, parsed.is_encrypted())?;
            tx.commit()?;
        }
        Ok(())
    }

    /// The places listed for message `id` in order, each with whether the listing places it.
    fn listed_places(&self, id: MessageId) -> Result<Vec<(bool, AttachmentPlace)>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT filename, mime_type, size, section, encoding, charset, sealed, body_start, body_end
             FROM attachments WHERE message_id = ?1 ORDER BY CAST(part AS INTEGER)",
        )?;
        let rows = stmt.query_map([id.0], |row| {
            let section: Option<String> = row.get(3)?;
            let encoding: Option<String> = row.get(4)?;
            let sealed: bool = row.get(6)?;
            let start: Option<u64> = row.get(7)?;
            let end: Option<u64> = row.get(8)?;
            Ok((
                section.is_some() || sealed,
                AttachmentPlace {
                    name: row.get(0)?,
                    content_type: row.get(1)?,
                    size: row.get(2)?,
                    part: section.as_deref().map_or_default(parse_section),
                    encoding: encoding.as_deref().map_or_default(encoding_of),
                    charset: row.get(5)?,
                    sealed,
                    body: start.zip(end).map(|(start, end)| start..end),
                },
            ))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Hands `write` the bytes at `range` of message `id`'s stored body a chunk at a time,
    /// inflating the compressed body as it reads it and stopping once past `range`; false when
    /// no body is stored.
    pub fn stored_content<E: From<Error>>(
        &self,
        id: MessageId,
        range: Range<u64>,
        mut write: impl FnMut(&[u8]) -> std::result::Result<(), E>,
    ) -> std::result::Result<bool, E> {
        let corrupt = || E::from(Error::Database(format!("corrupt body of message {}", id.0)));
        let failed = |error: rusqlite::Error| E::from(error.into());
        let row: Option<i64> = self
            .conn
            .query_row("SELECT rowid FROM bodies WHERE message_id = ?1", [id.0], |row| {
                row.get(0)
            })
            .optional()
            .map_err(failed)?;
        let Some(row) = row else {
            return Ok(false);
        };
        let mut blob = self
            .conn
            .blob_open(MAIN_DB, "bodies", "raw", row, true)
            .map_err(failed)?;
        let mut state = InflateState::new_boxed(DataFormat::Raw);
        let (mut input, mut output) = (vec![0; CHUNK], vec![0; CHUNK]);
        let (mut start, mut filled, mut at) = (0, 0, 0u64);
        while at < range.end {
            if start == filled {
                filled = blob.read(&mut input).map_err(|_| corrupt())?;
                start = 0;
            }
            let result = inflate(&mut state, &input[start..filled], &mut output, MZFlush::None);
            start += result.bytes_consumed;
            let out = &output[..result.bytes_written];
            let end = at.saturating_add(u64::try_from(out.len()).map_err(|_| corrupt())?);
            let from = usize::try_from(range.start.saturating_sub(at)).unwrap_or(usize::MAX);
            let to = usize::try_from(range.end.saturating_sub(at)).unwrap_or(usize::MAX);
            if let Some(wanted) = out.get(from.min(out.len())..to.min(out.len()))
                && !wanted.is_empty()
            {
                write(wanted)?;
            }
            at = end;
            match result.status {
                Ok(MZStatus::StreamEnd) => break,
                Ok(_) | Err(MZError::Buf) if result.bytes_consumed > 0 || result.bytes_written > 0 => {}
                _ => return Err(corrupt()),
            }
        }
        Ok(true)
    }
}

pub(crate) fn encoding_name(encoding: TransferEncoding) -> &'static str {
    match encoding {
        TransferEncoding::Plain => "plain",
        TransferEncoding::QuotedPrintable => "quoted-printable",
        TransferEncoding::Base64 => "base64",
    }
}

fn encoding_of(name: &str) -> TransferEncoding {
    match name {
        "quoted-printable" => TransferEncoding::QuotedPrintable,
        "base64" => TransferEncoding::Base64,
        _ => TransferEncoding::Plain,
    }
}

fn parse_section(section: &str) -> Vec<u32> {
    section.split('.').filter_map(|n| n.parse().ok()).collect()
}

#[cfg(test)]
mod tests {
    use engine::{AccountId, Envelope, Flags, Mailbox, MessageSummary, Uid};
    use mail_mime::TransferDecoder;
    use tempfile::TempDir;

    use super::*;

    /// Bytes that barely compress, so the stored body spans many chunks.
    fn noise(len: usize, seed: u32) -> Vec<u8> {
        let mut x = seed;
        (0..len)
            .map(|_| {
                x = x.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                x.to_be_bytes()[1]
            })
            .collect()
    }

    fn base64_lines(data: &[u8]) -> String {
        const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for (n, chunk) in data.chunks(3).enumerate() {
            let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
            let v = u32::from_be_bytes([0, b[0], b[1], b[2]]);
            for i in 0..4 {
                if i <= chunk.len() {
                    out.push(char::from(
                        ALPHABET[usize::try_from((v >> (18 - 6 * i)) & 63).unwrap()],
                    ));
                } else {
                    out.push('=');
                }
            }
            if n % 19 == 18 {
                out.push_str("\r\n");
            }
        }
        out
    }

    fn stored(store: &mut Store, raw: &[u8]) -> MessageId {
        let inbox = store
            .save_mailbox(
                AccountId(1),
                &Mailbox {
                    name: "INBOX".into(),
                    delimiter: None,
                    role: None,
                    spare_role: None,
                    sync: None,
                },
            )
            .unwrap();
        let summary = MessageSummary {
            uid: Uid::new(1).unwrap(),
            flags: Flags::default(),
            envelope: Envelope::default(),
            modseq: None,
        };
        let id = store.add_messages(inbox, &[summary]).unwrap()[0];
        store.save_body(id, raw).unwrap();
        id
    }

    fn content(store: &Store, id: MessageId, place: &AttachmentPlace) -> Vec<u8> {
        let mut decoder = TransferDecoder::new(place.encoding);
        let mut out = Vec::new();
        let found = store
            .stored_content(id, place.body.clone().unwrap(), |chunk| {
                decoder.decode(chunk, &mut out);
                Ok::<_, Error>(())
            })
            .unwrap();
        assert!(found);
        decoder.finish(&mut out);
        out
    }

    fn three_files(pdf: &[u8], zip: &[u8]) -> Vec<u8> {
        format!(
            "From: bob@example.org\r\nMIME-Version: 1.0\r\n\
             Content-Type: multipart/mixed; boundary=\"b\"\r\n\r\n\
             --b\r\nContent-Type: text/plain\r\n\r\nThree files.\r\n\
             --b\r\nContent-Type: application/pdf; name=\"a.pdf\"\r\n\
             Content-Transfer-Encoding: base64\r\n\r\n{}\r\n\
             --b\r\nContent-Type: text/plain; name=\"notes.txt\"\r\n\
             Content-Disposition: attachment; filename=\"notes.txt\"\r\n\r\nplain notes\r\n\
             --b\r\nContent-Type: application/zip; name=\"b.zip\"\r\n\
             Content-Transfer-Encoding: base64\r\n\r\n{}\r\n--b--\r\n",
            base64_lines(pdf),
            base64_lines(zip),
        )
        .into_bytes()
    }

    #[test]
    fn a_placed_listing_gives_each_charset_without_loading_the_body() {
        let dir = TempDir::new().unwrap();
        let mut store = crate::drafts::tests::store(&dir);
        let raw = b"From: bob@example.org\r\nMIME-Version: 1.0\r\n\
            Content-Type: multipart/mixed; boundary=\"b\"\r\n\r\n\
            --b\r\nContent-Type: text/plain\r\n\r\nTwo files.\r\n\
            --b\r\nContent-Type: text/csv; charset=windows-1252; name=\"a.csv\"\r\n\
            Content-Disposition: attachment\r\n\r\nM\xfcller\r\n\
            --b\r\nContent-Type: application/zip; name=\"b.zip\"\r\n\r\nzip\r\n--b--\r\n";
        let id = stored(&mut store, raw);
        let before = crate::bodies_loaded();
        let places = store.attachment_places(id).unwrap();
        assert_eq!(
            (
                places
                    .iter()
                    .map(|place| (place.name.as_deref(), place.charset.as_deref()))
                    .collect::<Vec<_>>(),
                crate::bodies_loaded() - before
            ),
            (
                vec![(Some("a.csv"), Some("windows-1252")), (Some("b.zip"), None)],
                0
            )
        );
    }

    #[test]
    fn each_attachment_reads_out_of_the_stored_body_on_its_own() {
        let dir = TempDir::new().unwrap();
        let mut store = crate::drafts::tests::store(&dir);
        let (pdf, zip) = (noise(700_000, 1), noise(300_001, 2));
        let id = stored(&mut store, &three_files(&pdf, &zip));
        let first = store.attachment_place(id, 0).unwrap().unwrap();
        assert_eq!(
            (
                first.name.as_deref(),
                first.content_type.as_str(),
                first.size,
                first.sealed
            ),
            (Some("a.pdf"), "application/pdf", 700_000, false)
        );
        assert_eq!(content(&store, id, &first), pdf);
        let notes = store.attachment_place(id, 1).unwrap().unwrap();
        assert_eq!(content(&store, id, &notes), b"plain notes");
        let last = store.attachment_place(id, 2).unwrap().unwrap();
        assert_eq!(
            (last.part.as_slice(), last.encoding),
            (&[4][..], TransferEncoding::Base64)
        );
        assert_eq!(content(&store, id, &last), zip);
        assert_eq!(store.attachment_place(id, 3).unwrap(), None);
    }

    #[test]
    fn a_listing_from_before_places_is_placed_again_from_the_body() {
        let dir = TempDir::new().unwrap();
        let mut store = crate::drafts::tests::store(&dir);
        let zip = noise(1000, 3);
        let id = stored(&mut store, &three_files(b"%PDF-1.7", &zip));
        store
            .conn
            .execute(
                "UPDATE attachments SET section = NULL, encoding = NULL, body_start = NULL, body_end = NULL",
                [],
            )
            .unwrap();
        let last = store.attachment_place(id, 2).unwrap().unwrap();
        assert_eq!(content(&store, id, &last), zip);
    }

    #[test]
    fn an_encrypted_messages_parts_are_sealed() {
        let dir = TempDir::new().unwrap();
        let mut store = crate::drafts::tests::store(&dir);
        let raw = b"From: bob@example.org\r\nMIME-Version: 1.0\r\n\
            Content-Type: multipart/encrypted; protocol=\"application/pgp-encrypted\"; boundary=\"p\"\r\n\r\n\
            --p\r\nContent-Type: application/pgp-encrypted\r\n\r\nVersion: 1\r\n\
            --p\r\nContent-Type: application/octet-stream; name=\"encrypted.asc\"\r\n\r\n\
            -----BEGIN PGP MESSAGE-----\r\nhQEMA\r\n-----END PGP MESSAGE-----\r\n--p--\r\n";
        let id = stored(&mut store, raw);
        let place = store.attachment_place(id, 0).unwrap().unwrap();
        assert!(place.sealed);
    }
}
