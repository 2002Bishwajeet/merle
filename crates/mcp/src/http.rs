//! MCP over Streamable HTTP, for agents on the server's own machine and, behind a gateway, for those elsewhere
//! (docs/SECURITY-SERVER.md). rmcp speaks the protocol; what it leaves open is here: who may connect, how many, how
//! much they may send and for how long.

use std::collections::{HashMap, VecDeque};
use std::convert::Infallible;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::num::NonZeroU16;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll};
use std::time::{Duration, SystemTime};

use engine::Connect;
use http_body_util::combinators::BoxBody;
use http_body_util::{BodyExt, Full};
use hyper::body::{Body, Bytes, Frame, Incoming, SizeHint};
use hyper::header::{
    AUTHORIZATION, CACHE_CONTROL, CONTENT_LENGTH, HOST, HeaderMap, HeaderName, HeaderValue, ORIGIN,
    RETRY_AFTER, WWW_AUTHENTICATE,
};
use hyper::http::uri::Authority;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::{TokioIo, TokioTimer};
use mail_store::{AgentGrant, ClientAction, PublicEndpoint, Store, TokenKey};
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use serde::Deserialize;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore};
use tokio::task::JoinSet;
use tokio::time::{MissedTickBehavior, interval, sleep, timeout};

use crate::server::CameFrom;
use crate::shared::Shared;
use crate::{MAX_MESSAGE, MailServer, scope};

mod authorization;
mod client;
mod documents;
#[cfg(feature = "fuzzing")]
mod fuzzing;
mod limits;
mod passkey;
mod sessions;

use authorization::Authorization;
pub use documents::Documents;
#[cfg(feature = "fuzzing")]
pub use fuzzing::authorize_any;
use sessions::{CALLER, Caller, Sessions};

const PATH: &str = "/mcp";
/// What a gateway adds to a request it passes on, besides anything that starts with [`FORWARDED_PREFIXES`].
const FORWARDED: [&str; 3] = ["forwarded", "x-real-ip", "via"];
const FORWARDED_PREFIXES: [&str; 2] = ["x-forwarded-", "tailscale-"];
const FORWARDED_FOR: HeaderName = HeaderName::from_static("x-forwarded-for");

const HEADERS_MAX: usize = 64 << 10;
const BODY_TIME: Duration = Duration::from_secs(60);
/// A body longer than this needs one of the server's places for large ones.
const LARGE_BODY: usize = 1 << 20;
/// How long, and how much, an answered client may still send, so that it gets to read the answer.
const LINGER_TIME: Duration = Duration::from_secs(2);
const LINGER_MAX: u64 = 1 << 20;

const KNOWN_MAX: usize = 64;
const STRANGERS_MAX: usize = 32;
const STRANGERS_PER_SOURCE: usize = 4;
/// How long a connection that lost its place still has to show a token: agents on one machine share one
/// address, and may open more than its places at once.
const GRACE: Duration = Duration::from_millis(100);
/// The most connections in their [`GRACE`]. One more closes the oldest of them at once.
const LEAVING_MAX: usize = 128;
/// The most connections with a task of their own: those of the limits above, and some that are closing.
const TASKS_MAX: usize = KNOWN_MAX + STRANGERS_MAX + LEAVING_MAX + 32;
/// How long to wait after a connection could not be taken.
const ACCEPT_AGAIN: Duration = Duration::from_millis(100);

/// How often open streams and sessions are checked for a grant that was revoked.
const LOOK_FOR_REVOKED: Duration = Duration::from_secs(1);
const MINUTE: Duration = Duration::from_secs(60);
/// The most sources whose refused requests get a log line of their own in a minute.
const SOURCES_LOGGED: usize = 20;

type Answer = Response<BoxBody<Bytes, Infallible>>;

/// What the endpoint waits for, which tests shorten.
#[derive(Clone, Copy)]
pub struct Times {
    /// How long a session may be idle.
    pub session_idle: Duration,
    /// How long a client has to send its headers.
    pub headers: Duration,
    /// How often an open event stream gets a comment line.
    pub stream_comment: Duration,
}

impl Default for Times {
    fn default() -> Times {
        Times {
            session_idle: Duration::from_secs(5 * 60),
            headers: Duration::from_secs(10),
            stream_comment: Duration::from_secs(30),
        }
    }
}

