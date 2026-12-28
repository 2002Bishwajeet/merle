//! The authorization server of the endpoint for agents elsewhere (ADR-0009; docs/SECURITY-SERVER.md, AUTH-3 to
//! AUTH-13): the owner signs in with a passkey, sees who asks for what, and the agent gets tokens for that.

mod approval;

use std::fmt::Display;
use std::net::IpAddr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use engine::Account;
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::{Bytes, Incoming};
use hyper::header::{
    ALLOW, CONTENT_LENGTH, CONTENT_SECURITY_POLICY, CONTENT_TYPE, HeaderMap, HeaderValue, ORIGIN,
    REFERRER_POLICY,
};
use hyper::{Method, Request, StatusCode};
use mail_store::{Agreement, ClientAction, CodeTrade, PublicEndpoint, TokenKey, Traded};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::time::timeout;

use approval::Approvals;

use super::client::{Asked, Client, Form, NotAsked, NotKnown, label};
use super::documents::Documents;
use super::limits::{Once, Requests};
use super::passkey::{self, Ceremony, Party, Shown};
use super::{Answer, PATH, count_failure, failed, only, says, too_many};
use crate::scope;
use crate::shared::Shared;

const RESOURCE_METADATA: &str = "/.well-known/oauth-protected-resource/mcp";
const RESOURCE_METADATA_AT_ROOT: &str = "/.well-known/oauth-protected-resource";
const SERVER_METADATA: &str = "/.well-known/oauth-authorization-server";

const BODY_MAX: usize = 16 << 10;
const BODY_TIME: Duration = Duration::from_secs(10);
const CHALLENGE_LASTS: Duration = Duration::from_secs(5 * 60);
/// How long the owner has for the consent page after signing in (AUTH-13).
const CONSENT_LASTS: Duration = Duration::from_secs(10 * 60);

const JSON: &str = "application/json";
const HTML: &str = "text/html; charset=utf-8";
/// What Merle's own pages may do: run and show what this server sends, and be in no other page.
const PAGE_POLICY: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; \
     connect-src 'self'; form-action 'none'; base-uri 'none'; frame-ancestors 'none'";

const AUTHORIZE: &str = include_str!("pages/authorize.html");
const REFUSED: &str = include_str!("pages/refused.html");
const PASSKEY: &str = include_str!("pages/passkey.html");

const NOT_SIGNED_IN: &str = "Merle doesn't know this passkey, or the page was open for too long. Load the page \
     again and use a passkey of this server.";
const CONSENT_ENDED: &str = "Your sign-in has ended. Connect again from your agent.";
const NOTHING_CHOSEN: &str =
    "An agent needs a name, an account and something it may do. Connect again from it.";
const WRONG_CODE: &str = "This link was used, replaced by a newer one, or is over 10 minutes old. \
     `merle-ctl passkey add` prints a new one.";
const NOT_ADDED: &str = "The passkey wasn't added, because the browser's answer doesn't fit this server. Load the \
     page again.";

/// Why a request gets nothing, and what that counts as.
enum Refused {
    /// It has no credential (REQ-7).
    Stranger(Answer),
    /// Its credential is wrong (REQ-5).
    Wrong(Answer),
}

impl From<NotAsked> for Refused {
    /// The answer of an endpoint for clients (RFC 6749, 5.2).
    fn from(why: NotAsked) -> Refused {
        Refused::Stranger(oauth_error("invalid_request", &why))
    }
}

impl From<mail_store::Error> for Refused {
    fn from(error: mail_store::Error) -> Refused {
        Refused::Stranger(failed(error))
    }
}

type Outcome = Result<Answer, Refused>;

