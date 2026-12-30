//! OAuth 2.0 sign-in for Gmail and Microsoft 365, as an installed app (RFC 8252): the
//! authorization code with PKCE (RFC 7636) in the system browser, received on a loopback
//! redirect, and the access tokens IMAP and SMTP sign in with, refreshed before they expire and
//! after a refusal. On a server, which has no browser, the owner signs in on another device: with a
//! [`DeviceSignIn`], or a [`PastedSignIn`] where the provider doesn't offer that for mail. The
//! refresh token is the account's secret: it is kept where a password would be, never in clear in
//! the store, and never logged or shown by `Debug`.
//!
//! The redirect's checks and the loopback listener are ported from Overlook (MIT),
//! `overlook-provider/src/oauth.rs` and `overlook-app/src/loopback.rs`.

use std::fmt;
use std::io::{Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest as _, Sha256};
use zeroize::Zeroizing;

use crate::{Error, Result, Secret};

/// Why a sign-in ended without its answer. What the provider or the system says of it is kept as it is.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Unfinished {
    #[error("the sign-in was declined in the browser")]
    Declined,
    #[error("the sign-in was cancelled")]
    Cancelled,
    #[error("the browser didn't come back from the sign-in in time")]
    TimedOut,
    #[error("no local port for the sign-in: {0}")]
    NoPort(String),
    #[error("no local port for the sign-in: every port tried was taken")]
    PortsTaken,
    #[error("the sign-in listener failed: {0}")]
    ListenerFailed(String),
    /// The provider's own code for why.
    #[error("the provider refused the sign-in ({0}); sign in again")]
    Refused(String),
    #[error(transparent)]
    Failed(#[from] Error),
}

impl From<Unfinished> for Error {
    fn from(why: Unfinished) -> Error {
        match why {
            Unfinished::Declined | Unfinished::Cancelled | Unfinished::Refused(_) => {
                Error::Auth(why.to_string())
            }
            Unfinished::TimedOut
            | Unfinished::NoPort(_)
            | Unfinished::PortsTaken
            | Unfinished::ListenerFailed(_) => Error::Network(why.to_string()),
            Unfinished::Failed(error) => error,
        }
    }
}

type Finished<T> = std::result::Result<T, Unfinished>;

/// How long the browser has to come back with the redirect.
pub const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(600);
/// An access token this close to its expiry is refreshed before use.
const EARLY: Duration = Duration::from_secs(300);
const TOKEN_TIMEOUT: Duration = Duration::from_secs(30);
/// Token responses are a few hundred bytes.
const MAX_RESPONSE: u64 = 64 * 1024;
/// What `slow_down` adds to the pause between two polls (RFC 8628 §3.5).
const SLOWER: Duration = Duration::from_secs(5);
/// The errors of RFC 6749 §5.2 and RFC 8628 §3.5, and Microsoft's own: two for the device flow, and
/// `interaction_required` when a refresh needs the owner to sign in again.
const KNOWN_ERRORS: [&str; 13] = [
    "invalid_request",
    "invalid_client",
    "invalid_grant",
    "unauthorized_client",
    "unsupported_grant_type",
    "invalid_scope",
    "access_denied",
    "authorization_pending",
    "slow_down",
    "expired_token",
    "authorization_declined",
    "bad_verification_code",
    "interaction_required",
];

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
                device_url: None,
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
                device_url: Some("https://login.microsoftonline.com/common/oauth2/v2.0/devicecode".into()),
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
    /// Where a [`DeviceSignIn`] starts. `None` for Google, whose device flow has no scope for mail.
    pub device_url: Option<String>,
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
#[derive(Debug, Clone, PartialEq, Eq)]
struct Tokens {
    access_token: Secret,
    refresh_token: Option<Secret>,
    /// Seconds since the Unix epoch.
    expires_at: u64,
}

/// A PKCE verifier and its S256 challenge (RFC 7636 §4.1, §4.2).
#[derive(Clone, PartialEq, Eq)]
struct Pkce {
    verifier: Secret,
    challenge: String,
}

impl Pkce {
    fn from_random(random: &[u8]) -> Pkce {
        let verifier = URL_SAFE_NO_PAD.encode(random);
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        Pkce {
            verifier: verifier.into(),
            challenge,
        }
    }
}

fn random_bytes<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(|e| Error::Protocol(format!("no randomness for sign-in: {e}")))?;
    Ok(bytes)
}

/// One request for an authorization code, and what trades that code for tokens. The trade takes it
/// apart, so its `state` and its PKCE verifier serve once.
struct CodeRequest {
    client: Client,
    url: String,
    redirect: Redirect,
    verifier: Secret,
}