/// The local endpoint, `http://127.0.0.1:<port>/mcp`, for whoever has a local token; or the public one,
/// `https://<name>/mcp` through a gateway, for whoever got a token from its own authorization server.
pub struct HttpEndpoint<C: Connect> {
    listener: TcpListener,
    door: Arc<Door<C>>,
}

impl<C: Connect> HttpEndpoint<C> {
    /// Listens on `port` of the loopback address. No other address can be given (NET-1).
    pub async fn bind(server: MailServer<C>, key: TokenKey, port: NonZeroU16) -> std::io::Result<Self> {
        Self::listen(server, key, None, port.get(), Times::default()).await
    }

    /// Listens for the gateway that `endpoint` names, on the loopback address too.
    pub async fn bind_public(
        server: MailServer<C>,
        key: TokenKey,
        endpoint: &PublicEndpoint,
        documents: Documents,
    ) -> std::io::Result<Self> {
        let port = endpoint.port.get();
        Self::listen(server, key, Some((endpoint, documents)), port, Times::default()).await
    }

    /// Listens on a free port.
    #[cfg(feature = "testing")]
    pub async fn on_a_free_port(server: MailServer<C>, key: TokenKey, times: Times) -> std::io::Result<Self> {
        Self::listen(server, key, None, 0, times).await
    }

    /// The public endpoint on a free port, whatever port `endpoint` names.
    #[cfg(feature = "testing")]
    pub async fn public_on_a_free_port(
        server: MailServer<C>,
        key: TokenKey,
        endpoint: &PublicEndpoint,
        documents: Documents,
    ) -> std::io::Result<Self> {
        Self::listen(server, key, Some((endpoint, documents)), 0, Times::default()).await
    }

    async fn listen(
        server: MailServer<C>,
        key: TokenKey,
        public: Option<(&PublicEndpoint, Documents)>,
        port: u16,
        times: Times,
    ) -> std::io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await?;
        let server = server.for_grants();
        let sessions = Arc::new(Sessions::new(times.session_idle));
        let large_bodies = server.large_requests();
        let config = StreamableHttpServerConfig::default()
            .enforce_origin_validation()
            .with_sse_keep_alive(Some(times.stream_comment))
            .with_max_request_body_bytes(MAX_MESSAGE);
        let config = match public {
            Some((endpoint, _)) => config.with_allowed_hosts([endpoint.host.clone()]),
            None => config,
        };
        let key = Arc::new(key);
        let public = public.map(|(endpoint, documents)| {
            Authorization::new(server.shared(), Arc::clone(&key), endpoint, documents)
        });
        let door = Door {
            port: listener.local_addr()?.port(),
            headers_time: times.headers,
            store: server.shared(),
            key,
            mcp: StreamableHttpService::new(move || Ok(server.clone()), Arc::clone(&sessions), config),
            sessions,
            places: Mutex::default(),
            large_bodies,
            refused: Mutex::default(),
            public,
            nameless_gateway: AtomicBool::new(false),
        };
        Ok(Self {
            listener,
            door: Arc::new(door),
        })
    }

    pub fn address(&self) -> std::io::Result<SocketAddr> {
        self.listener.local_addr()
    }

    /// Answers agents until `stop`.
    pub async fn serve(self, stop: impl Future<Output = ()>) {
        let mut connections = JoinSet::new();
        let [mut second, mut minute] = [LOOK_FOR_REVOKED, MINUTE].map(|every| {
            let mut ticks = interval(every);
            ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
            ticks
        });
        tokio::pin!(stop);
        loop {
            tokio::select! {
                () = &mut stop => break,
                // Those past the limits were told to close, so this waits only for their tasks to run.
                accepted = self.listener.accept(), if connections.len() < TASKS_MAX => match accepted {
                    Ok((stream, peer)) => {
                        let peer = peer.ip();
                        let place = self.door.places().enter(self.door.known_source(peer));
                        connections.spawn(Arc::clone(&self.door).connection(stream, place, peer));
                    }
                    Err(error) => {
                        log::warn!("the agents' endpoint can't take a connection: {error}");
                        sleep(ACCEPT_AGAIN).await;
                    }
                },
                Some(_) = connections.join_next() => {}
                _ = second.tick(), if self.door.is_busy() => self.door.close_revoked().await,
                _ = minute.tick(), if self.door.remembers_strangers() => self.door.forget_strangers(),
            }
        }
        connections.shutdown().await;
        self.door.log_refused();
    }
}

