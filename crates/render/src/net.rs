use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Cursor;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use blitz_traits::net::{AbortSignal, Bytes, NetHandler, NetProvider, Request, Url};
use image::{ColorType, ImageDecoder as _, ImageReader};
use ureq::config::ConfigBuilder;
use ureq::typestate::AgentScope;

use crate::{Content, FailedRemote, Remote};

const MAX_RESOURCE_BYTES: u64 = 10 * 1024 * 1024;
/// Requests a page may make, repeats of a URL included, and distinct URLs a message may request
/// across all its renders. A stylesheet's `@import`s and fonts count too, so chains of them,
/// even of one cached stylesheet importing itself, can't grow the queue without bound. The
/// message's own images (`attachment:N`) aren't requests: they come from memory.
const MAX_REQUESTS: usize = 64;
/// Bytes a message may fetch across all its renders; they stay cached while it is shown.
const MAX_FETCHED_BYTES: u64 = 16 << 20;
/// The same two caps once the user asked to load all of a message.
const RAISED_REQUESTS: usize = 512;
const RAISED_FETCHED_BYTES: u64 = 64 << 20;
/// Bytes a page's remote images may take to decode, together, counted at their peak. A small
/// file can declare a huge image, and Blitz decodes whatever it is given.
const MAX_IMAGE_BYTES: u64 = 128 << 20;
const WORKERS: usize = 4;

/// Loads the message's own images, and remote content once the user has allowed it. The
/// sanitiser replaced every `cid:` URL with `attachment:N`, an index into `images`, and every
/// remote URL with `remote:N`, an index into `urls`; plain http(s) URLs come from remote
/// stylesheets. At most [`WORKERS`] fetches run at once. Once the render's signal is aborted the
/// ones still waiting are dropped, even when their handlers hold this provider as Blitz's
/// stylesheet handlers do.
pub(crate) struct RemoteNet {
    urls: Vec<String>,
    remote: Remote,
    fetcher: Arc<Fetcher>,
}

/// What a message fetched, kept for its later renders, and what it may still fetch.
pub(crate) struct Fetched {
    responses: Mutex<HashMap<String, Response>>,
    requested: Mutex<HashSet<String>>,
    max_requests: usize,
    bytes_left: AtomicU64,
    pub(crate) signal: Signal,
}

/// Wakes a render waiting on the network: a fetch finished, or the message was closed.
#[derive(Default)]
pub(crate) struct Signal {
    lock: Mutex<()>,
    changed: Condvar,
}

impl Signal {
    /// Call after changing what a waiter looks at. Taking the lock keeps the wake-up from
    /// falling between a waiter's look and its sleep.
    pub(crate) fn notify(&self) {
        drop(self.lock.lock().unwrap_or_else(PoisonError::into_inner));
        self.changed.notify_all();
    }

    /// Blocks until `done`, looked at again at each [`notify`](Self::notify), or for `timeout`.
    fn wait(&self, timeout: Duration, done: impl Fn() -> bool) {
        let guard = self.lock.lock().unwrap_or_else(PoisonError::into_inner);
        drop(self.changed.wait_timeout_while(guard, timeout, |()| !done()));
    }
}

type Response = Result<Bytes, Failure>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Failure {
    Unreachable,
    TimedOut,
    Refused,
    Unavailable,
    OverLimit,
    TooLarge,
}

impl Failure {
    /// Matches what [`FailedRemote::retryable`] counts.
    fn retryable(self) -> bool {
        matches!(self, Self::Unreachable | Self::TimedOut | Self::Unavailable)
    }

    fn message(self) -> String {
        match self {
            Self::Unreachable => "the image host could not be reached",
            Self::TimedOut => "the image host took too long",
            Self::Refused => "the image host refused the request",
            Self::Unavailable => "the image host could not answer the request",
            Self::OverLimit => "over the message's limits on remote content",
            Self::TooLarge => "too large to load",
        }
        .to_owned()
    }

    /// Why a fetch allowed to read `limit` bytes failed.
    fn from_fetch(error: &ureq::Error, limit: u64) -> Self {
        let cut_by_message_budget = limit < MAX_RESOURCE_BYTES;
        match error {
            ureq::Error::StatusCode(429 | 500..=599) => Self::Unavailable,
            ureq::Error::StatusCode(_) => Self::Refused,
            ureq::Error::Timeout(_) => Self::TimedOut,
            ureq::Error::BodyExceedsLimit(_) if cut_by_message_budget => Self::OverLimit,
            ureq::Error::BodyExceedsLimit(_) => Self::TooLarge,
            _ => Self::Unreachable,
        }
    }
}

struct Fetcher {
    agent: ureq::Agent,
    images: Vec<Option<Bytes>>,
    queue: Mutex<Queue>,
    aborted: AbortSignal,
    fetched: Arc<Fetched>,
    image_bytes_left: AtomicU64,
    /// Held while a handler parses what it fetched and while the document takes it in: both
    /// borrow the document's Stylo lock, an `AtomicRefCell` that panics on contention
    /// instead of waiting.
    styles: Mutex<()>,
}

#[derive(Default)]
struct Queue {
    waiting: VecDeque<Fetch>,
    workers: usize,
    running: usize,
    /// Fetches that handed their handler a resource or a failure.
    finished: usize,
    requests: usize,
    failed: FailedRemote,
}

struct Fetch {
    requested: String,
    url: String,
    handler: Box<dyn NetHandler>,
}

impl Default for Fetched {
    fn default() -> Self {
        Self::capped(MAX_REQUESTS, MAX_FETCHED_BYTES)
    }
}

impl Fetched {
    pub(crate) fn raised() -> Self {
        Self::capped(RAISED_REQUESTS, RAISED_FETCHED_BYTES)
    }

    fn capped(max_requests: usize, max_bytes: u64) -> Self {
        Self {
            responses: Mutex::default(),
            requested: Mutex::default(),
            max_requests,
            bytes_left: AtomicU64::new(max_bytes),
            signal: Signal::default(),
        }
    }