impl CodeRequest {
    /// Asks for `email`'s consent, with the answer sent to `redirect`.
    fn new(client: Client, redirect: Redirect, email: &str) -> Result<CodeRequest> {
        let pkce = Pkce::from_random(&random_bytes::<32>()?);
        let url = authorization_url(&client, &redirect.uri(), &redirect.state, &pkce.challenge, email);
        Ok(CodeRequest {
            client,
            url,
            redirect,
            verifier: pkce.verifier,
        })
    }

    fn trade(self, code: &Secret) -> Finished<Grant> {
        let tokens = request_tokens(
            &self.client,
            &[
                ("grant_type", "authorization_code"),
                ("code", code.expose()),
                ("code_verifier", self.verifier.expose()),
                ("redirect_uri", self.redirect.uri().as_str()),
            ],
        )?;
        Ok(Grant::from_tokens(self.client, tokens)?)
    }
}

/// A browser sign-in waiting for its redirect: the URL to open, and the loopback listener that
/// will receive the code.
pub struct SignIn {
    request: CodeRequest,
    loopback: Loopback,
}

/// Ends a [`SignIn`]'s or a [`Loopback`]'s wait from another thread: [`SignIn::finish`] then gives up
/// within a moment, closing the loopback listener.
#[derive(Clone, Debug)]
pub struct CancelSignIn(Arc<AtomicBool>);

impl CancelSignIn {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

impl fmt::Debug for SignIn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SignIn")
            .field("redirect_uri", &self.request.redirect.uri())
            .finish_non_exhaustive()
    }
}

impl SignIn {
    /// Opens the loopback listener and builds the authorization request for `email`.
    pub fn start(client: Client, email: &str) -> Finished<SignIn> {
        let loopback = Loopback::open(&client.redirect_host)?;
        Ok(SignIn {
            request: CodeRequest::new(client, loopback.redirect.clone(), email)?,
            loopback,
        })
    }

    /// A handle that cancels [`SignIn::finish`].
    pub fn canceller(&self) -> CancelSignIn {
        self.loopback.canceller()
    }

    /// The URL to open in the system browser.
    pub fn url(&self) -> &str {
        &self.request.url
    }

    /// Waits up to `timeout` for the browser's redirect, then trades its code for a grant. Blocks.
    pub fn finish(self, timeout: Duration) -> Finished<Grant> {
        let answer = self.loopback.finish(&["code"], timeout)?;
        self.request.trade(&answer[0])
    }
}

/// A sign-in in a browser on another device, which nothing on this machine waits for: after the
/// consent that browser goes to a port of its own machine, where the page fails to load, and its
/// address holds the code.
pub struct PastedSignIn(CodeRequest);

impl PastedSignIn {
    pub fn start(client: Client, email: &str) -> Result<PastedSignIn> {
        // One of the ports no service is assigned (RFC 6335 §6), so the browser finds nobody there.
        let port = 0xc000 | u16::from_be_bytes(random_bytes()?);
        let redirect = Redirect::new(&client.redirect_host, port)?;
        CodeRequest::new(client, redirect, email).map(PastedSignIn)
    }

    /// The URL to open on any device.
    pub fn url(&self) -> &str {
        &self.0.url
    }

    /// Trades the code in `address`, the one the browser ended on, for a grant. An address that
    /// this sign-in's URL didn't lead to is refused, and ends the sign-in too. Blocks.
    pub fn finish(self, address: &str) -> Result<Grant> {
        let answer = self.answer(address).ok_or_else(|| {
            Error::Protocol(
                "the address is not the one this sign-in ends on. Start again, and copy all of it".into(),
            )
        })??;
        Ok(self.0.trade(&answer[0])?)
    }

    fn answer(&self, address: &str) -> Option<Finished<Vec<Secret>>> {
        let query = address
            .trim()
            .strip_prefix(&self.0.redirect.uri())?
            .strip_prefix('?')?;
        let query = query.split_once('#').map_or(query, |(query, _)| query);
        callback_values(query, &self.0.redirect.state, &["code"])
    }
}

/// The time between two polls when the provider asks for fewer.
#[cfg(not(any(test, feature = "testing")))]
const SHORTEST_PAUSE: Duration = Duration::from_secs(1);
/// None, so that a sign-in under test needn't take a second.
#[cfg(any(test, feature = "testing"))]
const SHORTEST_PAUSE: Duration = Duration::ZERO;

/// A sign-in by a short code the owner types on another device (RFC 8628).
pub struct DeviceSignIn {
    client: Client,
    device_code: Secret,
    user_code: String,
    verification_uri: String,
    interval: Duration,
    expires_in: Duration,
}

