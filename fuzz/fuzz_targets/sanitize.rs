//! A message's HTML through the sanitiser, or the input itself as HTML when it is no HTML message.
#![no_main]

use libfuzzer_sys::fuzz_target;
use mail_mime::{html_to_text, parse, sanitize_html};

#[path = "../../crates/mime/tests/safety/mod.rs"]
mod safety;

fuzz_target!(|input: &[u8]| {
    let message = parse(input);
    let html = message
        .html
        .unwrap_or_else(|| String::from_utf8_lossy(input).into_owned());
    let clean = sanitize_html(&html, &message.attachments).html;
    if let Some(tag) = safety::violation(&clean) {
        panic!("{tag} in {clean}");
    }
    html_to_text(&html);
});
