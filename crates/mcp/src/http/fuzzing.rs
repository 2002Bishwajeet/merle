//! The fuzz target `authorization` (`fuzz/`): what strangers hand the public endpoint before anyone signed in.

use base64::Engine as _;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use hyper::Uri;

use super::client::{Asked, Client, Form};
use super::passkey::{Ceremony, Party, Shown};

const HOST: &str = "mail.example.com";
const ORIGIN: &str = "https://mail.example.com";

/// `input` as what its first byte names: `0` a client's request and its document on the next line, `1` the form of a
/// token request, `2` what a browser says of a passkey, its JSON first and then the authenticator's own bytes.
pub fn authorize_any(input: &[u8]) {
    let Some((kind, input)) = input.split_first() else {
        return;
    };
    match kind % 3 {
        0 => request(input),
        1 => {
            let form = Form::read(input);
            for name in ["grant_type", "code", "code_verifier", "refresh_token", "token"] {
                form.get(name).ok();
            }
        }
        _ => passkey(input),
    }
}

fn request(input: &[u8]) {
    let end = input.iter().position(|byte| *byte == b'\n');
    let (query, document) = input.split_at(end.unwrap_or(input.len()));
    let Ok(query) = std::str::from_utf8(query) else {
        return;
    };
    let Ok(asked) = Asked::read(query, &format!("{ORIGIN}/mcp")) else {
        return;
    };
    let back: Uri = asked
        .redirect(("code", "c"), ORIGIN)
        .parse()
        .expect("the browser can go back");
    let wanted: Uri = asked.redirect_uri.parse().expect("a redirect URI is an address");
    assert_eq!(back.authority(), wanted.authority(), "the code goes elsewhere");
    assert_eq!(back.path(), wanted.path(), "the code goes elsewhere");
    if let Ok(client) = Client::read(document, &asked) {
        let host = wanted.host().expect("a redirect URI has a host");
        assert!(client.redirect_host.eq_ignore_ascii_case(host));
        assert!(!client.name.is_empty() && !client.name.contains(char::is_control));
    }
}

fn passkey(input: &[u8]) {
    let end = input.iter().position(|byte| *byte == b'}');
    let (client, authenticator) = input.split_at(end.map_or(input.len(), |end| end + 1));
    let [client, authenticator] = [client, authenticator].map(|part| BASE64_URL_SAFE_NO_PAD.encode(part));
    let shown = format!(r#"{{"id":"aWQ","client":"{client}","authenticator":"{authenticator}"}}"#);
    let shown: Shown = serde_json::from_str(&shown).expect("base64url needs no escape");
    for ceremony in [Ceremony::Add, Ceremony::SignIn] {
        if let Some(answer) = Party::new(HOST, ORIGIN).read(&shown, ceremony) {
            answer.is_signed_by(&answer.new_key.unwrap_or([4; 65]));
        }
    }
}
