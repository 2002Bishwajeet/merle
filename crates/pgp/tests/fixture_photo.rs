//! A key with a photo, offered in the `Autocrypt` header of a message that goes through the
//! fixture's SMTP and IMAP servers (#697).

mod common;
#[path = "common/photo.rs"]
mod photo;

use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use fixture::{ALICE, BOB, Connection, Imap, SMTPS_PORT};
use mail_mime::build_message;
use mail_pgp::{PublicKey, autocrypt_header, autocrypt_key};

use common::{address, draft};
use photo::{JPEG_96, padded, photos, public_with_photo};

/// Sends `command` and reads the reply, which must start with `code`.
fn expect(smtp: &mut Connection, command: &str, code: &str) {
    if !command.is_empty() {
        smtp.send(command).unwrap();
    }
    loop {
        let line = smtp.line().unwrap();
        assert!(line.starts_with(code), "{line}");
        if line.as_bytes().get(3) != Some(&b'-') {
            break;
        }
    }
}

fn submit(message: &[u8]) {
    let mut smtp = Connection::open(SMTPS_PORT).unwrap();
    expect(&mut smtp, "", "220");
    expect(&mut smtp, "EHLO localhost", "250");
    let login = STANDARD.encode(format!("\0{}\0{}", ALICE.email, ALICE.password));
    expect(&mut smtp, &format!("AUTH PLAIN {login}"), "235");
    expect(&mut smtp, &format!("MAIL FROM:<{}>", ALICE.email), "250");
    expect(&mut smtp, &format!("RCPT TO:<{}>", BOB.email), "250");
    expect(&mut smtp, "DATA", "354");
    smtp.write(message).unwrap();
    expect(&mut smtp, "\r\n.", "250");
}

/// The first message in Bob's Inbox, once it arrives.
fn delivered_to_bob() -> Vec<u8> {
    let mut bob = Imap::login(&BOB);
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        bob.run("SELECT INBOX", None).unwrap();
        let reply = bob.run("UID FETCH 1:* BODY.PEEK[]", None).unwrap();
        if let Some(raw) = reply.untagged.into_iter().find_map(|mut u| u.literals.pop()) {
            return raw;
        }
        assert!(Instant::now() < deadline, "nothing arrived");
        std::thread::sleep(Duration::from_millis(200));
    }
}

#[test]
fn fixture_a_key_with_a_photo_arrives_in_the_autocrypt_header() {
    if !fixture::start() {
        return;
    }
    fixture::reset();
    let image = padded(JPEG_96, 12 * 1024);
    // The key's own address is Carol's; the header names the address the mail is from.
    let key = PublicKey::from_bytes(&public_with_photo(&image)).unwrap();
    let header = autocrypt_header("carol@example.org", &key).unwrap();
    let letter = build_message(&draft(
        address("Carol", "carol@example.org"),
        address("Bob", BOB.email),
    ));

    submit(&[format!("Autocrypt: {header}\r\n").into_bytes(), letter].concat());

    let received = autocrypt_key(&delivered_to_bob(), "carol@example.org").expect("the offered key");
    assert_eq!(photos(&received), [image]);
}
