//! OAuth 2.0 sign-in for Gmail and Microsoft 365, as an installed app (RFC 8252): the
//! authorization code with PKCE (RFC 7636) in the system browser, received on a loopback
//! redirect, and the access tokens IMAP and SMTP sign in with, refreshed before they expire and
//! after a refusal. The refresh token is the account's secret: it is kept where a password would
//! be, in the OS keyring, never in the store, and never logged or shown by `Debug`.
//!
//! The redirect's checks and the loopback listener are ported from Overlook (MIT),
//! `overlook-provider/src/oauth.rs` and `overlook-app/src/loopback.rs`.

use std::fmt;
use std::io::{Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest as _, Sha256};

use crate::{Error, Result, Secret};

/// How long the browser has to come back with the redirect.
pub const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(600);
/// An access token this close to its expiry is refreshed before use.
const EARLY: Duration = Duration::from_secs(300);
const TOKEN_TIMEOUT: Duration = Duration::from_secs(30);
/// Token responses are a few hundred bytes.
const MAX_RESPONSE: u64 = 64 * 1024;

/// A mail provider whose servers take OAuth 2.0 access tokens instead of passwords.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Provider {
    Google,
    Microsoft,
}

impl Provider {
    /// The provider whose IMAP server is `imap_host`.
    pub fn for_host(imap_host: &str) -> Option<Provider> {
        let host = imap_host.trim_end_matches('.');
        let named = |hosts: &[&str]| hosts.iter().any(|h| h.eq_ignore_ascii_case(host));
        if named(&["imap.gmail.com", "imap.googlemail.com"]) {
            Some(Provider::Google)
        } else if named(&["outlook.office365.com", "imap-mail.outlook.com"]) {
            Some(Provider::Microsoft)
        } else {
            None
        }
    }

    /// What the sign-in button and messages call it.
    pub fn name(self) -> &'static str {
        match self {
            Provider::Google => "Google",
            Provider::Microsoft => "Microsoft",
        }
    }

    /// How the store names it.
    pub fn key(self) -> &'static str {
        match self {
            Provider::Google => "google",
            Provider::Microsoft => "microsoft",
        }
    }

    pub fn from_key(key: &str) -> Option<Provider> {
        [Provider::Google, Provider::Microsoft]
            .into_iter()
            .find(|provider| provider.key() == key)
    }

    /// The scopes of IMAP and SMTP access with a refresh token.
    pub fn scope(self) -> &'static str {
        match self {
            Provider::Google => "https://mail.google.com/",
            Provider::Microsoft => {
                "https://outlook.office.com/IMAP.AccessAsUser.All https://outlook.office.com/SMTP.Send \
                 offline_access"
            }
        }
    }

    /// The scope of the account's name and photo, asked for on the sign-in page beside [`Provider::scope`].
    fn profile_scope(self) -> Option<&'static str> {
        match self {
            Provider::Google => Some("https://www.googleapis.com/auth/userinfo.profile"),
            Provider::Microsoft => None,
        }
    }

    /// The OAuth client this build signs in with, from `MERLE_GOOGLE_CLIENT_ID` (and
    /// `MERLE_GOOGLE_CLIENT_SECRET`) or `MERLE_MICROSOFT_CLIENT_ID` at build time. A build made
    /// without them has none, and offers app passwords only.
    pub fn client(self) -> Option<Client> {
        match self {
            Provider::Google => self.client_from(
                option_env!("MERLE_GOOGLE_CLIENT_ID"),
                option_env!("MERLE_GOOGLE_CLIENT_SECRET"),
            ),
            Provider::Microsoft => self.client_from(option_env!("MERLE_MICROSOFT_CLIENT_ID"), None),
        }
    }

    fn client_from(self, id: Option<&str>, secret: Option<&str>) -> Option<Client> {
        let given = |value: Option<&str>| value.map(str::trim).filter(|v| !v.is_empty()).map(str::to_owned);
        let client_id = given(id)?;
        let client_secret = given(secret);
        Some(match self {
            Provider::Google => Client {
                authorize_url: "https://accounts.google.com/o/oauth2/v2/auth".into(),
                token_url: "https://oauth2.googleapis.com/token".into(),
                client_id,
                client_secret,
                scope: self.scope().into(),
                profile_scope: self.profile_scope().map(str::to_owned),
                // A refresh token comes only with offline access, and again on a later sign-in
                // only when consent is asked for again.
                extra: vec![
                    ("access_type".into(), "offline".into()),
                    ("prompt".into(), "consent".into()),
                ],
                redirect_host: "127.0.0.1".into(),
            },
            Provider::Microsoft => Client {
                authorize_url: "https://login.microsoftonline.com/common/oauth2/v2.0/authorize".into(),
                token_url: "https://login.microsoftonline.com/common/oauth2/v2.0/token".into(),
                client_id,
                client_secret,
                scope: self.scope().into(),
                profile_scope: self.profile_scope().map(str::to_owned),
                extra: Vec::new(),
                // Microsoft matches `http://localhost` redirects whatever their port.
                redirect_host: "localhost".into(),
            },
        })
    }
}

