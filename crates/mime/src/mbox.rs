//! Reading mbox files: the mail Thunderbird, Apple Mail and most others keep or export.
//!
//! Every variant starts a message with a `From ` line. What they do about a body line that starts the
//! same differs (RFC 4155, <https://www.loc.gov/preservation/digital/formats/fdd/fdd000383.shtml>):
//! mboxo and mboxrd put a `>` before it, mboxcl2 gives the body's length in Content-Length, mboxcl does
//! both, and some writers do neither.

use std::io::{self, BufRead, Read as _, Seek};

const FROM: &[u8] = b"From ";
/// A line is read this much at a time, so one without an end isn't held whole.
const LINE_PIECE: u64 = 64 * 1024;

/// What [`Mbox::next`] read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Entry {
    /// A message, now in the buffer.
    Message,
    /// A message over the limit, which was passed over.
    TooLarge,
}

/// Whether `file` starts as an mbox does, and not as a text that begins with "From".
pub fn is_mbox(file: impl BufRead) -> io::Result<bool> {
    let mut file = file.take(LINE_PIECE);
    let (mut first, mut second) = (Vec::new(), Vec::new());
    file.read_until(b'\n', &mut first)?;
    if !first.starts_with(FROM) {
        return Ok(false);
    }
    file.read_until(b'\n', &mut second)?;
    Ok(has_date(&first) || is_field(&second))
}

/// Reads the messages of an mbox file one after another, holding no more than one.
pub struct Mbox<R> {
    file: R,
    /// Most bytes of a message that is read.
    limit: usize,
    /// The line read last, or a piece of a long one.
    line: Vec<u8>,
    /// The line after it, when that had to be seen first.
    ahead: Option<Vec<u8>>,
    /// The `From ` line of the next message was read.
    started: bool,
    /// How long the file is, once a Content-Length asked.
    size: Option<u64>,
}

impl<R: BufRead + Seek> Mbox<R> {
    pub fn new(file: R, limit: usize) -> Self {
        Self {
            file,
            limit,
            line: Vec::new(),
            ahead: None,
            started: false,
            size: None,
        }
    }

    /// Reads the next message into `raw`, without its `From ` line and with the lines the file quotes as
    /// they were. `None` at the end of the file.
    pub fn next(&mut self, raw: &mut Vec<u8>) -> io::Result<Option<Entry>> {
        raw.clear();
        while !self.started {
            if !self.read_line()? {
                return Ok(None);
            }
            self.started = self.line.starts_with(FROM);
        }
        self.started = false;
        let mut kept = Kept {
            raw,
            limit: self.limit,
            too_large: false,
        };
        let mut length = None;
        let (mut in_header, mut after_blank, mut at_start) = (true, false, true);
        while self.read_line()? {
            if at_start && self.line.starts_with(FROM) && self.separates(after_blank)? {
                self.started = true;
                break;
            }
            let blank = at_start && is_blank(&self.line);
            let ends = self.line.ends_with(b"\n");
            if in_header && at_start {
                length = content_length(&self.line).or(length);
            }
            match at_start && !in_header && is_quoted(&self.line) {
                true => kept.push(&self.line[1..]),
                false => kept.push(&self.line),
            }
            if in_header && blank {
                in_header = false;
                if let Some(length) = length
                    && self.ends_message(length)?
                {
                    self.read_body(length, &mut kept)?;
                }
            }
            (after_blank, at_start) = (blank, ends);
        }
        Ok(Some(match kept.too_large {
            true => Entry::TooLarge,
            false => {
                drop_last_blank_line(raw);
                Entry::Message
            }
        }))
    }

    /// Reads a line, or a piece of a long one, into `line`; `false` at the end of the file.
    fn read_line(&mut self) -> io::Result<bool> {
        if let Some(ahead) = self.ahead.take() {
            self.line = ahead;
            return Ok(!self.line.is_empty());
        }
        self.line.clear();
        (&mut self.file)
            .take(LINE_PIECE)
            .read_until(b'\n', &mut self.line)?;
        Ok(!self.line.is_empty())
    }

