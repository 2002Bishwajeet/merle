//! What an agent's client and a browser hand the public endpoint before anyone signed in. The first byte says what it is.
#![no_main]

libfuzzer_sys::fuzz_target!(|input: &[u8]| {
    mail_mcp::authorize_any(input);
});