/// An OAuth client registered with a provider, and where it signs in.
#[derive(Clone, PartialEq, Eq)]
pub struct Client {
    pub authorize_url: String,
    pub token_url: String,
    pub client_id: String,
    /// Google gives installed apps a secret that it documents as not confidential; PKCE is what
    /// protects the code.
    pub client_secret: Option<String>,
    /// What IMAP and SMTP need.
    pub scope: String,
    /// What the account's name and photo need. The user can refuse it and still sign in, and accounts
    /// signed in before it was asked for lack it, so mail's access tokens never ask for it.
    pub profile_scope: Option<String>,
    /// More parameters of the authorization request.
    pub extra: Vec<(String, String)>,
    /// `127.0.0.1` or `localhost`, as the provider's registration names the loopback redirect.
    pub redirect_host: String,
}

impl fmt::Debug for Client {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Client")
            .field("token_url", &self.token_url)
            .field("client_id", &self.client_id)
            .finish_non_exhaustive()
    }
}

/// What a token endpoint answered: an access token, when it expires, and the refresh token when
/// it issued one.
#[derive(Clone, PartialEq, Eq)]
pub struct Tokens {
    pub access_token: String,
    pub refresh_token: Option<String>,
    /// Seconds since the Unix epoch.
    pub expires_at: u64,
}

impl fmt::Debug for Tokens {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Tokens")
            .field("expires_at", &self.expires_at)
            .finish_non_exhaustive()
    }
}

/// A PKCE verifier and its S256 challenge (RFC 7636 §4.1, §4.2).
#[derive(Clone, PartialEq, Eq)]
struct Pkce {
    verifier: String,
    challenge: String,
}

impl Pkce {
    fn from_random(random: &[u8]) -> Pkce {
        let verifier = URL_SAFE_NO_PAD.encode(random);
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        Pkce { verifier, challenge }
    }
}

fn random_bytes<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(|e| Error::Protocol(format!("no randomness for sign-in: {e}")))?;
    Ok(bytes)
}

/// A browser sign-in waiting for its redirect: the URL to open, and the loopback listener that
/// will receive the code.
pub struct SignIn {
    client: Client,
    url: String,
    redirect: Redirect,
    redirect_uri: String,
    verifier: String,
    listeners: Vec<TcpListener>,
    cancelled: Arc<AtomicBool>,
}

/// Ends a [`SignIn`]'s wait from another thread: [`SignIn::finish`] then gives up within a
/// moment, closing the loopback listener.
#[derive(Clone, Debug)]
pub struct CancelSignIn(Arc<AtomicBool>);

impl CancelSignIn {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

impl fmt::Debug for SignIn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SignIn")
            .field("redirect_uri", &self.redirect_uri)
            .finish_non_exhaustive()
    }
}

impl SignIn {
    /// Opens the loopback listener and builds the authorization request for `email`.
    pub fn start(client: Client, email: &str) -> Result<SignIn> {
        let (listeners, port) = bind(client.redirect_host == "localhost")?;
        let pkce = Pkce::from_random(&random_bytes::<32>()?);
        let state = URL_SAFE_NO_PAD.encode(random_bytes::<16>()?);
        let redirect_uri = format!("http://{}:{port}/", client.redirect_host);
        let url = authorization_url(&client, &redirect_uri, &state, &pkce.challenge, email);
        Ok(SignIn {
            redirect: Redirect {
                authority: format!("{}:{port}", client.redirect_host),
                state,
            },
            client,
            url,
            redirect_uri,
            verifier: pkce.verifier,
            listeners,
            cancelled: Arc::default(),
        })
    }

    /// A handle that cancels [`SignIn::finish`].
    pub fn canceller(&self) -> CancelSignIn {
        CancelSignIn(self.cancelled.clone())
    }

    /// The URL to open in the system browser.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// Waits up to `timeout` for the browser's redirect, then trades its code for tokens, which
    /// include a refresh token. Blocks.
    pub fn finish(self, timeout: Duration) -> Result<Tokens> {
        let code = wait_for_code(&self.listeners, &self.redirect, timeout, &self.cancelled)?;
        drop(self.listeners);
        let mut form = vec![
            ("grant_type", "authorization_code"),
            ("code", code.as_str()),
            ("code_verifier", self.verifier.as_str()),
            ("redirect_uri", self.redirect_uri.as_str()),
        ];
        let tokens = request_tokens(&self.client, &mut form)?;
        if tokens.refresh_token.is_none() {
            return Err(Error::Protocol("the sign-in gave no refresh token".into()));
        }
        Ok(tokens)
    }
}