/// Where a request came from, as failures are counted by it: an IPv4 address or an IPv6 /64.
fn source(address: IpAddr) -> String {
    match address.to_canonical() {
        IpAddr::V4(address) => address.to_string(),
        IpAddr::V6(address) => {
            let [a, b, c, d, ..] = address.segments();
            format!("{a:x}:{b:x}:{c:x}:{d:x}::/64")
        }
    }
}

struct Door<C: Connect> {
    port: u16,
    headers_time: Duration,
    store: Shared,
    key: Arc<TokenKey>,
    /// Set for the public endpoint, which agents reach through a gateway.
    public: Option<Authorization>,
    /// Whether the log says already that the gateway doesn't say who sends its requests.
    nameless_gateway: AtomicBool,
    mcp: StreamableHttpService<MailServer<C>, Sessions>,
    sessions: Arc<Sessions>,
    places: Mutex<Places>,
    large_bodies: Arc<Semaphore>,
    refused: Mutex<Refused>,
}

/// The requests refused since they were last logged, by source.
#[derive(Default)]
struct Refused {
    sources: HashMap<String, u64>,
    others: u64,
}

impl<C: Connect> Door<C> {
    fn places(&self) -> MutexGuard<'_, Places> {
        self.places.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn refused(&self) -> MutexGuard<'_, Refused> {
        self.refused.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn is_busy(&self) -> bool {
        self.places().open() > 0 || self.sessions.count() > 0
    }

    fn remembers_strangers(&self) -> bool {
        !self.refused().sources.is_empty() || self.public.as_ref().is_some_and(Authorization::remembers)
    }

    fn forget_strangers(&self) {
        self.log_refused();
        if let Some(public) = &self.public {
            public.forget_old();
        }
    }

    /// The source of a connection from `peer`, unless that is the gateway, which says it with each request.
    fn known_source(&self, peer: IpAddr) -> Option<String> {
        let is_gateway = self.public.as_ref().is_some_and(|public| public.gateway == peer);
        (!is_gateway).then(|| source(peer))
    }

    /// Who sent a request that `peer` hands over: the last address its gateway names, which is the only one the
    /// gateway saw itself (NET-5).
    fn sent_by(&self, headers: &HeaderMap, peer: IpAddr) -> Result<String, Answer> {
        if let Some(source) = self.known_source(peer) {
            return Ok(source);
        }
        let hops = headers.get_all(FORWARDED_FOR).iter().next_back();
        let last = hops.and_then(|hops| hops.to_str().ok()?.rsplit(',').next()?.trim().parse().ok());
        last.map(source).ok_or_else(|| {
            if !self.nameless_gateway.swap(true, Ordering::Relaxed) {
                log::error!("the gateway sends requests without X-Forwarded-For, which are refused");
            }
            says(StatusCode::BAD_REQUEST, "The gateway doesn't say who sent this.")
        })
    }

    async fn connection(self: Arc<Self>, stream: TcpStream, place: Connection, peer: IpAddr) {
        let _place = Place {
            door: &self,
            id: place.id,
        };
        let service = service_fn(|request| {
            let (door, place) = (Arc::clone(&self), place.clone());
            async move { Ok::<_, Infallible>(door.answer(request, place, peer).await) }
        });
        let connection = http1::Builder::new()
            .timer(TokioTimer::new())
            .header_read_timeout(self.headers_time)
            .max_buf_size(HEADERS_MAX)
            .keep_alive(false)
            .serve_connection(TokioIo::new(stream), service)
            .without_shutdown();
        let answered = async {
            if let Ok(parts) = connection.await {
                linger(parts.io.into_inner()).await;
            }
        };
        tokio::pin!(answered);
        loop {
            tokio::select! {
                biased;
                () = &mut answered => break,
                () = place.close.notified() => {}
            }
            if self.places().is_leaving(place.id) {
                tokio::select! {
                    biased;
                    () = &mut answered => break,
                    () = place.close.notified() => {}
                    () = sleep(GRACE) => {}
                }
            }
            if !self.places().knows(place.id) {
                break;
            }
        }
    }

