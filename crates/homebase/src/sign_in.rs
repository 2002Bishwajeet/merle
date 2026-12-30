//! The sign-in in the owner's browser (Homebase's YouAuth): the owner lets Merle register as an app on the
//! identity, which sends the browser back with a public key; both sides derive a key from that, and it opens
//! the login.
//!
//! Ported from Homebase Filesync (AGPL-3.0), `crates/hbsync-homebase/src/youauth.rs` and `app.rs`.

use std::fmt;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use engine::oauth::{CancelSignIn, Loopback, url_encode};
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest as _, Sha256};

use crate::crypto::{Exchange, Key, aes_cbc_decrypt, decode, key_of};
use crate::drive::{EMAIL_DRIVE, EMAIL_DRIVE_TYPE};
use crate::login::{self, config};
use crate::{Error, Login, Result, protocol};

/// Merle on every identity. Neither may change: an identity recognises the app by them.
const APP_ID: &str = "1b5a9f0de3244d809829b129384d5a50";
const APP_SLUG: &str = "merle";

/// Read (1) and Write (2), added up as Homebase's drive permissions are.
const READ_AND_WRITE: u8 = 1 | 2;

/// A sign-in waiting for the owner's browser to come back from the identity.
pub struct SignIn {
    agent: ureq::Agent,
    identity: String,
    exchange: Exchange,
    loopback: Loopback,
    url: String,
}

impl fmt::Debug for SignIn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SignIn")
            .field("identity", &self.identity)
            .finish_non_exhaustive()
    }
}

impl SignIn {
    /// Starts a sign-in on `identity`, a domain such as `frodo.example.com`. `device` names this one in the
    /// owner's list of what is signed in.
    pub fn start(identity: &str, device: &str) -> Result<SignIn> {
        SignIn::with(config().build().into(), identity, device)
    }

    pub(crate) fn with(agent: ureq::Agent, identity: &str, device: &str) -> Result<SignIn> {
        let identity = domain(identity).ok_or(Error::NotAnIdentity)?;
        let (exchange, loopback) = (Exchange::new()?, Loopback::open("localhost")?);
        let redirect_uri = loopback.redirect_uri();
        // Lists go as strings. A drive asked for without a name has to be there: the identity makes none for
        // it.
        let drives = json!([{
            "a": EMAIL_DRIVE,
            "t": EMAIL_DRIVE_TYPE,
            "ts": "email",
            "p": READ_AND_WRITE,
        }]);
        let permission_request = json!({
            "appId": APP_ID,
            "n": "Merle",
            "as": APP_SLUG,
            "fn": device,
            "d": drives.to_string(),
            "cd": "[]",
            "return": redirect_uri,
        });
        let query = [
            ("client_id", APP_ID),
            ("client_type", "app"),
            ("client_info", device),
            ("public_key", &exchange.public_jwk_base64url()),
            ("zk_app_key", "1"),
            ("permission_request", &permission_request.to_string()),
            ("state", loopback.state()),
            ("redirect_uri", &redirect_uri),
        ]
        .map(|(name, value)| format!("{name}={}", url_encode(value)))
        .join("&");
        Ok(SignIn {
            url: format!("https://{identity}/api/v2/youauth/authorize?{query}"),
            agent,
            identity,
            exchange,
            loopback,
        })
    }

    /// Asks the host whether it is an identity, before the browser is sent there: elsewhere the page doesn't
    /// exist, and nothing would come back. [`Error::NotAnIdentity`] when it answers as something else.
    pub fn check(&self) -> Result<()> {
        let answer = self
            .agent
            .get(format!("https://{}/api/guest/v1/auth/ident", self.identity))
            .call();
        let mut answer = login::succeeded(answer, "say that it is one").map_err(|error| match error {
            Error::Refused { status: 500.., .. } | Error::Network(_) => error,
            _ => Error::NotAnIdentity,
        })?;
        let ident = login::parse::<Ident>(&login::read(&mut answer)?);
        match ident {
            Ok(ident) if ident.odin_id.eq_ignore_ascii_case(&self.identity) => Ok(()),
            _ => Err(Error::NotAnIdentity),
        }
    }

    /// The page to open in the system browser.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// A handle that cancels [`SignIn::finish`].
    pub fn canceller(&self) -> CancelSignIn {
        self.loopback.canceller()
    }

    /// Waits up to `timeout` for the browser to come back, then fetches the login. [`Error::Declined`] when
    /// the owner declined, or could only cancel because email isn't set up.
    pub fn finish(self, timeout: Duration) -> Result<Login> {
        let canceller = self.loopback.canceller();
        let answer = self.loopback.finish(&["public_key", "salt"], timeout);
        let answer = answer.map_err(|error| match error {
            engine::Error::Auth(_) if !canceller.is_cancelled() => Error::Declined,
            error => Error::SignIn(error),
        })?;
        let key = self
            .exchange
            .derive(answer[0].expose(), &decode(answer[1].expose())?)?;
        let digest = json!({ "secret_digest": STANDARD.encode(Sha256::digest(&key[..])) });
        let request = self
            .agent
            .post(format!("https://{}/api/v2/youauth/token", self.identity));
        let request = request.content_type("application/json");
        let mut answer = login::succeeded(request.send(login::json(&digest)?), "hand over the login")?;
        let token: Token = login::parse(&login::read(&mut answer)?)?;
        if token.cipher.is_some_and(|cipher| cipher != "aes-cbc") {
            return Err(protocol("a login in a cipher Merle didn't ask for"));
        }
        let open = |cipher: &str, iv: &str| aes_cbc_decrypt(&key, &decode(iv)?, &decode(cipher)?);
        let client_token = open(
            &token.base64_client_auth_token_cipher,
            &token.base64_client_auth_token_iv,
        )?;
        let shared_secret: Key = key_of(&open(
            &token.base64_shared_secret_cipher,
            &token.base64_shared_secret_iv,
        )?)?;
        let sealed = token
            .zk_app_key
            .ok_or_else(|| protocol("a login without the key to private drives"))?;
        Ok(Login {
            token: STANDARD.encode(&client_token).into(),
            shared_secret,
            app_key: key_of(&self.exchange.unseal(&sealed)?)?,
            agent: self.agent,
            identity: self.identity,
        })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Ident {
    odin_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Token {
    base64_shared_secret_cipher: String,
    base64_shared_secret_iv: String,
    base64_client_auth_token_cipher: String,
    base64_client_auth_token_iv: String,
    /// What the four above are encrypted with. Absent for AES-CBC on an older server.
    cipher: Option<String>,
    /// The app's own key, sealed to this sign-in's public key.
    zk_app_key: Option<String>,
}

/// What was typed as a bare domain, in lower case. A port, a path or a user name would send the login
/// elsewhere.
fn domain(typed: &str) -> Option<String> {
    let domain = typed.trim().to_ascii_lowercase();
    let is_label = |label: &str| {
        !label.is_empty()
            && label
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    };
    (domain.contains('.') && domain.split('.').all(is_label)).then_some(domain)
}