    /// What a retry starts from: everything fetched, and what was spent on it, less the
    /// failures that fetching again may mend.
    pub(crate) fn retrying(&self) -> Self {
        let mut responses = self.responses().clone();
        responses.retain(|_, response| !matches!(response, Err(failure) if failure.retryable()));
        let requested = self.requested.lock().unwrap_or_else(PoisonError::into_inner);
        Self {
            responses: Mutex::new(responses),
            requested: Mutex::new(requested.clone()),
            max_requests: self.max_requests,
            bytes_left: AtomicU64::new(self.bytes_left.load(Ordering::SeqCst)),
            signal: Signal::default(),
        }
    }

    /// What raising the caps starts from: a retry that may also fetch what was over the limit,
    /// with the raised caps less the bytes already spent.
    pub(crate) fn raising(&self) -> Self {
        let mut raising = self.retrying();
        let responses = raising
            .responses
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner);
        responses.retain(|_, response| !matches!(response, Err(Failure::OverLimit)));
        let spent: u64 = responses.values().flatten().map(|bytes| bytes.len() as u64).sum();
        raising.max_requests = RAISED_REQUESTS;
        raising.bytes_left = AtomicU64::new(RAISED_FETCHED_BYTES.saturating_sub(spent));
        raising
    }

    fn responses(&self) -> MutexGuard<'_, HashMap<String, Response>> {
        self.responses.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether `url` may be fetched: it was requested before, or the message may request
    /// another URL.
    fn take_request(&self, url: &str) -> bool {
        let mut requested = self.requested.lock().unwrap_or_else(PoisonError::into_inner);
        requested.contains(url) || (requested.len() < self.max_requests && requested.insert(url.to_owned()))
    }
}

impl FailedRemote {
    fn count(&mut self, failure: Failure) {
        match failure {
            Failure::Unreachable => self.unreachable += 1,
            Failure::TimedOut => self.timed_out += 1,
            Failure::Refused => self.refused += 1,
            Failure::Unavailable => self.unavailable += 1,
            Failure::OverLimit => self.over_limit += 1,
            Failure::TooLarge => self.too_large += 1,
        }
    }
}

/// An HTTP client that only reaches public addresses, and in tests this machine.
fn public_agent(config: ConfigBuilder<AgentScope>) -> ureq::Agent {
    engine::public::agent(config, cfg!(any(test, feature = "testing")))
}

/// Leaves a mailing list the RFC 8058 way: POSTs `List-Unsubscribe=One-Click` to `url`, on a
/// public address, with no cookies or credentials, and follows no redirect. Blocking.
pub fn unsubscribe_one_click(url: &str) -> Result<(), String> {
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(15)))
        .max_redirects(0);
    public_agent(config)
        .post(url)
        .send_form([("List-Unsubscribe", "One-Click")])
        .map(drop)
        .map_err(|error| match error {
            ureq::Error::StatusCode(status) => format!("the list's server answered {status}"),
            ureq::Error::HostNotFound => "the list's server could not be found".to_owned(),
            error => error.to_string(),
        })
}

impl Queue {
    /// Counts a failed fetch of `url` unless it is the message's own image: that isn't remote
    /// content, and allowing remote content won't load it.
    fn count(&mut self, url: &str, failure: Failure) {
        if !url.starts_with("attachment:") {
            self.failed.count(failure);
        }
    }
}

impl RemoteNet {
    pub(crate) fn new(content: &Content, fetched: Arc<Fetched>, aborted: AbortSignal) -> Self {
        let agent = public_agent(ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(8))));
        Self {
            urls: content.html.remote_resources.clone(),
            remote: content.remote,
            fetcher: Arc::new(Fetcher {
                agent,
                images: content.images.clone(),
                queue: Mutex::default(),
                aborted,
                fetched,
                image_bytes_left: AtomicU64::new(MAX_IMAGE_BYTES),
                styles: Mutex::default(),
            }),
        }
    }

    /// Keeps the fetch handlers out of the document's styles until dropped.
    pub(crate) fn styles(&self) -> MutexGuard<'_, ()> {
        self.fetcher.styles()
    }

    pub(crate) fn in_flight(&self) -> usize {
        let queue = self.fetcher.queue();
        queue.waiting.len() + queue.running
    }

    pub(crate) fn finished(&self) -> usize {
        self.fetcher.queue().finished
    }

    /// Blocks until a fetch has finished since [`finished`](Self::finished) gave `seen`, none
    /// is in flight, `closed` says the message was closed, or for `timeout`.
    pub(crate) fn wait(&self, seen: usize, timeout: Duration, closed: impl Fn() -> bool) {
        self.fetcher.fetched.signal.wait(timeout, || {
            closed() || self.finished() != seen || self.in_flight() == 0
        });
    }

    /// Fetches that failed, with the ones still unfinished counted as timed out.
    pub(crate) fn failed(&self) -> FailedRemote {
        let queue = self.fetcher.queue();
        FailedRemote {
            timed_out: queue.failed.timed_out + queue.waiting.len() + queue.running,
            ..queue.failed
        }
    }

    fn resolve(&self, url: &Url) -> Option<String> {
        match url.scheme() {
            "attachment" => {
                let index = url.path().parse::<usize>().ok()?;
                self.fetcher.images.get(index)?.as_ref()?;
                Some(url.to_string())
            }
            _ if self.remote == Remote::Blocked => None,
            "remote" => {
                let url = self.urls.get(url.path().parse::<usize>().ok()?)?;
                // A network-path reference takes the scheme of its base (RFC 3986 §4.2); a
                // message has no base, so it gets the secure one.
                Some(match url.strip_prefix("//") {
                    Some(rest) => format!("https://{rest}"),
                    None => url.clone(),
                })
            }
            "http" | "https" => Some(url.to_string()),
            _ => None,
        }
    }
}