    async fn answer(&self, request: Request<Incoming>, connection: Connection, peer: IpAddr) -> Answer {
        let mut answer = match self.sent_by(request.headers(), peer) {
            Ok(source) => {
                let answered = self.answer_to(request, connection, &source).await;
                answered.unwrap_or_else(|refusal| {
                    self.note_refused(&source);
                    refusal
                })
            }
            Err(refusal) => refusal,
        };
        let headers = answer.headers_mut();
        headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
        headers.insert(
            HeaderName::from_static("x-content-type-options"),
            HeaderValue::from_static("nosniff"),
        );
        answer
    }

    fn note_refused(&self, source: &str) {
        let mut refused = self.refused();
        if refused.sources.len() >= SOURCES_LOGGED && !refused.sources.contains_key(source) {
            refused.others += 1;
        } else {
            *refused.sources.entry(source.to_owned()).or_default() += 1;
        }
    }

    /// The answer to a request of `source`, or as an error the one to a request that is refused before anything
    /// of its body is used, for want of a credential.
    async fn answer_to(
        &self,
        request: Request<Incoming>,
        connection: Connection,
        source: &str,
    ) -> Result<Answer, Answer> {
        self.check_address(&request)?;
        match &self.public {
            Some(public) if request.uri().path() != PATH => {
                self.places().name(connection.id, source);
                let admit = || {
                    self.places().admit(connection, None);
                };
                public.answer(request, source, admit).await
            }
            _ => {
                let grant = self.grant(request.headers(), source).inspect_err(|_| {
                    self.places().name(connection.id, source);
                })?;
                match self.admit(connection, grant) {
                    Ok(grant) => Ok(self.pass_on(request, grant, source).await),
                    Err(refusal) => Ok(refusal),
                }
            }
        }
    }

    fn admit(&self, connection: Connection, grant: AgentGrant) -> Result<AgentGrant, Answer> {
        if !self.places().admit(connection, Some(grant.id)) {
            return Err(busy("Too many connections."));
        }
        let now = SystemTime::now();
        let used_lately = |used: SystemTime| now.duration_since(used).is_ok_and(|since| since < MINUTE);
        if !grant.last_used_at.is_some_and(used_lately) {
            self.store.lock().grant_used(grant.id, now).map_err(failed)?;
        }
        Ok(grant)
    }

    /// Whether `request` is short enough and for this endpoint, by the way it is meant to come.
    fn check_address(&self, request: &Request<Incoming>) -> Result<(), Answer> {
        let headers = request.headers();
        // hyper's own limit is on its buffer, which it may fill further.
        let fields = headers
            .iter()
            .map(|(name, value)| name.as_str().len() + value.len());
        if fields.sum::<usize>() > HEADERS_MAX {
            return Err(says(
                StatusCode::REQUEST_HEADER_FIELDS_TOO_LARGE,
                "The headers have at most 64 KiB.",
            ));
        }
        let is_forwarded = headers.keys().any(|name| {
            FORWARDED.contains(&name.as_str())
                || FORWARDED_PREFIXES
                    .iter()
                    .any(|prefix| name.as_str().starts_with(prefix))
        });
        if self.public.is_none() && is_forwarded {
            return Err(says(
                StatusCode::FORBIDDEN,
                "This endpoint is for this machine only: no gateway may forward to it.",
            ));
        }
        let named = request.uri().authority().map(Authority::as_str);
        if !only(headers, HOST).is_some_and(|host| self.is_ours(host))
            || named.is_some_and(|name| !self.is_ours(name))
        {
            return Err(says(
                StatusCode::MISDIRECTED_REQUEST,
                "This is not the host it asks for.",
            ));
        }
        Ok(())
    }

    /// The grant of whoever sent `headers`.
    fn grant(&self, headers: &HeaderMap, source: &str) -> Result<AgentGrant, Answer> {
        if headers.contains_key(ORIGIN) {
            return Err(says(StatusCode::FORBIDDEN, "No web page may use this endpoint."));
        }
        if !headers.contains_key(AUTHORIZATION) {
            return Err(self.unauthorized(None));
        }
        let token = only(headers, AUTHORIZATION)
            .and_then(|value| value.split_once(' '))
            .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
            .map(|(_, token)| token);
        let mut store = self.store.lock();
        let grant = token.map(|token| match &self.public {
            None => store.grant_of(token, &self.key),
            Some(public) => store.remote_grant_of(token, &public.resource, &self.key, SystemTime::now()),
        });
        if let Some(grant) = grant.transpose().map_err(failed)?.flatten() {
            return Ok(grant);
        }
        Err(count_failure(&mut store, source).unwrap_or_else(|| self.unauthorized(Some("invalid_token"))))
    }

