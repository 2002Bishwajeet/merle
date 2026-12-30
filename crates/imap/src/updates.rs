use io_imap::codec::fragmentizer::{FragmentInfo, Fragmentizer};

/// Enough of a response's first line to read `* <n> <KIND>` or `* VANISHED`.
const PREFIX: u32 = 64;

/// Notices what a server reports of the selected mailbox on its own, in the response to any
/// command (RFC 3501 §7). `io-imap`'s commands drop untagged data they did not ask for, and the
/// server does not send it again, so without this IDLE would sleep through a change.
pub(crate) struct Updates {
    framing: Fragmentizer,
    exists: Option<u32>,
    changed: bool,
    answering: Option<Command>,
}

/// A command whose answer looks like a change, up to its tagged completion.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Command {
    Select,
    Fetch,
}

impl Updates {
    pub fn new() -> Self {
        Self {
            framing: Fragmentizer::new(PREFIX),
            exists: None,
            changed: false,
            answering: None,
        }
    }

    /// Reads server bytes as they arrive.
    pub fn observe(&mut self, bytes: &[u8]) {
        let Self {
            framing,
            exists,
            changed,
            answering,
        } = self;
        framing.enqueue_bytes(bytes);
        while let Some(fragment) = framing.progress() {
            if let FragmentInfo::Line { start: 0, .. } = fragment {
                let line = framing.fragment_bytes(fragment);
                if is_tagged(line) && answering.take() == Some(Command::Select) {
                    *changed = false;
                }
                *changed |= reports_change(line, exists, *answering == Some(Command::Fetch));
            }
        }
    }

    /// Starts a SELECT: what the server reports up to its tagged completion is the answer to
    /// the command, not a change; anything after it is.
    pub fn begin_select(&mut self) {
        self.changed = false;
        self.answering = Some(Command::Select);
    }

    /// Starts a FETCH: the FETCH responses up to its tagged completion are the answer to the
    /// command, not a change; one after it is, even when the same read brings both.
    pub fn begin_fetch(&mut self) {
        self.answering = Some(Command::Fetch);
    }

    /// Whether the mailbox changed since the last call.
    pub fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }
}

fn is_tagged(line: &[u8]) -> bool {
    !matches!(line.first(), None | Some(b'*' | b'+' | b'\r' | b'\n'))
}

