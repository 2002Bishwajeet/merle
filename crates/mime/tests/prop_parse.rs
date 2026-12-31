//! Properties of [`parse`]: total on any bytes, and the inverse of [`build_message`].

use std::time::SystemTime;

use engine::{Address, Attendance, BookContact};
use mail_mime::{Draft, NewAttachment, build_message, parse, part_content, vcard};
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
    prop_oneof![structured, prop::collection::vec(any::<u8>(), 0..=4096)]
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
            text: text.into(),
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

/// Lines of a calendar, whole and broken.
const CALENDAR: &[&str] = &[
    "BEGIN:VCALENDAR\r\n",
    "METHOD:REQUEST\r\n",
    "BEGIN:VTIMEZONE\r\nTZID:Z\r\n",
    "BEGIN:STANDARD\r\nDTSTART:16010101T030000\r\n",
    "TZOFFSETTO:+0100\r\n",
    "TZOFFSETTO:-9999é\r\n",
    "RRULE:FREQ=YEARLY;BYDAY=-5SU;BYMONTH=2\r\n",
    "RRULE:FREQ=YEARLY;INTERVAL=0;BYDAY=127MO,é;BYMONTH=99;UNTIL=99991231T235959\r\n",
    "RDATE:99991231T235959,x\r\n",
    "RRULE:FREQ=DAILY;UNTIL=99991231T235959Z\r\n",
    "END:STANDARD\r\n",
    "END:VTIMEZONE\r\n",
    "BEGIN:VEVENT\r\n",
    "UID:a\r\n",
    "DTSTART;TZID=Z:20270112T140000\r\n",
    "DTSTART;TZID=\"Z:99991231T235959\r\n",
    "DTSTART;VALUE=DATE:99991231\r\n",
    "DTSTART:-0010101T000000Z\r\n",
    "DURATION:P99999D\r\n",
    "RECURRENCE-ID:20270112T140000Z\r\n",
    "ORGANIZER;CN=\"é:mailto:a@example.com\r\n",
    "ATTENDEE;CN=\\;EMAIL=a@example.com:é\r\n",
    "SUMMARY:\\",
    " \\n\r\n",
    "END:VEVENT\r\n",
];

fn calendar() -> impl Strategy<Value = String> {
    let line = prop_oneof![
        4 => prop::sample::select(CALENDAR).prop_map(str::to_owned),
        1 => "\\PC{0,20}\r\n",
    ];
    prop::collection::vec(line, 0..64).prop_map(|lines| lines.concat())
}

/// Pieces of a vCard, folded, grouped and with parameters.
const CARD: &[&str] = &[
    "BEGIN:VCARD\r\n",
    "FN:é\\, \\;\r\n",
    "N:a\\;b;c\r\n",
    "item1.EMAIL;TYPE=\"x:pref\";PREF=1:mailto:a@example.com\r\n",
    "EMAIL:\r\n",
    "EMAIL;TYPE=HOME,pref:b@example.com\r\n",
    "EMAIL:B@example.com\r\n",
    "TEL;PREF=999999999999:tel:1\r\n",
    "ORG:\\\r\n",
    "NOTE:a\\n\n",
    " folded\r\n",
    "\tfolded",
    ":\r\n",
    "UID\r\n",
    "END:VCARD\r\n",
];

fn card() -> impl Strategy<Value = String> {
    let line = prop_oneof![
        4 => prop::sample::select(CARD).prop_map(str::to_owned),
        1 => "\\PC{0,20}\r\n",
    ];
    prop::collection::vec(line, 0..32)
        .prop_map(|lines| format!("BEGIN:VCARD\r\n{}END:VCARD\r\n", lines.concat()))
}

fn contact() -> impl Strategy<Value = BookContact> {
    let line = || single_spaced("[A-Za-zé0-9 .,;:\\\\\"-]{0,30}");
    let email = "[ab]@example\\.com|[a-z]{1,8}@[a-z]{1,8}\\.example";
    let emails = prop::collection::btree_set(email, 0..4)
        .prop_map(Vec::from_iter)
        .prop_shuffle();
    (line(), emails, "[+0-9]{0,12}", line(), "[A-Za-zé ,;\\\\\n]{0,90}").prop_map(
        |(name, emails, phone, organisation, notes)| BookContact {
            name,
            emails,
            phone,
            organisation,
            notes: notes.trim().to_owned(),
        },
    )
}

proptest! {
    #[test]
    fn prop_a_card_edited_reads_as_the_contact(card in card(), contact in contact()) {
        let before = vcard::read(&card).unwrap_or_default();
        let nameless = BookContact { name: String::new(), ..contact.clone() };
        let after = if contact.name == nameless.called() { nameless } else { contact.clone() };
        let said = (after != BookContact::default()).then_some(after);
        prop_assert_eq!(vcard::read(&vcard::new(&contact, "a")), said);
        prop_assert_eq!(vcard::edited(&card, &before, &before), &*card);
        let edited = vcard::edited(&card, &before, &contact);
        if vcard::uid(&vcard::with_uid(&card, "a")).is_none() {
            prop_assert_eq!(edited, card, "it is no card");
            return Ok(());
        }
        let edited = vcard::read(&edited).unwrap_or_default();
        let nameless = BookContact { name: String::new(), ..edited.clone() };
        let name = if contact.name == nameless.called() { "" } else { &contact.name };
        // Without the one shown, the next of the card is.
        let or_next = |set: &String, shown: &String| if set.is_empty() { shown.clone() } else { set.clone() };
        prop_assert_eq!(&edited, &BookContact {
            name: name.to_owned(),
            emails: contact.emails.clone(),
            phone: or_next(&contact.phone, &edited.phone),
            organisation: or_next(&contact.organisation, &edited.organisation),
            notes: or_next(&contact.notes, &edited.notes),
        });
    }

    #[test]
    fn prop_invitation_total(calendar in calendar()) {
        let raw = format!("Content-Type: text/calendar; charset=utf-8; method=REQUEST\r\n\r\n{calendar}");
        let guest = Address { name: None, email: "b@example.com".into() };
        if let Some(invitation) = parse(raw.as_bytes()).invitation {
            let reply = invitation.reply(&guest, Attendance::Accepted, SystemTime::UNIX_EPOCH);
            prop_assert_eq!(reply.is_some(), invitation.organizer.is_some());
        }
    }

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