    /// Whether the `From ` line read last starts a message. One with a date, as every writer but newer
    /// Thunderbirds puts there, always does. One without does after a blank line and before a header.
    fn separates(&mut self, after_blank: bool) -> io::Result<bool> {
        if has_date(&self.line) {
            return Ok(true);
        }
        if !after_blank {
            return Ok(false);
        }
        let mut next = Vec::new();
        (&mut self.file).take(LINE_PIECE).read_until(b'\n', &mut next)?;
        let separates = is_field(&next);
        self.ahead = Some(next);
        Ok(separates)
    }

    /// Whether a message starts, or the file ends, `length` bytes from here. A length that is off is not
    /// followed.
    fn ends_message(&mut self, length: u64) -> io::Result<bool> {
        let here = self.file.stream_position()?;
        let size = match self.size {
            Some(size) => size,
            None => {
                let size = self.file.seek(io::SeekFrom::End(0))?;
                self.file.seek(io::SeekFrom::Start(here))?;
                *self.size.insert(size)
            }
        };
        let within = here.checked_add(length).is_some_and(|end| end <= size);
        let (true, Ok(forward)) = (within, i64::try_from(length)) else {
            return Ok(false);
        };
        self.file.seek_relative(forward)?;
        let mut after = Vec::new();
        (&mut self.file).take(9).read_to_end(&mut after)?;
        let read = i64::try_from(after.len()).unwrap_or_default();
        self.file.seek_relative(-forward - read)?;
        let next = after.trim_ascii_start();
        Ok(next.is_empty() || next.starts_with(FROM))
    }

    /// Reads a body of `length` bytes. An mboxcl file quotes its `From ` lines all the same and an mboxcl2
    /// file doesn't, so a body with an unquoted one has the others as they were.
    fn read_body(&mut self, length: u64, kept: &mut Kept) -> io::Result<()> {
        let start = kept.raw.len();
        let mut left = length;
        while left > 0 {
            self.line.clear();
            let read = (&mut self.file)
                .take(left.min(LINE_PIECE))
                .read_until(b'\n', &mut self.line)?;
            if read == 0 {
                break;
            }
            left -= u64::try_from(read).unwrap_or(left);
            kept.push(&self.line);
        }
        if !kept.too_large {
            unquote_from(kept.raw, start);
        }
        Ok(())
    }
}

/// The message being read, dropped once it is over the limit.
struct Kept<'a> {
    raw: &'a mut Vec<u8>,
    limit: usize,
    too_large: bool,
}

impl Kept<'_> {
    fn push(&mut self, line: &[u8]) {
        self.too_large |= self.raw.len() + line.len() > self.limit;
        match self.too_large {
            true => *self.raw = Vec::new(),
            false => self.raw.extend_from_slice(line),
        }
    }
}

/// Takes the quoting off the lines of `raw` from `start` on, unless one there is unquoted.
fn unquote_from(raw: &mut Vec<u8>, start: usize) {
    let lines = || raw[start..].split_inclusive(|&byte| byte == b'\n');
    if lines().any(|line| line.starts_with(FROM)) || !lines().any(is_quoted) {
        return;
    }
    let body = raw.split_off(start);
    for line in body.split_inclusive(|&byte| byte == b'\n') {
        raw.extend_from_slice(&line[usize::from(is_quoted(line))..]);
    }
}

/// Whether `line` is a `From ` line with at least one `>` before it. mboxrd puts one more before each,
/// and mboxo's one is taken off the same way.
fn is_quoted(line: &[u8]) -> bool {
    let from = line.iter().position(|&byte| byte != b'>');
    from.is_some_and(|marks| marks > 0 && line[marks..].starts_with(FROM))
}

fn is_blank(line: &[u8]) -> bool {
    matches!(line, b"\n" | b"\r\n")
}

