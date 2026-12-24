//! Properties of [`parse`]: total on any bytes, and the inverse of [`build_message`].

use engine::Address;
use mail_mime::{Draft, NewAttachment, build_message, parse, part_content};
use proptest::prelude::*;

/// Pieces of MIME structure, so generated input reaches past the first header.
const FRAGMENTS: &[&str] = &[
    "From: =?utf-8?B?w6k=?= <a@example.com>\r\n",
    "To: \"q\\\"uote\" <b@example.com>, group: c@example.com;\r\n",
    "Subject: =?iso-8859-1?Q?caf=E9?=\r\n",
    "Content-Type: multipart/mixed; boundary=b\r\n",
    "Content-Type: multipart/alternative; boundary=\"c\"\r\n",
    "Content-Type: message/rfc822\r\n",
    "Content-Type: text/html; charset=utf-8\r\n",
    "Content-Type: application/pgp-encrypted\r\n",
    "Content-Type: multipart/signed; protocol=\"application/pgp-signature\"; boundary=b\r\n",
    "Content-Disposition: attachment; filename*=utf-8''%C3%A9.bin; size=9\r\n",
    "Content-Transfer-Encoding: base64\r\n",
    "Content-Transfer-Encoding: quoted-printable\r\n",
    "Content-ID: <i@x>\r\n",
    " folded continuation\r\n",
    "\r\n",
    "--b\r\n",
    "--b--\r\n",
    "--c\r\n",
    "--c--\r\n",
    "SGVsbG8=\r\n",
    "caf=C3=A9=\r\n",
    "<p onclick=x>hi</p>\r\n",
    "-----BEGIN PGP MESSAGE-----\r\n",
];

fn raw_message() -> impl Strategy<Value = Vec<u8>> {
    let piece = prop_oneof![
        prop::sample::select(FRAGMENTS).prop_map(|fragment| fragment.as_bytes().to_vec()),
        prop::collection::vec(any::<u8>(), 0..64),
    ];
    let structured = prop::collection::vec(piece, 0..256).prop_map(|pieces| {
        let mut raw = pieces.concat();
        raw.truncate(64 * 1024);
        raw
    });
    prop_oneof![structured, prop::collection::vec(any::<u8>(), 0..=64 * 1024)]
}

/// Strings of `pattern` with single spaces between words and none at either end. A header field
/// drops white space at its ends, and mail-parser unfolds a fold in a run of spaces to one space
/// (#231).
fn single_spaced(pattern: &'static str) -> impl Strategy<Value = String> {
    pattern.prop_map(|text| text.split_whitespace().collect::<Vec<_>>().join(" "))
}

fn address() -> impl Strategy<Value = Address> {
    let name = prop_oneof![
        Just(String::new()),
        single_spaced("[A-Za-z0-9 .,\"'()<>@;:\\\\-]{1,30}"),
        single_spaced("\\PC{1,20}"),
    ]
    .prop_map(|name| Some(name).filter(|name| !name.is_empty()));
    let email = "[a-z0-9]{1,10}(\\.[a-z0-9]{1,5})?@[a-z]{1,10}\\.[a-z]{2,4}";
    (name, email).prop_map(|(name, email)| Address { name, email })
}

fn attachment() -> impl Strategy<Value = NewAttachment> {
    let name = prop_oneof!["[A-Za-z0-9 ._()-]{1,40}", "\\PC{1,30}"];
    let content_type = prop::sample::select(&["application/octet-stream", "text/plain", "image/png"][..]);
    let data = prop::collection::vec(any::<u8>(), 0..1024);
    (name, content_type, data).prop_map(|(name, content_type, data)| NewAttachment {
        name,
        content_type: content_type.to_owned(),
        data,
    })
}

fn draft() -> impl Strategy<Value = Draft> {
    let subject = prop_oneof![single_spaced("[ -~]{0,100}"), single_spaced("\\PC{0,60}")];
    let text = prop_oneof!["[ -~\n]{0,400}", "[\\PC\n]{0,200}"];
    (
        address(),
        prop::collection::vec(address(), 1..4),
        prop::collection::vec(address(), 0..3),
        subject,
        text,
        prop::collection::vec(attachment(), 0..=3),
    )
        .prop_map(|(from, to, cc, subject, text, attachments)| Draft {
            from,
            to,
            cc,
            subject,
            text,
            signature: String::new(),
            quoted: String::new(),
            in_reply_to: None,
            references: Vec::new(),
            reply_to: None,
            attachments,
            rich: false,
            quoted_html: String::new(),
            written_html: String::new(),
            inline: Vec::new(),
        })
}

proptest! {
    #[test]
    fn prop_parse_total(raw in raw_message()) {
        for attachment in parse(&raw).attachments {
            part_content(&raw, &attachment.part);
        }
    }

    #[test]
    fn prop_build_parse_round_trip(draft in draft()) {
        let raw = build_message(&draft);
        let parsed = parse(&raw);
        let envelope = &parsed.envelope;
        prop_assert_eq!(envelope.subject.as_deref().unwrap_or_default(), draft.subject.as_str());
        prop_assert_eq!(&envelope.from, &vec![draft.from.clone()]);
        prop_assert_eq!(&envelope.to, &draft.to);
        prop_assert_eq!(&envelope.cc, &draft.cc);
        // Lines end in CRLF on the wire (RFC 5322 §2.1), and the parsed body keeps them.
        let text = parsed.text.unwrap_or_default().replace("\r\n", "\n");
        prop_assert_eq!(text, draft.body());
        let names: Vec<_> = parsed.attachments.iter().map(|a| a.name.clone()).collect();
        let expected: Vec<_> = draft.attachments.iter().map(|a| Some(a.name.clone())).collect();
        prop_assert_eq!(names, expected);
        for (parsed, sent) in parsed.attachments.iter().zip(&draft.attachments) {
            prop_assert_eq!(part_content(&raw, &parsed.part), Some(sent.data.clone()));
        }
    }
}