    fn unauthorized(&self, error: Option<&str>) -> Answer {
        let answer = says(StatusCode::UNAUTHORIZED, "A valid token is needed.");
        self.challenged(answer, error, None)
    }

    /// `answer` with what a client needs to do better: why its token is refused, and where it gets one.
    fn challenged(&self, mut answer: Answer, error: Option<&str>, scope: Option<&str>) -> Answer {
        let mut said = "Bearer realm=\"merle\"".to_owned();
        for (name, value) in [("error", error), ("scope", scope)] {
            if let Some(value) = value {
                said += &format!(", {name}=\"{value}\"");
            }
        }
        if let Some(public) = &self.public {
            said += &format!(", {}", public.metadata_pointer());
        }
        let said = HeaderValue::try_from(said).ok();
        answer
            .headers_mut()
            .extend(said.map(|said| (WWW_AUTHENTICATE, said)));
        answer
    }

    /// Whether `host` is a name of this endpoint. Any other means a web page's own name was pointed at this
    /// machine (DNS rebinding).
    fn is_ours(&self, host: &str) -> bool {
        if let Some(public) = &self.public {
            return host.eq_ignore_ascii_case(&public.host);
        }
        let name = match host.rsplit_once(':') {
            Some((name, port)) if port.parse() == Ok(self.port) => name,
            None if self.port == 80 => host,
            _ => return false,
        };
        name == "127.0.0.1" || name.eq_ignore_ascii_case("localhost")
    }

    async fn pass_on(&self, request: Request<Incoming>, grant: AgentGrant, source: &str) -> Answer {
        if request.uri().path() != PATH {
            return says(StatusCode::NOT_FOUND, "MCP is at /mcp.");
        }
        let (mut parts, body) = request.into_parts();
        let (body, permit) = match timeout(BODY_TIME, self.read(&parts.headers, body)).await {
            Ok(Ok(read)) => read,
            Ok(Err(refusal)) => return refusal,
            Err(_) => {
                return says(
                    StatusCode::REQUEST_TIMEOUT,
                    "The request took too long to arrive.",
                );
            }
        };
        parts.headers.remove(AUTHORIZATION);
        let missing = self.public.as_ref().and_then(|_| missing_scope(&body, &grant));
        let caller = Caller::new(grant.id);
        parts.extensions.insert(Arc::new(grant));
        parts.extensions.insert(CameFrom(source.to_owned()));
        let request = Request::from_parts(parts, Full::new(body));
        let (answer, no_session_left) = CALLER
            .scope(caller, async {
                let answer = self.mcp.handle(request).await;
                (answer, CALLER.with(Caller::found_no_session_left))
            })
            .await;
        if no_session_left {
            return busy("Too many sessions.");
        }
        if let Some(scopes) = missing
            && answer.status() == StatusCode::OK
        {
            // The call was refused and logged by the time its answer is whole.
            let Ok(refusal) = answer.into_body().collect().await;
            let mut answer = Response::new(BoxBody::new(Full::from(refusal.to_bytes())));
            *answer.status_mut() = StatusCode::FORBIDDEN;
            return self.challenged(answer, Some("insufficient_scope"), Some(&scopes));
        }
        answer.map(|body| {
            BoxBody::new(Holding {
                body,
                _large_body: permit,
            })
        })
    }

    /// The whole of `body`, and its place among the large ones.
    async fn read(
        &self,
        headers: &HeaderMap,
        mut body: Incoming,
    ) -> Result<(Bytes, Option<OwnedSemaphorePermit>), Answer> {
        let too_large = || says(StatusCode::PAYLOAD_TOO_LARGE, "A request has at most 32 MiB.");
        let announced = headers
            .get(CONTENT_LENGTH)
            .and_then(|length| length.to_str().ok()?.parse::<usize>().ok());
        if announced.is_some_and(|length| length > MAX_MESSAGE) {
            return Err(too_large());
        }
        let (mut read, mut permit) = (Vec::new(), None);
        while let Some(frame) = body.frame().await {
            let frame = frame.map_err(|_| says(StatusCode::BAD_REQUEST, "The request was cut short."))?;
            let Ok(data) = frame.into_data() else { continue };
            if read.len() + data.len() > MAX_MESSAGE {
                return Err(too_large());
            }
            if permit.is_none() && read.len() + data.len() > LARGE_BODY {
                let place = Arc::clone(&self.large_bodies).acquire_owned().await;
                permit = Some(place.map_err(|_| busy("The endpoint is stopping."))?);
            }
            read.extend_from_slice(&data);
        }
        Ok((read.into(), permit))
    }

