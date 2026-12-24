//! A server's bytes through the IMAP session: responses, literals and IDLE updates, cut into reads of any size.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|input: &[u8]| {
    imap::fuzz::run(input);
});