impl Fetcher {
    fn queue(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn styles(&self) -> MutexGuard<'_, ()> {
        self.styles.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn fail(&self, fetch: Fetch, failure: Failure) {
        fetch.handler.error(fetch.requested, failure.message());
        let mut queue = self.queue();
        queue.count(&fetch.url, failure);
        self.finish(queue);
    }

    /// Ends a running fetch whose handler has run, and wakes the render.
    fn finish(&self, mut queue: MutexGuard<'_, Queue>) {
        queue.running -= 1;
        queue.finished += 1;
        drop(queue);
        self.fetched.signal.notify();
    }

    fn work(&self) {
        while let Some(fetch) = self.next_fetch() {
            let cached = self.attachment(&fetch.url).map(Ok);
            let cached = cached.or_else(|| self.fetched.responses().get(&fetch.url).cloned());
            let response = cached.unwrap_or_else(|| {
                let response = self.download(&fetch.url);
                self.fetched
                    .responses()
                    .insert(fetch.url.clone(), response.clone());
                response
            });
            match response {
                Ok(bytes) if !self.take_image_bytes(&bytes) => self.fail(fetch, Failure::TooLarge),
                Ok(bytes) => {
                    let styles = self.styles();
                    fetch.handler.bytes(fetch.requested, bytes);
                    drop(styles);
                    self.finish(self.queue());
                }
                Err(failure) => self.fail(fetch, failure),
            }
        }
    }

    /// The message's own image an `attachment:N` URL points at.
    fn attachment(&self, url: &str) -> Option<Bytes> {
        let index = url.strip_prefix("attachment:")?.parse::<usize>().ok()?;
        self.images.get(index)?.clone()
    }

    /// Fetches `url` within what is left of the message's byte budget.
    fn download(&self, url: &str) -> Response {
        let left = &self.fetched.bytes_left;
        let limit = MAX_RESOURCE_BYTES.min(left.load(Ordering::SeqCst));
        let bytes = self
            .agent
            .get(url)
            .call()
            .and_then(|mut response| response.body_mut().with_config().limit(limit).read_to_vec())
            .map_err(|error| Failure::from_fetch(&error, limit))?;
        let size = bytes.len() as u64;
        left.try_update(Ordering::SeqCst, Ordering::SeqCst, |left| left.checked_sub(size))
            .map_err(|_| Failure::OverLimit)?;
        Ok(bytes.into())
    }

    /// Takes the peak memory decoding `bytes` needs out of the page's image budget, from the
    /// image's header; false when the budget doesn't cover it. Anything that isn't an image
    /// costs nothing.
    fn take_image_bytes(&self, bytes: &[u8]) -> bool {
        let Some(decoded) = decoding_peak(bytes) else {
            return true;
        };
        self.image_bytes_left
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                left.checked_sub(decoded)
            })
            .is_ok()
    }

    fn next_fetch(&self) -> Option<Fetch> {
        let mut queue = self.queue();
        if self.aborted.aborted() {
            queue.waiting.clear();
        }
        let fetch = queue.waiting.pop_front();
        if fetch.is_some() {
            queue.running += 1;
        } else {
            queue.workers -= 1;
        }
        fetch
    }
}

/// The bytes decoding an image holds at once: its pixels in the file's own colour type
/// (16 bits a channel for some PNGs) and, unless that is already RGBA8, the RGBA8 copy Blitz
/// makes from them.
fn decoding_peak(bytes: &[u8]) -> Option<u64> {
    let decoder = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?
        .into_decoder()
        .ok()?;
    let (width, height) = decoder.dimensions();
    let rgba8 = u64::from(width) * u64::from(height) * 4;
    let native = decoder.total_bytes();
    Some(if decoder.color_type() == ColorType::Rgba8 {
        native
    } else {
        native.saturating_add(rgba8)
    })
}

