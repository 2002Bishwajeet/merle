//! A message as another mail app saved it in a file: with that app's marks in its header.

use engine::Flags;

/// The fields mail apps keep their own state in. They change with every mark, and are not the sender's,
/// but for a `Status` or `X-Status` that says something else than marks.
const OWN_FIELDS: [&str; 6] = [
    "Status",
    "X-Status",
    "X-Mozilla-Status",
    "X-Mozilla-Status2",
    "X-Mozilla-Keys",
    "Content-Length",
];
/// One of these is in the header of every message (RFC 5322 §3.6).
const MAIL_FIELDS: [&str; 9] = [
    "From",
    "Date",
    "Subject",
    "To",
    "Cc",
    "Message-ID",
    "Received",
    "Return-Path",
    "Sender",
];

/// `X-Mozilla-Status` as Thunderbird's `nsMsgMessageFlags` numbers it.
const MOZILLA_READ: u32 = 0x1;
const MOZILLA_REPLIED: u32 = 0x2;
const MOZILLA_STARRED: u32 = 0x4;
const MOZILLA_EXPUNGED: u32 = 0x8;
/// What mbox apps write in `Status` and in `X-Status`. Any other value is the sender's own.
const STATUS_LETTERS: &str = "RONU";
const X_STATUS_LETTERS: &str = "AFDT";

/// A message read from an mbox, Maildir or .eml file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SavedMessage {
    /// The message as it is sent: its lines end in CRLF, and the fields the mail app added are gone.
    pub raw: Vec<u8>,
    /// Whether it is read, starred and answered; `None` when its header says nothing of it.
    pub marks: Option<Flags>,
    /// It was deleted there and waits to be removed from the file.
    pub deleted: bool,
    /// Its header has a field that mail has. What has none is damaged, or no mail.
    pub is_mail: bool,
}

#[derive(Default)]
struct Marks {
    flags: Flags,
    deleted: bool,
}

/// The marks in a header, by what wrote them.
#[derive(Default)]
struct HeaderMarks {
    mozilla: Option<Marks>,
    letters: Option<Marks>,
}

impl SavedMessage {
    pub fn read(file: &[u8]) -> Self {
        let mut saved = Self {
            raw: Vec::with_capacity(file.len() + file.len() / 32),
            ..Self::default()
        };
        let (mut in_header, mut left_out) = (true, false);
        let mut marks = HeaderMarks::default();
        for line in file.split_inclusive(|&byte| byte == b'\n') {
            let text = line
                .strip_suffix(b"\r\n")
                .or_else(|| line.strip_suffix(b"\n"))
                .unwrap_or(line);
            if in_header && !text.starts_with(b" ") && !text.starts_with(b"\t") {
                in_header = !text.is_empty();
                left_out = saved.read_field(text, &mut marks);
            }
            if in_header && left_out {
                continue;
            }
            saved.raw.extend_from_slice(text);
            if line.ends_with(b"\n") {
                saved.raw.extend_from_slice(b"\r\n");
            }
        }
        if let Some(Marks { flags, deleted }) = marks.mozilla.or(marks.letters) {
            saved.marks = Some(flags);
            saved.deleted = deleted;
        }
        saved
    }