    /// Ends the streams and sessions of every grant that was revoked (REQ-16).
    async fn close_revoked(&self) {
        let live: Vec<u64> = match self.store.lock().grants(SystemTime::now()) {
            Ok(grants) => grants.into_iter().map(|grant| grant.id).collect(),
            Err(error) => {
                log::error!("the agents' connections are closed, as their tokens can't be checked: {error}");
                Vec::new()
            }
        };
        self.places().keep(&live);
        self.sessions.keep(&live).await;
    }

    fn log_refused(&self) {
        let refused = std::mem::take(&mut *self.refused());
        let others = (refused.others > 0).then(|| ("others".to_owned(), refused.others));
        let mut store = self.store.lock();
        for (source, count) in refused.sources.into_iter().chain(others) {
            let logged = store.log_client_action(&ClientAction {
                at: SystemTime::now(),
                action: "mcp.request".into(),
                account: None,
                mailbox: None,
                grant: None,
                outcome: "refused".into(),
                source,
                count,
            });
            if let Err(error) = logged {
                log::error!("refused requests to the agents' endpoint were not logged: {error}");
            }
        }
    }
}

/// The scopes a call in `body` needs, with those `grant` has, if it lacks one that agents can be given (AUTH-4).
fn missing_scope(body: &[u8], grant: &AgentGrant) -> Option<String> {
    #[derive(Deserialize)]
    struct Message {
        method: String,
        params: Option<Params>,
    }
    #[derive(Deserialize)]
    struct Params {
        name: Option<String>,
    }
    let message: Message = serde_json::from_slice(body).ok()?;
    let tool = message.params.filter(|_| message.method == "tools/call")?.name?;
    let needed = scope::scope_of(&tool).filter(|_| !scope::opens(grant, &tool))?;
    Some(format!("{} {needed}", grant.scopes.join(" ")))
}

/// Counts a wrong token, code or passkey of `source`, and answers it once there were too many (REQ-5).
fn count_failure(store: &mut Store, source: &str) -> Option<Answer> {
    let refused = match store.count_failed_auth(source, SystemTime::now()) {
        Ok(refused) => refused?,
        Err(error) => return Some(failed(error)),
    };
    if refused.locked_now {
        log::warn!("too many wrong tokens at the agents' endpoint: their source is locked out for an hour");
    }
    Some(too_many(refused.retry_after))
}

fn too_many(wait: Duration) -> Answer {
    let mut answer = says(
        StatusCode::TOO_MANY_REQUESTS,
        "Too many requests from this address.",
    );
    let seconds = wait.as_secs().max(1);
    answer.headers_mut().insert(RETRY_AFTER, seconds.into());
    answer
}

/// The only value of header `name`, so that no two readers can pick a different one.
fn only(headers: &HeaderMap, name: HeaderName) -> Option<&str> {
    let mut values = headers.get_all(name).iter();
    let value = values.next()?.to_str().ok()?;
    values.next().is_none().then_some(value)
}

fn says(status: StatusCode, text: &'static str) -> Answer {
    let mut answer = Response::new(BoxBody::new(Full::from(text)));
    *answer.status_mut() = status;
    answer
}

fn busy(why: &'static str) -> Answer {
    let mut answer = says(StatusCode::SERVICE_UNAVAILABLE, why);
    answer
        .headers_mut()
        .insert(RETRY_AFTER, HeaderValue::from_static("5"));
    answer
}

#[allow(clippy::needless_pass_by_value)] // guard: used as a `map_err` callback, which hands the error over
fn failed(error: mail_store::Error) -> Answer {
    log::error!("the agents' endpoint can't check a token: {error}");
    says(StatusCode::INTERNAL_SERVER_ERROR, "The token can't be checked.")
}