impl DeviceSignIn {
    /// Asks the provider for a code. Blocks.
    pub fn start(client: Client) -> Result<DeviceSignIn> {
        let Some(url) = &client.device_url else {
            return Err(Error::Protocol("the provider has no sign-in by code".into()));
        };
        let (status, body) = post(&client, url, &[("scope", client.scope.as_str())])?;
        let json: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
        if status != 200 {
            return Err(refusal(status, error_code(&json)).into());
        }
        let seconds = |name: &str| json.get(name).and_then(serde_json::Value::as_u64);
        let (Some(device_code), Some(user_code), Some(verification_uri), Some(expires_in)) = (
            text(&json, "device_code"),
            text(&json, "user_code"),
            text(&json, "verification_uri"),
            seconds("expires_in"),
        ) else {
            return Err(Error::Protocol("the provider gave no code to type".into()));
        };
        Ok(DeviceSignIn {
            device_code: device_code.into(),
            user_code: user_code.to_owned(),
            verification_uri: verification_uri.to_owned(),
            interval: Duration::from_secs(seconds("interval").unwrap_or(5)).max(SHORTEST_PAUSE),
            expires_in: Duration::from_secs(expires_in),
            client,
        })
    }

    /// The page to open on any device.
    pub fn verification_uri(&self) -> &str {
        &self.verification_uri
    }

    /// What to type there.
    pub fn user_code(&self) -> &str {
        &self.user_code
    }

    /// Asks again and again until the code was typed and the sign-in is done, declined or expired.
    /// Blocks.
    pub fn finish(self) -> Result<Grant> {
        self.poll(std::thread::sleep)
    }

    fn poll(self, mut sleep: impl FnMut(Duration)) -> Result<Grant> {
        let form = [
            ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
            ("device_code", self.device_code.expose()),
        ];
        let (mut interval, mut left) = (self.interval, self.expires_in);
        while let Some(after) = left.checked_sub(interval) {
            left = after;
            sleep(interval);
            let asked = unix_now();
            let (status, body) = match post(&self.client, &self.client.token_url, &form) {
                Ok(answer) => answer,
                Err(Error::Network(_)) => {
                    interval = interval.saturating_mul(2);
                    continue;
                }
                Err(error) => return Err(error),
            };
            let json: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
            match (status, error_code(&json)) {
                (200, _) => return Grant::from_tokens(self.client, tokens_from(status, &json, asked)?),
                (_, "authorization_pending") => {}
                (_, "slow_down") => interval = interval.saturating_add(SLOWER),
                (_, "expired_token") => break,
                (_, "access_denied" | "authorization_declined") => return Err(Unfinished::Declined.into()),
                (500.., _) => interval = interval.saturating_mul(2),
                (_, code) => return Err(refusal(status, code).into()),
            }
        }
        Err(Error::Auth("the code expired before the sign-in was done".into()))
    }
}

fn authorization_url(
    client: &Client,
    redirect_uri: &str,
    state: &str,
    challenge: &str,
    email: &str,
) -> String {
    let scopes = [Some(client.scope.as_str()), client.profile_scope.as_deref()];
    let scopes = scopes.into_iter().flatten().collect::<Vec<_>>().join(" ");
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
    client: Box<Client>,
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
            client: Box::new(client),
            held: Arc::new(Mutex::new(Held {
                refresh_token,
                access: None,
            })),
            keep: None,
        }
    }

    /// The grant of a sign-in, which has to come with a refresh token.
    fn from_tokens(client: Client, tokens: Tokens) -> Result<Grant> {
        let refresh_token = tokens
            .refresh_token
            .ok_or_else(|| Error::Protocol("the sign-in gave no refresh token".into()))?;
        let grant = Grant::new(client, refresh_token);
        grant.held().access = Some((tokens.access_token, tokens.expires_at));
        Ok(grant)
    }

    fn held(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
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
        let mut held = self.held();
        if let Some((token, expires_at)) = &held.access
            && unix_now() + EARLY.as_secs() < *expires_at
        {
            return Ok(token.clone());
        }
        let tokens = self.refresh(&mut held, &self.client.scope)?;
        let token = tokens.access_token;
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
        Ok(self.refresh(&mut held, scope)?.access_token)
    }

    fn refresh(&self, held: &mut Held, scope: &str) -> Result<Tokens> {
        let refresh_token = held.refresh_token.clone();
        let form = [
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token.expose()),
            ("scope", scope),
        ];
        let mut tokens = request_tokens(&self.client, &form)?;
        let rotated = tokens.refresh_token.take();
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
        self.held().refresh_token.clone()
    }

    /// Forgets the access token a server refused, so the next one is refreshed.
    pub fn refused(&self) {
        self.held().access = None;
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

/// Posts `form` with the client's id (and secret) to `url`, one of its endpoints, which must be
/// HTTPS unless it is on this machine. Returns the answer's status and body.
fn post(client: &Client, url: &str, form: &[(&str, &str)]) -> Result<(u16, Zeroizing<String>)> {
    if !url.starts_with("https://") && !url.starts_with("http://127.0.0.1:") {
        return Err(Error::Protocol("the token endpoint is not HTTPS".into()));
    }
    let id = ("client_id", client.client_id.as_str());
    let secret = client
        .client_secret
        .as_deref()
        .map(|secret| ("client_secret", secret));
    let agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .timeout_global(Some(TOKEN_TIMEOUT))
        .build()
        .new_agent();
    let mut response = agent
        .post(url)
        .send_form(form.iter().copied().chain([id]).chain(secret))
        .map_err(|e| Error::Network(format!("token endpoint: {e}")))?;
    let status = response.status().as_u16();
    let body = response
        .body_mut()
        .with_config()
        .limit(MAX_RESPONSE)
        .read_to_string()
        .map_err(|e| Error::Network(format!("token endpoint: {e}")))?;
    Ok((status, Zeroizing::new(body)))
}

fn request_tokens(client: &Client, form: &[(&str, &str)]) -> Finished<Tokens> {
    let asked = unix_now();
    let (status, body) = post(client, &client.token_url, form)?;
    tokens_from(status, &serde_json::from_str(&body).unwrap_or_default(), asked)
}

fn text<'a>(json: &'a serde_json::Value, name: &str) -> Option<&'a str> {
    json.get(name)?.as_str().filter(|value| !value.is_empty())
}

