//! Properties of [`TransferDecoder`]: chunking never changes what it decodes, and it decodes what
//! `build_message` encodes.

use engine::Address;
use mail_mime::{Draft, NewAttachment, TransferDecoder, TransferEncoding, build_message, parse};
use proptest::prelude::*;
use proptest::sample::Index;

const ENCODINGS: [TransferEncoding; 3] = [
    TransferEncoding::Plain,
    TransferEncoding::QuotedPrintable,
    TransferEncoding::Base64,
];

/// Bytes rich in what the decoders treat specially: escapes, soft breaks, padding.
fn encoded_bytes() -> impl Strategy<Value = Vec<u8>> {
    let special = prop::sample::select(b"=\r\n \t0123456789ABCDEFabcdef+/".to_vec());
    prop::collection::vec(prop_oneof![any::<u8>(), special], 0..256)
}

fn decode(encoding: TransferEncoding, chunks: &[&[u8]]) -> Vec<u8> {
    let mut decoder = TransferDecoder::new(encoding);
    let mut out = Vec::new();
    for chunk in chunks {
        decoder.decode(chunk, &mut out);
    }
    decoder.finish(&mut out);
    out
}

/// `bytes` cut at `cuts`, in order.
fn split<'b>(bytes: &'b [u8], cuts: &[Index]) -> Vec<&'b [u8]> {
    let mut at: Vec<usize> = cuts.iter().map(|cut| cut.index(bytes.len() + 1)).collect();
    at.sort_unstable();
    let mut chunks = Vec::new();
    let mut start = 0;
    for end in at.into_iter().chain([bytes.len()]) {
        chunks.push(&bytes[start..end]);
        start = end;
    }
    chunks
}

proptest! {
    #[test]
    fn prop_transfer_decoder_chunk_invariant(
        input in encoded_bytes(),
        cuts in prop::collection::vec(any::<Index>(), 0..16),
    ) {
        let chunks = split(&input, &cuts);
        for encoding in ENCODINGS {
            prop_assert_eq!(decode(encoding, &chunks), decode(encoding, &[&input]), "{:?}", encoding);
        }
    }

    #[test]
    fn prop_transfer_round_trip(data in encoded_bytes()) {
        let address = Address { name: None, email: "a@example.com".to_owned() };
        let attachment = |content_type: &str| NewAttachment {
            name: "data.bin".to_owned(),
            content_type: content_type.to_owned(),
            data: data.clone(),
        };
        let draft = Draft {
            from: address.clone(),
            to: vec![address],
            cc: Vec::new(),
            subject: String::new(),
            text: Default::default(),
            signature: String::new(),
            quoted: String::new(),
            in_reply_to: None,
            references: Vec::new(),
            reply_to: None,
            // mail-builder picks quoted-printable or base64 for text, base64 for anything else.
            attachments: vec![attachment("text/plain"), attachment("application/octet-stream")],
            rich: false,
            quoted_html: String::new(),
            written_html: String::new(),
            inline: Vec::new(),
        };
        let raw = build_message(&draft);
        let parsed = parse(&raw);
        prop_assert_eq!(parsed.attachments.len(), 2);
        for attachment in &parsed.attachments {
            let decoded = decode(attachment.encoding, &[&raw[attachment.body.clone()]]);
            prop_assert_eq!(&decoded, &data, "{:?}", attachment.encoding);
        }
    }
}