pub(super) struct Authorization {
    store: Shared,
    key: Arc<TokenKey>,
    documents: Documents,
    /// The name in this server's address, and its port if that has one.
    pub host: String,
    pub gateway: IpAddr,
    origin: String,
    /// The address of the MCP endpoint, which every token is for.
    pub resource: String,
    party: Party,
    requests: Mutex<Requests>,
    challenges: Mutex<Once<()>>,
    /// The requests whose consent page is open, and the passkey that signed in for each.
    consents: Mutex<Once<(Asked, u64)>>,
    approvals: Approvals,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Authorization {
    pub(super) fn new(
        store: Shared,
        key: Arc<TokenKey>,
        endpoint: &PublicEndpoint,
        documents: Documents,
    ) -> Authorization {
        let origin = format!("https://{}", endpoint.host);
        Authorization {
            store,
            key,
            documents,
            host: endpoint.host.clone(),
            gateway: endpoint.gateway.into(),
            resource: format!("{origin}{PATH}"),
            party: Party::new(&endpoint.host, &origin),
            origin,
            requests: Mutex::default(),
            challenges: Mutex::new(Once::new(CHALLENGE_LASTS)),
            consents: Mutex::new(Once::new(CONSENT_LASTS)),
            approvals: Approvals::new(),
        }
    }

    /// Where a client without a token reads how to get one, for a `WWW-Authenticate` header.
    pub(super) fn metadata_pointer(&self) -> String {
        format!("resource_metadata=\"{}{RESOURCE_METADATA}\"", self.origin)
    }

    /// Whether anything of strangers is remembered.
    pub(super) fn remembers(&self) -> bool {
        !(lock(&self.requests).is_empty()
            && lock(&self.challenges).is_empty()
            && lock(&self.consents).is_empty()
            && self.approvals.is_empty())
    }

    pub(super) fn forget_old(&self) {
        let now = Instant::now();
        lock(&self.requests).forget_old(now);
        lock(&self.challenges).forget_old(now);
        lock(&self.consents).forget_old(now);
        self.approvals.forget_old(now);
    }

    /// Answers a request for anything but MCP. What had no valid credential, and is refused, comes back as an error.
    /// `admit` is called once the owner's passkey is checked, before what then takes a while.
    pub(super) async fn answer(
        &self,
        request: Request<Incoming>,
        source: &str,
        admit: impl FnOnce(),
    ) -> Result<Answer, Answer> {
        let answer = self.route(request, source, admit).await;
        let answer = answer.map_err(|refused| self.count(refused, source));
        let own_page = |mut answer: Answer| {
            let headers = answer.headers_mut();
            headers
                .entry(CONTENT_SECURITY_POLICY)
                .or_insert(HeaderValue::from_static(PAGE_POLICY));
            headers.insert(REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
            answer
        };
        answer.map(own_page).map_err(own_page)
    }

    async fn route(&self, request: Request<Incoming>, source: &str, admit: impl FnOnce()) -> Outcome {
        let (parts, body) = request.into_parts();
        let path = parts.uri.path();
        let allowed = match path {
            "/authorize"
            | "/passkey"
            | "/page.css"
            | "/page.js"
            | "/authorize.js"
            | "/passkey.js"
            | "/icon.svg"
            | RESOURCE_METADATA
            | RESOURCE_METADATA_AT_ROOT
            | SERVER_METADATA => Method::GET,
            "/authorize/sign-in" | "/authorize/decide" | "/passkey/start" | "/passkey/finish" | "/token"
            | "/revoke" => Method::POST,
            _ => match approval::method(path) {
                Some(method) => method,
                None => return Ok(says(StatusCode::NOT_FOUND, "There is nothing here.")),
            },
        };
        if parts.method != allowed {
            let mut answer = says(StatusCode::METHOD_NOT_ALLOWED, "This takes another method.");
            let allowed = HeaderValue::from_str(allowed.as_str());
            answer
                .headers_mut()
                .extend(allowed.ok().map(|allowed| (ALLOW, allowed)));
            return Ok(answer);
        }
        let query = parts.uri.query().unwrap_or_default();
        if allowed == Method::GET {
            return match path {
                "/authorize" => self.authorize(query, source),
                approval::PAGE => self.approval_page(source),
                "/approve.js" => Ok(sent("text/javascript", include_str!("pages/approve.js"))),
                approval::MAIL | approval::QUOTE | approval::FILE => {
                    self.show_part(path, query, &parts.headers, source, admit)
                }
                "/passkey" => Ok(sent(HTML, PASSKEY)),
                "/page.css" => Ok(sent("text/css", include_str!("pages/page.css"))),
                "/page.js" => Ok(sent("text/javascript", include_str!("pages/page.js"))),
                "/authorize.js" => Ok(sent("text/javascript", include_str!("pages/authorize.js"))),
                "/passkey.js" => Ok(sent("text/javascript", include_str!("pages/passkey.js"))),
                "/icon.svg" => Ok(sent("image/svg+xml", include_str!("pages/icon.svg"))),
                SERVER_METADATA => Ok(json(StatusCode::OK, &self.server_metadata())),
                _ => Ok(json(StatusCode::OK, &self.resource_metadata())),
            };
        }
        let for_clients = matches!(path, "/token" | "/revoke");
        self.check_origin(&parts.headers, for_clients)?;
        let body = read(&parts.headers, body).await.map_err(Refused::Stranger)?;
        match path {
            "/authorize/sign-in" => self.sign_in(&body, source, admit).await,
            "/authorize/decide" => self.decide(&body, source),
            "/passkey/start" => self.start_passkey(&body, source),
            "/passkey/finish" => self.add_passkey(&body, source),
            "/token" => self.token(&body, source),
            "/revoke" => self.give_back(&body, source),
            _ => self.approvals(path, &parts.headers, &body, source, admit),
        }
    }

    /// The answer to a request that was refused, or that it came too often (REQ-5 and REQ-7).
    fn count(&self, refused: Refused, source: &str) -> Answer {
        let (answer, too_often) = match refused {
            Refused::Stranger(answer) => (answer, None),
            Refused::Wrong(answer) => (answer, count_failure(&mut self.store.lock(), source)),
        };
        too_often
            .or_else(|| self.count_stranger(source).err())
            .unwrap_or(answer)
    }

    fn count_stranger(&self, source: &str) -> Result<(), Answer> {
        let locked_out = self.store.lock().locked_out(source, SystemTime::now());
        let wait = match locked_out.map_err(failed)? {
            None => lock(&self.requests).count(source, Instant::now()),
            locked_out => locked_out,
        };
        wait.map_or(Ok(()), |wait| Err(too_many(wait)))
    }

    /// Pages post only to their own server. A client that is no browser says nothing of where it is.
    fn check_origin(&self, headers: &HeaderMap, for_clients: bool) -> Result<(), Refused> {
        let own = only(headers, ORIGIN) == Some(&*self.origin);
        let is_json = only(headers, CONTENT_TYPE).is_some_and(|kind| {
            kind.split(';')
                .next()
                .is_some_and(|kind| kind.trim().eq_ignore_ascii_case(JSON))
        });
        if (own && (for_clients || is_json)) || (for_clients && !headers.contains_key(ORIGIN)) {
            return Ok(());
        }
        let refusal = says(StatusCode::FORBIDDEN, "Only a page of this server may ask this.");
        Err(Refused::Stranger(refusal))
    }

    /// RFC 9728.
    fn resource_metadata(&self) -> Value {
        json!({
            "resource": self.resource,
            "resource_name": "Merle",
            "authorization_servers": [self.origin],
            "scopes_supported": scope::offered(),
            "bearer_methods_supported": ["header"],
        })
    }

    /// RFC 8414. It names no way to register clients, as each describes itself in a document (AUTH-6).
    fn server_metadata(&self) -> Value {
        let at = |path: &str| format!("{}{path}", self.origin);
        json!({
            "issuer": self.origin,
            "authorization_endpoint": at("/authorize"),
            "token_endpoint": at("/token"),
            "revocation_endpoint": at("/revoke"),
            "response_types_supported": ["code"],
            "response_modes_supported": ["query"],
            "grant_types_supported": ["authorization_code", "refresh_token"],
            "token_endpoint_auth_methods_supported": ["none"],
            "revocation_endpoint_auth_methods_supported": ["none"],
            "code_challenge_methods_supported": ["S256"],
            "scopes_supported": scope::offered(),
            "authorization_response_iss_parameter_supported": true,
            "client_id_metadata_document_supported": true,
        })
    }

    /// The page to sign in on. Whatever is wrong with the request is said there and never to the client, whose
    /// address no one vouches for yet.
    fn authorize(&self, query: &str, source: &str) -> Outcome {
        self.count_stranger(source).map_err(Refused::Stranger)?;
        if let Err(why) = Asked::read(query, &self.resource) {
            let mut answer = sent(HTML, REFUSED.replace("{why}", &why.to_string()));
            *answer.status_mut() = StatusCode::BAD_REQUEST;
            return Ok(answer);
        }
        let challenge = self.challenge(source)?;
        let page = AUTHORIZE.replace("{challenge}", &challenge);
        Ok(sent(HTML, page.replace("{party}", &self.party.id)))
    }

    fn challenge(&self, source: &str) -> Result<String, Refused> {
        let given = lock(&self.challenges).give(source, (), Instant::now());
        Ok(given?.expose().to_owned())
    }

    /// The passkey that signed one of the open challenges.
    fn signed_in(&self, shown: &Shown) -> mail_store::Result<Option<u64>> {
        let Some(answer) = self.party.read(shown, Ceremony::SignIn) else {
            return Ok(None);
        };
        let challenge = lock(&self.challenges).take(&answer.challenge, Instant::now());
        challenge.map_or(Ok(None), |()| self.passkey_of(&answer))
    }

    /// The owner's passkey that gave `answer`, whose challenge was checked.
    fn passkey_of(&self, answer: &passkey::Answer) -> mail_store::Result<Option<u64>> {
        let mut store = self.store.lock();
        let passkey = store.passkey(&answer.id)?;
        let Some(passkey) = passkey.filter(|passkey| answer.is_signed_by(&passkey.public_key)) else {
            return Ok(None);
        };
        let counted = store.passkey_used(passkey.id, answer.sign_count, SystemTime::now())?;
        if !counted {
            log::warn!(
                "passkey {} is refused: its counter went back, as a copy's would",
                passkey.id
            );
        }
        Ok(counted.then_some(passkey.id))
    }

    /// The accounts the owner lets agents see.
    fn open_accounts(&self) -> mail_store::Result<Vec<Account>> {
        let store = self.store.lock();
        let agents = store.settings()?.agents;
        let mut accounts = store.accounts()?;
        accounts.retain(|account| agents.sees_account(account.id));
        Ok(accounts)
    }

    async fn sign_in(&self, body: &[u8], source: &str, admit: impl FnOnce()) -> Outcome {
        #[derive(Deserialize)]
        struct SignIn<'a> {
            /// The query the client sent the browser with.
            request: String,
            #[serde(borrow)]
            passkey: Shown<'a>,
        }
        let shown: SignIn = from_page(body)?;
        let asked = Asked::read(&shown.request, &self.resource);
        let asked = asked.map_err(|why| Refused::Stranger(problem(StatusCode::BAD_REQUEST, &why)))?;
        let passkey = self.signed_in(&shown.passkey)?;
        let passkey = passkey.ok_or_else(|| Refused::Wrong(problem(StatusCode::FORBIDDEN, NOT_SIGNED_IN)))?;
        admit();
        log::info!("the owner signed in with passkey {passkey} to connect an agent");
        self.log("sign_in", None, &format!("ok, passkey {passkey}"), source);
        let signed_in_at = Instant::now();

        let document = self.documents.read(&asked.client_id).await;
        let client = document
            .ok_or(NotKnown::Unread)
            .and_then(|document| Client::read(&document, &asked));
        let client = match client {
            Ok(client) => client,
            Err(why) => return Ok(problem(StatusCode::BAD_REQUEST, &why)),
        };
        let accounts: Vec<Value> = self
            .open_accounts()?
            .iter()
            .map(|account| {
                json!({
                    "id": account.id.0,
                    "address": account.identities.default_identity().email,
                })
            })
            .collect();
        let scopes = asked.scopes.clone();
        let ticket = lock(&self.consents).give(source, (asked, passkey), signed_in_at)?;
        Ok(json(
            StatusCode::OK,
            &json!({
                "ticket": ticket.expose(),
                "client": client.name,
                "client_host": client.host,
                "redirect_host": client.redirect_host,
                "is_local": client.is_local,
                "scopes": scopes,
                "accounts": accounts,
            }),
        ))
    }

    fn decide(&self, body: &[u8], source: &str) -> Outcome {
        #[derive(Deserialize)]
        struct Decision<'a> {
            ticket: &'a str,
            allow: bool,
            #[serde(default)]
            label: String,
            #[serde(default)]
            scopes: Vec<String>,
            #[serde(default)]
            accounts: Vec<u64>,
        }
        let decision: Decision = from_page(body)?;
        let ended = || Refused::Wrong(problem(StatusCode::FORBIDDEN, CONSENT_ENDED));
        let consent = lock(&self.consents).take(decision.ticket, Instant::now());
        let (asked, passkey) = consent.ok_or_else(ended)?;
        if !self.store.lock().has_passkey(passkey)? {
            return Err(ended());
        }
        let back = |answer| {
            let location = asked.redirect(answer, &self.origin);
            Ok(json(StatusCode::OK, &json!({ "location": location })))
        };
        if !decision.allow {
            self.log("grant.create", None, "refused by the owner", source);
            return back(("error", "access_denied"));
        }
        let open = self.open_accounts()?;
        let accounts: Vec<_> = open
            .iter()
            .map(|account| account.id)
            .filter(|id| decision.accounts.contains(&id.0))
            .collect();
        let scopes: Vec<String> = asked
            .scopes
            .iter()
            .filter(|scope| decision.scopes.iter().any(|chosen| chosen == *scope))
            .map(|scope| (*scope).to_owned())
            .collect();
        let label = label(&decision.label);
        let only_offered = scopes.len() == decision.scopes.len() && accounts.len() == decision.accounts.len();
        if label.is_empty() || accounts.is_empty() || scopes.is_empty() || !only_offered {
            return Ok(problem(StatusCode::BAD_REQUEST, NOTHING_CHOSEN));
        }
        let agreement = Agreement {
            passkey,
            label,
            scopes,
            accounts,
            client_id: asked.client_id.clone(),
            resource: self.resource.clone(),
            redirect_uri: asked.redirect_uri.clone(),
            challenge: asked.challenge.clone(),
        };
        let agreed = self.store.lock().agree(&agreement, &self.key, SystemTime::now());
        let (grant, code) = agreed?.ok_or_else(ended)?;
        log::info!("the owner gave an agent the grant {grant}");
        self.log("grant.create", Some(grant), "ok", source);
        back(("code", code.expose()))
    }