    /// Reads the first line of a header field; whether it is one the mail app added.
    fn read_field(&mut self, line: &[u8], marks: &mut HeaderMarks) -> bool {
        let Some((name, value)) = std::str::from_utf8(line)
            .ok()
            .and_then(|line| line.split_once(':'))
        else {
            return false;
        };
        let is = |field: &&str| field.eq_ignore_ascii_case(name);
        self.is_mail |= MAIL_FIELDS.iter().any(is);
        let Some(&own) = OWN_FIELDS.iter().find(|field| is(field)) else {
            return false;
        };
        let value = value.trim();
        match own {
            "X-Mozilla-Status" => {
                if let Ok(bits) = u32::from_str_radix(value, 16) {
                    let Marks { flags, deleted } = marks.mozilla.get_or_insert_default();
                    flags.seen |= bits & MOZILLA_READ != 0;
                    flags.answered |= bits & MOZILLA_REPLIED != 0;
                    flags.flagged |= bits & MOZILLA_STARRED != 0;
                    *deleted |= bits & MOZILLA_EXPUNGED != 0;
                }
            }
            "Status" | "X-Status" => {
                let known = match own {
                    "Status" => STATUS_LETTERS,
                    _ => X_STATUS_LETTERS,
                };
                if !value.chars().all(|letter| known.contains(letter)) {
                    return false;
                }
                let Marks { flags, deleted } = marks.letters.get_or_insert_default();
                flags.seen |= value.contains('R');
                flags.answered |= value.contains('A');
                flags.flagged |= value.contains('F');
                *deleted |= value.contains('D');
            }
            _ => {}
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marks(header: &str) -> Option<(bool, bool, bool)> {
        let saved = SavedMessage::read(format!("Subject: Hi\n{header}\n\nHello\n").as_bytes());
        let marks = saved.marks?;
        Some((marks.seen, marks.flagged, marks.answered))
    }

    #[test]
    fn each_apps_marks_are_read() {
        for (header, seen_starred_answered) in [
            ("X-Mozilla-Status: 0001", Some((true, false, false))),
            ("X-Mozilla-Status: 0006", Some((false, true, true))),
            ("X-Mozilla-Status: 0000", Some((false, false, false))),
            ("Status: RO", Some((true, false, false))),
            ("Status: O\nX-Status: AF", Some((false, true, true))),
            ("Status: \nX-Status:   ", Some((false, false, false))),
            ("X-Mozilla-Status: 0000\nStatus: RO", Some((false, false, false))),
            ("Status: RO\nX-Mozilla-Status: 0004", Some((false, true, false))),
            ("X-Mozilla-Status: wrong", None),
            ("X-Mozilla-Status: wrong\nStatus: RO", Some((true, false, false))),
            ("Status: Read", None),
            ("X-Mailer: Status: R", None),
        ] {
            assert_eq!(marks(header), seen_starred_answered, "{header}");
        }
    }

    #[test]
    fn a_deleted_message_is_told() {
        for (header, deleted) in [
            ("X-Mozilla-Status: 0009", true),
            ("X-Status: D", true),
            ("X-Status: AFD", true),
            ("X-Mozilla-Status: 0001\nX-Status: D", false),
            ("X-Mozilla-Status: 0001", false),
        ] {
            let saved = SavedMessage::read(format!("{header}\nSubject: Hi\n\nHello\n").as_bytes());
            assert_eq!(saved.deleted, deleted, "{header}");
        }
    }

    #[test]
    fn a_status_the_sender_wrote_is_no_mark() {
        for status in ["Status: Delivered", "Status: Done", "Status: D", "X-Status: DONE"] {
            let file = format!("{status}\r\nSubject: Hi\r\n\r\nHello\r\n");
            let saved = SavedMessage::read(file.as_bytes());
            assert_eq!((saved.deleted, saved.marks), (false, None), "{status}");
            assert_eq!(String::from_utf8(saved.raw).unwrap(), file);
        }
    }

    #[test]
    fn the_message_is_what_was_sent() {
        let file = "X-Mozilla-Status: 0001\nX-Mozilla-Keys: \n   \nSubject: Hi\n there\nStatus: R\n\nStatus: open\r\nBye";
        let saved = SavedMessage::read(file.as_bytes());
        assert_eq!(
            String::from_utf8(saved.raw).unwrap(),
            "Subject: Hi\r\n there\r\n\r\nStatus: open\r\nBye"
        );
        assert!(saved.is_mail);
    }

    #[test]
    fn what_has_no_mail_field_is_no_mail() {
        for file in [
            "",
            "\0\0\0\0",
            "\nSubject: Hi\n",
            "just text\n\nmore",
            "Foo: bar\n\nx",
        ] {
            assert!(!SavedMessage::read(file.as_bytes()).is_mail, "{file:?}");
        }
    }
}