fn authorization_url(
    client: &Client,
    redirect_uri: &str,
    state: &str,
    challenge: &str,
    email: &str,
) -> String {
    let scopes: Vec<&str> = std::iter::once(client.scope.as_str())
        .chain(client.profile_scope.as_deref())
        .collect();
    let scopes = scopes.join(" ");
    let params = [
        ("response_type", "code"),
        ("client_id", client.client_id.as_str()),
        ("redirect_uri", redirect_uri),
        ("scope", scopes.as_str()),
        ("state", state),
        ("code_challenge", challenge),
        ("code_challenge_method", "S256"),
        ("login_hint", email),
    ];
    let query: Vec<String> = params
        .into_iter()
        .chain(
            client
                .extra
                .iter()
                .map(|(name, value)| (name.as_str(), value.as_str())),
        )
        .map(|(name, value)| format!("{name}={}", url_encode(value)))
        .collect();
    format!("{}?{}", client.authorize_url, query.join("&"))
}

/// A sign-in that stays valid: the refresh token, and the access token last issued with it,
/// shared by every clone, so IMAP and SMTP refresh once between them.
#[derive(Clone)]
pub struct Grant {
    client: Client,
    held: Arc<Mutex<Held>>,
    keep: Option<Arc<dyn RefreshKeeper>>,
}

/// Saves a refresh token the provider rotated, where the one it replaces was kept.
pub trait RefreshKeeper: Send + Sync {
    fn keep(&self, refresh_token: &Secret);
}

struct Held {
    refresh_token: Secret,
    /// The access token, and when it expires in seconds since the Unix epoch.
    access: Option<(Secret, u64)>,
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

impl fmt::Debug for Grant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Grant")
            .field("client", &self.client)
            .finish_non_exhaustive()
    }
}

impl Grant {
    pub fn new(client: Client, refresh_token: Secret) -> Grant {
        Grant {
            client,
            held: Arc::new(Mutex::new(Held {
                refresh_token,
                access: None,
            })),
            keep: None,
        }
    }

    /// Hands `keeper` every new refresh token the provider issues in a refresh (Microsoft
    /// rotates them), to save it where the old one was.
    #[must_use]
    pub fn kept_by(mut self, keeper: Arc<dyn RefreshKeeper>) -> Grant {
        self.keep = Some(keeper);
        self
    }

    /// An access token valid for a while yet, refreshed first if there is none or it is about to
    /// expire. A refresh the provider refuses, as for a revoked grant, is [`Error::Auth`]: the
    /// user signs in again. Blocks while it refreshes.
    pub fn access_token(&self) -> Result<Secret> {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((token, expires_at)) = &held.access
            && unix_now() + EARLY.as_secs() < *expires_at
        {
            return Ok(token.clone());
        }
        let tokens = self.refresh(&mut held, &self.client.scope)?;
        let token = Secret::from(tokens.access_token);
        held.access = Some((token.clone(), tokens.expires_at));
        Ok(token)
    }

    /// An access token for the account's name and photo alone, which isn't kept. [`Error::Auth`]
    /// when the sign-in didn't give that permission. Blocks while it refreshes.
    pub fn profile_token(&self) -> Result<Secret> {
        let scope = self
            .client
            .profile_scope
            .as_deref()
            .ok_or_else(|| Error::Auth("the sign-in never asks for the profile".into()))?;
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(self.refresh(&mut held, scope)?.access_token.into())
    }

    fn refresh(&self, held: &mut Held, scope: &str) -> Result<Tokens> {
        let refresh_token = held.refresh_token.clone();
        let mut form = vec![
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token.expose()),
            ("scope", scope),
        ];
        let tokens = request_tokens(&self.client, &mut form)?;
        let rotated = tokens.refresh_token.clone().map(Secret::from);
        if let Some(rotated) = rotated.filter(|new| *new != held.refresh_token) {
            if let Some(keep) = &self.keep {
                keep.keep(&rotated);
            }
            held.refresh_token = rotated;
        }
        Ok(tokens)
    }

    /// The refresh token it holds: the one it was given, or the last the provider rotated to.
    pub fn refresh_token(&self) -> Secret {
        self.held
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .refresh_token
            .clone()
    }

    /// Forgets the access token a server refused, so the next one is refreshed.
    pub fn refused(&self) {
        self.held.lock().unwrap_or_else(PoisonError::into_inner).access = None;
    }
}

/// How an account proves who it is: the secret the keyring keeps for it, as a password or as an
/// OAuth grant.
#[derive(Clone)]
pub enum Credential {
    Password(Secret),
    OAuth(Grant),
}

impl Credential {
    /// What the keyring keeps for it: the password, or the grant's current refresh token.
    pub fn secret(&self) -> Secret {
        match self {
            Credential::Password(password) => password.clone(),
            Credential::OAuth(grant) => grant.refresh_token(),
        }
    }
}