/// The writer puts a blank line after each message, which is not part of it.
fn drop_last_blank_line(raw: &mut Vec<u8>) {
    for end in [&b"\r\n"[..], b"\n"] {
        if let Some(rest) = raw.strip_suffix(end) {
            if rest.ends_with(b"\n") {
                raw.truncate(rest.len());
            }
            return;
        }
    }
}

const MONTHS: [&[u8]; 12] = [
    b"Jan", b"Feb", b"Mar", b"Apr", b"May", b"Jun", b"Jul", b"Aug", b"Sep", b"Oct", b"Nov", b"Dec",
];

/// Whether the `From ` line `line` has a month, a time of day and a year, as asctime writes them.
fn has_date(line: &[u8]) -> bool {
    let words = || {
        line.split(u8::is_ascii_whitespace)
            .filter(|word| !word.is_empty())
    };
    let is_time =
        |word: &[u8]| word.contains(&b':') && word.iter().all(|&byte| byte.is_ascii_digit() || byte == b':');
    words().any(|word| MONTHS.contains(&word))
        && words().any(is_time)
        && words().any(|word| word.len() == 4 && word.iter().all(u8::is_ascii_digit))
}

/// Whether `line` is a header field (RFC 5322 §2.2).
fn is_field(line: &[u8]) -> bool {
    let name = line.iter().position(|&byte| byte == b':');
    name.is_some_and(|end| end > 0 && line[..end].iter().all(u8::is_ascii_graphic))
}

