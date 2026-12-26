//! An attachment a stranger sent through the reader agents are given it by. The first byte says which reader.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(
    init: {
        // A decoder's panic refuses the attachment. libFuzzer's hook would end the run before it is caught.
        drop(std::panic::take_hook());
    },
    |input: &[u8]| {
        mail_mcp::read_any(input);
    }
);