    /// RFC 6749, 4.1.3 and 6.
    fn token(&self, body: &[u8], source: &str) -> Outcome {
        let form = Form::read(body);
        let kind = form.get("grant_type")?;
        let client_id = form.get("client_id")?;
        let now = SystemTime::now();
        let traded = match kind {
            "authorization_code" => {
                let trade = CodeTrade {
                    code: form.get("code")?,
                    client_id,
                    resource: form.get("resource")?,
                    redirect_uri: form.get("redirect_uri")?,
                    verifier: form.get("code_verifier")?,
                };
                self.store.lock().trade_code(&trade, &self.key, now)?
            }
            "refresh_token" => {
                let token = form.get("refresh_token")?;
                // The token is bound to its resource, so a client that leaves it out gets no other.
                let resource = form.find("resource")?.unwrap_or(&self.resource);
                let mut store = self.store.lock();
                store.refresh(token, client_id, resource, &self.key, now)?
            }
            _ => {
                let why = "Only authorization_code and refresh_token are.";
                return Err(Refused::Stranger(oauth_error("unsupported_grant_type", &why)));
            }
        };
        match traded {
            Traded::Tokens(tokens) => Ok(json(
                StatusCode::OK,
                &json!({
                    "access_token": tokens.access.expose(),
                    "token_type": "Bearer",
                    "expires_in": tokens.lasts.as_secs(),
                    "refresh_token": tokens.refresh.expose(),
                    "scope": tokens.scopes,
                }),
            )),
            Traded::Refused => Err(invalid_grant()),
            Traded::Revoked(grant) => {
                let id = grant.id;
                log::warn!("the grant {id} is revoked, as a code or token of it was used twice");
                self.log("grant.revoke", Some(id), "ok, a code or token came twice", source);
                Err(invalid_grant())
            }
            Traded::TooOften(grant) => {
                let id = grant.id;
                log::warn!("the grant {id} is revoked, as it was refreshed too often");
                self.log("grant.revoke", Some(id), "ok, it was refreshed too often", source);
                Err(invalid_grant())
            }
        }
    }

