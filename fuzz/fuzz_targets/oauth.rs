//! The address pasted to end a sign-in on a server, as the browser's redirect with this query and as it is. The token
//! endpoint isn't HTTPS, so a code that is found goes nowhere.
#![no_main]

use engine::oauth::{Client, PastedSignIn};
use libfuzzer_sys::fuzz_target;

fn sign_in() -> PastedSignIn {
    let client = Client {
        authorize_url: "https://login.invalid/authorize".into(),
        token_url: "http://login.invalid/token".into(),
        device_url: None,
        client_id: "fuzz".into(),
        client_secret: None,
        scope: "mail".into(),
        profile_scope: None,
        extra: Vec::new(),
        redirect_host: "127.0.0.1".into(),
    };
    PastedSignIn::start(client, "ada@example.org").expect("the system has randomness")
}

/// The value of `name` in a sign-in's `url`, which escapes nothing else in these.
fn parameter(url: &str, name: &str) -> String {
    let (_, value) = url.split_once(&format!("{name}=")).expect("the link has it");
    let value = value.split('&').next().unwrap_or_default();
    value.replace("%3A", ":").replace("%2F", "/")
}

fuzz_target!(|input: &[u8]| {
    let typed = String::from_utf8_lossy(input);
    assert!(sign_in().finish(&typed).is_err());
    let sign_in = sign_in();
    let (redirect, state) = (
        parameter(sign_in.url(), "redirect_uri"),
        parameter(sign_in.url(), "&state"),
    );
    let address = format!("{redirect}?{}", typed.replace("STATE", &state));
    assert!(sign_in.finish(&address).is_err());
});