/// Reads the start of a response line, keeping `exists` up to date.
fn reports_change(line: &[u8], exists: &mut Option<u32>, fetching: bool) -> bool {
    let mut words = line
        .split(u8::is_ascii_whitespace)
        .filter(|word| !word.is_empty());
    if words.next() != Some(b"*") {
        return false;
    }
    let (Some(first), second) = (words.next(), words.next()) else {
        return false;
    };
    let count = std::str::from_utf8(first).ok().and_then(|n| n.parse().ok());
    let kind = second.unwrap_or_default();
    let is = |name: &[u8]| kind.eq_ignore_ascii_case(name);
    match count {
        Some(n) if is(b"EXISTS") => exists.replace(n) != Some(n),
        Some(_) if is(b"EXPUNGE") => {
            *exists = exists.map(|n| n.saturating_sub(1));
            true
        }
        Some(_) if is(b"FETCH") => !fetching,
        None if first.eq_ignore_ascii_case(b"VANISHED") => {
            // RFC 7162 §3.2.10: a VANISHED without (EARLIER) lowers the message count.
            if !is(b"(EARLIER)") {
                *exists = None;
            }
            true
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    /// What a server sends between two looks at the updates, and the command the client gave first.
    #[derive(Debug, Clone)]
    struct Sent {
        bytes: Vec<u8>,
        /// Where the reads are cut, as places in `bytes`.
        cuts: Vec<prop::sample::Index>,
        command: Option<Command>,
    }

    /// Whole and broken responses, with literals that hold what looks like one.
    fn sent() -> impl Strategy<Value = Sent> {
        const PIECES: &[&str] = &[
            "* 30 EXISTS\r\n",
            "* 31 exists\n",
            "* 3 EXPUNGE\r\n",
            "* VANISHED 3:4\r\n",
            "* VANISHED (EARLIER) 3:4\r\n",
            "* 4 FETCH (FLAGS (\\Seen))\r\n",
            "* 1 FETCH (BODY[] {13}\r\n* 9 EXISTS\r\n\r\n)\r\n",
            "* 1 FETCH (BODY[] {3+}\r\n",
            "* OK [UIDVALIDITY 1] a line longer than the sixty-four bytes that are kept of it\r\n",
            "* 0000000000000000000000000000000000000000000000000000000000000000031 EXISTS\r\n",
            "+ idling\r\n",
            "A3 OK [READ-WRITE] SELECT completed\r\n",
            "* ",
            "30 ",
            " EXISTS",
            "{2}",
            "{99999999999}\r\n",
            "\r",
            "\n",
        ];
        let piece = prop_oneof![
            8 => prop::sample::select(PIECES).prop_map(|piece| piece.as_bytes().to_vec()),
            1 => prop::collection::vec(any::<u8>(), 0..8),
        ];
        (
            prop::collection::vec(piece, 0..6).prop_map(|pieces| pieces.concat()),
            prop::collection::vec(any::<prop::sample::Index>(), 0..12),
            prop::sample::select(&[None, Some(Command::Select), Some(Command::Fetch)][..]),
        )
            .prop_map(|(bytes, cuts, command)| Sent { bytes, cuts, command })
    }

    /// The change seen after each of `sent`, read as `reads` cuts it, and the count then known.
    fn seen(sent: &[Sent], reads: impl Fn(&Sent) -> Vec<&[u8]>) -> Vec<(bool, Option<u32>)> {
        let mut updates = Updates::new();
        sent.iter()
            .map(|sent| {
                match sent.command {
                    Some(Command::Select) => updates.begin_select(),
                    Some(Command::Fetch) => updates.begin_fetch(),
                    None => {}
                }
                for read in reads(sent) {
                    updates.observe(read);
                }
                (updates.take_changed(), updates.exists)
            })
            .collect()
    }

    fn cut(sent: &Sent) -> Vec<&[u8]> {
        let mut places: Vec<usize> = sent
            .cuts
            .iter()
            .map(|at| at.index(sent.bytes.len() + 1))
            .collect();
        places.sort_unstable();
        let mut start = 0;
        let mut reads = Vec::new();
        for end in places.into_iter().chain([sent.bytes.len()]) {
            reads.push(&sent.bytes[start..end]);
            start = end;
        }
        reads
    }

    proptest! {
        #[test]
        fn prop_changes_do_not_depend_on_how_reads_are_split(sent in prop::collection::vec(sent(), 1..6)) {
            let whole = seen(&sent, |sent| vec![&sent.bytes]);
            prop_assert_eq!(&seen(&sent, cut), &whole);
            prop_assert_eq!(&seen(&sent, |sent| sent.bytes.chunks(1).collect()), &whole);
        }
    }

    fn after(responses: &[&str], fetching: bool) -> bool {
        let mut updates = Updates::new();
        updates.observe(b"* 30 EXISTS\r\n");
        updates.take_changed();
        if fetching {
            updates.begin_fetch();
        }
        for response in responses {
            updates.observe(response.as_bytes());
        }
        updates.take_changed()
    }

    #[test]
    fn new_message_count_is_a_change() {
        assert!(after(&["* 31 EXISTS\r\n"], true));
    }

    #[test]
    fn repeated_message_count_is_no_change() {
        assert!(!after(&["* 30 EXISTS\r\n", "a1 OK done\r\n"], false));
    }

    #[test]
    fn expunge_and_vanished_are_changes() {
        assert!(after(&["* 3 EXPUNGE\r\n"], true));
        assert!(after(&["* VANISHED 3:4\r\n"], true));
    }

    fn exists_after_taking(vanished: &[u8]) -> bool {
        let mut updates = Updates::new();
        updates.observe(b"* 30 EXISTS\r\n");
        updates.observe(vanished);
        updates.take_changed();
        updates.observe(b"* 30 EXISTS\r\n");
        updates.take_changed()
    }

    #[test]
    fn message_count_after_vanished_is_a_change() {
        assert!(exists_after_taking(b"* VANISHED 1:2\r\n"));
    }

    #[test]
    fn vanished_earlier_keeps_the_message_count() {
        assert!(!exists_after_taking(b"* VANISHED (EARLIER) 1:2\r\n"));
    }

    #[test]
    fn fetch_is_a_change_only_outside_a_fetch() {
        let flags = "* 4 FETCH (FLAGS (\\Seen) UID 4)\r\n";
        assert_eq!((after(&[flags], false), after(&[flags], true)), (true, false));
    }

    #[test]
    fn a_blank_line_does_not_complete_a_fetch() {
        assert!(!after(&["\r\n* 4 FETCH (UID 4)\r\n"], true));
    }

    #[test]
    fn literal_text_is_not_read_as_a_response() {
        let body = "* 99 EXISTS\r\n* 2 EXPUNGE\r\n";
        let fetch = format!("* 1 FETCH (UID 1 BODY[] {{{}}}\r\n{body})\r\n", body.len());
        assert!(!after(&[&fetch], true));
    }

    #[test]
    fn a_response_split_across_reads_is_still_seen() {
        assert!(after(&["* 3", "1 EXIS", "TS\r\n"], true));
    }

    fn select_response(rest: &str) -> bool {
        let mut updates = Updates::new();
        updates.observe(b"* 30 EXISTS\r\n");
        updates.take_changed();
        updates.begin_select();
        let response =
            format!("* 30 EXISTS\r\n* OK [UIDVALIDITY 1]\r\nA3 OK [READ-WRITE] SELECT completed\r\n{rest}");
        updates.observe(response.as_bytes());
        updates.take_changed()
    }

    #[test]
    fn select_answer_is_not_a_change() {
        assert!(!select_response(""));
    }

    #[test]
    fn exists_after_the_tagged_select_completion_is_a_change() {
        assert!(select_response("* 31 EXISTS\r\n"));
    }

    #[test]
    fn select_completion_split_across_reads_still_separates_the_change() {
        let mut updates = Updates::new();
        updates.begin_select();
        for part in [
            "* 30 EXISTS\r\nA3 OK [READ-WR",
            "ITE] done\r\n* 3",
            "1 EXISTS\r\n",
        ] {
            updates.observe(part.as_bytes());
        }
        assert_eq!((updates.take_changed(), updates.take_changed()), (true, false));
        updates.observe(b"* 31 EXISTS\r\n");
        assert!(!updates.take_changed());
    }

    #[test]
    fn change_is_reported_once() {
        let mut updates = Updates::new();
        updates.observe(b"* 1 EXPUNGE\r\n");
        assert_eq!((updates.take_changed(), updates.take_changed()), (true, false));
    }
}