    /// RFC 7009: a client that is disconnected gives its grant back.
    fn give_back(&self, body: &[u8], source: &str) -> Outcome {
        let form = Form::read(body);
        let (token, client_id) = (form.get("token")?, form.get("client_id")?);
        let ended = self
            .store
            .lock()
            .end_grant_of(token, client_id, &self.key, SystemTime::now())?;
        // Either way the token is of no use any more, which is all a client learns.
        let done = json(StatusCode::OK, &json!({}));
        let Some(grant) = ended else {
            return Err(Refused::Wrong(done));
        };
        log::info!("the grant {} was given back by its agent", grant.id);
        self.log("grant.revoke", Some(grant.id), "ok, by its agent", source);
        Ok(done)
    }

    fn start_passkey(&self, body: &[u8], source: &str) -> Outcome {
        #[derive(Deserialize)]
        struct Start<'a> {
            code: &'a str,
        }
        let start: Start = from_page(body)?;
        let is_valid = self
            .store
            .lock()
            .is_passkey_code(start.code, &self.key, SystemTime::now())?;
        if !is_valid {
            return Err(Refused::Wrong(problem(StatusCode::FORBIDDEN, WRONG_CODE)));
        }
        let challenge = self.challenge(source)?;
        let party = &self.party.id;
        Ok(json(
            StatusCode::OK,
            &json!({ "challenge": challenge, "party": party }),
        ))
    }

    fn add_passkey(&self, body: &[u8], source: &str) -> Outcome {
        #[derive(Deserialize)]
        struct Finish<'a> {
            code: &'a str,
            #[serde(borrow)]
            passkey: Shown<'a>,
        }
        let finish: Finish = from_page(body)?;
        let not_added = || Refused::Wrong(problem(StatusCode::FORBIDDEN, NOT_ADDED));
        let answer = self
            .party
            .read(&finish.passkey, Ceremony::Add)
            .ok_or_else(not_added)?;
        let key = answer.new_key.ok_or_else(not_added)?;
        let challenge = lock(&self.challenges).take(&answer.challenge, Instant::now());
        challenge.ok_or_else(not_added)?;
        let (now, count) = (SystemTime::now(), answer.sign_count);
        let added = self
            .store
            .lock()
            .add_passkey(finish.code, &answer.id, &key, count, &self.key, now)?;
        let id = added.ok_or_else(|| Refused::Wrong(problem(StatusCode::FORBIDDEN, WRONG_CODE)))?;
        log::info!("passkey {id} was added");
        self.log("passkey.add", None, &format!("ok, passkey {id}"), source);
        Ok(json(StatusCode::OK, &json!({ "passkey": id })))
    }

    fn log(&self, action: &str, grant: Option<u64>, outcome: &str, source: &str) {
        self.log_action(&ClientAction {
            at: SystemTime::now(),
            action: action.to_owned(),
            account: None,
            mailbox: None,
            grant,
            outcome: outcome.to_owned(),
            source: source.to_owned(),
            count: 1,
        });
    }

    fn log_action(&self, action: &ClientAction) {
        if let Err(error) = self.store.lock().log_client_action(action) {
            log::error!("{} is not in the client log: {error}", action.action);
        }
    }
}

