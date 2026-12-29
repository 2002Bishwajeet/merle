//! What a sign-in gives this device, and the requests made with it. JSON goes inside an envelope under the
//! login's shared secret, on top of TLS.
//!
//! Ported from Homebase Filesync (AGPL-3.0), `crates/hbsync-homebase/src/client.rs`, `multipart.rs` and the
//! credentials of `youauth.rs`.

use std::fmt;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use engine::Secret;
use serde::Serialize;
use serde::de::DeserializeOwned;
use ureq::Body;
use ureq::config::ConfigBuilder;
use ureq::http::Response;
use ureq::typestate::AgentScope;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::crypto::{Envelope, Key, decode, key_of};
use crate::{Error, Result, protocol};

/// Longer than the mail server behind an identity takes to make an app password.
const TIMEOUT: Duration = Duration::from_secs(60);
/// A page of keyrings is far smaller.
const MAX_ANSWER: u64 = 8 * 1024 * 1024;

/// Reaches an identity over HTTPS only, and follows no redirect, so nothing meant for it goes to another
/// host.
pub(crate) fn config() -> ConfigBuilder<AgentScope> {
    ureq::Agent::config_builder()
        .https_only(true)
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_global(Some(TIMEOUT))
}

/// A device's login on an identity: the client token, the shared secret, and the key of the app's own that
/// opens a private drive. All of it is wiped from memory when dropped, and `Debug` shows only the identity.
pub struct Login {
    pub(crate) agent: ureq::Agent,
    pub(crate) identity: String,
    /// Base64, as the identity takes it.
    pub(crate) token: Secret,
    pub(crate) shared_secret: Key,
    pub(crate) app_key: Key,
}

impl fmt::Debug for Login {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Login")
            .field("identity", &self.identity)
            .finish_non_exhaustive()
    }
}

impl Login {
    /// The login as the one value to keep, where an account's password would be. [`Login::from_secret`] reads
    /// it.
    pub fn to_secret(&self) -> Secret {
        let shared_secret = Zeroizing::new(STANDARD.encode(&self.shared_secret[..]));
        let app_key = Zeroizing::new(STANDARD.encode(&self.app_key[..]));
        [&self.identity, self.token.expose(), &shared_secret, &app_key]
            .join(" ")
            .into()
    }

    pub fn from_secret(secret: &Secret) -> Result<Login> {
        Login::read(config().build().into(), secret)
    }

    pub(crate) fn read(agent: ureq::Agent, secret: &Secret) -> Result<Login> {
        let parts: Vec<&str> = secret.expose().split(' ').collect();
        let [identity, token, shared_secret, app_key] = parts[..] else {
            return Err(protocol("a kept login that isn't one"));
        };
        let key = |base64: &str| key_of(&Zeroizing::new(decode(base64)?));
        Ok(Login {
            agent,
            identity: identity.to_owned(),
            token: token.into(),
            shared_secret: key(shared_secret)?,
            app_key: key(app_key)?,
        })
    }

    fn url(&self, path: &str) -> String {
        format!("https://{}{path}", self.identity)
    }

    fn bearer(&self) -> Zeroizing<String> {
        Zeroizing::new(format!("Bearer {}", self.token.expose()))
    }

    /// The identity's answer at `path`. `what` says in an error what it was asked to do.
    pub(crate) fn get<T: DeserializeOwned>(&self, path: &str, what: &str) -> Result<T> {
        let request = self.agent.get(self.url(path));
        self.opened(
            request.header("Authorization", self.bearer().as_str()).call(),
            what,
        )
    }

    pub(crate) fn post<T: DeserializeOwned>(
        &self,
        path: &str,
        body: &impl Serialize,
        what: &str,
    ) -> Result<T> {
        let sealed = Envelope::seal(&self.shared_secret, &Zeroizing::new(json(body)?))?;
        let request = self.agent.post(self.url(path));
        let request = request.header("Authorization", self.bearer().as_str());
        self.opened(
            request.content_type("application/json").send(json(&sealed)?),
            what,
        )
    }

    /// Uploads a file that is a header alone, as the form a drive takes one in. `metadata` is encrypted
    /// already.
    pub(crate) fn create(&self, path: &str, instructions: &[u8], metadata: &[u8], what: &str) -> Result<()> {
        let boundary = Uuid::new_v4().simple().to_string();
        let part = |name, kind| {
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\nContent-Type: {kind}\r\n\r\n"
            )
        };
        let form = [
            part("instructions", "application/json").as_bytes(),
            instructions,
            b"\r\n",
            part("metadata", "application/octet-stream").as_bytes(),
            metadata,
            format!("\r\n--{boundary}--\r\n").as_bytes(),
        ]
        .concat();
        let request = self.agent.post(self.url(path));
        let request = request.header("Authorization", self.bearer().as_str());
        let kind = format!("multipart/form-data; boundary={boundary}");
        succeeded(request.content_type(kind).send(form), what).map(drop)
    }

    pub(crate) fn delete(&self, path: &str, what: &str) -> Result<()> {
        let request = self.agent.delete(self.url(path));
        let request = request.header("Authorization", self.bearer().as_str());
        succeeded(request.call(), what).map(drop)
    }

    /// The answer's JSON, out of the envelope that the identity marks one with.
    fn opened<T: DeserializeOwned>(&self, answer: Answer, what: &str) -> Result<T> {
        let mut answer = succeeded(answer, what)?;
        let is_sealed = answer.headers().get("X-SSE").is_some_and(|mark| mark == "1");
        let body = read(&mut answer)?;
        if is_sealed {
            parse(&parse::<Envelope>(&body)?.open(&self.shared_secret)?)
        } else {
            parse(&body)
        }
    }
}

type Answer = std::result::Result<Response<Body>, ureq::Error>;

/// The identity's answer when asked to do `what`, unless it refused. A redirect is a refusal too.
pub(crate) fn succeeded(answer: Answer, what: &str) -> Result<Response<Body>> {
    let answer = answer.map_err(|error| Error::Network(error.to_string()))?;
    match answer.status().as_u16() {
        200..=299 => Ok(answer),
        401 | 403 => Err(Error::SignInAgain),
        status => Err(Error::Refused {
            what: what.to_owned(),
            status,
        }),
    }
}

pub(crate) fn read(answer: &mut Response<Body>) -> Result<Zeroizing<Vec<u8>>> {
    let body = answer.body_mut().with_config().limit(MAX_ANSWER).read_to_vec();
    body.map(Zeroizing::new)
        .map_err(|error| Error::Network(error.to_string()))
}

/// Reads JSON. What serde says of a wrong value quotes it, so that is left out.
pub(crate) fn parse<T: DeserializeOwned>(json: &[u8]) -> Result<T> {
    serde_json::from_slice(json).map_err(|_| protocol("not the JSON expected"))
}

pub(crate) fn json(value: &impl Serialize) -> Result<Vec<u8>> {
    serde_json::to_vec(value).map_err(|_| protocol("a value that has no JSON"))
}