impl NetProvider for RemoteNet {
    /// Answers with the requested URL, not the fetched one: Blitz matches images to the nodes
    /// waiting for them by URL. Relative URLs inside a remote stylesheet therefore don't resolve.
    fn fetch(&self, _: usize, request: Request, handler: Box<dyn NetHandler>) {
        let requested = request.url.to_string();
        let Some(url) = self.resolve(&request.url) else {
            handler.error(requested, "not remote content".to_owned());
            return;
        };
        let mut queue = self.fetcher.queue();
        let own = url.starts_with("attachment:");
        if !own {
            queue.requests += 1;
        }
        if !own
            && (queue.requests > self.fetcher.fetched.max_requests
                || !self.fetcher.fetched.take_request(&url))
        {
            queue.count(&url, Failure::OverLimit);
            drop(queue);
            handler.error(requested, Failure::OverLimit.message());
            return;
        }
        queue.waiting.push_back(Fetch {
            requested,
            url,
            handler,
        });
        if queue.workers < WORKERS {
            let fetcher = Arc::clone(&self.fetcher);
            if std::thread::Builder::new().spawn(move || fetcher.work()).is_ok() {
                queue.workers += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead as _, BufReader, Write as _};
    use std::net::TcpListener;
    use std::sync::Weak;
    use std::sync::atomic::AtomicUsize;
    use std::time::Instant;

    use blitz_traits::net::AbortController;
    use mail_mime::SanitizedHtml;

    use super::*;
    use crate::tests::{painted, pixel};
    use crate::{FailedRemote, Page, REMOTE_TIMEOUT, Remote, Session, Tile, open};

    const GREEN_PNG: [u8; 69] = [
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52, 0x00,
        0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90, 0x77, 0x53, 0xde, 0x00,
        0x00, 0x00, 0x0c, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0x60, 0x68, 0x60, 0x00, 0x00, 0x01, 0x04,
        0x00, 0x81, 0x70, 0xf6, 0xc7, 0xa5, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60,
        0x82,
    ];

    #[derive(Default)]
    struct Requests {
        served: AtomicUsize,
        open: AtomicUsize,
        peak: AtomicUsize,
    }

    fn image_server(png: &[u8], delay: Duration) -> (String, Arc<Requests>) {
        let png = png.to_vec();
        let (origin, requests) = server(delay, move |_, _| png.clone());
        (format!("{origin}/pixel.png"), requests)
    }

    /// Serves `respond(origin, path)` to every request, `delay` after reading it.
    fn server(
        delay: Duration,
        respond: impl Fn(&str, &str) -> Vec<u8> + Send + Sync + 'static,
    ) -> (String, Arc<Requests>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Requests::default());
        let counts = Arc::clone(&requests);
        let respond = Arc::new(respond);
        let base = origin.clone();
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let counts = Arc::clone(&counts);
                let respond = Arc::clone(&respond);
                let origin = base.clone();
                std::thread::spawn(move || {
                    let open = counts.open.fetch_add(1, Ordering::SeqCst) + 1;
                    counts.peak.fetch_max(open, Ordering::SeqCst);
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    let mut request_line = String::new();
                    let _ = reader.read_line(&mut request_line);
                    let mut line = String::new();
                    while reader.read_line(&mut line).is_ok_and(|n| n > 2) {
                        line.clear();
                    }
                    std::thread::sleep(delay);
                    let path = request_line.split(' ').nth(1).unwrap_or("/");
                    let body = respond(&origin, path);
                    counts.served.fetch_add(1, Ordering::SeqCst);
                    counts.open.fetch_sub(1, Ordering::SeqCst);
                    let head = format!(
                        "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(head.as_bytes());
                    let _ = stream.write_all(&body);
                });
            }
        });
        (origin, requests)
    }

    struct Painted {
        failed_remote: FailedRemote,
        tiles: Vec<Tile>,
    }

    fn paint(html: &SanitizedHtml, width: f32, remote: Remote, session: &Session) -> Painted {
        let (page, tiles) = painted(html, width, 1., remote, session);
        Painted {
            failed_remote: page.failed_remote,
            tiles,
        }
    }

    /// A provider for `urls` with remote content allowed.
    fn remote_net(urls: &[String], fetched: Arc<Fetched>, aborted: AbortSignal) -> RemoteNet {
        let content = Content {
            html: SanitizedHtml {
                remote_resources: urls.to_vec(),
                ..SanitizedHtml::default()
            },
            images: Vec::new(),
            remote: Remote::Allowed,
        };
        RemoteNet::new(&content, fetched, aborted)
    }

    /// `<img src="attachment:N">` for each of `images`, 40 px square, laid out with the bytes of
    /// the message's own images.
    fn attached_images(images: &[Option<&[u8]>], remote: Remote) -> (Page, Vec<Tile>) {
        let tags: String = (0..images.len())
            .map(|n| format!(r#"<img src="attachment:{n}" width="40" height="40" style="display:block">"#))
            .collect();
        let html = SanitizedHtml {
            html: format!(r#"<body style="margin:0">{tags}</body>"#),
            ..SanitizedHtml::default()
        };
        let images: Vec<_> = images
            .iter()
            .map(|image| image.map(Bytes::copy_from_slice))
            .collect();
        let (page, document) = open(&html, &images, 100., 1., remote, &Session::default())
            .expect("renders")
            .expect("not cancelled");
        let tiles = (0..page.tiles())
            .map(|index| document.paint(index).expect("paints").expect("a tile"))
            .collect();
        (page, tiles)
    }

    #[test]
    fn the_messages_own_images_are_painted_with_remote_content_blocked() {
        let (_, tiles) = attached_images(&[Some(&GREEN_PNG)], Remote::Blocked);
        assert_eq!(pixel(&tiles, 20, 20), [0, 128, 0]);
    }

    #[test]
    fn remote_content_stays_blocked_beside_the_messages_own_images() {
        let (url, requests) = image_server(&GREEN_PNG, Duration::ZERO);
        let html = SanitizedHtml {
            html: r#"<img src="attachment:0" width="40" height="40"><img src="remote:0" width="40" height="40">"#
                .to_owned(),
            remote_resources: vec![url],
            inline: vec![0],
        };
        let images = [Some(Bytes::from_static(&GREEN_PNG))];
        open(&html, &images, 100., 1., Remote::Blocked, &Session::default())
            .expect("renders")
            .expect("not cancelled");
        assert_eq!(requests.served.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn seventy_inline_images_are_all_painted_past_the_request_cap() {
        let images = vec![Some(&GREEN_PNG[..]); MAX_REQUESTS + 6];
        let (_, tiles) = attached_images(&images, Remote::Blocked);
        let last = u32::try_from(images.len() - 1).unwrap() * 40 + 20;
        assert_eq!(pixel(&tiles, 20, last), [0, 128, 0]);
    }

    #[test]
    fn an_image_the_message_does_not_hold_is_left_blank() {
        let (_, tiles) = attached_images(&[None, Some(&GREEN_PNG)], Remote::Allowed);
        assert_eq!(
            (pixel(&tiles, 20, 20), pixel(&tiles, 20, 60)),
            ([255, 255, 255], [0, 128, 0])
        );
    }

    #[test]
    fn the_messages_own_images_count_against_the_decoding_budget() {
        let content = Content {
            html: SanitizedHtml::default(),
            images: vec![Some(Bytes::from(png_declaring(20_000, 20_000, 8, 6)))],
            remote: Remote::Blocked,
        };
        let net = RemoteNet::new(&content, Arc::default(), AbortSignal::default());
        let answers = Arc::new(Mutex::new(Vec::new()));
        let request = Request::get(Url::parse("attachment:0").unwrap());
        net.fetch(0, request, Box::new(Answers(Arc::clone(&answers))));
        wait_until(|| net.in_flight() == 0);
        assert_eq!(*answers.lock().unwrap(), [false]);
    }

    #[test]
    fn the_messages_own_images_over_the_budget_are_not_failed_remote_content() {
        let (page, _) = attached_images(&[Some(&png_declaring(20_000, 20_000, 8, 6))], Remote::Allowed);
        assert_eq!(page.failed_remote, FailedRemote::default());
    }

    fn fetch_all(net: &RemoteNet, count: usize, handler: impl Fn() -> Box<dyn NetHandler>) {
        for index in 0..count {
            let request = Request::get(Url::parse(&format!("remote:{index}")).unwrap());
            net.fetch(0, request, handler());
        }
    }

    fn wait_until(done: impl Fn() -> bool) {
        let started = Instant::now();
        while !done() && started.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn remote_images(count: usize, url: &str) -> SanitizedHtml {
        let images: String = (0..count)
            .map(|index| {
                format!(r#"<img src="remote:{index}" width="40" height="40" style="display:block">"#)
            })
            .collect();
        SanitizedHtml {
            html: format!(r#"<body style="margin:0">{images}</body>"#),
            remote_resources: (0..count).map(|index| format!("{url}?{index}")).collect(),
            ..SanitizedHtml::default()
        }
    }

    fn png_declaring(width: u32, height: u32, bit_depth: u8, colour_type: u8) -> Vec<u8> {
        let mut png = GREEN_PNG.to_vec();
        png[24] = bit_depth;
        png[25] = colour_type;
        png[16..20].copy_from_slice(&width.to_be_bytes());
        png[20..24].copy_from_slice(&height.to_be_bytes());
        let crc = crc32(&png[12..29]);
        png[29..33].copy_from_slice(&crc.to_be_bytes());
        png
    }

    /// The CRC that closes each PNG chunk (ISO 3309, as in the PNG spec's annex D).
    fn crc32(bytes: &[u8]) -> u32 {
        !bytes.iter().fold(!0, |crc, &byte| {
            (0..8).fold(crc ^ u32::from(byte), |crc, _| {
                (crc >> 1) ^ (0xedb8_8320 & (crc & 1).wrapping_neg())
            })
        })
    }

    /// Holds the provider, as Blitz's stylesheet handlers do to fetch `@import`s.
    struct HoldsProvider {
        _provider: Arc<RemoteNet>,
    }

    impl NetHandler for HoldsProvider {
        fn bytes(self: Box<Self>, _: String, _: Bytes) {}
    }

    struct Answers(Arc<Mutex<Vec<bool>>>);

    impl NetHandler for Answers {
        fn bytes(self: Box<Self>, _: String, _: Bytes) {
            self.0.lock().unwrap().push(true);
        }

        fn error(self: Box<Self>, _: String, _: String) {
            self.0.lock().unwrap().push(false);
        }
    }

    fn answers(body: &[u8], count: usize) -> Vec<bool> {
        let (url, _) = image_server(body, Duration::ZERO);
        let net = remote_net(
            &remote_images(count, &url).remote_resources,
            Arc::default(),
            AbortSignal::default(),
        );
        let answers = Arc::new(Mutex::new(Vec::new()));
        fetch_all(&net, count, || Box::new(Answers(Arc::clone(&answers))));
        wait_until(|| net.in_flight() == 0);
        let mut answers = answers.lock().unwrap().clone();
        answers.sort_unstable_by(|a, b| b.cmp(a));
        answers
    }

    #[test]
    fn a_proxy_does_not_reach_private_addresses_for_the_page() {
        let proxy = TcpListener::bind("127.0.0.1:0").unwrap();
        let proxied = format!("http://{}", proxy.local_addr().unwrap());
        proxy.set_nonblocking(true).unwrap();
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(2)))
            .proxy(Some(ureq::Proxy::new(&proxied).unwrap()));
        let result = public_agent(config)
            .get("http://169.254.169.254/latest/meta-data/")
            .call();
        assert_eq!(
            (
                matches!(result, Err(ureq::Error::HostNotFound)),
                proxy.accept().is_err()
            ),
            (true, true),
            "{result:?}"
        );
    }

    /// Answers one request with `status` and hands over what was asked, head and body.
    fn one_request_server(status: &'static str) -> (String, std::sync::mpsc::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/u?id=1", listener.local_addr().unwrap());
        let (sent, asked) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut request = String::new();
            let mut length = 0;
            let mut line = String::new();
            while reader.read_line(&mut line).is_ok_and(|n| n > 2) {
                if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap();
                }
                request.push_str(&line);
                line.clear();
            }
            let mut body = vec![0; length];
            std::io::Read::read_exact(&mut reader, &mut body).unwrap();
            request.push_str(&String::from_utf8_lossy(&body));
            let _ = write!(
                stream,
                "HTTP/1.1 {status}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
            );
            sent.send(request).unwrap();
        });
        (url, asked)
    }

    #[test]
    fn one_click_unsubscribe_posts_the_rfc_8058_form() {
        let (url, asked) = one_request_server("200 OK");
        let result = unsubscribe_one_click(&url);
        let request = asked.recv().unwrap();
        assert_eq!(
            (
                result,
                request.starts_with("POST /u?id=1 "),
                request.ends_with("\r\nList-Unsubscribe=One-Click")
            ),
            (Ok(()), true, true),
            "{request}"
        );
    }

    #[test]
    fn one_click_unsubscribe_reports_a_refusal() {
        let (url, _asked) = one_request_server("404 Not Found");
        assert_eq!(
            unsubscribe_one_click(&url),
            Err("the list's server answered 404".to_owned())
        );
    }

    #[test]
    fn blocked_remote_content_is_not_fetched() {
        let (url, requests) = image_server(&GREEN_PNG, Duration::ZERO);
        let page = paint(
            &remote_images(1, &url),
            100.,
            Remote::Blocked,
            &Session::default(),
        );
        assert_eq!(
            (requests.served.load(Ordering::SeqCst), pixel(&page.tiles, 20, 20)),
            (0, [255, 255, 255])
        );
    }

    #[test]
    fn allowed_remote_images_are_fetched_and_painted() {
        let (url, requests) = image_server(&GREEN_PNG, Duration::ZERO);
        let page = paint(
            &remote_images(1, &url),
            100.,
            Remote::Allowed,
            &Session::default(),
        );
        assert_eq!(
            (
                requests.served.load(Ordering::SeqCst),
                pixel(&page.tiles, 20, 20),
                page.failed_remote
            ),
            (1, [0, 128, 0], FailedRemote::default())
        );
    }

    #[test]
    fn a_page_counts_images_over_the_decode_cap_as_too_large() {
        let (url, _) = image_server(&png_declaring(20_000, 20_000, 8, 6), Duration::ZERO);
        let page = paint(
            &remote_images(2, &url),
            100.,
            Remote::Allowed,
            &Session::default(),
        );
        assert_eq!(
            page.failed_remote,
            FailedRemote {
                too_large: 2,
                ..FailedRemote::default()
            }
        );
    }

    #[test]
    fn a_page_counts_remote_images_the_server_refused() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/a.png", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let _ = BufReader::new(stream.try_clone().unwrap()).read_line(&mut String::new());
                let _ = stream
                    .write_all(b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n");
            }
        });
        let page = paint(
            &remote_images(1, &url),
            100.,
            Remote::Allowed,
            &Session::default(),
        );
        assert_eq!(
            page.failed_remote,
            FailedRemote {
                refused: 1,
                ..FailedRemote::default()
            }
        );
    }

    #[test]
    fn a_page_splits_refusals_from_errors_worth_retrying() {
        let failed = [
            "403 Forbidden",
            "404 Not Found",
            "410 Gone",
            "429 Too Many Requests",
            "500 Internal Server Error",
            "503 Service Unavailable",
        ]
        .map(|status| {
            let (url, _asked) = one_request_server(status);
            let page = paint(
                &remote_images(1, &url),
                100.,
                Remote::Allowed,
                &Session::default(),
            );
            let failed = page.failed_remote;
            (failed.refused, failed.unavailable, failed.retryable())
        });
        assert_eq!(
            failed,
            [(1, 0, 0), (1, 0, 0), (1, 0, 0), (0, 1, 1), (0, 1, 1), (0, 1, 1)]
        );
    }

    #[test]
    fn a_retried_session_fetches_again_only_what_may_now_load() {
        let (loads, requests) = image_server(&GREEN_PNG, Duration::ZERO);
        let (gone, _asked_gone) = one_request_server("404 Not Found");
        let (busy, _asked_busy) = one_request_server("503 Service Unavailable");
        let html = SanitizedHtml {
            remote_resources: vec![loads, gone, busy],
            ..remote_images(3, "")
        };
        let session = Session::default();
        let first = paint(&html, 100., Remote::Allowed, &session).failed_remote;
        let second = paint(&html, 100., Remote::Allowed, &session.retrying()).failed_remote;
        let failed = |unreachable, unavailable| FailedRemote {
            unreachable,
            unavailable,
            refused: 1,
            ..FailedRemote::default()
        };
        assert_eq!(
            (first, second, requests.served.load(Ordering::SeqCst)),
            (failed(0, 1), failed(1, 0), 1)
        );
    }

    #[test]
    fn a_timed_out_request_is_its_own_failure() {
        let error = ureq::Error::Timeout(ureq::Timeout::Global);
        assert_eq!(Failure::from_fetch(&error, MAX_RESOURCE_BYTES), Failure::TimedOut);
    }

    #[test]
    fn fetches_unfinished_at_the_timeout_count_as_timed_out() {
        let (url, _) = image_server(&GREEN_PNG, Duration::from_secs(2));
        let net = remote_net(
            &remote_images(2, &url).remote_resources,
            Arc::default(),
            AbortSignal::default(),
        );
        fetch_all(&net, 2, || Box::new(Answers(Arc::default())));
        assert_eq!(
            net.failed(),
            FailedRemote {
                timed_out: 2,
                ..FailedRemote::default()
            }
        );
    }

    #[test]
    fn a_raised_session_loads_past_the_message_caps_but_not_the_decode_cap() {
        let failed = |body: &[u8], count, session: &Session| {
            let (url, _) = image_server(body, Duration::ZERO);
            paint(&remote_images(count, &url), 100., Remote::Allowed, session).failed_remote
        };
        let many = MAX_REQUESTS + 6;
        let seven_mib = vec![0; 7 << 20];
        let huge = png_declaring(20_000, 20_000, 8, 6);
        let over = |over_limit| FailedRemote {
            over_limit,
            ..FailedRemote::default()
        };
        let too_large = FailedRemote {
            too_large: 1,
            ..FailedRemote::default()
        };
        assert_eq!(
            [
                failed(&GREEN_PNG, many, &Session::default()),
                failed(&GREEN_PNG, many, &Session::raised()),
                failed(&seven_mib, 3, &Session::default()),
                failed(&seven_mib, 3, &Session::raised()),
                failed(&huge, 1, &Session::raised()),
            ],
            [over(6), over(0), over(1), over(0), too_large]
        );
    }

    #[test]
    fn a_raising_session_fetches_only_what_the_caps_stopped() {
        let (url, requests) = image_server(&GREEN_PNG, Duration::ZERO);
        let html = remote_images(MAX_REQUESTS + 6, &url);
        let session = Session::default();
        let capped = paint(&html, 100., Remote::Allowed, &session).failed_remote;
        let raised = paint(&html, 100., Remote::Allowed, &session.raising()).failed_remote;
        assert_eq!(
            (capped.over_limit, raised, requests.served.load(Ordering::SeqCst)),
            (6, FailedRemote::default(), MAX_REQUESTS + 6)
        );
    }

    #[test]
    fn a_raising_session_has_left_what_was_not_spent() {
        let body = vec![0; 7 << 20];
        let (url, _) = image_server(&body, Duration::ZERO);
        let html = remote_images(3, &url);
        let session = Session::default();
        let capped = paint(&html, 100., Remote::Allowed, &session).failed_remote;
        let raising = session.raising();
        let left = raising.fetched.bytes_left.load(Ordering::SeqCst);
        let raised = paint(&html, 100., Remote::Allowed, &raising).failed_remote;
        assert_eq!(
            (capped.over_limit, left, raised),
            (1, RAISED_FETCHED_BYTES - (14 << 20), FailedRemote::default())
        );
    }

    #[test]
    fn a_resource_over_its_own_cap_is_too_large_for_load_all() {
        let body = vec![0; usize::try_from(MAX_RESOURCE_BYTES).unwrap() + 1];
        let (url, _) = image_server(&body, Duration::ZERO);
        let page = paint(&remote_images(1, &url), 100., Remote::Allowed, &Session::raised());
        assert_eq!(
            page.failed_remote,
            FailedRemote {
                too_large: 1,
                ..FailedRemote::default()
            }
        );
    }

    #[test]
    fn a_page_counts_an_unreachable_remote_image() {
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/a.png", closed.local_addr().unwrap());
        drop(closed);
        let page = paint(
            &remote_images(1, &url),
            100.,
            Remote::Allowed,
            &Session::default(),
        );
        assert_eq!(
            page.failed_remote,
            FailedRemote {
                unreachable: 1,
                ..FailedRemote::default()
            }
        );
    }

    #[test]
    fn a_blocked_page_has_no_failed_remote_content() {
        let page = paint(
            &remote_images(1, "http://127.0.0.1:1/a.png"),
            100.,
            Remote::Blocked,
            &Session::default(),
        );
        assert_eq!(page.failed_remote, FailedRemote::default());
    }

    #[test]
    fn fetches_run_a_few_at_a_time() {
        let (url, requests) = image_server(&GREEN_PNG, Duration::from_millis(50));
        paint(
            &remote_images(12, &url),
            100.,
            Remote::Allowed,
            &Session::default(),
        );
        let peak = requests.peak.load(Ordering::SeqCst);
        assert_eq!(
            (requests.served.load(Ordering::SeqCst), peak <= WORKERS),
            (12, true),
            "{peak}"
        );
    }

    #[test]
    fn a_failed_fetch_is_never_counted_twice() {
        let (url, _) = image_server(&png_declaring(20_000, 20_000, 8, 6), Duration::ZERO);
        let count = 6;
        let net = remote_net(
            &remote_images(count, &url).remote_resources,
            Arc::default(),
            AbortSignal::default(),
        );
        fetch_all(&net, count, || Box::new(Answers(Arc::default())));
        let mut most = 0;
        while net.in_flight() > 0 {
            most = most.max(net.failed().total());
        }
        assert_eq!((most <= count, net.failed().total()), (true, count), "{most}");
    }

    #[test]
    fn aborting_drops_waiting_fetches_whose_handlers_hold_the_provider() {
        let (url, requests) = image_server(&GREEN_PNG, Duration::from_millis(100));
        let fetches = 3 * WORKERS;
        let fetches_of_a_render = AbortController::default();
        let net = Arc::new(remote_net(
            &remote_images(fetches, &url).remote_resources,
            Arc::default(),
            fetches_of_a_render.signal.clone(),
        ));
        fetch_all(&net, fetches, || {
            Box::new(HoldsProvider {
                _provider: Arc::clone(&net),
            })
        });
        let provider: Weak<RemoteNet> = Arc::downgrade(&net);
        drop(net);
        fetches_of_a_render.abort();
        wait_until(|| provider.strong_count() == 0);
        assert_eq!(
            (
                provider.strong_count(),
                requests.served.load(Ordering::SeqCst) <= WORKERS
            ),
            (0, true)
        );
    }

    #[test]
    fn a_message_makes_a_capped_number_of_requests() {
        let answers = answers(&GREEN_PNG, MAX_REQUESTS + 5);
        assert_eq!(answers.iter().filter(|&&fetched| fetched).count(), MAX_REQUESTS);
    }

    #[test]
    fn urls_an_aborted_render_dropped_are_fetched_by_the_next() {
        let (url, _) = image_server(&GREEN_PNG, Duration::from_millis(50));
        let count = MAX_REQUESTS * 5 / 8;
        let urls = remote_images(count, &url).remote_resources;
        let fetched = Arc::<Fetched>::default();
        let aborted_render = AbortController::default();
        let first = remote_net(&urls, Arc::clone(&fetched), aborted_render.signal.clone());
        fetch_all(&first, count, || Box::new(Answers(Arc::default())));
        aborted_render.abort();
        wait_until(|| first.in_flight() == 0);
        let second = remote_net(&urls, fetched, AbortSignal::default());
        let answers = Arc::new(Mutex::new(Vec::new()));
        fetch_all(&second, count, || Box::new(Answers(Arc::clone(&answers))));
        wait_until(|| second.in_flight() == 0);
        assert_eq!(*answers.lock().unwrap(), vec![true; count]);
    }

    #[test]
    fn a_message_fetches_a_capped_number_of_bytes() {
        let three_eighths_of_the_cap = vec![0; (MAX_FETCHED_BYTES * 3 / 8) as usize];
        assert_eq!(answers(&three_eighths_of_the_cap, 3), [true, true, false]);
    }

    #[test]
    fn stylesheets_importing_two_more_stop_at_the_request_cap() {
        let (origin, requests) = server(Duration::ZERO, |origin, path| {
            let n: usize = path
                .trim_matches(|c: char| !c.is_ascii_digit())
                .parse()
                .unwrap_or(0);
            let (left, right) = (2 * n + 1, 2 * n + 2);
            format!(r#"@import url("{origin}/{left}.css"); @import url("{origin}/{right}.css");"#)
                .into_bytes()
        });
        let html = SanitizedHtml {
            html: r#"<html><head><link rel="stylesheet" href="remote:0"></head><body></body></html>"#
                .to_owned(),
            remote_resources: vec![format!("{origin}/0.css")],
            ..SanitizedHtml::default()
        };
        let started = Instant::now();
        paint(&html, 100., Remote::Allowed, &Session::default());
        wait_until(|| requests.served.load(Ordering::SeqCst) >= MAX_REQUESTS);
        let served = requests.served.load(Ordering::SeqCst);
        assert_eq!(
            (
                served > 2,
                served <= MAX_REQUESTS,
                started.elapsed() < REMOTE_TIMEOUT / 2
            ),
            (true, true, true),
            "{served}"
        );
    }

    #[test]
    fn a_stylesheet_importing_itself_ten_times_stops_at_the_request_cap() {
        let (origin, requests) = server(Duration::ZERO, |origin, _| {
            format!(r#"@import url("{origin}/a.css");"#)
                .repeat(10)
                .into_bytes()
        });
        let html = SanitizedHtml {
            html: r#"<html><head><link rel="stylesheet" href="remote:0"></head><body></body></html>"#
                .to_owned(),
            remote_resources: vec![format!("{origin}/a.css")],
            ..SanitizedHtml::default()
        };
        let started = Instant::now();
        let page = paint(&html, 100., Remote::Allowed, &Session::default());
        let refused = page.failed_remote.over_limit;
        assert_eq!(
            (
                requests.served.load(Ordering::SeqCst),
                refused > 0 && refused <= 10 * MAX_REQUESTS,
                started.elapsed() < REMOTE_TIMEOUT / 2
            ),
            (1, true, true),
            "{refused}"
        );
    }

    #[test]
    fn a_session_lays_its_message_out_again_without_fetching_again() {
        let (url, requests) = image_server(&GREEN_PNG, Duration::ZERO);
        let html = remote_images(1, &url);
        let session = Session::default();
        let wide = paint(&html, 100., Remote::Allowed, &session);
        let narrow = paint(&html, 50., Remote::Allowed, &session);
        assert_eq!(
            (
                requests.served.load(Ordering::SeqCst),
                pixel(&wide.tiles, 20, 20),
                pixel(&narrow.tiles, 20, 20)
            ),
            (1, [0, 128, 0], [0, 128, 0])
        );
    }

    #[test]
    fn cancelling_stops_a_render_waiting_on_the_network() {
        let (url, _) = image_server(&GREEN_PNG, Duration::from_secs(6));
        let session = Session::default();
        let selection_changes = session.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            selection_changes.cancel();
        });
        let started = Instant::now();
        let opened = open(&remote_images(1, &url), &[], 100., 1., Remote::Allowed, &session);
        assert_eq!(
            (
                matches!(opened, Ok(None)),
                started.elapsed() < Duration::from_secs(3)
            ),
            (true, true)
        );
    }

    #[test]
    fn a_slow_image_server_gets_one_layout_per_arrival_at_most() {
        let count = 6;
        let (origin, _) = server(Duration::from_millis(100), |_, path| {
            let index: u64 = path.rsplit('?').next().and_then(|n| n.parse().ok()).unwrap_or(0);
            std::thread::sleep(Duration::from_millis(100 * index));
            GREEN_PNG.to_vec()
        });
        let session = Session::default();
        let html = remote_images(count, &format!("{origin}/pixel.png"));
        let page = paint(&html, 100., Remote::Allowed, &session);
        let layouts = session.layouts.load(Ordering::SeqCst);
        assert_eq!(
            ((3..=count + 2).contains(&layouts), pixel(&page.tiles, 20, 220)),
            (true, [0, 128, 0]),
            "{layouts} layouts"
        );
    }

    #[test]
    fn a_stylesheet_that_fails_ends_the_wait() {
        let html = SanitizedHtml {
            html: r#"<html><head><link rel="stylesheet" href="remote:0"></head><body></body></html>"#
                .to_owned(),
            remote_resources: vec!["http://127.0.0.1:1/a.css".to_owned()],
            ..SanitizedHtml::default()
        };
        let session = Session::default();
        let started = Instant::now();
        let page = paint(&html, 100., Remote::Allowed, &session);
        let layouts = session.layouts.load(Ordering::SeqCst);
        assert_eq!(
            (
                page.failed_remote.unreachable,
                started.elapsed() < REMOTE_TIMEOUT / 2,
                (2..=3).contains(&layouts)
            ),
            (1, true, true),
            "{layouts} layouts"
        );
    }

    #[test]
    fn perf_closing_a_message_ends_the_wait_for_an_image_within_50_ms() {
        // The first render of a process scans the system's fonts.
        paint(
            &SanitizedHtml::default(),
            100.,
            Remote::Blocked,
            &Session::default(),
        );
        let (url, requests) = image_server(&GREEN_PNG, Duration::from_secs(5));
        let session = Session::default();
        let reader = session.clone();
        let closing = std::thread::spawn(move || {
            wait_until(|| requests.open.load(Ordering::SeqCst) > 0);
            std::thread::sleep(Duration::from_millis(300));
            let closed = Instant::now();
            reader.cancel();
            closed
        });
        let opened = open(&remote_images(1, &url), &[], 100., 1., Remote::Allowed, &session);
        let took = closing.join().unwrap().elapsed();
        let layouts = session.layouts.load(Ordering::SeqCst);
        assert_eq!(
            (
                matches!(opened, Ok(None)),
                took < Duration::from_millis(50),
                layouts
            ),
            (true, true, 1),
            "{took:?}, {layouts} layouts"
        );
    }

    #[test]
    fn a_16_bit_png_is_charged_for_its_wide_pixels() {
        let rgba8 = png_declaring(4096, 4096, 8, 6);
        let rgba16 = png_declaring(4096, 4096, 16, 6);
        assert_eq!(
            (answers(&rgba8, 1), answers(&rgba16, 1)),
            (vec![true], vec![false])
        );
    }

    #[test]
    fn images_are_refused_once_the_budget_is_spent() {
        let half_the_budget = png_declaring(4096, 4096, 8, 6);
        assert_eq!(answers(&half_the_budget, 3), [true, true, false]);
    }

    #[test]
    fn a_page_with_an_image_past_the_budget_is_painted_without_it() {
        let (url, _) = image_server(&png_declaring(20_000, 20_000, 8, 6), Duration::ZERO);
        let page = paint(
            &remote_images(1, &url),
            100.,
            Remote::Allowed,
            &Session::default(),
        );
        assert_eq!(pixel(&page.tiles, 20, 20), [255, 255, 255]);
    }

    #[test]
    fn placeholders_resolve_to_their_remote_url() {
        let net = remote_net(
            &[
                "https://a.example/1.png".to_owned(),
                "//a.example/2.png".to_owned(),
            ],
            Arc::default(),
            AbortSignal::default(),
        );
        let url = |s: &str| net.resolve(&Url::parse(s).unwrap());
        assert_eq!(
            (
                url("remote:0"),
                url("remote:1"),
                url("remote:2"),
                url("attachment:0")
            ),
            (
                Some("https://a.example/1.png".to_owned()),
                Some("https://a.example/2.png".to_owned()),
                None,
                None
            )
        );
    }
}