/// The error an endpoint named. One it isn't known to use is never repeated, as it could quote
/// what it was sent.
fn error_code(json: &serde_json::Value) -> &'static str {
    let named = text(json, "error");
    let mut known = KNOWN_ERRORS.into_iter();
    known
        .find(|code| Some(*code) == named)
        .unwrap_or("no known error code")
}

/// What an endpoint's refusal means (RFC 6749 §5.2).
fn refusal(status: u16, code: &'static str) -> Unfinished {
    match (status, code) {
        (
            _,
            "invalid_grant"
            | "invalid_client"
            | "unauthorized_client"
            | "access_denied"
            | "invalid_scope"
            | "interaction_required",
        ) => Unfinished::Refused(code.to_owned()),
        (500.., _) => Error::Network(format!("token endpoint answered {status}")).into(),
        _ => Error::Protocol(format!("token endpoint answered {status} ({code})")).into(),
    }
}

/// The tokens in a token endpoint's answer (RFC 6749 §5.1), or why it refused.
fn tokens_from(status: u16, json: &serde_json::Value, asked: u64) -> Finished<Tokens> {
    if status != 200 {
        return Err(refusal(status, error_code(json)));
    }
    let access_token = text(json, "access_token")
        .ok_or_else(|| Error::Protocol("the token endpoint gave no access token".into()))?;
    let expires_in = json
        .get("expires_in")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(3600);
    Ok(Tokens {
        access_token: access_token.into(),
        refresh_token: text(json, "refresh_token").map(Secret::from),
        expires_at: asked.saturating_add(expires_in),
    })
}

/// What the browser's redirect must look like: its `Host`, and the request's `state`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Redirect {
    authority: String,
    state: String,
}

impl Redirect {
    fn new(host: &str, port: u16) -> Result<Redirect> {
        Ok(Redirect {
            authority: format!("{host}:{port}"),
            state: URL_SAFE_NO_PAD.encode(random_bytes::<16>()?),
        })
    }

    fn uri(&self) -> String {
        format!("http://{}/", self.authority)
    }
}

/// The port of this machine that a sign-in's page sends the browser back to with its answer. [`SignIn`] has
/// its own; this is for a sign-in that isn't OAuth's, such as Homebase's.
pub struct Loopback {
    listeners: Vec<TcpListener>,
    redirect: Redirect,
    cancelled: Arc<AtomicBool>,
}

impl fmt::Debug for Loopback {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Loopback")
            .field("redirect_uri", &self.redirect.uri())
            .finish_non_exhaustive()
    }
}

impl Loopback {
    /// Takes a free port, for a page that sends browsers to `host`: `127.0.0.1` or `localhost`.
    pub fn open(host: &str) -> Finished<Loopback> {
        let (listeners, port) = bind(host == "localhost")?;
        Ok(Loopback {
            listeners,
            redirect: Redirect::new(host, port)?,
            cancelled: Arc::default(),
        })
    }

    pub fn redirect_uri(&self) -> String {
        self.redirect.uri()
    }

    /// What the answer has to carry as its `state`: a new one for each sign-in.
    pub fn state(&self) -> &str {
        &self.redirect.state
    }

    /// A handle that cancels [`Loopback::finish`].
    pub fn canceller(&self) -> CancelSignIn {
        CancelSignIn(self.cancelled.clone())
    }