impl fmt::Debug for Credential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Credential::Password(_) => f.write_str("Password(..)"),
            Credential::OAuth(grant) => f.debug_tuple("OAuth").field(grant).finish(),
        }
    }
}

/// Posts `form` with the client's id (and secret) to its token endpoint, which must be HTTPS
/// unless it is on this machine.
fn request_tokens<'a>(client: &'a Client, form: &mut Vec<(&'a str, &'a str)>) -> Result<Tokens> {
    let local = client.token_url.starts_with("http://127.0.0.1:");
    if !client.token_url.starts_with("https://") && !local {
        return Err(Error::Protocol("the token endpoint is not HTTPS".into()));
    }
    form.push(("client_id", client.client_id.as_str()));
    if let Some(secret) = &client.client_secret {
        form.push(("client_secret", secret.as_str()));
    }
    let agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .timeout_global(Some(TOKEN_TIMEOUT))
        .build()
        .new_agent();
    let asked = unix_now();
    let mut response = agent
        .post(&client.token_url)
        .send_form(form.iter().copied())
        .map_err(|e| Error::Network(format!("token endpoint: {e}")))?;
    let status = response.status().as_u16();
    let body = response
        .body_mut()
        .with_config()
        .limit(MAX_RESPONSE)
        .read_to_string()
        .map_err(|e| Error::Network(format!("token endpoint: {e}")))?;
    tokens_from(status, &body, asked)
}

/// The tokens in a token endpoint's answer (RFC 6749 §5.1), or why it refused (§5.2). Only the
/// error code is kept from a refusal; nothing of a token is ever put in an error.
fn tokens_from(status: u16, body: &str, asked: u64) -> Result<Tokens> {
    let json: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
    let text = |name: &str| json.get(name).and_then(|v| v.as_str()).filter(|v| !v.is_empty());
    if status != 200 {
        let code = text("error").unwrap_or("no error code");
        return Err(match (status, code) {
            (
                _,
                "invalid_grant"
                | "invalid_client"
                | "unauthorized_client"
                | "access_denied"
                | "invalid_scope",
            ) => Error::Auth(format!(
                "the provider refused the sign-in ({code}); sign in again"
            )),
            (500.., _) => Error::Network(format!("token endpoint answered {status}")),
            _ => Error::Protocol(format!("token endpoint answered {status} ({code})")),
        });
    }
    let access_token = text("access_token")
        .ok_or_else(|| Error::Protocol("the token endpoint gave no access token".into()))?
        .to_owned();
    let expires_in = json
        .get("expires_in")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(3600);
    Ok(Tokens {
        access_token,
        refresh_token: text("refresh_token").map(str::to_owned),
        expires_at: asked.saturating_add(expires_in),
    })
}

/// What the browser's redirect must look like: its `Host`, and the request's `state`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Redirect {
    authority: String,
    state: String,
}

/// A listener on an ephemeral port of 127.0.0.1 and, for a redirect to `localhost`, the same
/// port of `::1`: a browser may try either, so no other program may hold the second. A machine
/// without IPv6 needs only the first.
fn bind(both: bool) -> Result<(Vec<TcpListener>, u16)> {
    let failed = |e: std::io::Error| Error::Network(format!("no local port for the sign-in: {e}"));
    for _ in 0..8 {
        let v4 = TcpListener::bind("127.0.0.1:0").map_err(failed)?;
        let port = v4.local_addr().map_err(failed)?.port();
        let mut listeners = vec![v4];
        if both {
            match TcpListener::bind(("::1", port)) {
                Ok(v6) => listeners.push(v6),
                Err(e) if e.kind() == std::io::ErrorKind::AddrNotAvailable => {}
                Err(_) => continue,
            }
        }
        for listener in &listeners {
            listener.set_nonblocking(true).map_err(failed)?;
        }
        return Ok((listeners, port));
    }
    Err(Error::Network(
        "no local port for the sign-in: every port tried was taken".into(),
    ))
}

