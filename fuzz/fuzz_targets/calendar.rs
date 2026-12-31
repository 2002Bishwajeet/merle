//! The text of a calendar, as a server or an invitation has it, asked for what is on in a month and at any time.
#![no_main]

use jiff::tz::TimeZone;
use jiff::Timestamp;
use libfuzzer_sys::fuzz_target;
use mail_mime::occurrences;

const LIMIT: usize = 100;

fuzz_target!(|input: &[u8]| {
    let text = String::from_utf8_lossy(input);
    let from: Timestamp = "2027-03-01T00:00:00Z".parse().expect("a time");
    let to: Timestamp = "2027-04-01T00:00:00Z".parse().expect("a time");
    for (from, to) in [(from, to), (Timestamp::MIN, Timestamp::MAX)] {
        let found = occurrences(&text, from, to, &TimeZone::UTC, LIMIT);
        assert!(found.list.len() <= LIMIT);
        assert!(found.list.iter().all(|on| on.event < found.events.len()));
    }
});