    /// Waits up to `timeout` for the browser to bring the answer, and gives the values that it has for
    /// `names`, in their order. [`Unfinished::Declined`] when the owner declined. Blocks.
    pub fn finish(self, names: &[&str], timeout: Duration) -> Finished<Vec<Secret>> {
        let started = Instant::now();
        while started.elapsed() < timeout {
            if self.cancelled.load(Ordering::Relaxed) {
                return Err(Unfinished::Cancelled);
            }
            let mut idle = true;
            for listener in &self.listeners {
                match listener.accept() {
                    Ok((stream, _)) => {
                        idle = false;
                        if let Some(answer) = answer_redirect(stream, &self.redirect, names) {
                            return answer;
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                    Err(e) => return Err(Unfinished::ListenerFailed(e.to_string())),
                }
            }
            if idle {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        Err(Unfinished::TimedOut)
    }
}

/// A listener on an ephemeral port of 127.0.0.1 and, for a redirect to `localhost`, the same
/// port of `::1`: a browser may try either, so no other program may hold the second. A machine
/// without IPv6 needs only the first.
fn bind(both: bool) -> Finished<(Vec<TcpListener>, u16)> {
    let failed = |e: std::io::Error| Unfinished::NoPort(e.to_string());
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
    Err(Unfinished::PortsTaken)
}

/// Reads one request and, when it is the redirect, sends the browser on to a page of merle.email
/// and returns its values for `names`, or the refusal it carries. The website gets neither. Anything else,
/// such as a favicon or a forged request, is answered 400.
fn answer_redirect(
    mut stream: TcpStream,
    redirect: &Redirect,
    names: &[&str],
) -> Option<Finished<Vec<Secret>>> {
    stream.set_nonblocking(false).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    let mut buf = [0; 8192];
    let n = stream.read(&mut buf).ok()?;
    let request = String::from_utf8_lossy(&buf[..n]);
    let Some(answer) = redirected_values(&request, redirect, names) else {
        drop(stream.write_all(
            b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\nCache-Control: no-store\r\n\r\n",
        ));
        return None;
    };
    let page = match answer {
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
    Some(answer)
}

/// The values for `names` of `request` when it is exactly the redirect: `GET /?<query> HTTP/1.1` with one
/// `Host` header naming the listener and the request's `state`. A query with the state that
/// carries an error instead is the user declining, reported as [`Unfinished::Declined`] without
/// reflecting what it says.
fn redirected_values(request: &str, redirect: &Redirect, names: &[&str]) -> Option<Finished<Vec<Secret>>> {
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
    callback_values(query, &redirect.state, names)
}

/// The values for `names`, in their order, in a redirect's query whose `state` is `state` and that has them
/// all. A repeated name, `state` or `error`, or a value beside an error, is refused, so a polluted redirect
/// can't slip in another code.
fn callback_values(query: &str, state: &str, names: &[&str]) -> Option<Finished<Vec<Secret>>> {
    let (mut values, mut given, mut error) = (vec![None; names.len()], None, None);
    for pair in query.split('&') {
        let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
        let slot = match url_decode(name).as_str() {
            "state" => &mut given,
            "error" => &mut error,
            name => match names.iter().position(|wanted| *wanted == name) {
                Some(at) => &mut values[at],
                None => continue,
            },
        };
        if slot.replace(url_decode(value)).is_some() {
            return None;
        }
    }
    if given.as_deref() != Some(state) {
        return None;
    }
    if error.is_some() {
        return values
            .iter()
            .all(Option::is_none)
            .then_some(Err(Unfinished::Declined));
    }
    let values = values.into_iter().map(|value| {
        let value: String = value?;
        (!value.is_empty()).then(|| Secret::from(value))
    });
    values.collect::<Option<Vec<Secret>>>().map(Ok)
}

/// `text` as a value in a URL's query, or as one segment of its path.
pub fn url_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(char::from(byte)),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// A value of a URL's query as it was before [`url_encode`].
pub fn url_decode(text: &str) -> String {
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
            (pkce.verifier.expose(), pkce.challenge.as_str()),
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
        let [google, microsoft] = [Provider::Google, Provider::Microsoft]
            .map(|provider| provider.client_from(Some("id"), None).unwrap());
        assert_eq!(
            (
                found,
                (Provider::Google.scope(), microsoft.profile_scope.clone()),
                microsoft.scope.split(' ').collect::<Vec<_>>(),
                (google.device_url, microsoft.device_url.as_deref()),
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
                (
                    None,
                    Some("https://login.microsoftonline.com/common/oauth2/v2.0/devicecode")
                ),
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
        let grant = waiting.join().unwrap().unwrap();
        assert_eq!(
            (
                refused,
                answered.starts_with("HTTP/1.1 303")
                    && answered.contains("\r\nLocation: https://merle.email/signed-in\r\n")
                    && answered.contains("\r\nReferrer-Policy: no-referrer\r\n")
                    && !answered.contains("c0de")
                    && !answered.contains(&state),
                grant.access_token().unwrap().expose(),
                endpoint.requests().len()
            ),
            ([true; 5], true, "at", 1)
        );
    }

    #[test]
    fn a_loopback_hands_over_the_values_asked_for() {
        let loopback = Loopback::open("localhost").unwrap();
        let (redirect, state) = (loopback.redirect_uri(), loopback.state().to_owned());
        let port: u16 = redirect
            .rsplit(':')
            .next()
            .unwrap()
            .trim_end_matches('/')
            .parse()
            .unwrap();
        let waiting =
            std::thread::spawn(move || loopback.finish(&["public_key", "salt"], Duration::from_secs(20)));
        let answers = [
            format!("public_key=k&state={state}"),
            format!("public_key=k&salt=&state={state}"),
            format!("public_key=k&salt=s&state={state}&salt=t"),
            "public_key=k&salt=s&state=other".to_owned(),
            format!("salt=s%2B%2F%3D&identity=x&public_key=k&state={state}"),
        ]
        .map(|query| {
            let answer = browse(
                port,
                &format!("GET /?{query} HTTP/1.1\r\nHost: localhost:{port}\r\n\r\n"),
            );
            answer[..12].to_owned()
        });
        let values = waiting.join().unwrap().unwrap();
        assert_eq!(
            (redirect, answers.each_ref().map(String::as_str)),
            (
                format!("http://localhost:{port}/"),
                [
                    "HTTP/1.1 400",
                    "HTTP/1.1 400",
                    "HTTP/1.1 400",
                    "HTTP/1.1 400",
                    "HTTP/1.1 303"
                ]
            )
        );
        assert_eq!(values, [Secret::from("k"), Secret::from("s+/=")]);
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
        let grant = waiting.join().unwrap().unwrap();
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
                grant.access_token().unwrap().expose(),
                grant.refresh_token().expose(),
            ),
            (
                Some("authorization_code"),
                Some("4/c0de"),
                Some(format!("http://127.0.0.1:{port}/")),
                Some("test-client"),
                challenge,
                "access-1",
                "refresh-1",
            )
        );
    }

    /// Cancels a sign-in that waits for its redirect. Returns how long it then took to end.
    fn cancel_a_waiting_sign_in() -> Duration {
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
        let took = started.elapsed();
        let rebound = TcpListener::bind(("127.0.0.1", port)).is_ok();
        assert_eq!(answer.err(), Some(Unfinished::Cancelled));
        assert_eq!((held, rebound), (true, true));
        assert!(endpoint.requests().is_empty());
        took
    }

    #[test]
    fn a_cancelled_sign_in_frees_its_port_at_once() {
        cancel_a_waiting_sign_in();
    }

    #[test]
    fn perf_a_cancelled_sign_in_frees_its_port_at_once() {
        let took = cancel_a_waiting_sign_in();
        assert!(took < Duration::from_secs(2), "{took:?}");
    }

    #[test]
    fn a_browser_sign_in_that_gets_no_grant_says_why() {
        let endpoint = TokenEndpoint::start(vec![refused("invalid_grant")]);
        let start = || SignIn::start(test_client(&endpoint), "ada@example.org").unwrap();
        let late = start().finish(Duration::ZERO).err();
        let sign_in = start();
        let (port, state) = redirect_parts(sign_in.url());
        let waiting = std::thread::spawn(move || sign_in.finish(Duration::from_secs(20)));
        browse(
            port,
            &format!("GET /?state={state}&code=c0de HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"),
        );
        assert_eq!(
            (late, waiting.join().unwrap().err()),
            (
                Some(Unfinished::TimedOut),
                Some(Unfinished::Refused("invalid_grant".into()))
            )
        );
    }

    fn refused(code: &str) -> (u16, String) {
        (400, format!(r#"{{"error":"{code}"}}"#))
    }

    /// The provider's answer to a [`DeviceSignIn`], with a code that lasts `expires_in` seconds.
    fn device_code(expires_in: u64) -> (u16, String) {
        let answer = serde_json::json!({
            "device_code": "dev/ice", "user_code": "ABC-DEF", "interval": 5, "expires_in": expires_in,
            "verification_uri": "https://login.invalid/device", "message": "Type it there."
        });
        (200, answer.to_string())
    }

    /// Goes through a device sign-in against `replies`, without the pauses, and returns them.
    fn device_sign_in(
        expires_in: u64,
        replies: Vec<(u16, String)>,
    ) -> (Result<Grant>, Vec<u64>, TokenEndpoint) {
        let endpoint = TokenEndpoint::start([vec![device_code(expires_in)], replies].concat());
        let sign_in = DeviceSignIn::start(test_client(&endpoint)).unwrap();
        assert_eq!(
            (sign_in.verification_uri(), sign_in.user_code()),
            ("https://login.invalid/device", "ABC-DEF")
        );
        let mut pauses = Vec::new();
        let grant = sign_in.poll(|pause| pauses.push(pause.as_secs()));
        (grant, pauses, endpoint)
    }

    #[test]
    fn a_device_sign_in_polls_no_faster_than_it_is_told_until_the_code_is_entered() {
        let (grant, pauses, endpoint) = device_sign_in(
            900,
            vec![
                refused("authorization_pending"),
                refused("slow_down"),
                refused("authorization_pending"),
                (503, String::new()),
                (200, TokenEndpoint::tokens("access", Some("refresh"), 3600)),
            ],
        );
        let grant = grant.unwrap();
        assert_eq!(pauses, [5, 5, 10, 10, 20]);
        assert_eq!(
            (
                grant.access_token().unwrap().expose(),
                grant.refresh_token().expose()
            ),
            ("access", "refresh")
        );
        let requests = endpoint.requests();
        let fields = |form: &str| {
            ["client_id", "scope", "grant_type", "device_code"].map(|name| TokenEndpoint::field(form, name))
        };
        let some = |text: &str| Some(text.to_owned());
        assert_eq!(
            fields(&requests[0]),
            [some("test-client"), some("mail"), None, None]
        );
        let polled = [
            some("test-client"),
            None,
            some("urn:ietf:params:oauth:grant-type:device_code"),
            some("dev/ice"),
        ];
        assert_eq!(requests.len(), 6);
        assert!(requests[1..].iter().all(|form| fields(form) == polled));
    }

    #[test]
    fn a_device_sign_in_ends_when_it_is_declined_or_its_code_expires() {
        let expired = "authentication failed: the code expired before the sign-in was done";
        for (expires_in, answer, why, polls) in [
            (
                900,
                "access_denied",
                "authentication failed: the sign-in was declined in the browser",
                1,
            ),
            (
                900,
                "authorization_declined",
                "authentication failed: the sign-in was declined in the browser",
                1,
            ),
            (900, "expired_token", expired, 1),
            (
                900,
                "bad_verification_code",
                "protocol error: token endpoint answered 400 (bad_verification_code)",
                1,
            ),
            (12, "authorization_pending", expired, 2),
        ] {
            let (grant, pauses, endpoint) = device_sign_in(expires_in, vec![refused(answer); 9]);
            assert_eq!(
                (
                    grant.map(drop).map_err(|error| error.to_string()),
                    pauses.len(),
                    endpoint.requests().len()
                ),
                (Err(why.to_owned()), polls, polls + 1),
                "{answer}"
            );
        }
    }

    #[test]
    fn a_device_sign_in_needs_a_provider_that_offers_one() {
        let start = |replies| {
            let endpoint = TokenEndpoint::start(replies);
            DeviceSignIn::start(test_client(&endpoint)).err()
        };
        assert!(matches!(
            start(vec![refused("unauthorized_client")]),
            Some(Error::Auth(_))
        ));
        assert!(matches!(
            start(vec![(200, r#"{"user_code":"ABC-DEF"}"#.into())]),
            Some(Error::Protocol(_))
        ));
        let google = Provider::Google.client_from(Some("id"), None).unwrap();
        assert!(matches!(
            DeviceSignIn::start(google).err(),
            Some(Error::Protocol(_))
        ));
    }

    #[test]
    fn a_pasted_address_trades_its_code_with_the_verifier_of_its_link() {
        let endpoint = TokenEndpoint::start(vec![(200, TokenEndpoint::tokens("at", Some("rt"), 3600))]);
        let sign_in = PastedSignIn::start(test_client(&endpoint), "ada@example.org").unwrap();
        let url = sign_in.url().to_owned();
        let (port, state) = redirect_parts(&url);
        let address = format!(" http://127.0.0.1:{port}/?state={state}&code=4%2Fc0de&scope=mail#\n");
        let grant = sign_in.finish(&address).unwrap();
        let request = &endpoint.requests()[0];
        let field = |name: &str| TokenEndpoint::field(request, name).unwrap();
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(field("code_verifier").as_bytes()));
        assert!(url.contains(&format!(
            "&code_challenge={challenge}&code_challenge_method=S256&"
        )));
        assert_eq!(
            (
                field("grant_type").as_str(),
                field("code").as_str(),
                field("redirect_uri"),
                grant.refresh_token().expose(),
            ),
            (
                "authorization_code",
                "4/c0de",
                format!("http://127.0.0.1:{port}/"),
                "rt"
            )
        );
    }

    #[test]
    fn a_mismatched_or_replayed_address_is_refused_and_nothing_is_asked() {
        let endpoint = TokenEndpoint::start(Vec::new());
        let start = || PastedSignIn::start(test_client(&endpoint), "ada@example.org").unwrap();
        let used = {
            let (port, state) = redirect_parts(start().url());
            format!("http://127.0.0.1:{port}/?code=c&state={state}")
        };
        for change in [
            |_, _| String::new(),
            |port, _| format!("http://127.0.0.1:{port}/?code=c"),
            |port, _| format!("http://127.0.0.1:{port}/?code=c&state=other"),
            |port, state| format!("http://127.0.0.1:{port}/?code=c&code=d&state={state}"),
            |port, state| format!("http://127.0.0.1:{port}/?code=c&state={state}&state={state}"),
            |port, state| format!("http://127.0.0.1:{port}/?code=c&error=e&state={state}"),
            |port, state| format!("http://127.0.0.1:{port}/?code=&state={state}"),
            |port, state| format!("http://127.0.0.1:{port}/callback?code=c&state={state}"),
            |port, state| format!("http://127.0.0.1:{port}1/?code=c&state={state}"),
            |port, state| format!("http://127.0.0.1:{port}@evil.example/?code=c&state={state}"),
            |port, state| format!("https://127.0.0.1:{port}/?code=c&state={state}"),
            |port, state| format!("http://localhost:{port}/?code=c&state={state}"),
            |_, state| format!("code=c&state={state}"),
        ] as [fn(u16, String) -> String; 13]
        {
            let sign_in = start();
            let (port, state) = redirect_parts(sign_in.url());
            let address = change(port, state);
            let refused = sign_in.finish(&address).err();
            assert!(
                matches!(refused, Some(Error::Protocol(_))),
                "{address}: {refused:?}"
            );
        }
        let replayed = start().finish(&used).err();
        assert!(matches!(replayed, Some(Error::Protocol(_))), "{replayed:?}");
        let sign_in = start();
        let (port, state) = redirect_parts(sign_in.url());
        let declined = sign_in.finish(&format!(
            "http://127.0.0.1:{port}/?error=access_denied&state={state}"
        ));
        assert!(matches!(declined.err(), Some(Error::Auth(_))));
        assert_eq!(endpoint.requests(), Vec::<String>::new());
    }

    #[test]
    fn a_pasted_sign_in_opens_no_port() {
        let google = Provider::Google.client_from(Some("id"), None).unwrap();
        let sign_in = PastedSignIn::start(google, "ada@example.org").unwrap();
        let (port, _) = redirect_parts(sign_in.url());
        assert!(port >= 0xc000, "{port}");
        assert!(TcpStream::connect(("127.0.0.1", port)).is_err());
        assert!(TcpStream::connect(("::1", port)).is_err());
        drop(sign_in);
    }

    #[test]
    fn a_refusal_names_only_the_errors_it_knows() {
        let endpoint = TokenEndpoint::start(vec![
            refused("invalid_request"),
            refused("the refresh-1 you sent"),
        ]);
        let grant = Grant::new(test_client(&endpoint), "refresh-1".into());
        let why = || grant.access_token().unwrap_err().to_string();
        assert_eq!(
            [why(), why()],
            [
                "protocol error: token endpoint answered 400 (invalid_request)",
                "protocol error: token endpoint answered 400 (no known error code)"
            ]
        );
    }

    #[test]
    fn the_expiry_is_a_unix_timestamp() {
        let before = unix_now();
        let json = serde_json::json!({"access_token": "a", "expires_in": 120});
        let tokens = tokens_from(200, &json, before).unwrap();
        assert_eq!(tokens.expires_at, before + 120);
        assert!(before > 1_700_000_000);
    }

    #[test]
    fn a_sign_in_declined_in_the_browser_says_so() {
        let endpoint = TokenEndpoint::start(Vec::new());
        let sign_in = SignIn::start(test_client(&endpoint), "ada@example.org").unwrap();
        let (port, state) = redirect_parts(sign_in.url());
        let waiting = std::thread::spawn(move || sign_in.finish(Duration::from_secs(20)));
        browse(
            port,
            &format!("GET /?error=access_denied&state={state} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"),
        );
        assert_eq!(waiting.join().unwrap().err(), Some(Unfinished::Declined));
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
            (400, r#"{"error":"interaction_required"}"#.into()),
            (503, String::new()),
        ]);
        let grant = Grant::new(test_client(&endpoint), "revoked-refresh".into());
        let revoked = grant.access_token().unwrap_err();
        let interaction = grant.access_token().unwrap_err();
        let unavailable = grant.access_token().unwrap_err();
        assert!(matches!(revoked, Error::Auth(_)), "{revoked:?}");
        assert!(matches!(interaction, Error::Auth(_)), "{interaction:?}");
        assert!(interaction.to_string().contains("interaction_required"));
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