/// Closes a connection whose client may still be sending. Closed at once, it would lose the answer.
async fn linger(mut stream: TcpStream) {
    if stream.shutdown().await.is_ok() {
        let mut rest = stream.take(LINGER_MAX);
        timeout(LINGER_TIME, tokio::io::copy(&mut rest, &mut tokio::io::sink()))
            .await
            .ok();
    }
}

/// An answer that holds its request's place among the large ones until it is sent.
struct Holding {
    body: BoxBody<Bytes, Infallible>,
    _large_body: Option<OwnedSemaphorePermit>,
}

impl Body for Holding {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        Pin::new(&mut self.body).poll_frame(context)
    }

    fn is_end_stream(&self) -> bool {
        self.body.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.body.size_hint()
    }
}

#[derive(Clone)]
struct Connection {
    id: u64,
    /// Told when it lost its place, and again when it has to go at once.
    close: Arc<Notify>,
}

/// The open connections (REQ-11).
#[derive(Default)]
struct Places {
    last: u64,
    /// Those that showed no credential, or not yet, oldest first.
    strangers: VecDeque<Stranger>,
    /// Those that lost their place and may still show a token, oldest first.
    leaving: VecDeque<Connection>,
    known: Vec<Known>,
}

struct Stranger {
    connection: Connection,
    /// `None` until the gateway says it, with the headers of the request.
    source: Option<String>,
}

struct Known {
    connection: Connection,
    /// `None` for the owner, who signs in.
    grant: Option<u64>,
}

impl Places {
    fn open(&self) -> usize {
        self.strangers.len() + self.known.len()
    }

    /// The oldest stranger of `source`, if it has as many as it may.
    fn oldest_of(&self, source: &str) -> Option<usize> {
        let of_source = |stranger: &Stranger| stranger.source.as_deref() == Some(source);
        let is_full = self.strangers.iter().filter(|s| of_source(s)).count() >= STRANGERS_PER_SOURCE;
        self.strangers.iter().position(of_source).filter(|_| is_full)
    }

    /// Has the stranger at `index` leave.
    fn close(&mut self, index: usize) {
        if let Some(stranger) = self.strangers.remove(index) {
            stranger.connection.close.notify_one();
            self.leaving.push_back(stranger.connection);
        }
        if self.leaving.len() > LEAVING_MAX
            && let Some(oldest) = self.leaving.pop_front()
        {
            oldest.close.notify_one();
        }
    }

    /// Takes in a connection, of `source` if that is known, in place of the one that is in its way.
    fn enter(&mut self, source: Option<String>) -> Connection {
        let is_full = self.strangers.len() >= STRANGERS_MAX;
        let in_the_way = source.as_deref().and_then(|source| self.oldest_of(source));
        if let Some(index) = in_the_way.or(is_full.then_some(0)) {
            self.close(index);
        }
        self.last += 1;
        let connection = Connection {
            id: self.last,
            close: Arc::default(),
        };
        self.strangers.push_back(Stranger {
            connection: connection.clone(),
            source,
        });
        connection
    }

    /// Says that connection `id`, whose source was not known, is of `source`.
    fn name(&mut self, id: u64, source: &str) {
        let is_nameless = |stranger: &Stranger| stranger.connection.id == id && stranger.source.is_none();
        if !self.strangers.iter().any(is_nameless) {
            return;
        }
        if let Some(index) = self.oldest_of(source) {
            self.close(index);
        }
        if let Some(stranger) = self.strangers.iter_mut().find(|stranger| is_nameless(stranger)) {
            stranger.source = Some(source.to_owned());
        }
    }

    /// Moves `connection` to those with a credential, if there is a place: a token of `grant`, or the owner's
    /// passkey, for which there always is one.
    fn admit(&mut self, connection: Connection, grant: Option<u64>) -> bool {
        self.leave(connection.id);
        let is_room = grant.is_none() || self.known.len() < KNOWN_MAX;
        if is_room {
            self.known.push(Known { connection, grant });
        }
        is_room
    }

    fn knows(&self, id: u64) -> bool {
        self.known.iter().any(|known| known.connection.id == id)
    }

    fn is_leaving(&self, id: u64) -> bool {
        self.leaving.iter().any(|connection| connection.id == id)
    }

