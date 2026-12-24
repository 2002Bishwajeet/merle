//! A received message through everything that reads it as MIME.
#![no_main]

use libfuzzer_sys::fuzz_target;
use mail_mime::{TransferDecoder, decode_text, parse, pgp_payload, smime_payload, with_part_contents};

fuzz_target!(|raw: &[u8]| {
    let message = parse(raw);
    message.plain_text();
    pgp_payload(raw);
    smime_payload(raw);

    let paths: Vec<&[u32]> = message.attachments.iter().map(|a| a.part.as_slice()).collect();
    let mut attachments = message.attachments.iter();
    with_part_contents(raw, &paths, |content| {
        let attachment = attachments.next().expect("one call for each path");
        let content = content.expect("a listed part is found at its path");
        decode_text(attachment.charset.as_deref(), &content);

        let body = raw
            .get(attachment.body.clone())
            .expect("a part's body lies in its message");
        let mut whole = Vec::new();
        TransferDecoder::new(attachment.encoding).decode(body, &mut whole);
        let mut bytewise = Vec::new();
        let mut decoder = TransferDecoder::new(attachment.encoding);
        for byte in body.chunks(1) {
            decoder.decode(byte, &mut bytewise);
        }
        assert_eq!(whole, bytewise);
    });
});