fn content_length(line: &[u8]) -> Option<u64> {
    let (name, value) = line.split_at_checked(b"Content-Length:".len())?;
    if !name.eq_ignore_ascii_case(b"Content-Length:") {
        return None;
    }
    std::str::from_utf8(value).ok()?.trim().parse().ok()
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use proptest::prelude::*;

    use super::*;

    fn read(file: &str) -> Vec<String> {
        read_up_to(file, usize::MAX)
            .into_iter()
            .map(|(_, raw)| raw)
            .collect()
    }

    fn read_up_to(file: &str, limit: usize) -> Vec<(Entry, String)> {
        let mut mbox = Mbox::new(Cursor::new(file.as_bytes()), limit);
        let mut raw = Vec::new();
        let mut all = Vec::new();
        while let Some(entry) = mbox.next(&mut raw).unwrap() {
            all.push((entry, String::from_utf8(raw.clone()).unwrap()));
        }
        all
    }

    const LINE: &str = "From ada@example.org Tue Dec 29 03:05:15 2026\n";

    #[test]
    fn quoted_from_lines_lose_one_mark_and_split_nothing() {
        let file = format!(
            "{LINE}Subject: One\n\nDear Bob,\n\n>From here on it is easy.\n>>From an older mail.\n> From a reply.\n\n\
             {LINE}Subject: Two\n\nHi\n\n"
        );
        assert_eq!(
            read(&file),
            [
                "Subject: One\n\nDear Bob,\n\nFrom here on it is easy.\n>From an older mail.\n> From a reply.\n",
                "Subject: Two\n\nHi\n"
            ]
        );
    }

    #[test]
    fn an_unquoted_from_line_in_a_text_splits_nothing() {
        let file = format!(
            "{LINE}Subject: One\n\nDear Bob,\n\nFrom here on it is easy.\nBye\n\n{LINE}Subject: Two\n\nHi\n"
        );
        assert_eq!(
            read(&file),
            [
                "Subject: One\n\nDear Bob,\n\nFrom here on it is easy.\nBye\n",
                "Subject: Two\n\nHi\n"
            ]
        );
    }

    #[test]
    fn a_from_line_without_a_date_starts_a_message_before_a_header() {
        let file = "From \r\nSubject: One\r\n\r\nHi\r\n\r\nFrom \r\nSubject: Two\r\n\r\nHo\r\n\r\n";
        assert_eq!(
            read(file),
            ["Subject: One\r\n\r\nHi\r\n", "Subject: Two\r\n\r\nHo\r\n"]
        );
    }

    #[test]
    fn a_length_keeps_an_unquoted_from_line_in_its_message() {
        let body = format!("Forwarded:\n\n{LINE}Subject: Old\n\n>From me\n");
        let file = format!(
            "{LINE}Subject: One\nContent-Length: {}\n\n{body}\n{LINE}Subject: Two\n\nHi\n",
            body.len()
        );
        assert_eq!(
            read(&file),
            [
                format!("Subject: One\nContent-Length: {}\n\n{body}", body.len()),
                "Subject: Two\n\nHi\n".to_owned()
            ]
        );
    }

    #[test]
    fn a_length_beside_quoted_lines_unquotes_them() {
        let body = "Dear Bob,\n>From here on it is easy.\n";
        let file = format!(
            "{LINE}Content-Length: {}\n\n{body}\n{LINE}Subject: Two\n\nHi\n",
            body.len()
        );
        let [first, _] = &read(&file)[..] else { panic!() };
        assert!(
            first.ends_with("Dear Bob,\nFrom here on it is easy.\n"),
            "{first}"
        );
    }

    #[test]
    fn a_wrong_length_is_not_followed() {
        for length in ["3", "17", "99999", "18446744073709551615", "-1", "many"] {
            let file = format!("{LINE}Content-Length: {length}\n\nHello Bob\n\n{LINE}Subject: Two\n\nHi\n");
            assert_eq!(
                read(&file),
                [
                    format!("Content-Length: {length}\n\nHello Bob\n"),
                    "Subject: Two\n\nHi\n".to_owned()
                ]
            );
        }
    }

    #[test]
    fn a_message_past_the_limit_is_passed_over_without_being_held() {
        let long = "x".repeat(200 * 1024);
        let file = format!("{LINE}Subject: One\n\n{long}\n{long}\n\n{LINE}Subject: Two\n\nHi\n");
        let mut mbox = Mbox::new(Cursor::new(file.as_bytes()), 100 * 1024);
        let mut raw = Vec::new();
        assert_eq!(mbox.next(&mut raw).unwrap(), Some(Entry::TooLarge));
        assert!(raw.capacity() <= 200 * 1024 && mbox.line.capacity() <= 200 * 1024);
        assert_eq!(mbox.next(&mut raw).unwrap(), Some(Entry::Message));
        assert_eq!(raw, b"Subject: Two\n\nHi\n");
    }

    #[test]
    fn a_long_line_is_kept_whole() {
        let long = "x".repeat(200 * 1024);
        let file = format!("{LINE}Subject: One\n\n{long}From here\n");
        assert_eq!(read(&file), [format!("Subject: One\n\n{long}From here\n")]);
    }

    proptest! {
        #[test]
        fn what_a_writer_quotes_reads_back(bodies in prop::collection::vec(
            prop::collection::vec("(>{0,2}From )?[a-z:> ]{0,12}", 0..6), 1..5
        )) {
            let messages: Vec<String> = bodies
                .iter()
                .map(|lines| format!("Subject: Hi\n\n{}", lines.iter().map(|line| format!("{line}\n")).collect::<String>()))
                .collect();
            let mut file = String::new();
            for message in &messages {
                file.push_str(LINE);
                for line in message.split_inclusive('\n') {
                    if line.trim_start_matches('>').starts_with("From ") {
                        file.push('>');
                    }
                    file.push_str(line);
                }
                file.push('\n');
            }
            prop_assert_eq!(read(&file), messages);
        }

        #[test]
        fn any_bytes_end(file in prop::collection::vec(any::<u8>(), 0..400)) {
            let mut mbox = Mbox::new(Cursor::new([LINE.as_bytes(), &file].concat()), 100);
            let mut raw = Vec::new();
            while mbox.next(&mut raw).unwrap().is_some() {
                prop_assert!(raw.len() <= 100);
            }
        }
    }
}