    fn leave(&mut self, id: u64) {
        self.leaving.retain(|connection| connection.id != id);
        self.strangers.retain(|stranger| stranger.connection.id != id);
        self.known.retain(|known| known.connection.id != id);
    }

    /// Closes the connections of every grant that is not in `live`.
    fn keep(&mut self, live: &[u64]) {
        let is_revoked = |known: &mut Known| known.grant.is_some_and(|grant| !live.contains(&grant));
        for revoked in self.known.extract_if(.., is_revoked) {
            revoked.connection.close.notify_one();
        }
    }
}

/// A connection's place, given back when it ends, however it does.
struct Place<'a, C: Connect> {
    door: &'a Door<C>,
    id: u64,
}

impl<C: Connect> Drop for Place<'_, C> {
    fn drop(&mut self) {
        self.door.places().leave(self.id);
    }
}

#[cfg(test)]
mod tests {
    use futures_util::FutureExt as _;

    use super::*;

    #[test]
    fn a_source_is_an_ipv4_address_or_an_ipv6_network() {
        let of = |address: &str| source(address.parse().unwrap());
        assert_eq!(of("192.0.2.7"), "192.0.2.7");
        assert_eq!(of("::ffff:192.0.2.7"), "192.0.2.7");
        assert_eq!(of("2001:db8:1:2:3:4:5:6"), of("2001:db8:1:2::1"));
        assert_ne!(of("2001:db8:1:2::1"), of("2001:db8:1:3::1"));
    }

    #[test]
    fn a_new_connection_closes_the_oldest_without_a_token_and_never_one_with_it() {
        let mut places = Places::default();
        let is_closed = |connection: &Connection| connection.close.notified().now_or_never().is_some();
        let known = places.enter(Some("a".into()));
        assert!(places.admit(known.clone(), Some(1)));
        let of_a: Vec<_> = (0..4).map(|_| places.enter(Some("a".into()))).collect();
        assert!(!of_a.iter().any(is_closed));
        places.enter(Some("a".into()));
        assert_eq!(
            of_a.iter().map(is_closed).collect::<Vec<_>>(),
            [true, false, false, false]
        );

        let others: Vec<_> = (0..28).map(|n| places.enter(Some(n.to_string()))).collect();
        assert_eq!(places.strangers.len(), STRANGERS_MAX);
        assert!(!is_closed(&of_a[1]) && !others.iter().any(is_closed));
        places.enter(Some("new".into()));
        assert_eq!(places.strangers.len(), STRANGERS_MAX);
        assert!(is_closed(&of_a[1]) && !is_closed(&known));
        assert!(places.is_leaving(of_a[1].id) && !places.knows(of_a[1].id));
        assert!(
            places.admit(of_a[1].clone(), Some(1)),
            "its token was waiting to be read"
        );
        assert!(!places.is_leaving(of_a[1].id));
    }

    #[test]
    fn a_flood_of_connections_leaves_a_bounded_number_open() {
        let mut places = Places::default();
        let first = places.enter(Some("a".into()));
        let fill = STRANGERS_PER_SOURCE + LEAVING_MAX;
        for _ in 1..fill {
            places.enter(Some("a".into()));
        }
        assert!(places.is_leaving(first.id));
        places.enter(Some("a".into()));
        assert!(!places.is_leaving(first.id));
        for _ in 0..1000 {
            places.enter(Some("a".into()));
        }
        assert_eq!(places.strangers.len() + places.leaving.len(), fill);
    }

    #[test]
    fn at_most_64_connections_have_a_token_and_a_revoked_one_loses_its_own() {
        let mut places = Places::default();
        let admitted = (0..70).filter(|n| {
            let connection = places.enter(Some("a".into()));
            places.admit(connection, Some(n % 2))
        });
        assert_eq!(admitted.count(), KNOWN_MAX);
        let owner = places.enter(Some("a".into()));
        assert!(places.admit(owner.clone(), None), "the owner still signs in");
        places.keep(&[1]);
        assert_eq!(places.known.len(), KNOWN_MAX / 2 + 1);
        assert!(places.knows(owner.id));
        places.leave(owner.id);
        let connection = places.enter(Some("a".into()));
        assert!(places.admit(connection.clone(), Some(1)));
        places.leave(connection.id);
        assert_eq!(places.known.len(), KNOWN_MAX / 2);
    }
}