fn sent(kind: &'static str, text: impl Into<Bytes>) -> Answer {
    let mut answer = Answer::new(Full::new(text.into()).boxed());
    answer
        .headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static(kind));
    answer
}

fn json(status: StatusCode, value: &Value) -> Answer {
    let mut answer = sent(JSON, value.to_string());
    *answer.status_mut() = status;
    answer
}

/// What a page shows its reader.
fn problem(status: StatusCode, why: &(impl Display + ?Sized)) -> Answer {
    json(status, &json!({ "problem": why.to_string() }))
}

fn oauth_error(error: &str, why: &impl Display) -> Answer {
    let said = json!({ "error": error, "error_description": why.to_string() });
    json(StatusCode::BAD_REQUEST, &said)
}

fn invalid_grant() -> Refused {
    Refused::Wrong(oauth_error(
        "invalid_grant",
        &"It is wrong, used, expired or another client's.",
    ))
}

fn from_page<'a, T: Deserialize<'a>>(body: &'a [u8]) -> Result<T, Refused> {
    let not_read = |_| {
        Refused::Stranger(problem(
            StatusCode::BAD_REQUEST,
            "The page sent something unreadable.",
        ))
    };
    serde_json::from_slice(body).map_err(not_read)
}

/// The whole of `body`, which is short and comes soon, as no credential was seen yet (REQ-10 and REQ-11).
async fn read(headers: &HeaderMap, body: Incoming) -> Result<Bytes, Answer> {
    let too_large = || says(StatusCode::PAYLOAD_TOO_LARGE, "This takes at most 16 KiB.");
    let announced = only(headers, CONTENT_LENGTH).and_then(|length| length.parse::<usize>().ok());
    if announced.is_some_and(|length| length > BODY_MAX) {
        return Err(too_large());
    }
    match timeout(BODY_TIME, Limited::new(body, BODY_MAX).collect()).await {
        Ok(Ok(body)) => Ok(body.to_bytes()),
        Ok(Err(error)) if error.is::<http_body_util::LengthLimitError>() => Err(too_large()),
        Ok(Err(_)) => Err(says(StatusCode::BAD_REQUEST, "The request was cut short.")),
        Err(_) => Err(says(
            StatusCode::REQUEST_TIMEOUT,
            "The request took too long to arrive.",
        )),
    }
}