/// The authorization code of the first request on `listeners` that is exactly `redirect`, once
/// it has had its answer. Anything else, such as a favicon or a forged request, is answered 400.
fn wait_for_code(
    listeners: &[TcpListener],
    redirect: &Redirect,
    timeout: Duration,
    cancelled: &AtomicBool,
) -> Result<String> {
    let started = Instant::now();
    while started.elapsed() < timeout {
        if cancelled.load(Ordering::Relaxed) {
            return Err(Error::Auth("the sign-in was cancelled".into()));
        }
        let mut idle = true;
        for listener in listeners {
            match listener.accept() {
                Ok((stream, _)) => {
                    idle = false;
                    if let Some(answer) = answer_redirect(stream, redirect) {
                        return answer;
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(Error::Network(format!("the sign-in listener failed: {e}"))),
            }
        }
        if idle {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    Err(Error::Network(
        "the browser didn't come back from the sign-in in time".into(),
    ))
}

/// Reads one request and, when it is the redirect, sends the browser on to a page of merle.email
/// and returns its code, or the refusal it carries. The website gets neither.
fn answer_redirect(mut stream: TcpStream, redirect: &Redirect) -> Option<Result<String>> {
    stream.set_nonblocking(false).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    let mut buf = [0; 8192];
    let n = stream.read(&mut buf).ok()?;
    let request = String::from_utf8_lossy(&buf[..n]);
    let Some(code) = redirected_code(&request, redirect) else {
        drop(stream.write_all(
            b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\nCache-Control: no-store\r\n\r\n",
        ));
        return None;
    };
    let page = match code {
        Ok(_) => "signed-in",
        Err(_) => "sign-in-cancelled",
    };
    drop(
        stream.write_all(
            format!(
                "HTTP/1.1 303 See Other\r\nLocation: https://merle.email/{page}\r\nContent-Length: 0\r\n\
             Connection: close\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\n\r\n"
            )
            .as_bytes(),
        ),
    );
    Some(code)
}

/// The code of `request` when it is exactly the redirect: `GET /?<query> HTTP/1.1` with one
/// `Host` header naming the listener and the request's `state`. A query with the state that
/// carries an error instead is the user declining, reported as [`Error::Auth`] without
/// reflecting what it says.
fn redirected_code(request: &str, redirect: &Redirect) -> Option<Result<String>> {
    let mut words = request.lines().next()?.split_whitespace();
    if words.next()? != "GET" {
        return None;
    }
    let (path, query) = words.next()?.split_once('?')?;
    if path != "/" || words.next()? != "HTTP/1.1" || words.next().is_some() {
        return None;
    }
    let hosts: Vec<&str> = request
        .lines()
        .skip(1)
        .take_while(|line| !line.is_empty())
        .filter_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("host").then_some(value.trim())
        })
        .collect();
    if hosts != [redirect.authority.as_str()] {
        return None;
    }
    callback_code(query, &redirect.state)
}

/// The code in a redirect's query whose `state` is `state`. A repeated `code`, `state` or
/// `error`, or a code beside an error, is refused, so a polluted redirect can't slip in another
/// code.
fn callback_code(query: &str, state: &str) -> Option<Result<String>> {
    let (mut code, mut given, mut error) = (None, None, None);
    for pair in query.split('&') {
        let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
        let slot = match url_decode(name).as_str() {
            "code" => &mut code,
            "state" => &mut given,
            "error" => &mut error,
            _ => continue,
        };
        if slot.replace(url_decode(value)).is_some() {
            return None;
        }
    }
    match (given.as_deref() == Some(state), code, error) {
        (true, Some(code), None) if !code.is_empty() => Some(Ok(code)),
        (true, None, Some(_)) => Some(Err(Error::Auth("the sign-in was declined in the browser".into()))),
        _ => None,
    }
}

fn url_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(char::from(byte)),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

pub(crate) fn url_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |at: usize| {
            bytes
                .get(at)
                .and_then(|b| char::from(*b).to_digit(16))
                .and_then(|d| u8::try_from(d).ok())
        };
        let (byte, len) = match (bytes[i], hex(i + 1), hex(i + 2)) {
            (b'%', Some(high), Some(low)) => (high * 16 + low, 3),
            (b'+', ..) => (b' ', 1),
            (byte, ..) => (byte, 1),
        };
        out.push(byte);
        i += len;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::testing::{TokenEndpoint, test_client};

    #[test]
    fn pkce_challenge_is_the_rfc_7636_example() {
        // RFC 7636 appendix B: these 32 octets give this verifier and challenge.
        let random = [
            116, 24, 223, 180, 151, 153, 224, 37, 79, 250, 96, 125, 216, 173, 187, 186, 22, 212, 37, 77, 105,
            214, 191, 240, 91, 88, 5, 88, 83, 132, 141, 121,
        ];
        let pkce = Pkce::from_random(&random);
        assert_eq!(
            (pkce.verifier.as_str(), pkce.challenge.as_str()),
            (
                "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk",
                "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
            )
        );
    }

    #[test]
    fn the_authorization_url_asks_for_a_code_with_pkce_and_the_loopback_redirect() {
        let client = Provider::Google
            .client_from(Some("id.apps"), Some("not-secret"))
            .unwrap();
        let url = authorization_url(
            &client,
            "http://127.0.0.1:4312/",
            "st@te",
            "chal",
            "ada@gmail.com",
        );
        let (base, query) = url.split_once('?').unwrap();
        let mut params: Vec<&str> = query.split('&').collect();
        params.sort_unstable();
        assert_eq!(
            (base, params),
            (
                "https://accounts.google.com/o/oauth2/v2/auth",
                vec![
                    "access_type=offline",
                    "client_id=id.apps",
                    "code_challenge=chal",
                    "code_challenge_method=S256",
                    "login_hint=ada%40gmail.com",
                    "prompt=consent",
                    "redirect_uri=http%3A%2F%2F127.0.0.1%3A4312%2F",
                    "response_type=code",
                    "scope=https%3A%2F%2Fmail.google.com%2F%20https%3A%2F%2Fwww.googleapis.com%2Fauth%2Fuserinfo.profile",
                    "state=st%40te",
                ]
            )
        );
    }

    #[test]
    fn providers_sign_in_to_their_own_servers_with_their_mail_scopes_and_redirect_hosts() {
        let found: Vec<Option<Provider>> = [
            "imap.gmail.com",
            "IMAP.googlemail.com.",
            "outlook.office365.com",
            "imap-mail.outlook.com",
            "imap.fastmail.com",
        ]
        .into_iter()
        .map(Provider::for_host)
        .collect();
        let microsoft = Provider::Microsoft.client_from(Some("ms-id"), None).unwrap();
        assert_eq!(
            (
                found,
                (Provider::Google.scope(), microsoft.profile_scope.clone()),
                microsoft.scope.split(' ').collect::<Vec<_>>(),
                microsoft.authorize_url.as_str(),
                microsoft.redirect_host.as_str(),
                Provider::from_key(Provider::Microsoft.key()),
            ),
            (
                vec![
                    Some(Provider::Google),
                    Some(Provider::Google),
                    Some(Provider::Microsoft),
                    Some(Provider::Microsoft),
                    None
                ],
                ("https://mail.google.com/", None),
                vec![
                    "https://outlook.office.com/IMAP.AccessAsUser.All",
                    "https://outlook.office.com/SMTP.Send",
                    "offline_access"
                ],
                "https://login.microsoftonline.com/common/oauth2/v2.0/authorize",
                "localhost",
                Some(Provider::Microsoft),
            )
        );
    }

    #[test]
    fn a_build_without_a_client_id_has_no_client() {
        let google = Provider::Google;
        assert_eq!(
            (
                google.client_from(None, Some("secret")),
                google.client_from(Some("  "), None),
                google
                    .client_from(Some(" id\n"), Some(""))
                    .map(|c| (c.client_id, c.client_secret)),
            ),
            (None, None, Some(("id".to_owned(), None)))
        );
    }

    /// Sends `request` to the loopback listener at `port` as a browser would, and returns what
    /// it answered.
    fn browse(port: u16, request: &str) -> String {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream.write_all(request.as_bytes()).unwrap();
        let mut answer = String::new();
        drop(stream.read_to_string(&mut answer));
        answer
    }

    fn redirect_parts(url: &str) -> (u16, String) {
        let query = url.split_once('?').unwrap().1;
        let param = |name: &str| {
            query
                .split('&')
                .find_map(|pair| pair.strip_prefix(&format!("{name}=")))
                .map(url_decode)
                .unwrap()
        };
        let redirect = param("redirect_uri");
        let port = redirect
            .rsplit(':')
            .next()
            .unwrap()
            .trim_end_matches('/')
            .parse()
            .unwrap();
        (port, param("state"))
    }

    #[test]
    fn only_the_redirect_that_carries_the_state_sends_the_browser_on_to_merle_email() {
        let endpoint = TokenEndpoint::start(vec![(200, TokenEndpoint::tokens("at", Some("rt"), 3600))]);
        let sign_in = SignIn::start(test_client(&endpoint), "ada@example.org").unwrap();
        let (port, state) = redirect_parts(sign_in.url());
        let host = format!("Host: 127.0.0.1:{port}");
        let waiting = std::thread::spawn(move || sign_in.finish(Duration::from_secs(20)));
        let refused = [
            format!("GET /favicon.ico HTTP/1.1\r\n{host}\r\n\r\n"),
            format!("GET /?code=forged&state=other HTTP/1.1\r\n{host}\r\n\r\n"),
            format!("GET /?code=a&code=b&state={state} HTTP/1.1\r\n{host}\r\n\r\n"),
            format!("POST /?code=c&state={state} HTTP/1.1\r\n{host}\r\n\r\n"),
            format!("GET /?code=c&state={state} HTTP/1.1\r\nHost: evil.example\r\n\r\n"),
        ]
        .map(|request| browse(port, &request).starts_with("HTTP/1.1 400"));
        let answered = browse(
            port,
            &format!("GET /?code=c0de&state={state} HTTP/1.1\r\n{host}\r\n\r\n"),
        );
        let tokens = waiting.join().unwrap().unwrap();
        assert_eq!(
            (
                refused,
                answered.starts_with("HTTP/1.1 303")
                    && answered.contains("\r\nLocation: https://merle.email/signed-in\r\n")
                    && answered.contains("\r\nReferrer-Policy: no-referrer\r\n")
                    && !answered.contains("c0de")
                    && !answered.contains(&state),
                tokens.access_token.as_str(),
                endpoint.requests().len()
            ),
            ([true; 5], true, "at", 1)
        );
    }

    #[test]
    fn the_browser_sign_in_exchanges_the_code_with_its_verifier() {
        let endpoint = TokenEndpoint::start(vec![(
            200,
            TokenEndpoint::tokens("access-1", Some("refresh-1"), 3600),
        )]);
        let sign_in = SignIn::start(test_client(&endpoint), "ada@example.org").unwrap();
        let url = sign_in.url().to_owned();
        let (port, state) = redirect_parts(&url);
        let challenge = url
            .split('&')
            .find_map(|pair| pair.strip_prefix("code_challenge="))
            .unwrap()
            .to_owned();
        let waiting = std::thread::spawn(move || sign_in.finish(Duration::from_secs(20)));
        browse(
            port,
            &format!("GET /?state={state}&code=4%2Fc0de&scope=x HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"),
        );
        let tokens = waiting.join().unwrap().unwrap();
        let request = &endpoint.requests()[0];
        let field = |name: &str| TokenEndpoint::field(request, name);
        let verifier = field("code_verifier").unwrap();
        assert_eq!(
            (
                field("grant_type").as_deref(),
                field("code").as_deref(),
                field("redirect_uri"),
                field("client_id").as_deref(),
                URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes())),
                tokens.access_token.as_str(),
                tokens.refresh_token.as_deref(),
            ),
            (
                Some("authorization_code"),
                Some("4/c0de"),
                Some(format!("http://127.0.0.1:{port}/")),
                Some("test-client"),
                challenge,
                "access-1",
                Some("refresh-1"),
            )
        );
    }

    #[test]
    fn a_cancelled_sign_in_frees_its_port_at_once() {
        let endpoint = TokenEndpoint::start(Vec::new());
        let sign_in = SignIn::start(test_client(&endpoint), "ada@example.org").unwrap();
        let (port, _) = redirect_parts(sign_in.url());
        let cancel = sign_in.canceller();
        let waiting = std::thread::spawn(move || sign_in.finish(Duration::from_secs(60)));
        std::thread::sleep(Duration::from_millis(100));
        let held = TcpListener::bind(("127.0.0.1", port)).is_err();
        let started = Instant::now();
        cancel.cancel();
        let answer = waiting.join().unwrap();
        let rebound = TcpListener::bind(("127.0.0.1", port)).is_ok();
        assert!(matches!(answer, Err(Error::Auth(_))), "{answer:?}");
        assert!(started.elapsed() < Duration::from_secs(2));
        assert_eq!((held, rebound), (true, true));
        assert!(endpoint.requests().is_empty());
    }

    #[test]
    fn the_expiry_is_a_unix_timestamp() {
        let before = unix_now();
        let tokens = tokens_from(200, r#"{"access_token":"a","expires_in":120}"#, before).unwrap();
        assert_eq!(tokens.expires_at, before + 120);
        assert!(before > 1_700_000_000);
    }

    #[test]
    fn a_sign_in_declined_in_the_browser_is_an_auth_error() {
        let endpoint = TokenEndpoint::start(Vec::new());
        let sign_in = SignIn::start(test_client(&endpoint), "ada@example.org").unwrap();
        let (port, state) = redirect_parts(sign_in.url());
        let waiting = std::thread::spawn(move || sign_in.finish(Duration::from_secs(20)));
        browse(
            port,
            &format!("GET /?error=access_denied&state={state} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"),
        );
        assert!(matches!(waiting.join().unwrap(), Err(Error::Auth(_))));
        assert!(endpoint.requests().is_empty());
    }

    #[test]
    fn an_access_token_is_reused_until_close_to_expiry() {
        let endpoint = TokenEndpoint::start(vec![
            (200, TokenEndpoint::tokens("long", None, 3600)),
            (200, TokenEndpoint::tokens("short", None, 60)),
            (200, TokenEndpoint::tokens("next", None, 3600)),
        ]);
        let grant = Grant::new(test_client(&endpoint), "refresh".into());
        let long = [grant.access_token().unwrap(), grant.access_token().unwrap()];
        grant.refused();
        let short = grant.access_token().unwrap();
        let after_short = grant.access_token().unwrap();
        let request = &endpoint.requests()[0];
        assert_eq!(
            (
                long,
                short.expose(),
                after_short.expose(),
                endpoint.requests().len(),
                TokenEndpoint::field(request, "grant_type").as_deref(),
                TokenEndpoint::field(request, "refresh_token").as_deref(),
            ),
            (
                ["long".into(), "long".into()],
                "short",
                "next",
                3,
                Some("refresh_token"),
                Some("refresh"),
            )
        );
    }

    #[test]
    fn a_refused_access_token_is_refreshed() {
        let endpoint = TokenEndpoint::start(vec![
            (200, TokenEndpoint::tokens("first", None, 3600)),
            (200, TokenEndpoint::tokens("second", None, 3600)),
        ]);
        let grant = Grant::new(test_client(&endpoint), "refresh".into());
        let shared = grant.clone();
        let first = grant.access_token().unwrap();
        shared.refused();
        assert_eq!(
            (
                first.expose(),
                grant.access_token().unwrap().expose(),
                endpoint.requests().len()
            ),
            ("first", "second", 2)
        );
    }

    #[test]
    fn a_revoked_grant_asks_to_sign_in_again() {
        let endpoint = TokenEndpoint::start(vec![
            (
                400,
                r#"{"error":"invalid_grant","error_description":"Token has been expired or revoked."}"#
                    .into(),
            ),
            (503, String::new()),
        ]);
        let grant = Grant::new(test_client(&endpoint), "revoked-refresh".into());
        let revoked = grant.access_token().unwrap_err();
        let unavailable = grant.access_token().unwrap_err();
        assert!(matches!(revoked, Error::Auth(_)), "{revoked:?}");
        assert!(matches!(unavailable, Error::Network(_)), "{unavailable:?}");
        assert!(!revoked.to_string().contains("revoked-refresh"));
    }

    #[test]
    fn mail_and_the_profile_are_refreshed_apart() {
        let endpoint = TokenEndpoint::start(vec![
            (400, r#"{"error":"invalid_scope"}"#.into()),
            (200, TokenEndpoint::tokens("mail-1", None, 3600)),
            (200, TokenEndpoint::tokens("profile-1", None, 3600)),
        ]);
        let mut client = test_client(&endpoint);
        let without = Grant::new(client.clone(), "r".into()).profile_token();
        client.profile_scope = Some("profile".into());
        let grant = Grant::new(client, "r".into());
        let ungranted = grant.profile_token();
        let mail = grant.access_token().unwrap();
        let profile = grant.profile_token().unwrap();
        let mail_again = grant.access_token().unwrap();
        let scopes: Vec<Option<String>> = endpoint
            .requests()
            .iter()
            .map(|request| TokenEndpoint::field(request, "scope"))
            .collect();
        assert!(matches!(without, Err(Error::Auth(_))), "{without:?}");
        assert!(matches!(ungranted, Err(Error::Auth(_))), "{ungranted:?}");
        assert_eq!(
            [&mail, &profile, &mail_again].map(Secret::expose),
            ["mail-1", "profile-1", "mail-1"]
        );
        assert_eq!(
            scopes,
            ["profile", "mail", "profile"].map(|scope| Some(scope.to_owned()))
        );
    }

    #[test]
    fn a_rotated_refresh_token_is_handed_to_its_keeper() {
        let endpoint = TokenEndpoint::start(vec![
            (200, TokenEndpoint::tokens("a1", Some("r2"), 60)),
            (200, TokenEndpoint::tokens("a2", Some("r2"), 60)),
        ]);
        let kept = Arc::new(Mutex::new(Vec::new()));
        struct Keeper(Arc<Mutex<Vec<Secret>>>);
        impl RefreshKeeper for Keeper {
            fn keep(&self, refresh_token: &Secret) {
                self.0.lock().unwrap().push(refresh_token.clone());
            }
        }
        let grant = Grant::new(test_client(&endpoint), "r1".into()).kept_by(Arc::new(Keeper(kept.clone())));
        let credential = Credential::OAuth(grant.clone());
        grant.access_token().unwrap();
        grant.access_token().unwrap();
        let sent: Vec<Option<String>> = endpoint
            .requests()
            .iter()
            .map(|request| TokenEndpoint::field(request, "refresh_token"))
            .collect();
        assert_eq!(
            (sent, kept.lock().unwrap().clone(), credential.secret()),
            (
                vec![Some("r1".to_owned()), Some("r2".to_owned())],
                vec!["r2".into()],
                "r2".into()
            )
        );
    }

    #[test]
    fn the_token_endpoint_must_be_https_off_this_machine() {
        let mut client = Provider::Microsoft.client_from(Some("id"), None).unwrap();
        client.token_url = "http://login.example/token".into();
        let refused = Grant::new(client, "r".into()).access_token();
        assert!(matches!(refused, Err(Error::Protocol(_))));
    }

    #[test]
    fn secrets_stay_out_of_the_debug_output_of_every_oauth_type() {
        let mut client = Provider::Google
            .client_from(Some("id"), Some("client-secret-value"))
            .unwrap();
        client.token_url = "http://127.0.0.1:1/".into();
        let grant = Grant::new(client.clone(), "refresh-secret-value".into());
        let tokens = Tokens {
            access_token: "access-secret-value".into(),
            refresh_token: Some("refresh-secret-value".into()),
            expires_at: 0,
        };
        let shown = format!(
            "{client:?} {grant:?} {tokens:?} {:?} {:?}",
            Credential::OAuth(grant.clone()),
            Credential::Password("password-secret-value".into())
        );
        assert!(!shown.contains("secret-value"), "{shown}");
    }
}
